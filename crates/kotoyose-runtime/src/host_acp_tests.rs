#![cfg(unix)]
use super::*;
use std::os::unix::fs::PermissionsExt;

struct Fixture {
    home: tempfile::TempDir,
    path: OsString,
}
impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let path =
            std::env::join_paths([home.path().join("shim"), home.path().join("bin")]).unwrap();
        Self { home, path }
    }
    fn file(&self, relative: &str) -> String {
        let path = self.home.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path.to_string_lossy().into_owned()
    }
    fn resolve(
        &self,
        provider: &str,
        rows: &[&ProviderDeclaration],
        model: &str,
        surface: Surface,
    ) -> Result<Vec<String>, RuntimeError> {
        let env = |key: &str| match key {
            "HOME" | "USERPROFILE" => Some(self.home.path().as_os_str().to_owned()),
            "PATH" => Some(self.path.clone()),
            _ => None,
        };
        HostAcp {
            data_dir: Some(self.home.path().join(".local/share/kotoyose")),
            env: &env,
        }
        .resolve(provider, rows, model, surface)
    }
}
fn declaration(id: &str) -> ProviderDeclaration {
    bundled_declarations()
        .into_iter()
        .find(|row| row.id == id)
        .unwrap()
}

#[test]
fn cursor_uses_official_agent_and_never_the_ide_shim() {
    let f = Fixture::new();
    f.file("shim/cursor");
    let official = f.file(".local/bin/agent");
    let path_agent = f.file("bin/agent");
    let row = declaration("cursor-cli");
    for provider in ["cursor", "cursor-cli"] {
        assert_eq!(
            f.resolve(provider, &[&row], "auto", Surface::Read).unwrap(),
            [official.clone(), "acp".into()]
        );
    }
    std::fs::remove_file(official).unwrap();
    assert_eq!(
        f.resolve("cursor", &[&row], "auto", Surface::Read).unwrap(),
        [path_agent.clone(), "acp".into()]
    );
    assert_eq!(
        f.resolve("cursor", &[], "auto", Surface::Read).unwrap(),
        [path_agent.clone(), "acp".into()]
    );
    std::fs::remove_file(path_agent).unwrap();
    assert!(f.resolve("cursor", &[], "auto", Surface::Read).is_err());
    let alternate = f.file("bin/cursor-agent");
    assert_eq!(
        f.resolve("cursor", &[], "auto", Surface::Read).unwrap(),
        [alternate, "acp".into()]
    );
}

#[test]
fn grok_official_precedes_legacy_and_path_with_per_turn_args() {
    let f = Fixture::new();
    let row = declaration("grok-build");
    let legacy = f.file(&format!(
        ".local/share/kotoyose/tools/grok/{}/grok",
        row.version
    ));
    f.file("bin/grok");
    let official = f.file(".local/bin/grok");
    let alternate = f.file(".grok/bin/grok");
    for (surface, expected_prefix) in [
        (Surface::Read, vec!["--sandbox", "read-only"]),
        (Surface::Write, vec!["--sandbox", "strict"]),
        (
            Surface::Full,
            vec!["--no-subagents", "--disable-web-search"],
        ),
    ] {
        for model in ["grok-code", "grok-other"] {
            let command = f.resolve("grok", &[&row], model, surface).unwrap();
            assert_eq!(command[0], official);
            assert_eq!(&command[1..3], expected_prefix);
            assert_eq!(
                &command[command.len() - 5..],
                ["agent", "--no-leader", "--model", model, "stdio"]
            );
        }
    }
    std::fs::remove_file(official).unwrap();
    assert_eq!(
        f.resolve("grok-build", &[&row], "m", Surface::Read)
            .unwrap()[0],
        alternate
    );
    std::fs::remove_file(alternate).unwrap();
    assert_eq!(
        f.resolve("grok", &[&row], "m", Surface::Read).unwrap()[0],
        legacy
    );
}

#[test]
fn agy_aliases_keep_acp_and_write_falls_back_to_read() {
    let f = Fixture::new();
    let binary = f.file("bin/agy");
    let row = declaration("agy-cli");
    for provider in ["agy", "antigravity", "agy-cli", "antigravity-cli"] {
        for surface in [Surface::Read, Surface::Write, Surface::Full] {
            assert_eq!(
                f.resolve(provider, &[&row], "m", surface).unwrap(),
                [binary.clone(), "acp".into()]
            );
        }
    }
}

#[test]
fn offered_declaration_wins_and_matches_profile_and_alias() {
    let f = Fixture::new();
    f.file("bin/agent");
    let bundled = declaration("cursor-cli");
    let mut offered = bundled.clone();
    offered.profile_id = "custom-profile".into();
    offered.aliases = vec!["custom-alias".into()];
    offered.acp.as_mut().unwrap().read_argv = Some(vec!["custom".into(), "{model}".into()]);
    for provider in ["cursor", "cursor-cli", "custom-profile", "custom-alias"] {
        let command = f
            .resolve(
                provider,
                &[&offered, &bundled],
                "alias-model",
                Surface::Read,
            )
            .unwrap();
        assert_eq!(&command[1..], ["custom", "alias-model"]);
    }
}

#[test]
fn missing_full_argv_is_an_error_and_unknown_provider_is_clear() {
    let f = Fixture::new();
    f.file("bin/agent");
    let mut row = declaration("cursor-cli");
    row.acp.as_mut().unwrap().unrestricted_argv = None;
    let error = f
        .resolve("cursor", &[&row], "m", Surface::Full)
        .unwrap_err();
    assert!(matches!(error, RuntimeError::ProviderError(_)));
    assert!(
        error
            .to_string()
            .contains("provider declaration has no ACP argv for surface Full")
    );
    let error = f
        .resolve("unknown", &[&row], "m", Surface::Read)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("ACP executable not found for provider \"unknown\"")
    );
}

#[test]
fn missing_declaration_keeps_path_and_legacy_discovery() {
    let f = Fixture::new();
    let grok = f.file("bin/grok");
    let legacy = f.file(".local/share/kotoyose/tools/grok/1.0.89/grok");
    assert_eq!(
        f.resolve("grok", &[], "m", Surface::Read).unwrap(),
        [grok.clone(), "acp".into()]
    );
    std::fs::remove_file(grok).unwrap();
    assert_eq!(
        f.resolve("grok", &[], "m", Surface::Read).unwrap(),
        [legacy, "acp".into()]
    );
}

#[test]
fn managed_installer_roots_precede_legacy_and_path() {
    use sha2::{Digest, Sha256};
    for root in ["tools/provider-data-v2", "tools/provider-data", "tools"] {
        let f = Fixture::new();
        let mut row = declaration("grok-build");
        let platform = installer::platform(&row).unwrap().key;
        let pin = row
            .platforms
            .iter_mut()
            .find(|p| p.key == platform)
            .unwrap()
            .install
            .as_mut()
            .unwrap();
        let payload = b"#!/bin/sh\nexit 0\n";
        pin.format = kotoyose_protocol::ArchiveFormat::Raw;
        pin.sha256 = hex::encode(Sha256::digest(payload));
        pin.member = None;
        pin.directory = None;
        pin.entrypoint = None;
        pin.entrypoint_args.clear();
        let data = f.home.path().join(".local/share/kotoyose");
        let installed = installer::install_bytes(&row, payload, &data.join(root)).unwrap();
        f.file(&format!(
            ".local/share/kotoyose/tools/grok/{}/grok",
            row.version
        ));
        f.file("bin/grok");
        assert_eq!(
            f.resolve("grok", &[&row], "m", Surface::Read).unwrap()[0],
            installed.to_string_lossy()
        );
    }
}

#[test]
fn declared_paths_expand_windows_environment_variables() {
    let f = Fixture::new();
    let env = |key: &str| (key == "USERPROFILE").then(|| f.home.path().as_os_str().to_owned());
    let resolver = HostAcp {
        data_dir: None,
        env: &env,
    };
    assert_eq!(
        resolver.expand_path("%USERPROFILE%/bin/agy"),
        Some(f.home.path().join("bin/agy"))
    );
    assert_eq!(resolver.expand_path("%MISSING%/bin/agy"), None);
}
