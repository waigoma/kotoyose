use std::path::PathBuf;

use anyhow::Context;
use chrono::{DateTime, Utc};
use futures_util::FutureExt;
use kotoyose_domain::ConfigV2;
use kotoyose_server::{AdminAuthConfig, AppState, build_router};
use kotoyose_storage::{SecretStore, SessionRepository, StoragePool};
use tracing_subscriber::EnvFilter;

#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some("mcp-bridge".as_ref()) {
        return kotoyose_server::mcp_bridge::run_from_env().await;
    }
    let executable = std::env::current_exe()?
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("server executable path is not valid UTF-8"))?;
    // 実行中に同じパスへ再ビルドすると、Linux の current_exe は末尾に " (deleted)" が付く。
    // 置き換わった新しいバイナリも mcp-bridge を持つので、元のパスを使う。
    let executable = executable
        .strip_suffix(" (deleted)")
        .map(str::to_owned)
        .unwrap_or(executable);
    kotoyose_runtime::mcp_bridge::set_bridge_command(vec![executable, "mcp-bridge".into()])
        .map_err(|_| anyhow::anyhow!("MCP bridge command already configured"))?;
    let started_at = Utc::now();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "kotoyose_server=info,tower_http=info".into()),
        )
        .init();
    let instance = uuid::Uuid::new_v4();
    let state = bootstrap(started_at).await?;
    tokio::spawn(kotoyose_server::warm_provider_cache(state.clone()));
    tokio::spawn(kotoyose_server::warm_agent_models(state.clone()));
    let host = std::env::var("HOST").unwrap_or_else(|_| "127.0.0.1".into());
    validate_bind(&host, &state.auth)?;
    let port: u16 = std::env::var("PORT")
        .unwrap_or_else(|_| "8000".into())
        .parse()
        .context("PORT must be a number")?;
    let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
    state.set_self_url(listener.local_addr()?);
    tracing::info!(%instance, %host, port, "kotoyose server listening");
    let child_home = kotoyose_server::child_mtls::child_home();
    kotoyose_server::child_mtls::initialize(&child_home, &state)?;
    tracing::info!(update_dir = %state.update_dir.display(), "Child update publication directory");
    let update = state.host_update.clone();
    update.spawn_background_checks();
    let restart = update.clone();
    let shutdown = async move {
        tokio::select! {
            () = shutdown_signal() => {}
            () = restart.restart_requested() => {}
        }
    }
    .shared();
    let child = if let Ok(port) = std::env::var("KOTOYOSE_CHILD_PORT") {
        let port = port
            .parse::<u16>()
            .context("KOTOYOSE_CHILD_PORT must be a port number")?;
        let bind = std::env::var("KOTOYOSE_CHILD_BIND").unwrap_or_else(|_| "0.0.0.0".into());
        let state = state.clone();
        let shutdown = shutdown.clone();
        Some(tokio::spawn(async move {
            kotoyose_server::child_mtls::serve(&bind, port, child_home, state, shutdown).await
        }))
    } else {
        None
    };
    let router = build_router(state.clone());
    let http = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(shutdown)
            .await
    });
    tokio::spawn(kotoyose_server::delegation::recover(state));
    let serve = async {
        if let Some(child) = child {
            tokio::try_join!(async { child.await? }, async {
                http.await?.map_err(anyhow::Error::from)
            },)?;
        } else {
            http.await??;
        }
        Ok(())
    };
    tokio::pin!(serve);
    tokio::select! {
        biased;
        () = update.restart_requested() => {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(10), serve).await;
            std::process::exit(75);
        }
        result = &mut serve => result,
    }
}

async fn bootstrap(started_at: DateTime<Utc>) -> anyhow::Result<std::sync::Arc<AppState>> {
    let explicit = std::env::var_os("KOTOYOSE_CONFIG").is_some();
    let config_path = std::env::var("KOTOYOSE_CONFIG")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("config.yml"));
    let (config, stored_path) = if config_path.exists() {
        let text = tokio::fs::read_to_string(&config_path)
            .await
            .with_context(|| format!("failed to read {}", config_path.display()))?;
        let config = ConfigV2::from_yaml_str(&text).context("invalid KOTOYOSE_CONFIG")?;
        (config, Some(config_path))
    } else if explicit {
        anyhow::bail!("{} does not exist", config_path.display());
    } else {
        tracing::warn!("config.yml not found; starting with an empty config");
        (ConfigV2::default(), None)
    };
    let pool = StoragePool::from_env().await?;
    let storage_mode = if let Some(pg) = pool.pg_pool() {
        // DB は Host 1 台で使う前提。起動前から残っている処理中の行を回収する。
        SessionRepository::new(pg)
            .fail_stale_in_progress(started_at, kotoyose_storage::RESTART_REASON)
            .await
            .context("failed to reconcile interrupted turns")?;
        "postgres"
    } else {
        "memory"
    };
    let secrets = load_secrets(&pool).await?;
    tracing::info!(
        storage = storage_mode,
        secrets_enabled = secrets.is_some(),
        config = ?stored_path,
        "kotoyose bootstrap complete"
    );
    Ok(AppState::new(
        config,
        stored_path,
        pool,
        AdminAuthConfig::from_env(),
        secrets,
    ))
}

async fn load_secrets(pool: &StoragePool) -> anyhow::Result<Option<SecretStore>> {
    let key_file = std::env::var("KOTOYOSE_MASTER_KEY_FILE")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join(".local/share/kotoyose/master.key"))
        });
    let has_env = std::env::var("KOTOYOSE_SECRETS_KEY")
        .ok()
        .is_some_and(|v| !v.is_empty());
    if !has_env && !key_file.as_ref().is_some_and(|f| f.is_file()) {
        return Ok(None);
    }
    let path = std::env::var("KOTOYOSE_SECRETS_PATH")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let file = key_file.unwrap_or_default();
    let store = SecretStore::from_env_or_file(
        path.as_deref().unwrap_or("secrets.json"),
        "KOTOYOSE_SECRETS_KEY",
        &file,
    )
    .with_context(|| "failed to load secrets master key")?;
    if path.is_none()
        && let Some(pg) = pool.pg_pool()
    {
        let store = store.with_postgres(pg);
        store.ensure_schema().await?;
        return Ok(Some(store));
    }
    Ok(Some(store))
}

async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c().map(|_| ());
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                tracing::error!(error = %err, "failed to install SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("shutdown signal received");
}

fn validate_bind(host: &str, auth: &AdminAuthConfig) -> anyhow::Result<()> {
    if auth.auth_disabled() && !matches!(host, "127.0.0.1" | "::1" | "localhost") {
        anyhow::bail!("Refusing to bind non-loopback address without KOTOYOSE_TOKEN");
    }
    Ok(())
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    #[test]
    fn unauthenticated_listener_requires_loopback() {
        let disabled = AdminAuthConfig::new("admin", None);
        for host in ["127.0.0.1", "::1", "localhost"] {
            assert!(validate_bind(host, &disabled).is_ok());
        }
        for host in ["0.0.0.0", "::", "198.51.100.5", "localhost.evil"] {
            assert!(validate_bind(host, &disabled).is_err());
            assert!(
                validate_bind(host, &AdminAuthConfig::new("admin", Some("token".into()))).is_ok()
            );
        }
    }
}
