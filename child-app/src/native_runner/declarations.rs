//! Python を使わない provider-data のローカル承認ストア。
use super::{
    approved_declaration, artifact_root, declaration, official, official::VersionProbe, safe_id,
};
use crate::state::{self, InstallSource, ProviderInstallConfig, Settings};
use anyhow::{Context, Result, ensure};
use kotoyose_protocol::{
    Capability, DataDriver, PlatformPin, ProviderDeclaration, parse_declaration,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

fn root(home: &Path) -> PathBuf {
    home.join("provider-declarations")
}

fn secure(path: &Path) -> Result<()> {
    if path.exists() {
        ensure!(
            !std::fs::symlink_metadata(path)?.file_type().is_symlink(),
            "unsafe declaration store"
        );
    }
    state::ensure_private_dir(path)?;
    Ok(())
}

fn read(path: &Path, maximum: u64) -> Result<Value> {
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink() && metadata.len() <= maximum,
        "unsafe declaration file"
    );
    state::read_json(path)
}

fn offers(payload: &Value) -> Result<Vec<ProviderDeclaration>> {
    let offers = payload["offers"]
        .as_array()
        .context("invalid provider catalog")?;
    ensure!(offers.len() <= 16, "too many providers");
    let mut total = 0;
    let mut ids = HashSet::new();
    offers
        .iter()
        .map(|offer| {
            let document = offer["document"]
                .as_str()
                .context("missing provider document")?;
            total += document.len();
            ensure!(total <= 96 * 1024, "catalog too large");
            let row = parse_declaration(document.as_bytes())?;
            ensure!(
                offer["sha256"] == row.sha256
                    && offer["id"] == row.id
                    && ids.insert(row.id.clone()),
                "provider declaration hash or ID mismatch"
            );
            Ok(row)
        })
        .collect()
}

pub(crate) fn store(home: &Path, payload: &Value) -> Result<()> {
    offers(payload)?;
    let fingerprint = state::Host::load(home)?.fingerprint;
    secure(&root(home))?;
    let path = root(home).join("offered.json");
    if path.symlink_metadata().is_ok() {
        read(&path, 128 * 1024)?;
    }
    state::write_secret(
        &path,
        &serde_json::to_vec(&json!({"host_fingerprint":fingerprint,"offers":payload["offers"]}))?,
    )
}

fn capability(value: Capability) -> &'static str {
    match value {
        Capability::Read => "read",
        Capability::Write => "write",
        Capability::Mcp => "mcp",
        Capability::Unrestricted => "unrestricted",
    }
}

pub(super) fn platform(row: &ProviderDeclaration) -> Option<&PlatformPin> {
    row.platforms
        .iter()
        .find(|p| format!("{}-{}", p.os, p.arch) == crate::declarations::platform_key())
}

fn offered(home: &Path) -> Result<Value> {
    read(&root(home).join("offered.json"), 128 * 1024)
}

pub(super) fn native_declaration(home: &Path, provider: &str) -> Option<ProviderDeclaration> {
    let driver = match provider {
        "claude" => DataDriver::ClaudeNative,
        "codex" => DataDriver::CodexNative,
        _ => return None,
    };
    let matches = |row: &ProviderDeclaration| row.driver == driver && row.profile_id == provider;
    let bundled = kotoyose_protocol::bundled_declarations()
        .into_iter()
        .find(matches);
    // Host が提示したパスを native driver で起動するにはローカル承認が要る。
    if let Ok(host) = state::Host::load(home) {
        if let Ok(stored) = offered(home)
            && let Ok(rows) = offers(&stored)
            && let Some(row) = rows.into_iter().find(matches)
            && approved_declaration(home, &host.fingerprint, &row.id, Some(&row.sha256)).is_ok()
        {
            return Some(row);
        }
        if let Ok(row) =
            approved_declaration(home, &host.fingerprint, &format!("{provider}-cli"), None)
            && matches(&row)
        {
            return Some(row);
        }
    }
    bundled
}

pub(crate) fn preview(home: &Path) -> Result<Value> {
    preview_with_refresh(home, None)
}

pub(crate) fn check(home: &Path, id: &str) -> Result<Value> {
    safe_id(id)?;
    preview_with_refresh(home, Some(id))
}

fn preview_with_refresh(home: &Path, refresh_id: Option<&str>) -> Result<Value> {
    if root(home).exists() {
        let _ = secure(&root(home));
    }
    let stored = match offered(home) {
        Ok(value) => value,
        Err(error) if !root(home).join("offered.json").exists() => {
            let _ = error;
            return Ok(json!({"offers":[]}));
        }
        Err(error) => return Err(error),
    };
    let rows = offers(&stored)?;
    let settings = Settings::load(home).unwrap_or_default();
    let bundled = kotoyose_protocol::bundled_declarations();
    let fingerprint = state::Host::load(home)?.fingerprint;
    let revoked = read(&root(home).join("revoked.json"), 64 * 1024).unwrap_or(json!([]));
    let mut entries = vec![];
    for row in rows {
        let approval = read(
            &root(home).join("approved").join(format!("{}.json", row.id)),
            24 * 1024,
        )
        .ok();
        let approved_capability = approval
            .as_ref()
            .and_then(|a| a["capability"].as_str())
            .unwrap_or("read");
        let approved = declaration(
            home,
            &fingerprint,
            &row.id,
            Some(&row.sha256),
            approved_capability,
        )
        .is_ok();
        let status = if approved {
            "approved"
        } else if revoked
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v["sha256"] == row.sha256))
        {
            "revoked"
        } else if approval.is_some() {
            "stale"
        } else {
            "pending"
        };
        let (policy_adapter, quota_provider) = match row.driver {
            DataDriver::ClaudeNative => ("claude.agent-sdk", Some("claude")),
            DataDriver::CodexNative => ("codex.app-server", Some("codex")),
            _ => (
                row.id.as_str(),
                match row.id.as_str() {
                    "agy-cli" => Some("antigravity"),
                    "grok-build" => Some("grok"),
                    _ => None,
                },
            ),
        };
        let is_native = matches!(
            row.driver,
            DataDriver::ClaudeNative | DataDriver::CodexNative
        );
        let config = official::install_config(&settings, &row.id, &row.profile_id);
        let pin = platform(&row);
        let install = pin.and_then(|p| p.install.as_ref());
        let official = official::platform_installer(&row);
        let resolved = if let Some(provider) = quota_provider.filter(|_| is_native && !approved) {
            let binary = official::resolve_native_cli(home, provider, provider);
            (binary.is_absolute() && binary.is_file()).then(|| {
                official::ResolvedCommand::from_path(
                    &binary,
                    config.map_or(InstallSource::Official, |config| config.source),
                )
            })
        } else {
            official::resolve_declaration_command(home, &row, &settings).ok()
        };
        let probe = match refresh_id {
            Some(id) if id == row.id => VersionProbe::Refresh,
            Some(_) => VersionProbe::CachedOnly,
            None => VersionProbe::IfMissing,
        };
        // プレビューだけで未承認の Host 宣言に含まれる argv を起動させない。
        let can_probe =
            approved || (is_native && bundled.iter().any(|bundled| bundled.sha256 == row.sha256));
        let detected_version = resolved
            .as_ref()
            .filter(|_| can_probe)
            .and_then(|resolved| {
                official::cached_version(resolved, &official::version_args(official), probe)
            });
        let pinned_installed = approved
            && install.is_some()
            && (resolved
                .as_ref()
                .is_some_and(|r| r.active_source == InstallSource::Pinned)
                || kotoyose_runtime::installer::managed_command(&row, &artifact_root(home))
                    .is_ok());
        let unrestricted = pin.is_some_and(|p| p.max_capability == Capability::Unrestricted);
        let mut commands = Vec::new();
        let prefix = install
            .map(|install| {
                let mut argv = vec![
                    install
                        .entrypoint
                        .as_ref()
                        .unwrap_or(&install.binary)
                        .clone(),
                ];
                argv.extend(install.entrypoint_args.iter().cloned());
                argv
            })
            .or_else(|| official.map(|official| vec![official.binary_name.clone()]));
        if let Some(prefix) = prefix {
            let command = |operation: &str, args: &[String]| {
                let mut argv = prefix.clone();
                argv.extend(args.iter().cloned());
                json!({"operation":operation,"argv":argv,"placeholders":{"model":"child-validated model id"}})
            };
            commands.push(command("status", &row.status.argv));
            if let Some(acp) = &row.acp {
                for (name, args) in [
                    ("acp (read)", &acp.read_argv),
                    ("acp (write)", &acp.write_argv),
                    ("acp (unrestricted)", &acp.unrestricted_argv),
                ] {
                    if let Some(args) = args {
                        commands.push(command(name, args));
                    }
                }
            }
        }
        let artifacts = install.map(|p| p.urls.iter().map(|url| json!({
            "url":url,"sha256":p.sha256,"version":p.version,"platform":crate::declarations::platform_key()
        })).collect::<Vec<_>>()).unwrap_or_default();
        let installer = official.map(|o| json!({
            "shell": o.shell.as_str(),
            "url": o.url,
            "command": o.display_command(),
            "binary_name": o.binary_name,
            "binary_paths": o.binary_paths,
            "version_argv": o.version_argv,
            "update_mode": if o.update_argv.is_some() { "command" } else { "reinstall" },
            "update_command": o.update_argv.as_ref().map(|a| format!("{} {}", o.binary_name, a.join(" "))).unwrap_or_else(|| o.display_command()),
        }));
        let mut entry = json!({
            "id":row.id, "profile_id":row.profile_id, "display_name":row.display_name,
            "publisher":row.publisher, "sha256":row.sha256,
            "driver":row.driver.as_str(),
            "contract_version":row.contract_version, "status":status,
            "capability":pin.map(|p|capability(p.max_capability)),
            "approved_capability":if approved {Some(approved_capability)} else {None},
            "can_install":approved && (official.is_some() || install.is_some()),
            "installed":resolved.is_some() && (approved || is_native),
            "binary":install.map(|p|p.binary.as_str()).or_else(|| official.map(|o| o.binary_name.as_str())),
            "version":row.version,
            "platform":crate::declarations::platform_key(), "host_fingerprint":stored["host_fingerprint"],
            "local_login":approved && super::login::declaration_spec(&row.id).is_some(), "artifacts":artifacts, "commands":commands,
            "status_check":super::supports_login_status(&row.status),
            "network":{"download_hosts":row.download_hosts,"login_hosts":row.login_hosts,"runtime_hosts":row.runtime_hosts},
            "output_guard_env":row.output_guard_env,
            "rights":if unrestricted {
                "The approved CLI runs with your user rights. Tool limits and the work folder are not enforced."
            } else {
                "The approved CLI runs with your user rights. Only the declared command and approved capability may be used."
            }
        });
        let install_details = json!({
            "is_native": is_native,
            "policy_adapter": policy_adapter,
            "quota_provider": quota_provider,
            "official_installer": installer,
            "has_pinned_install": install.is_some(),
            "pinned_installed": pinned_installed,
            "pinned_present": pinned_paths(home, &row.id, &row.profile_id).map(|paths| paths.iter().any(|p| p.is_dir())).unwrap_or(false),
            "install_source": config.map(|config| config.source).or_else(|| resolved.as_ref().map(|r| r.active_source)).unwrap_or_default(),
            "active_source": resolved.as_ref().map(|r| r.active_source),
            "custom_path": config.and_then(|config| config.custom_path.as_deref()),
            "resolved_path": resolved.as_ref().map(|r| &r.display_path),
            "detected_version": detected_version,
            "can_install_official": approved && official.is_some(),
            "can_install_pinned": approved && install.is_some(),
            "can_update": approved && official.is_some() && resolved.as_ref().is_some_and(|r| r.active_source == InstallSource::Official),
        });
        entry.as_object_mut().expect("offer object").extend(
            install_details
                .as_object()
                .expect("install details")
                .clone(),
        );
        entries.push(entry);
    }
    Ok(
        json!({"offers":entries,"host_fingerprint":stored["host_fingerprint"],"current_fingerprint":fingerprint}),
    )
}

pub(crate) fn approve(
    home: &Path,
    id: &str,
    sha: &str,
    capability: &str,
    confirm: bool,
) -> Result<Value> {
    safe_id(id)?;
    let stored = read(&root(home).join("offered.json"), 128 * 1024)?;
    let fingerprint = state::Host::load(home)?.fingerprint;
    ensure!(
        stored["host_fingerprint"] == fingerprint,
        "provider catalog belongs to another host"
    );
    let row = offers(&stored)?
        .into_iter()
        .find(|r| r.id == id && r.sha256 == sha)
        .context("provider declaration changed")?;
    let maximum = platform(&row)
        .context("unsupported platform")?
        .max_capability;
    let allowed = match capability {
        "read" => matches!(
            maximum,
            Capability::Read | Capability::Write | Capability::Mcp
        ),
        "write" => matches!(maximum, Capability::Write | Capability::Mcp),
        "mcp" => maximum == Capability::Mcp,
        "unrestricted" => maximum == Capability::Unrestricted && confirm,
        _ => false,
    };
    ensure!(
        allowed,
        "capability not offered or unrestricted approval missing"
    );
    secure(&root(home))?;
    secure(&root(home).join("approved"))?;
    let path = root(home).join("approved").join(format!("{id}.json"));
    if path.symlink_metadata().is_ok() {
        read(&path, 24 * 1024)?;
    }
    state::write_secret(
        &path,
        &serde_json::to_vec(
            &json!({"document":row.document,"sha256":sha,"host_fingerprint":fingerprint,"capability":capability,"platform":crate::declarations::platform_key(),"approved_at":chrono::Utc::now().to_rfc3339(),"generation":super::hash(chrono::Utc::now().to_rfc3339().as_bytes())}),
        )?,
    )?;
    preview(home)
}

pub(crate) fn revoke(home: &Path, id: &str) -> Result<Value> {
    safe_id(id)?;
    let path = root(home).join("approved").join(format!("{id}.json"));
    if path.exists() {
        let approval = read(&path, 24 * 1024)?;
        secure(&root(home))?;
        state::write_secret(
            &root(home).join("revoked.json"),
            &serde_json::to_vec(&json!([{"id":id,"sha256":approval["sha256"]}]))?,
        )?;
        std::fs::remove_file(path)?;
    }
    preview(home)
}

/// ローカルで選んだ入手元を保存し、更新後の宣言プレビューを返す。
pub(crate) async fn set_source(
    home: &Path,
    id: &str,
    source: InstallSource,
    custom_path: Option<String>,
) -> Result<Value> {
    safe_id(id)?;
    let custom_path = if source == InstallSource::Custom {
        ensure!(
            custom_path
                .as_ref()
                .is_some_and(|p| p.chars().count() <= 512),
            "custom path is required and must be at most 512 characters"
        );
        official::custom_binary(custom_path.as_deref())?;
        custom_path
    } else {
        None
    };
    let lock = state::SAVE_LOCK.lock().await;
    let home = home.to_owned();
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || {
        let (revision, settings) = state::settings_revision(&home);
        let mut settings = settings?;
        settings.provider_installs.insert(
            id.clone(),
            ProviderInstallConfig {
                source,
                custom_path,
            },
        );
        settings.save(&home, &revision)?;
        drop(lock);
        preview_with_refresh(&home, Some(&id))
    })
    .await?
}

pub(crate) fn advertised(home: &Path) -> Vec<Value> {
    let Ok(fingerprint) = state::Host::load(home).map(|h| h.fingerprint) else {
        return vec![];
    };
    let Ok(entries) = std::fs::read_dir(root(home).join("approved")) else {
        return vec![];
    };
    let settings = Settings::load(home).unwrap_or_default();
    entries.filter_map(|entry| {
        let path=entry.ok()?.path();
        let id=path.file_stem()?.to_str()?;
        let approval=read(&path,24*1024).ok()?;
        let cap=approval["capability"].as_str()?;
        let row=declaration(home,&fingerprint,id,None,cap).ok()?;
        if !matches!(row.driver, DataDriver::CliAcp | DataDriver::CliPrint) {
            return None;
        }
        official::resolve_declaration_command(home,&row,&settings).ok()?;
        Some(json!({"provider":row.id,"profile":row.profile_id,"driver":row.driver.as_str(),"sha256":row.sha256,"contract_version":row.contract_version,"capability":cap}))
    }).collect()
}

fn pinned_paths(home: &Path, id: &str, profile: &str) -> Result<Vec<PathBuf>> {
    safe_id(id)?;
    safe_id(profile)?;
    Ok(vec![
        home.join("tools/provider-data-v2").join(id),
        home.join("tools/provider-data").join(profile),
        home.join("tools/provider-data").join(id),
    ])
}

fn validate_pinned_tree(path: &Path) -> Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        !meta.file_type().is_symlink(),
        "Refusing linked pinned artifact"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "Refusing linked pinned artifact"
        );
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(path)? {
            validate_pinned_tree(&entry?.path())?;
        }
    }
    Ok(())
}

pub(crate) async fn remove_pinned(home: &Path, id: &str, sha: &str) -> Result<Value> {
    let _save = state::SAVE_LOCK.lock().await;
    let _component = crate::components::COMPONENT_LOCK
        .try_write()
        .map_err(|_| anyhow::anyhow!("A component operation is in progress."))?;
    let fingerprint = state::Host::load(home)?.fingerprint;
    let row = approved_declaration(home, &fingerprint, id, Some(sha))?;
    let settings = Settings::load(home)?;
    ensure!(
        official::install_config(&settings, &row.id, &row.profile_id)
            .map(|config| config.source)
            .unwrap_or_default()
            != InstallSource::Pinned
            && !official::resolve_declaration_command(home, &row, &settings)
                .is_ok_and(|resolved| resolved.active_source == InstallSource::Pinned),
        "Switch the install source to Official or Custom before removing the pinned binary."
    );
    let paths = pinned_paths(home, &row.id, &row.profile_id)?;
    for path in &paths {
        for ancestor in path.ancestors().take(3) {
            if let Ok(meta) = std::fs::symlink_metadata(ancestor) {
                ensure!(
                    !meta.file_type().is_symlink(),
                    "Refusing linked pinned artifact"
                );
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(
                        meta.file_attributes() & 0x400 == 0,
                        "Refusing linked pinned artifact"
                    );
                }
            }
        }
        validate_pinned_tree(path)?;
    }
    for path in paths {
        match std::fs::remove_dir_all(path) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => anyhow::bail!(
                "The pinned binary is in use. Stop running turns and try again. {error}"
            ),
        }
    }
    official::invalidate_version_cache(None);
    let mut view = preview_with_refresh(home, Some(id))?;
    view["ok"] = json!(true);
    view["message"] = json!("Pinned binary removed.");
    Ok(view)
}
