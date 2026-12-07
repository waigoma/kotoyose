use std::{path::Path, process::Stdio, sync::OnceLock, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::{process::Command, sync::RwLock, time::timeout};

use crate::messages;

#[derive(Clone, Deserialize, Serialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    initial: String,
    tone: String,
    pub driver: String,
    #[serde(skip_serializing)]
    cli: String,
    pub packages: Vec<String>,
    aliases: Vec<String>,
    provider: Option<String>,
    login: Option<Login>,
    quota: bool,
    managed: Option<ManagedCli>,
    #[serde(skip_deserializing)]
    local_login: bool,
}

#[derive(Clone, Deserialize, Serialize)]
struct Login {
    command: Vec<String>,
    cli_name: String,
    status: Vec<String>,
    #[serde(skip_deserializing)]
    status_check: bool,
}

#[derive(Clone, Deserialize, Serialize)]
struct ManagedCli {
    version: String,
}

#[derive(Deserialize)]
struct Catalog {
    providers: Vec<Provider>,
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut catalog: Catalog = serde_json::from_str(include_str!(concat!(
            env!("OUT_DIR"),
            "/child_components.json"
        )))
        .expect("valid child components catalog");
        for provider in &mut catalog.providers {
            if let Some(spec) = provider.login_status_spec()
                && let Some(login) = &mut provider.login
            {
                login.status_check = kotoyose_runtime::login::supports_login_status(&spec);
            }
            provider.local_login = provider.login_spec().is_some();
        }
        catalog
    })
}

pub fn providers() -> Vec<Provider> {
    catalog().providers.clone()
}

pub fn provider(id: &str) -> Option<Provider> {
    catalog().providers.iter().find(|row| row.id == id).cloned()
}

impl Provider {
    pub(crate) fn terminal_login_command(&self) -> Option<String> {
        self.login.as_ref().map(|login| login.command.join(" "))
    }

    pub(crate) fn login_spec(&self) -> Option<kotoyose_runtime::login::LoginSpec> {
        kotoyose_runtime::login::login_spec(self.provider.as_deref().unwrap_or(&self.id), false)
    }

    pub(crate) fn cli_path(&self, home: &Path) -> std::path::PathBuf {
        crate::native_runner::official::resolve_native_cli(home, &self.id, &self.cli)
    }

    fn login_status_spec(&self) -> Option<kotoyose_protocol::StatusOperation> {
        let login = self.login.as_ref()?;
        kotoyose_runtime::login::builtin_status(self.provider.as_deref().unwrap_or(&self.id))
            .filter(|spec| spec.argv == login.status)
    }
}

pub fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}

#[derive(Deserialize, Serialize)]
pub struct Probe {
    id: String,
    system_cli: bool,
    system_version: Option<String>,
    turns_supported: bool,
    managed_available: bool,
}

pub static COMPONENT_LOCK: RwLock<()> = RwLock::const_new(());

#[derive(Clone, Copy)]
pub enum ProbeMode {
    Status,
    Check,
}

async fn native_probe(home: &Path, mode: ProbeMode) -> Vec<Probe> {
    let managed = crate::native_runner::installed_providers(home);
    let mut rows = Vec::new();
    for provider in &catalog().providers {
        let binary = provider.cli_path(home);
        let cli = (binary.is_absolute() && binary.is_file()).then_some(binary);
        let mut system_version = None;
        if let Some(path) = &cli
            && matches!(mode, ProbeMode::Status | ProbeMode::Check)
            && let Ok(Ok(output)) = timeout(
                Duration::from_secs(5),
                command(path).arg("--version").output(),
            )
            .await
            && output.status.success()
        {
            system_version = String::from_utf8(output.stdout)
                .ok()
                .map(|text| crate::component_output::redact(text.trim(), None));
        }
        let managed_available = managed.iter().any(|row| {
            ["provider", "profile"]
                .iter()
                .filter_map(|key| row[key].as_str())
                .any(|id| {
                    let family = id
                        .strip_suffix("-cli")
                        .or_else(|| id.strip_suffix("-build"))
                        .unwrap_or(id);
                    family == provider.id || provider.provider.as_deref() == Some(family)
                })
        });
        // 組み込みの native driver は CLI の導入前でも turn を扱える。UI は CLI の有無で案内する。
        let native = is_native_driver(&provider.driver);
        rows.push(Probe {
            id: provider.id.clone(),
            system_cli: cli.is_some(),
            system_version,
            turns_supported: native || cli.is_some() || managed_available,
            managed_available,
        });
    }
    rows
}

#[derive(Debug)]
pub enum AvailabilityError {
    Busy,
}

impl std::fmt::Display for AvailabilityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Busy => messages::COMPONENT_BUSY,
        })
    }
}

impl std::error::Error for AvailabilityError {}

fn is_native_driver(driver: &str) -> bool {
    matches!(driver, "claude.agent-sdk" | "codex.app-server")
}

fn native_adapters() -> Vec<String> {
    catalog()
        .providers
        .iter()
        .filter(|row| is_native_driver(&row.driver))
        .map(|row| row.driver.clone())
        .collect()
}

pub async fn available(_home: &Path) -> Result<Vec<String>, AvailabilityError> {
    let _guard = COMPONENT_LOCK
        .try_read()
        .map_err(|_| AvailabilityError::Busy)?;
    Ok(native_adapters())
}

#[derive(Serialize)]
pub struct Status {
    pub providers: Vec<Provider>,
    pub installed: Vec<Probe>,
    /// Python を必要としない native runner が既定かどうか。
    pub native_runtime: bool,
    pub error: Option<&'static str>,
}

pub async fn status(home: &Path, mode: ProbeMode) -> Status {
    let native_runtime = crate::native_runner::is_default();
    let providers = providers();
    let Ok(_guard) = COMPONENT_LOCK.try_read() else {
        return Status {
            native_runtime,
            providers,
            installed: Vec::new(),
            error: Some(messages::COMPONENT_BUSY),
        };
    };
    Status {
        native_runtime,
        providers,
        installed: native_probe(home, mode).await,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_status_without_python_on_path() {
        const MARKER: &str = "KOTOYOSE_NATIVE_PROBE_TEST";
        if std::env::var_os(MARKER).is_none() {
            let empty_profile = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "components::tests::native_status_without_python_on_path",
                    "--nocapture",
                ])
                .env(MARKER, "1")
                .env("PATH", "")
                .env("HOME", empty_profile.path())
                .env("USERPROFILE", empty_profile.path())
                .env("APPDATA", empty_profile.path())
                .env("LOCALAPPDATA", empty_profile.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        assert!(crate::native_runner::is_default());
        let home = tempfile::tempdir().unwrap();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for mode in [ProbeMode::Status, ProbeMode::Check] {
                let status = status(home.path(), mode).await;
                assert_eq!(status.error, None);
                assert!(status.native_runtime);
                let payload = serde_json::to_value(&status).unwrap();
                assert_eq!(payload["native_runtime"], true);
                for removed in ["can_manage_packages", "needs_reinstall", "auto_repair"] {
                    assert!(payload.get(removed).is_none(), "{removed}");
                }
                for probe in payload["installed"].as_array().unwrap() {
                    for removed in ["packages", "bundled_cli", "choice", "sdk_importable"] {
                        assert!(probe.get(removed).is_none(), "{removed}");
                    }
                }
                assert_eq!(status.installed.len(), catalog().providers.len());
                assert!(
                    status
                        .installed
                        .iter()
                        .all(|row| !row.system_cli && row.system_version.is_none())
                );
                for row in &status.installed {
                    let built_in = matches!(row.id.as_str(), "claude" | "codex");
                    assert_eq!(row.turns_supported, built_in, "{}", row.id);
                }
            }
            assert_eq!(
                available(home.path()).await.unwrap(),
                vec!["claude.agent-sdk", "codex.app-server"]
            );
        });
    }
}

#[cfg(test)]
#[test]
fn catalog_login_status_matches_runtime() {
    for provider in providers() {
        if let Some(login) = &provider.login {
            let name = provider.provider.as_deref().unwrap_or(&provider.id);
            let check = kotoyose_runtime::login::status_check(name).unwrap();
            assert_eq!(login.status, check.argv, "{name}");
        }
    }
}
