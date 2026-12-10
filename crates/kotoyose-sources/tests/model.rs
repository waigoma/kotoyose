use kotoyose_sources::{error::*, model::*, policy::*, tree::*};
use serde_json::{Value, json};
use url::Url;

fn github() -> Value {
    json!({"kind":"github","repo":"o/r","path":"skills/pdf","reference":"v1.2"})
}

fn spec(value: Value) -> SourceSpec {
    serde_json::from_value(value).unwrap()
}

#[test]
fn spec_roundtrips_with_kind_tag() {
    assert_eq!(serde_json::to_value(spec(github())).unwrap(), github());
    let mut input = github();
    input["path"] = json!("skills/pdf/");
    assert_eq!(serde_json::to_value(spec(input)).unwrap(), github());
    assert_eq!(
        serde_json::to_value(GithubTracking::Commit).unwrap(),
        json!({"type":"commit"})
    );
}

#[test]
fn invalid_specs_rejected() {
    for (field, value) in [
        ("repo", "o"),
        ("repo", "o/r/x"),
        ("repo", "o/.."),
        ("path", "../x"),
        ("path", "a//b"),
        ("path", "a//"),
        ("reference", "-x"),
        ("token_secret", "a/b"),
    ] {
        let mut input = github();
        input[field] = json!(value);
        assert!(spec(input).validate().is_err(), "{field} {value}");
    }
    for input in [
        json!({"kind":"npm","package":"Upper"}),
        json!({"kind":"npm","package":"pkg","version":"^1.2.3"}),
        json!({"kind":"local","path":"relative"}),
        json!({"kind":"marketplace","catalog":{"kind":"local","path":"/abs"},"plugin":"../x"}),
    ] {
        assert!(spec(input).validate().is_err());
    }
}

#[test]
fn labels_and_pin_display() {
    for (input, label) in [
        (github(), "github:o/r/skills/pdf@v1.2"),
        (json!({"kind":"github","repo":"o/r"}), "github:o/r"),
        (
            json!({"kind":"npm","package":"@s/n","version":"1.2.3"}),
            "npm:@s/n@1.2.3",
        ),
        (
            json!({"kind":"local","path":"/abs/path"}),
            "local:/abs/path",
        ),
        (
            json!({"kind":"marketplace","catalog":{"kind":"local","path":"/abs/path"},"plugin":"foo"}),
            "marketplace:local:/abs/path › foo",
        ),
    ] {
        let source = spec(input);
        source.validate().unwrap();
        assert_eq!(source.label(), label);
    }
    for (tracking, display) in [
        (
            GithubTracking::Tag {
                name: "v1.2".into(),
            },
            "v1.2 @ abc1234",
        ),
        (
            GithubTracking::Branch {
                name: "main".into(),
            },
            "main @ abc1234",
        ),
        (GithubTracking::Commit, "abc1234"),
    ] {
        assert_eq!(
            Pin::Github {
                sha: "abc123456789".into(),
                tracking
            }
            .display(),
            display
        );
    }
    assert_eq!(
        Pin::Npm {
            version: "1.2.3".into(),
            integrity: "hash".into(),
            tracking: NpmTracking::Exact
        }
        .display(),
        "1.2.3"
    );
    assert_eq!(
        Pin::Content {
            sha256: "abcdef123456".into()
        }
        .display(),
        "sha256:abcdef12"
    );
}

#[test]
fn identity_ignores_reference() {
    let original = spec(github());
    let mut updated = github();
    updated["reference"] = json!("main");
    updated["token_secret"] = json!("token");
    assert_eq!(original.identity(), spec(updated.clone()).identity());
    updated["path"] = json!("skills/other");
    assert_ne!(original.identity(), spec(updated).identity());
    let npm = |path, version| {
        spec(json!({"kind":"npm","package":"pkg","path":path,"version":version})).identity()
    };
    assert_eq!(npm("one", "latest"), npm("one", "1.2.3"));
    assert_ne!(npm("one", "latest"), npm("two", "latest"));
}

#[test]
fn rule_for_picks_longest_prefix() {
    let base = Url::parse("http://127.0.0.1:4893/").unwrap();
    let mut endpoints = Endpoints::loopback(&base);
    let mut broader = endpoints.rules[0].clone();
    broader.path_prefix = "/".into();
    broader.auth = AuthScope::Anonymous;
    endpoints.rules.insert(0, broader);
    let selected = endpoints
        .rule_for(&base.join("github/repos/o/r").unwrap())
        .unwrap();
    assert_eq!(selected.auth, AuthScope::GithubToken);
    assert_eq!(selected.addresses, AddressRule::LoopbackOnly);
    assert!(
        endpoints
            .rule_for(&Url::parse("http://127.0.0.1/github/").unwrap())
            .is_none()
    );
}

#[test]
fn public_endpoints_token_only_on_api() {
    let endpoints = Endpoints::public();
    for (host, scope) in [
        ("api.github.com", AuthScope::GithubToken),
        ("codeload.github.com", AuthScope::Anonymous),
        ("registry.npmjs.org", AuthScope::Anonymous),
    ] {
        let url = Url::parse(&format!("https://{host}/file")).unwrap();
        let rule = endpoints.rule_for(&url).unwrap();
        assert_eq!(rule.auth, scope);
        assert_eq!(rule.addresses, AddressRule::PublicOnly);
    }
    for address in [
        "http://api.github.com/",
        concat!("https://user", "@api.github.com/"),
        "https://api.github.com/#anchor",
        "https://api.github.com:444/",
        "https://api.github.com.example.org/",
    ] {
        assert!(endpoints.rule_for(&Url::parse(address).unwrap()).is_none());
    }
    assert_eq!(Limits::DEFAULT.download_bytes, 64 * 1024 * 1024);
}

#[test]
fn token_debug_is_redacted() {
    assert_eq!(
        format!("{:?}", Token::new("secret".into())),
        "Token(<redacted>)"
    );
    assert_eq!(
        SourceError::RateLimited {
            host: "api.github.com".into()
        }
        .to_string(),
        "rate limited by GitHub; add a token secret"
    );
}

#[test]
fn tree_subtree_and_digest_stable() {
    let mut tree = FileTree::default();
    tree.insert("a/SKILL.md".into(), b"hello".to_vec());
    tree.insert("abc/SKILL.md".into(), b"other".to_vec());
    tree.insert("SKILL.md".into(), vec![]);
    assert_eq!(tree.dirs_containing("SKILL.md"), ["", "a", "abc"]);
    let sub = tree.subtree("a");
    assert_eq!(sub.paths().collect::<Vec<_>>(), ["SKILL.md"]);
    assert_eq!(sub.get("SKILL.md"), Some(&b"hello"[..]));
    assert_eq!(sub.digest(), skill_digest(&sub));
    assert_eq!(
        sub.digest(),
        "67bc600894d556149b0b76a2317b0df7b14cb51184979cfa133fc8c811284ad4"
    );
    assert_eq!(tree.digest(), tree.subtree("").digest());
    let mut reversed = FileTree::default();
    for path in ["SKILL.md", "abc/SKILL.md", "a/SKILL.md"] {
        reversed.insert(path.into(), tree.get(path).unwrap().to_vec());
    }
    assert_eq!(tree.digest(), reversed.digest());
    for reason in [
        SkipReason::Link,
        SkipReason::Special,
        SkipReason::NotUtf8,
        SkipReason::TooLarge,
        SkipReason::TooDeep,
    ] {
        assert!(!reason.message().is_empty());
    }
    for (warning, expected) in [
        (
            DraftWarning::Secret {
                name: "secret_name".into(),
            },
            "secret_name",
        ),
        (DraftWarning::PluginRoot, "plugin root"),
        (
            DraftWarning::Variable {
                name: "variable_name".into(),
            },
            "variable_name",
        ),
        (
            DraftWarning::NeedsRuntime {
                command: "command_name".into(),
            },
            "command_name",
        ),
    ] {
        assert!(warning.message().contains(expected));
    }
}

#[test]
fn validation_accepts_boundary_values() {
    let source = spec(json!({
        "kind": "github",
        "repo": format!("{}/{}", "o".repeat(39), "r".repeat(100)),
        "path": "a".repeat(512),
        "reference": "é".repeat(255),
        "token_secret": "s".repeat(128)
    }));
    source.validate().unwrap();
    for (package, version) in [
        ("@s-cope/my-pkg", "1.2.3+build"),
        ("~package", "next_1"),
        ("-pkg", "latest"),
    ] {
        spec(json!({"kind":"npm","package":package,"version":version}))
            .validate()
            .unwrap();
    }
}

#[test]
fn identity_normalizes_repositories_and_local_paths_without_changing_labels() {
    let mixed = spec(json!({"kind":"github","repo":"O/R","path":"Skill"}));
    let lower = spec(json!({"kind":"github","repo":"o/r","path":"Skill"}));
    assert_eq!(mixed.identity(), lower.identity());
    assert_eq!(mixed.label(), "github:O/R/Skill");
    for (path, trimmed) in [("/abs/", "/abs"), ("//", "/")] {
        let local = spec(json!({"kind":"local","path":path}));
        let expected = spec(json!({"kind":"local","path":trimmed}));
        assert_eq!(local.identity(), expected.identity());
        assert_eq!(local.label(), format!("local:{path}"));
        let marketplace = |path| {
            spec(
                json!({"kind":"marketplace","catalog":{"kind":"local","path":path},"plugin":"foo"}),
            )
        };
        assert_eq!(
            marketplace(path).identity(),
            marketplace(trimmed).identity()
        );
    }
}

#[test]
fn tracking_serializes_in_snake_case_and_reads_existing_records() {
    for (old, new) in [
        (
            json!({"type":"Branch","name":"main"}),
            json!({"type":"branch","name":"main"}),
        ),
        (
            json!({"type":"Tag","name":"v1"}),
            json!({"type":"tag","name":"v1"}),
        ),
        (json!({"type":"Commit"}), json!({"type":"commit"})),
    ] {
        let tracking: GithubTracking = serde_json::from_value(old).unwrap();
        assert_eq!(serde_json::to_value(tracking).unwrap(), new);
    }
    for (old, new) in [
        (
            json!({"type":"DistTag","name":"latest"}),
            json!({"type":"dist_tag","name":"latest"}),
        ),
        (json!({"type":"Exact"}), json!({"type":"exact"})),
    ] {
        let tracking: NpmTracking = serde_json::from_value(old).unwrap();
        assert_eq!(serde_json::to_value(tracking).unwrap(), new);
    }
}

#[test]
fn validation_rejects_one_past_each_length_limit() {
    for (field, value) in [
        ("repo", format!("{}/r", "o".repeat(40))),
        ("repo", format!("o/{}", "r".repeat(101))),
        ("path", "a".repeat(513)),
        ("reference", "é".repeat(256)),
        ("token_secret", "s".repeat(129)),
    ] {
        let mut input = github();
        input[field] = json!(value);
        assert!(spec(input).validate().is_err(), "{field}");
    }
    for (field, limit) in [("package", 214), ("version", 64), ("plugin", 128)] {
        let mut input = match field {
            "plugin" => json!({"kind":"marketplace","catalog":{"kind":"local","path":"/abs"}}),
            _ => json!({"kind":"npm","package":"pkg"}),
        };
        input[field] = json!("a".repeat(limit));
        spec(input.clone()).validate().unwrap();
        input[field] = json!("a".repeat(limit + 1));
        assert!(spec(input).validate().is_err(), "{field}");
    }
}

/// 取り込み元の短い名前: リポジトリ名、パッケージ名 (scope を除く)、フォルダー名、プラグイン名。
#[test]
fn short_name_is_the_repository_package_folder_or_plugin() {
    assert_eq!(spec(github()).short_name(), "r");
    assert_eq!(
        spec(json!({"kind":"npm","package":"@scope/mcp-pack","version":"1.0.0"})).short_name(),
        "mcp-pack"
    );
    assert_eq!(
        spec(json!({"kind":"local","path":"/home/u/skills-kit/"})).short_name(),
        "skills-kit"
    );
    assert_eq!(
        spec(json!({"kind":"marketplace","catalog":{"kind":"github","repo":"o/market"},"plugin":"superpowers"}))
            .short_name(),
        "superpowers"
    );
}
