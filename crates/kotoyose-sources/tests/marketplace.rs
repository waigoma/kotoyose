use kotoyose_sources::{
    error::SourceError,
    marketplace::{CatalogPlugin, PluginSource, concrete_spec, parse_catalog},
    model::{CatalogLocation, GithubSpec, GithubTracking, LocalSpec, Pin, SourceSpec},
};
use serde_json::{Value, json};

fn plugin(source: Value) -> CatalogPlugin {
    parse_catalog(
        json!({"name":"demo","plugins":[{"name":"..","source":source}]})
            .to_string()
            .as_bytes(),
    )
    .unwrap()
    .plugins
    .remove(0)
}

fn github() -> CatalogLocation {
    CatalogLocation::Github(GithubSpec {
        repo: "owner/catalog".into(),
        path: Some("catalog/".into()),
        reference: Some("main".into()),
        token_secret: Some("github-token".into()),
    })
}

fn pin() -> Pin {
    Pin::Github {
        sha: "a".repeat(40),
        tracking: GithubTracking::Commit,
    }
}

#[test]
fn relative_source_resolves_inside_catalog_repo_at_catalog_sha() {
    let spec = concrete_spec(&github(), &pin(), &plugin(json!("./plugins/demo"))).unwrap();
    let SourceSpec::Github(spec) = spec else {
        panic!("expected GitHub")
    };
    assert_eq!(spec.repo, "owner/catalog");
    assert_eq!(spec.path.as_deref(), Some("catalog/plugins/demo"));
    assert_eq!(spec.reference, Some("a".repeat(40)));
    assert_eq!(spec.token_secret.as_deref(), Some("github-token"));
}

#[test]
fn plugin_root_metadata_prefix() {
    let catalog = parse_catalog(
        br#"{"name":"demo","metadata":{"pluginRoot":"./plugins/"},"plugins":[
        {"name":"..","description":"A plugin","version":"1.2.3","source":"actual"},
        {"name":".","source":"./elsewhere"}]}"#,
    )
    .unwrap();
    assert_eq!(catalog.name, "demo");
    assert_eq!(catalog.plugins[0].description.as_deref(), Some("A plugin"));
    assert_eq!(catalog.plugins[0].version.as_deref(), Some("1.2.3"));
    let at = CatalogLocation::Local(LocalSpec {
        path: "/catalog".into(),
    });
    for (entry, expected) in catalog
        .plugins
        .iter()
        .zip(["/catalog/plugins/actual", "/catalog/elsewhere"])
    {
        assert_eq!(
            concrete_spec(
                &at,
                &Pin::Content {
                    sha256: "digest".into()
                },
                entry
            )
            .unwrap(),
            SourceSpec::Local(LocalSpec {
                path: expected.into()
            })
        );
    }
}

#[test]
fn github_object_source_prefers_sha() {
    let entry = plugin(
        json!({"source":"github","repo":"other/demo","ref":"main","sha":"B".repeat(40),"path":"./plugin/"}),
    );
    let SourceSpec::Github(spec) = concrete_spec(&github(), &pin(), &entry).unwrap() else {
        panic!("expected GitHub")
    };
    assert_eq!(spec.repo, "other/demo");
    assert_eq!(spec.reference, Some("b".repeat(40)));
    assert_eq!(spec.path.as_deref(), Some("plugin"));
    assert_eq!(spec.token_secret.as_deref(), Some("github-token"));
}

#[test]
fn github_url_maps_and_other_url_unsupported() {
    for kind in ["url", "git-subdir"] {
        let entry = plugin(
            json!({"source":kind,"url":"https://GitHub.COM/Other/Demo.git","path":"plugin","ref":"stable"}),
        );
        let SourceSpec::Github(spec) = concrete_spec(&github(), &pin(), &entry).unwrap() else {
            panic!("expected GitHub")
        };
        assert_eq!(spec.repo, "Other/Demo");
        assert_eq!(spec.reference.as_deref(), Some("stable"));
        assert_eq!(spec.path.as_deref(), Some("plugin"));
        for url in [
            "https://gitlab.com/other/demo",
            "HTTPS://GitHub.com/other/demo",
            "https://GitHub.com:443/other/demo",
            "https://github.com/other/demo?secret=private",
            "https://github.com/other/demo/../another",
            "https://github.com/other/%64emo",
        ] {
            let entry = plugin(json!({"source":kind,"url":url}));
            assert_eq!(
                entry.source,
                PluginSource::Unsupported { kind: kind.into() }
            );
            assert!(
                matches!(concrete_spec(&github(), &pin(), &entry), Err(SourceError::Invalid(message))
                if message == format!("plugin source {kind} is not supported"))
            );
        }
    }
}

#[test]
fn npm_source_maps() {
    let entry = plugin(json!({"source":"npm","package":"@owner/demo","version":"1.2.3"}));
    let SourceSpec::Npm(spec) = concrete_spec(&github(), &pin(), &entry).unwrap() else {
        panic!("expected npm")
    };
    assert_eq!(spec.package, "@owner/demo");
    assert_eq!(spec.version.as_deref(), Some("1.2.3"));
    assert_eq!(spec.path, None);
}

#[test]
fn invalid_paths_and_wrong_catalog_pin_are_rejected() {
    let local = CatalogLocation::Local(LocalSpec {
        path: "/catalog".into(),
    });
    for path in [
        "../escape",
        "/absolute",
        "./plugins/../escape",
        "a//b",
        "a\\b",
        "a:secret",
    ] {
        assert!(concrete_spec(&local, &pin(), &plugin(json!(path))).is_err());
    }
    let entry = plugin(json!("./"));
    let SourceSpec::Github(spec) = concrete_spec(&github(), &pin(), &entry).unwrap() else {
        panic!("expected GitHub")
    };
    assert_eq!(spec.path.as_deref(), Some("catalog"));
    assert!(
        concrete_spec(
            &github(),
            &Pin::Content {
                sha256: "digest".into()
            },
            &entry
        )
        .is_err()
    );
}

#[test]
fn catalog_errors_do_not_echo_raw_json() {
    for bytes in [
        br#"{"name":"demo","plugins":42}"#.as_slice(),
        br#"{"name":"demo"}"#,
        br#"["demo",[]]"#,
        b"not JSON",
    ] {
        assert!(
            matches!(parse_catalog(bytes), Err(SourceError::Invalid(message))
            if message == "invalid .claude-plugin/marketplace.json")
        );
    }
    let entry = plugin(json!({"source":"gitlab","url":"https://example.com/?token=value"}));
    assert_eq!(
        entry.source,
        PluginSource::Unsupported {
            kind: "gitlab".into()
        }
    );
    let entry = plugin(json!({"source":"https://example.com/?token=value"}));
    assert_eq!(
        entry.source,
        PluginSource::Unsupported {
            kind: "unknown".into()
        }
    );
}

#[test]
fn malformed_plugin_entries_preserve_catalog_order() {
    let catalog = parse_catalog(
        br#"{"name":"demo","plugins":[
        {"name":"broken","source":{"source":"github"}},
        {"name":"bad metadata","description":42,"source":"./demo"},
        {"source":"./demo"},
        {"name":"bad source","source":42},
        {"name":"missing kind","source":{}},
        null,
        {"name":"good","source":"./demo"}
    ]}"#,
    )
    .unwrap();
    assert_eq!(catalog.plugins.len(), 7);
    for (entry, name) in catalog.plugins[..6].iter().zip([
        "broken",
        "bad metadata",
        "invalid-plugin",
        "bad source",
        "missing kind",
        "invalid-plugin",
    ]) {
        assert_eq!(entry.name, name);
        assert_eq!(
            entry.source,
            PluginSource::Unsupported {
                kind: "invalid".into()
            }
        );
    }
    assert_eq!(catalog.plugins[6].name, "good");
    assert_eq!(
        catalog.plugins[6].source,
        PluginSource::Relative("./demo".into())
    );
}

#[test]
fn invalid_sha_uses_ref_or_marks_source_unsupported() {
    for sha in ["".into(), "a".repeat(39), "a".repeat(41), "z".repeat(40)] {
        let entry = plugin(json!({"source":"github","repo":"other/demo","sha":sha,"ref":"stable"}));
        let SourceSpec::Github(spec) = concrete_spec(&github(), &pin(), &entry).unwrap() else {
            panic!("expected GitHub")
        };
        assert_eq!(spec.reference.as_deref(), Some("stable"));
        let entry = plugin(json!({"source":"github","repo":"other/demo","sha":sha}));
        assert_eq!(
            entry.source,
            PluginSource::Unsupported {
                kind: "invalid".into()
            }
        );
    }
    let entry = plugin(json!({"source":"github","repo":"other/demo","sha":"","ref":""}));
    assert_eq!(
        entry.source,
        PluginSource::Unsupported {
            kind: "invalid".into()
        }
    );
}

#[test]
fn local_dot_sources_select_the_catalog_folder() {
    let local = LocalSpec {
        path: "/catalog".into(),
    };
    let at = CatalogLocation::Local(local.clone());
    let pin = Pin::Content {
        sha256: "digest".into(),
    };
    for path in [".", "./"] {
        assert_eq!(
            concrete_spec(&at, &pin, &plugin(json!(path))).unwrap(),
            SourceSpec::Local(local.clone())
        );
    }
}

#[test]
fn plugin_root_combines_with_github_catalog_base_path() {
    let catalog = parse_catalog(
        br#"{"name":"demo","metadata":{"pluginRoot":"plugins"},
        "plugins":[{"name":"..","source":"actual"}]}"#,
    )
    .unwrap();
    let SourceSpec::Github(spec) = concrete_spec(&github(), &pin(), &catalog.plugins[0]).unwrap()
    else {
        panic!("expected GitHub")
    };
    assert_eq!(spec.path.as_deref(), Some("catalog/plugins/actual"));
}
