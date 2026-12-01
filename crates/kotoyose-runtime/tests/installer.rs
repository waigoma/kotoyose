use kotoyose_protocol::{ArchiveFormat, InstallPin};
use kotoyose_runtime::installer::{install_pin, verify_install};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
fn pin(format: ArchiveFormat, payload: &[u8]) -> InstallPin {
    InstallPin {
        version: "1.0.0".into(),
        urls: vec![],
        sha256: hex::encode(Sha256::digest(payload)),
        format,
        binary: "cli".into(),
        member: Some("package/cli".into()),
        directory: None,
        entrypoint: None,
        entrypoint_args: vec![],
    }
}
fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        out.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        out.write_all(bytes).unwrap();
    }
    out.finish().unwrap().into_inner()
}
#[test]
fn raw_hash_mismatch_and_tamper() {
    let dir = tempfile::tempdir().unwrap();
    let payload = b"executable";
    let pin = pin(ArchiveFormat::Raw, payload);
    let root = dir.path().join("release");
    let binary = install_pin(&pin, payload, &root).unwrap();
    assert_eq!(std::fs::read(&binary).unwrap(), payload);
    assert!(root.join("manifest.json").is_file());
    assert!(install_pin(&pin, b"wrong", &root).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::fs::write(binary, b"tampered").unwrap();
    assert!(verify_install(&pin, &root).is_err());
    assert!(install_pin(&pin, payload, &root).is_err());
}
#[test]
fn io_error_names_step_without_host_path() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"file").unwrap();
    let payload = b"executable";
    let pin = pin(ArchiveFormat::Raw, payload);
    let message = install_pin(&pin, payload, &blocker.join("release"))
        .unwrap_err()
        .to_string();
    assert!(
        message.starts_with("provider error: install create_dir failed: "),
        "{message}"
    );
    assert!(!message.contains("blocker"), "{message}");
}
#[test]
fn tar_gz_member() {
    let mut archive = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(6);
    header.set_mode(0o755);
    header.set_cksum();
    archive
        .append_data(&mut header, "package/cli", &b"binary"[..])
        .unwrap();
    let bytes = archive.into_inner().unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&bytes).unwrap();
    let bytes = encoder.finish().unwrap();
    let pin = pin(ArchiveFormat::TarGz, &bytes);
    let dir = tempfile::tempdir().unwrap();
    let path = install_pin(&pin, &bytes, &dir.path().join("release")).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"binary");
}
#[test]
fn zip_entrypoint_and_argument_hashes() {
    let bytes = zip(&[("package/node", b"node"), ("package/index.js", b"script")]);
    let mut pin = pin(ArchiveFormat::Zip, &bytes);
    pin.directory = Some("package".into());
    pin.entrypoint = Some("node".into());
    pin.entrypoint_args = vec!["index.js".into()];
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("release");
    let path = install_pin(&pin, &bytes, &root).unwrap();
    assert_eq!(path.file_name().unwrap(), "node");
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(
        record["entrypoint_arg_digests"]["index.js"],
        hex::encode(Sha256::digest(b"script"))
    );
    std::fs::write(root.join("index.js"), b"tampered").unwrap();
    assert!(verify_install(&pin, &root).is_err());
}
#[test]
fn zip_rejects_traversal_even_outside_selected_directory() {
    for name in [
        "../evil",
        "/absolute",
        "package/../../evil",
        "C:/evil",
        "package\\evil",
        "package/manifest.json",
    ] {
        let bytes = zip(&[("package/cli", b"binary"), (name, b"evil")]);
        let mut pin = pin(ArchiveFormat::Zip, &bytes);
        pin.directory = Some("package".into());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("release");
        assert!(install_pin(&pin, &bytes, &root).is_err(), "{name}");
        assert!(!root.exists());
        assert!(!dir.path().join("evil").exists());
    }
}
#[test]
fn zip_symlink_and_missing_argument_rejected() {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    archive
        .add_symlink(
            "package/cli",
            "/tmp/evil",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    let bytes = archive.finish().unwrap().into_inner();
    let pin = pin(ArchiveFormat::Zip, &bytes);
    let dir = tempfile::tempdir().unwrap();
    assert!(install_pin(&pin, &bytes, &dir.path().join("release")).is_err());
    let bytes = zip(&[("package/cli", b"binary")]);
    let mut pin = super_pin(&bytes);
    pin.entrypoint_args = vec!["missing.js".into()];
    assert!(install_pin(&pin, &bytes, &dir.path().join("release")).is_err());
}
fn super_pin(bytes: &[u8]) -> InstallPin {
    pin(ArchiveFormat::Zip, bytes)
}
#[test]
fn tar_symlink_rejected() {
    let mut archive = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    header.set_mode(0o777);
    header.set_link_name("/tmp/evil").unwrap();
    header.set_cksum();
    archive
        .append_data(&mut header, "package/cli", std::io::empty())
        .unwrap();
    let bytes = archive.into_inner().unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&bytes).unwrap();
    let bytes = encoder.finish().unwrap();
    let pin = pin(ArchiveFormat::TarGz, &bytes);
    let dir = tempfile::tempdir().unwrap();
    assert!(install_pin(&pin, &bytes, &dir.path().join("release")).is_err());
}
#[cfg(unix)]
#[test]
fn installed_symlink_rejected() {
    let bytes = b"binary";
    let pin = pin(ArchiveFormat::Raw, bytes);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("release");
    let path = install_pin(&pin, bytes, &root).unwrap();
    std::fs::rename(&path, root.join("other")).unwrap();
    std::os::unix::fs::symlink(root.join("other"), &path).unwrap();
    assert!(verify_install(&pin, &root).is_err());
}

fn declared_sizes(mut bytes: Vec<u8>, sizes: &[u32]) -> Vec<u8> {
    let positions: Vec<_> = bytes
        .windows(4)
        .enumerate()
        .filter_map(|(i, w)| (w == b"PK\x01\x02").then_some(i))
        .collect();
    assert_eq!(positions.len(), sizes.len());
    for (pos, size) in positions.into_iter().zip(sizes) {
        bytes[pos + 24..pos + 28].copy_from_slice(&size.to_le_bytes());
    }
    bytes
}
#[test]
fn expansion_caps_and_member_cap() {
    const MIB: u32 = 1024 * 1024;
    for (sizes, ok) in [
        ([512 * MIB, 6], true),
        ([512 * MIB + 1, 6], false),
        ([400 * MIB, 400 * MIB], false),
    ] {
        let bytes = declared_sizes(zip(&[("unused", b"x"), ("package/cli", b"binary")]), &sizes);
        let pin = pin(ArchiveFormat::Zip, &bytes);
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            install_pin(&pin, &bytes, &dir.path().join("release")).is_ok(),
            ok,
            "{sizes:?}"
        );
    }
    let names: Vec<_> = (0..20_001).map(|i| format!("unused/{i}")).collect();
    let entries: Vec<_> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
    let bytes = zip(&entries);
    let pin = pin(ArchiveFormat::Zip, &bytes);
    let dir = tempfile::tempdir().unwrap();
    assert!(install_pin(&pin, &bytes, &dir.path().join("release")).is_err());
}
#[test]
fn managed_command_resolves_fixed_file_arguments() {
    use kotoyose_protocol::{
        Capability, DataDriver, LoginFlow, LoginOperation, PlatformKey, PlatformPin,
        ProviderDeclaration, StatusOperation,
    };
    let bytes = zip(&[("package/node", b"binary"), ("package/index.js", b"script")]);
    let mut pin = pin(ArchiveFormat::Zip, &bytes);
    pin.directory = Some("package".into());
    pin.entrypoint = Some("node".into());
    pin.entrypoint_args = vec!["index.js".into()];
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        v => v,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        v => v,
    };
    let key = match (os, arch) {
        ("linux", "x64") => PlatformKey::LinuxX64,
        ("linux", "arm64") => PlatformKey::LinuxArm64,
        ("darwin", "x64") => PlatformKey::DarwinX64,
        ("darwin", "arm64") => PlatformKey::DarwinArm64,
        ("windows", "x64") => PlatformKey::WindowsX64,
        ("windows", "arm64") => PlatformKey::WindowsArm64,
        _ => return,
    };
    let declaration = ProviderDeclaration {
        document: String::new(),
        sha256: String::new(),
        id: "test".into(),
        profile_id: "legacy-profile".into(),
        aliases: vec![],
        display_name: "test".into(),
        publisher: "test".into(),
        driver: DataDriver::CliAcp,
        contract_version: 1,
        version: "1".into(),
        platforms: vec![PlatformPin {
            key,
            os: os.into(),
            arch: arch.into(),
            max_capability: Capability::Read,
            official_installer: None,
            install: Some(pin),
        }],
        download_hosts: vec![],
        login_hosts: vec![],
        runtime_hosts: vec![],
        acp: None,
        print: None,
        isolation: None,
        login: LoginOperation {
            argv: vec![],
            flow: LoginFlow::BrowserWait,
            timeout_seconds: 1,
        },
        status: StatusOperation {
            argv: vec![],
            timeout_seconds: 1,
            signed_out_pattern: None,
            success_json_field: None,
            success_json_value: None,
        },
        output_guard_env: vec![],
        native_skill_layout: None,
    };
    let dir = tempfile::tempdir().unwrap();
    let binary =
        kotoyose_runtime::installer::install_bytes(&declaration, &bytes, dir.path()).unwrap();
    let command = kotoyose_runtime::installer::managed_command(&declaration, dir.path()).unwrap();
    assert_eq!(
        command,
        vec![
            binary.to_string_lossy().into_owned(),
            binary
                .parent()
                .unwrap()
                .join("index.js")
                .to_string_lossy()
                .into_owned()
        ]
    );
    let pin = declaration.platforms[0].install.as_ref().unwrap();
    let legacy_root = dir.path().join("tools/provider-data");
    let legacy = legacy_root.join(&declaration.profile_id).join(&pin.sha256);
    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    std::fs::rename(binary.parent().unwrap(), &legacy).unwrap();
    let manifest_path = legacy.join("manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    manifest["artifact"] = serde_json::json!(format!("sha256:{}", pin.sha256));
    std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    for root in [&legacy_root, &dir.path().join("tools/provider-data-v2")] {
        let command = kotoyose_runtime::installer::managed_command(&declaration, root).unwrap();
        assert_eq!(
            std::path::Path::new(&command[0]).parent().unwrap(),
            legacy.canonicalize().unwrap()
        );
    }
    let command = kotoyose_runtime::installer::managed_command(&declaration, &legacy_root).unwrap();
    std::fs::write(&command[1], b"tamper").unwrap();
    assert!(kotoyose_runtime::installer::managed_command(&declaration, &legacy_root).is_err());
    std::fs::write(&command[1], b"script").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&command[0], std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(&command[0], b"tampered binary").unwrap();
    assert!(kotoyose_runtime::installer::managed_command(&declaration, &legacy_root).is_err());
    assert!(kotoyose_runtime::installer::managed_command(&declaration, dir.path()).is_err());
}
