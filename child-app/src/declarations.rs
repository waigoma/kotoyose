//! Offered and approved provider declarations stored under the child home.
//!
//! The approval file matches the Python store: original document text, host
//! fingerprint, content hash, OS, capability, and approval time.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, bail};
use ring::digest::{SHA256, digest};
use serde_json::{Value, json};

const MAX_OFFERS: usize = 16;
const MAX_DOCUMENT: usize = 16 * 1024;
const MAX_CATALOG: usize = 96 * 1024;

fn root(home: &Path) -> PathBuf {
    home.join("provider-declarations")
}

fn platform_key() -> String {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{}-{arch}", std::env::consts::OS)
}

fn identifier(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some(char) if char.is_ascii_lowercase())
        && value.len() <= 48
        && value
            .chars()
            .all(|char| char.is_ascii_lowercase() || char.is_ascii_digit() || char == '-')
}

fn sha256_hex(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

const WINDOWS_UNSUPPORTED: &str =
    "Windows provider declarations cannot be approved or stored until Windows support (C4)";

fn ensure_supported() -> Result<()> {
    if cfg!(windows) {
        bail!(WINDOWS_UNSUPPORTED);
    }
    Ok(())
}

fn open_new(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: do not follow a reparse point at the new path.
        options.custom_flags(0x0020_0000);
    }
    options.open(path)
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent"))?;
    if fs::symlink_metadata(parent).is_ok_and(|meta| meta.file_type().is_symlink())
        || fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(io::Error::other(
            "provider declaration path must not be a symlink",
        ));
    }
    fs::create_dir_all(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_nanos())
        .unwrap_or(0);
    let temporary = parent.join(format!(".provider-{unique}.tmp"));
    {
        let mut file = open_new(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(temporary, path)?;
    Ok(())
}

fn python_program() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("KOTOYOSE_CHILD_PYTHON") {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            bail!("KOTOYOSE_CHILD_PYTHON must name an absolute Python executable");
        }
        return Ok(path);
    }
    if let Some(root) = std::env::var_os("VIRTUAL_ENV") {
        let candidate = PathBuf::from(root).join("bin").join("python3");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    #[cfg(debug_assertions)]
    {
        let candidate = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.venv/bin/python3");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    crate::state::python()
}

fn python_validate(payload: &Value) -> Result<Value> {
    let mut child = Command::new(python_program()?)
        .args(["-I", "-m", "kotoyose.provider_data_child", "validate"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .env("PYTHON_DOTENV_DISABLED", "1")
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .spawn()
        .map_err(|_| anyhow::anyhow!("declaration validator is unavailable"))?;
    child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("declaration validator is unavailable"))?
        .write_all(&serde_json::to_vec(payload)?)
        .map_err(|_| anyhow::anyhow!("declaration validator is unavailable"))?;
    let output = child
        .wait_with_output()
        .map_err(|_| anyhow::anyhow!("declaration validator is unavailable"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message.trim();
        bail!(if message.is_empty() {
            "invalid declaration".to_owned()
        } else {
            message.to_owned()
        });
    }
    serde_json::from_slice(&output.stdout).map_err(|_| anyhow::anyhow!("invalid declaration"))
}

fn checked_offer(offer: &Value) -> Result<Value> {
    let id = offer["id"].as_str().unwrap_or("");
    let document = offer["document"].as_str().unwrap_or("");
    let pinned = offer["sha256"].as_str().unwrap_or("");
    if !identifier(id) || pinned != sha256_hex(document.as_bytes()) {
        bail!("offer id does not match identity.id");
    }
    Ok(json!({"id": id, "sha256": pinned, "document": document}))
}

fn read_json(path: &Path) -> Option<Value> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn host_fingerprint(home: &Path) -> Result<String> {
    let payload = read_json(&home.join("host.json"))
        .ok_or_else(|| anyhow::anyhow!("child host pin is unavailable"))?;
    let fingerprint = payload["fingerprint"].as_str().unwrap_or("");
    if fingerprint.len() == 64
        && fingerprint
            .chars()
            .all(|char| char.is_ascii_hexdigit() && !char.is_ascii_uppercase())
    {
        Ok(fingerprint.to_owned())
    } else {
        bail!("child host pin is unavailable")
    }
}

pub fn store_catalog(home: &Path, payload: &Value) -> Result<()> {
    ensure_supported()?;
    let offers = payload["offers"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("invalid provider catalog"))?;
    if offers.len() > MAX_OFFERS {
        bail!("invalid provider catalog")
    }
    let mut total = 0;
    for offer in offers {
        let document = offer["document"].as_str().unwrap_or("");
        let bytes = document.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_DOCUMENT {
            bail!("invalid provider catalog");
        }
        total += bytes.len();
    }
    if total > MAX_CATALOG {
        bail!("invalid provider catalog");
    }
    let validated = python_validate(&json!({"action": "offers", "offers": offers}))?;
    let rows = validated["offers"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("invalid declaration"))?;
    let rows = rows.iter().map(checked_offer).collect::<Result<Vec<_>>>()?;
    let fingerprint = host_fingerprint(home)?;
    write_private(
        &root(home).join("offered.json"),
        serde_json::to_vec(&json!({
            "host_fingerprint": fingerprint,
            "offers": rows,
        }))?
        .as_slice(),
    )
    .map_err(|_| anyhow::anyhow!("could not store provider catalog"))?;
    Ok(())
}

pub fn list(home: &Path) -> Value {
    if cfg!(windows) {
        return json!({"offers": [], "error": WINDOWS_UNSUPPORTED});
    }
    match python_validate(&json!({"action": "preview", "home": home.to_string_lossy()})) {
        Ok(value) => value,
        Err(err) => json!({"offers": [], "error": err.to_string()}),
    }
}

pub fn approve(home: &Path, id: &str, sha256: &str, capability: &str) -> Result<Value> {
    ensure_supported()?;
    if capability != "read" || !identifier(id) || sha256.len() != 64 {
        bail!("only the read capability can be approved")
    }
    let current = host_fingerprint(home)?;
    let offered = read_json(&root(home).join("offered.json"))
        .ok_or_else(|| anyhow::anyhow!("no offered declaration"))?;
    if offered["host_fingerprint"].as_str() != Some(current.as_str()) {
        bail!("offered declarations are not from the current host")
    }
    let offer = offered["offers"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|row| {
                    row["id"].as_str() == Some(id) && row["sha256"].as_str() == Some(sha256)
                })
                .cloned()
        })
        .ok_or_else(|| anyhow::anyhow!("no matching offered declaration"))?;
    let document = offer["document"].as_str().unwrap_or("");
    if sha256_hex(document.as_bytes()) != sha256 {
        bail!("catalog declaration pin does not match")
    }
    let validated = python_validate(&json!({
        "action": "approval",
        "document": document,
        "id": id,
        "sha256": sha256,
    }))?;
    let stored = checked_offer(&validated)?;
    if validated["platform"].as_str() != Some(platform_key().as_str()) {
        bail!("no artifact for this platform");
    }
    let stored_id = stored["id"].as_str().unwrap_or("");
    if stored_id != id {
        bail!("offer id does not match identity.id");
    }
    let record = json!({
        "host_fingerprint": current,
        "sha256": stored["sha256"],
        "capability": "read",
        "platform": validated["platform"].as_str().unwrap_or(""),
        "document": stored["document"],
        "approved_at": chrono_stamp(),
    });
    write_private(
        &root(home)
            .join("approved")
            .join(format!("{stored_id}.json")),
        serde_json::to_vec(&record)?.as_slice(),
    )
    .map_err(|_| anyhow::anyhow!("could not store the approval"))?;
    Ok(list(home))
}

pub fn revoke(home: &Path, id: &str) -> Result<Value> {
    ensure_supported()?;
    if !identifier(id) {
        bail!("invalid provider declaration")
    }
    let path = root(home).join("approved").join(format!("{id}.json"));
    let record =
        read_json(&path).ok_or_else(|| anyhow::anyhow!("provider declaration is not approved"))?;
    let mut revoked = read_json(&root(home).join("revoked.json"))
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    revoked.push(json!({
        "id": id,
        "sha256": record["sha256"].as_str().unwrap_or(""),
        "host_fingerprint": record["host_fingerprint"].as_str().unwrap_or(""),
    }));
    write_private(
        &root(home).join("revoked.json"),
        serde_json::to_vec(&json!(revoked))?.as_slice(),
    )
    .map_err(|_| anyhow::anyhow!("could not store the revocation"))?;
    fs::remove_file(path).map_err(|_| anyhow::anyhow!("could not remove the approval"))?;
    Ok(list(home))
}

fn chrono_stamp() -> String {
    // Seconds since the epoch are enough for the approval record. The child does not display them as a clock.
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs())
        .unwrap_or(0);
    format!("{seconds}")
}

pub fn advertised(home: &Path) -> Vec<Value> {
    if cfg!(windows) || !root(home).join("approved").is_dir() {
        return Vec::new();
    }
    python_validate(&json!({
        "action": "advertise",
        "home": home.to_string_lossy(),
    }))
    .ok()
    .and_then(|value| value["providers"].as_array().cloned())
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("kotoyose-decl-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("host.json"), br#"{"fingerprint":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","address":"127.0.0.1:1","name":"host","host_cert_pem":""}"#).unwrap();
        path
    }

    fn document(name: &str) -> String {
        format!(
            r#"{{"schema":"kotoyose.provider-data/1","identity":{{"id":"fake-cli","profile_id":"fake-cli","display_name":"{name}","publisher":"Example"}},"driver":{{"id":"cli.acp","contract_version":1}},"platforms":{{"{}":{{"max_capability":"read","install":{{"version":"1.0.0","urls":["https://example.com/fake-cli"],"sha256":"{}","format":"raw","binary":"fake-cli"}}}}}},"connection_kinds":["subscription"],"network":{{"download_hosts":["example.com"],"login_hosts":[],"runtime_hosts":[]}},"operations":{{"login":{{"argv":["login"],"timeout_seconds":30}},"status":{{"argv":["status"],"timeout_seconds":15}}}},"acp":{{"argv":["acp","--model","{{model}}"],"placeholders":["model"]}}}}"#,
            platform_key(),
            "ab".repeat(32),
        )
    }

    #[test]
    fn approval_file_is_owner_only_and_a_changed_hash_is_not_approved() {
        let home = home("approval");
        let first = document("Fake CLI");
        let sha = sha256_hex(first.as_bytes());
        store_catalog(
            &home,
            &json!({"offers":[{"id":"fake-cli","sha256":sha,"document":first}]}),
        )
        .unwrap();
        let listed = approve(&home, "fake-cli", &sha, "read").unwrap();
        let path = root(&home).join("approved").join("fake-cli.json");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(path.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        assert_eq!(listed["offers"][0]["status"], "approved");
        assert!(listed["offers"][0].get("document").is_none());
        assert_eq!(listed["offers"][0]["binary"], "fake-cli");
        let invalid = sha256_hex(b"other");
        assert!(
            store_catalog(
                &home,
                &json!({"offers":[{"id":"fake-cli","sha256":invalid,"document":"other"}]}),
            )
            .is_err()
        );
        let changed = document("Fake Tool");
        let changed_sha = sha256_hex(changed.as_bytes());
        store_catalog(
            &home,
            &json!({"offers":[{"id":"fake-cli","sha256":changed_sha,"document":changed}]}),
        )
        .unwrap();
        assert_eq!(list(&home)["offers"][0]["status"], "stale");
        revoke(&home, "fake-cli").unwrap();
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn private_write_refuses_a_symlink_and_an_existing_file() {
        let home = home("symlink");
        let existing = home.join("existing");
        fs::write(&existing, b"x").unwrap();
        assert!(open_new(&existing).is_err());
        #[cfg(unix)]
        {
            let link = home.join("link");
            std::os::unix::fs::symlink(&existing, &link).unwrap();
            assert!(open_new(&link).is_err());
            assert!(write_private(&link, b"no").is_err());
        }
        let _ = fs::remove_dir_all(home);
    }
}
