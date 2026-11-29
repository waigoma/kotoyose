//! Python を使わない provider-data のローカル承認ストア。
use super::{artifact_root, declaration, safe_id};
use crate::state;
use anyhow::{Context, Result, ensure};
use kotoyose_protocol::{Capability, ProviderDeclaration, parse_declaration};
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

fn platform(row: &ProviderDeclaration) -> Option<&kotoyose_protocol::PlatformPin> {
    row.platforms
        .iter()
        .find(|p| format!("{}-{}", p.os, p.arch) == crate::declarations::platform_key())
}

pub(crate) fn preview(home: &Path) -> Result<Value> {
    if root(home).exists() {
        let _ = secure(&root(home));
    }
    let stored = match read(&root(home).join("offered.json"), 128 * 1024) {
        Ok(value) => value,
        Err(error) if !root(home).join("offered.json").exists() => {
            let _ = error;
            return Ok(json!({"offers":[]}));
        }
        Err(error) => return Err(error),
    };
    let rows = offers(&stored)?;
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
        let pin = platform(&row);
        let unrestricted = pin.is_some_and(|p| p.max_capability == Capability::Unrestricted);
        let mut commands = Vec::new();
        if let Some(pin) = pin {
            let mut prefix = vec![
                pin.install
                    .entrypoint
                    .as_ref()
                    .unwrap_or(&pin.install.binary)
                    .clone(),
            ];
            prefix.extend(pin.install.entrypoint_args.iter().cloned());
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
        let artifacts = pin.map(|p| p.install.urls.iter().map(|url| json!({
            "url":url,"sha256":p.install.sha256,"version":p.install.version,"platform":crate::declarations::platform_key()
        })).collect::<Vec<_>>()).unwrap_or_default();
        entries.push(json!({
            "id":row.id, "profile_id":row.profile_id, "display_name":row.display_name,
            "publisher":row.publisher, "sha256":row.sha256,
            "driver":if row.acp.is_some(){"cli.acp"}else{"cli.print"},
            "contract_version":row.contract_version, "status":status,
            "capability":pin.map(|p|capability(p.max_capability)),
            "approved_capability":if approved {Some(approved_capability)} else {None},
            "can_install":approved && pin.is_some(),
            "installed":approved && kotoyose_runtime::installer::managed_command(&row,&artifact_root(home)).is_ok(),
            "binary":pin.map(|p|&p.install.binary), "version":row.version,
            "platform":crate::declarations::platform_key(), "host_fingerprint":stored["host_fingerprint"],
            "local_login":false, "artifacts":artifacts, "commands":commands,
            "network":{"download_hosts":row.download_hosts,"login_hosts":row.login_hosts,"runtime_hosts":row.runtime_hosts},
            "output_guard_env":row.output_guard_env,
            "rights":if unrestricted {
                "The approved CLI runs with your user rights. Tool limits and the work folder are not enforced."
            } else {
                "The approved CLI runs with your user rights. Only the declared command and approved capability may be used."
            }
        }));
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

pub(crate) fn advertised(home: &Path) -> Vec<Value> {
    let Ok(fingerprint) = state::Host::load(home).map(|h| h.fingerprint) else {
        return vec![];
    };
    let Ok(entries) = std::fs::read_dir(root(home).join("approved")) else {
        return vec![];
    };
    entries.filter_map(|entry| {
        let path=entry.ok()?.path();
        let id=path.file_stem()?.to_str()?;
        let approval=read(&path,24*1024).ok()?;
        let cap=approval["capability"].as_str()?;
        let row=declaration(home,&fingerprint,id,None,cap).ok()?;
        kotoyose_runtime::installer::managed_command(&row,&artifact_root(home)).ok()?;
        Some(json!({"provider":row.id,"profile":row.profile_id,"driver":if row.acp.is_some(){"cli.acp"}else{"cli.print"},"sha256":row.sha256,"contract_version":row.contract_version,"capability":cap}))
    }).collect()
}
