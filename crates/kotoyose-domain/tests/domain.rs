use kotoyose_domain::policy::{authorize_scope, normalize_path, path_within};
use kotoyose_domain::*;

fn config() -> ConfigV2 {
    ConfigV2::from_yaml_str("version: 2\nconnections:\n  account:\n    driver: claude\n    auth: {kind: subscription}\naliases:\n  agent:\n    connection: account\n    model: sonnet\n").unwrap()
}
#[test]
fn yaml_roundtrip_and_defaults() {
    let c = config();
    assert_eq!(c.connections["account"].data_policy, DataPolicy::NoTraining);
    assert!(c.connections["account"].show_quota);
    assert_eq!(c.aliases["agent"].place, Placement::Local);
    assert_eq!(c.aliases["agent"].surface, Surface::Read);
    let round = ConfigV2::from_yaml_str(&c.to_yaml_string().unwrap()).unwrap();
    assert!(round == c);
    for (yaml, expected) in [
        ("local", Placement::Local),
        ("isolated", Placement::Isolated),
        ("child:win", Placement::Child("win".into())),
    ] {
        let parsed: Placement = serde_yaml_ng::from_str(yaml).unwrap();
        assert_eq!(parsed, expected);
        assert_eq!(
            serde_yaml_ng::from_str::<Placement>(&serde_yaml_ng::to_string(&parsed).unwrap())
                .unwrap(),
            expected
        );
    }
}
#[test]
fn invalid_schema_and_names_do_not_echo_values() {
    for yaml in [
        "version: 1",
        "version: 2\nunknown: hidden-secret",
        "version: hidden-secret",
        "version: 2\nconnections: {a: {driver: hidden-secret}}",
    ] {
        let error = ConfigV2::from_yaml_str(yaml).err().unwrap().to_string();
        assert!(!error.contains("hidden-secret"));
    }
    for name in ["", "..", "../a", "a/b", "a\\b", "white space"] {
        let mut c = config();
        let a = c.aliases.remove("agent").unwrap();
        c.aliases.insert(name.into(), a);
        assert!(c.validate().is_err(), "{name}");
    }
    for placement in ["child:", "child:../win", "child:win/a", "host"] {
        assert!(serde_yaml_ng::from_str::<Placement>(placement).is_err());
    }
}
#[test]
fn missing_references_and_cycle_detection() {
    let mut c = config();
    c.aliases.get_mut("agent").unwrap().connection = "absent".into();
    assert!(c.validate().is_err());
    let mut c = config();
    c.pools.insert(
        "p".into(),
        Pool {
            candidates: vec!["absent".into()],
            ..Pool::default()
        },
    );
    assert!(c.validate().is_err());
    c.pools.get_mut("p").unwrap().candidates = vec!["p".into()];
    assert!(c.validate().is_err());
    c.pools.get_mut("p").unwrap().candidates = vec!["agent".into()];
    c.aliases.get_mut("agent").unwrap().delegates = vec!["p".into()];
    assert!(c.validate().is_err());
    c.aliases.get_mut("agent").unwrap().delegates.clear();
    assert!(c.validate().is_ok());
    for kind in ["mcp", "prompt", "skill", "delegate"] {
        let mut c = config();
        let a = c.aliases.get_mut("agent").unwrap();
        match kind {
            "mcp" => &mut a.mcps,
            "prompt" => &mut a.prompts,
            "skill" => &mut a.skills,
            _ => &mut a.delegates,
        }
        .push("missing".into());
        assert!(c.validate().is_err());
    }
}
#[test]
fn child_placement_and_explicit_full_permission() {
    let mut c = config();
    c.connections.get_mut("account").unwrap().on = Placement::Child("win".into());
    assert!(c.validate().is_err());
    let a = c.aliases.get_mut("agent").unwrap();
    a.place = Placement::Child("win".into());
    a.surface = Surface::Full;
    let mut client = ClientPolicy {
        aliases: vec!["agent".into()],
        places: vec![Placement::Child("win".into())],
        max_surface: Surface::Full,
        ..ClientPolicy::default()
    };
    c.clients.insert("test".into(), client.clone());
    assert!(c.validate().is_err());
    assert!(authorize_alias(&client, "agent", &c).is_err());
    client.allow_full = true;
    c.clients.insert("test".into(), client.clone());
    assert!(c.validate().is_ok());
    assert!(authorize_alias(&client, "agent", &c).is_ok());
}
#[test]
fn client_alias_place_surface_scope_and_workspace_boundaries() {
    let mut c = config();
    let mut client = ClientPolicy {
        aliases: vec!["*".into()],
        places: vec![Placement::Local],
        ..ClientPolicy::default()
    };
    assert!(authorize_alias(&client, "agent", &c).is_ok());
    assert!(matches!(
        authorize_alias(&client, "missing", &c),
        Err(DomainError::NotFound(_))
    ));
    client.aliases.clear();
    assert!(authorize_alias(&client, "agent", &c).is_err());
    client.aliases.push("agent".into());
    client.places.clear();
    assert!(authorize_alias(&client, "agent", &c).is_err());
    client.places.push(Placement::Local);
    c.aliases.get_mut("agent").unwrap().surface = Surface::Write;
    assert!(authorize_alias(&client, "agent", &c).is_err());
    client.max_surface = Surface::Write;
    // alias 設定の cwd は client workspace_roots で制限しない (空の roots でも利用できる)。
    c.aliases.get_mut("agent").unwrap().cwd = Some("/work/app".into());
    assert!(client.workspace_roots.is_empty());
    assert!(authorize_alias(&client, "agent", &c).is_ok());
    assert!(authorize_scope(&client, "sessions:export").is_err());
    client.scopes.push("sessions:export".into());
    assert!(authorize_scope(&client, "sessions:export").is_ok());
}
#[test]
fn lexical_paths_cover_unix_windows_unc_and_traversal() {
    for (path, root, expected) in [
        ("/work/a/../b", "/work", true),
        ("/work-other", "/work", false),
        ("/work/../secret", "/work", false),
        (r"C:\Work\app", r"c:\work", true),
        ("C:/WORK/./app", r"C:\Work", true),
        (r"C:\Work\..\secret", r"C:\Work", false),
        (r"D:\Work", r"C:\Work", false),
        (r"\\server\share\work", r"\\server\share", true),
        ("~/work/a", "~/work", true),
    ] {
        assert_eq!(path_within(path, root).unwrap(), expected, "{path}");
    }
    for path in [
        "relative",
        r"C:work",
        r"C:\..\secret",
        "/../../secret",
        "/work\0secret",
        r"C:\work\file:stream",
        r"C:\work\bad.",
    ] {
        assert!(normalize_path(path).is_err(), "{path}");
    }
}
#[test]
fn cwd_override_requires_opt_in_and_roots() {
    let mut a = config().aliases.remove("agent").unwrap();
    a.cwd = Some("/work".into());
    assert_eq!(validate_cwd(&a, None).unwrap(), Some("/work".into()));
    assert!(validate_cwd(&a, Some("/work/.")).is_ok());
    assert!(validate_cwd(&a, Some("/work/a")).is_err());
    a.allow_cwd_override = true;
    assert!(validate_cwd(&a, Some("/work/a")).is_err());
    a.cwd_allowed_roots = vec![r"C:\Work".into()];
    assert!(validate_cwd(&a, Some(r"c:\work\app")).is_ok());
    assert!(validate_cwd(&a, Some(r"c:\work\..\secret")).is_err());
}
#[test]
fn data_policy_handoff_guard() {
    for policy in [
        DataPolicy::NoTraining,
        DataPolicy::TrainingAllowed,
        DataPolicy::Unknown,
    ] {
        let mut c = config();
        c.connections.get_mut("account").unwrap().data_policy = policy;
        for origin in [
            None,
            Some("work"),
            Some("unknown"),
            Some("public"),
            Some("personal"),
        ] {
            assert_eq!(
                check_handoff_data_policy(&c, "agent", origin).is_ok(),
                policy == DataPolicy::NoTraining || matches!(origin, Some("public" | "personal"))
            );
        }
        assert_eq!(
            policy.allows_capabilities(),
            policy == DataPolicy::NoTraining
        );
    }
    assert!(check_handoff_data_policy(&config(), "missing", Some("public")).is_err());
}
#[test]
fn event_serialization_roundtrip() {
    let events = [
        TurnEvent::TextDelta {
            text: "hello".into(),
            block: None,
        },
        TurnEvent::ThinkingDelta {
            text: "reason".into(),
        },
        TurnEvent::ToolCall {
            id: "1".into(),
            name: "read".into(),
            kind: "read".into(),
            title: "Read".into(),
            status: "running".into(),
            input: None,
        },
        TurnEvent::ToolResult {
            id: "1".into(),
            is_error: false,
            summary: "ok".into(),
            output: None,
        },
        TurnEvent::PermissionRequest {
            request_id: "r".into(),
            tool_call_id: "1".into(),
            title: "approve".into(),
            tool_kind: "write".into(),
        },
        TurnEvent::SubagentProgress {
            id: "s".into(),
            alias: "agent".into(),
            status: "done".into(),
            summary: None,
            conversation_key: None,
            compose: None,
        },
        TurnEvent::Usage {
            prompt_tokens: 1,
            completion_tokens: 2,
            cache_read_tokens: 3,
            input_includes_cache: false,
            cache_read_unknown: false,
            cache_write_tokens: 4,
            cost_usd: Some(0.1),
            context_tokens: None,
            context_window: None,
        },
        TurnEvent::Done {
            runtime_session_id: Some("session".into()),
            finish_reason: "stop".into(),
        },
        TurnEvent::Error {
            code: "retry".into(),
            message: "later".into(),
            retryable: true,
        },
    ];
    for event in events {
        assert_eq!(
            serde_yaml_ng::from_str::<TurnEvent>(&serde_yaml_ng::to_string(&event).unwrap())
                .unwrap(),
            event
        );
    }
}

#[test]
fn pool_permissions_and_handoff_apply_to_every_member() {
    let mut c = config();
    c.aliases.get_mut("agent").unwrap().place = Placement::Child("win".into());
    c.connections.get_mut("account").unwrap().on = Placement::Child("win".into());
    c.aliases.get_mut("agent").unwrap().surface = Surface::Full;
    c.pools.insert(
        "inner".into(),
        Pool {
            candidates: vec!["agent".into()],
            ..Pool::default()
        },
    );
    c.pools.insert(
        "outer".into(),
        Pool {
            candidates: vec!["inner".into()],
            ..Pool::default()
        },
    );
    let mut client = ClientPolicy {
        aliases: vec!["outer".into()],
        places: vec![Placement::Child("win".into())],
        max_surface: Surface::Full,
        ..ClientPolicy::default()
    };
    c.clients.insert("test".into(), client.clone());
    assert!(c.validate().is_err());
    client.allow_full = true;
    c.clients.insert("test".into(), client.clone());
    assert!(c.validate().is_ok());
    assert!(authorize_alias(&client, "agent", &c).is_ok());
    assert!(check_handoff_data_policy(&c, "outer", Some("work")).is_ok());
    c.connections.get_mut("account").unwrap().data_policy = DataPolicy::Unknown;
    assert!(check_handoff_data_policy(&c, "outer", Some("work")).is_err());
    c.pools.get_mut("inner").unwrap().candidates = vec!["outer".into()];
    assert!(check_handoff_data_policy(&c, "outer", Some("public")).is_err());
}

#[test]
fn authentication_transports_and_validation_boundaries() {
    for auth in [
        "{kind: subscription, config_dir: /config, home: /home}",
        "{kind: api_key, secret: synthetic-secret, env: EXAMPLE_KEY, base_url: 'https://example.invalid'}",
        "{kind: local_llm, base_url: 'http://127.0.0.1:8000'}",
    ] {
        let yaml =
            format!("version: 2\nconnections:\n  c:\n    driver: openai\n    auth: {auth}\n");
        let c = ConfigV2::from_yaml_str(&yaml).unwrap();
        assert!(ConfigV2::from_yaml_str(&c.to_yaml_string().unwrap()).unwrap() == c);
        assert!(!format!("{:?}", c.connections["c"].auth).contains("synthetic-secret"));
    }
    for yaml in [
        "version: 2\nconnections: {c: {driver: openai, auth: {kind: local_llm, base_url: ''}}}",
        "version: 2\nmcps: {m: {type: stdio, command: ''}}",
        "version: 2\nprompts: {p: {path: ''}}",
        "version: 2\nskills: {s: {path: ''}}",
        "version: 2\nclients: {c: {scopes: [unknown]}}",
        "version: 2\npools: {p: {candidates: []}}",
    ] {
        assert!(ConfigV2::from_yaml_str(yaml).is_err(), "{yaml}");
    }
    let mut c = config();
    c.aliases.get_mut("agent").unwrap().timeout_seconds = Some(0);
    assert!(c.validate().is_err());
    c.aliases.get_mut("agent").unwrap().timeout_seconds = Some(1);
    assert!(c.validate().is_ok());
}

#[test]
fn prompts_and_skills_without_path_are_managed_and_round_trip() {
    let yaml = "version: 2\nprompts:\n  managed: {description: kept}\n  linked: {path: /p.md}\nskills:\n  managed: {}\n  linked: {path: /skills/s}\n";
    let c = ConfigV2::from_yaml_str(yaml).unwrap();
    assert_eq!(c.prompts["managed"].path, None);
    assert_eq!(c.prompts["linked"].path.as_deref(), Some("/p.md"));
    assert_eq!(c.skills["managed"].path, None);
    let written = c.to_yaml_string().unwrap();
    assert!(!written.contains("path: null"), "{written}");
    assert!(ConfigV2::from_yaml_str(&written).unwrap() == c);
}

#[test]
fn skills_mode_defaults_to_index_and_accepts_inline() {
    let yaml = "version: 2\nconnections:\n  c: {driver: claude, auth: {kind: subscription}}\naliases:\n  a: {connection: c, model: m}\n  b: {connection: c, model: m, skills_mode: inline}\n";
    let c = ConfigV2::from_yaml_str(yaml).unwrap();
    assert_eq!(c.aliases["a"].skills_mode, SkillsMode::Index);
    assert_eq!(c.aliases["b"].skills_mode, SkillsMode::Inline);
    let written = c.to_yaml_string().unwrap();
    assert!(ConfigV2::from_yaml_str(&written).unwrap() == c);
    assert!(ConfigV2::from_yaml_str(&yaml.replace("inline", "eager")).is_err());
}

#[test]
fn old_tool_call_json_deserializes_without_input() {
    let event: TurnEvent = serde_json::from_str(
        r#"{"type":"tool_call","id":"a","name":"Bash","kind":"execute","title":"ls","status":"pending"}"#,
    ).unwrap();
    assert!(matches!(event, TurnEvent::ToolCall { input: None, .. }));
    assert!(serde_json::to_value(event).unwrap().get("input").is_none());
}

#[test]
fn tool_result_output_roundtrip() {
    let event = TurnEvent::ToolResult {
        id: "a".into(),
        is_error: false,
        summary: "edited".into(),
        output: Some(ToolOutput {
            diffs: vec![FileDiff {
                path: "a.rs".into(),
                old_text: Some("x".into()),
                new_text: Some("y".into()),
                ..Default::default()
            }],
            ..Default::default()
        }),
    };
    let encoded = serde_json::to_value(&event).unwrap();
    assert_eq!(
        encoded["output"],
        serde_json::json!({
            "diffs": [{"path": "a.rs", "old_text": "x", "new_text": "y"}]
        })
    );
    assert_eq!(serde_json::from_value::<TurnEvent>(encoded).unwrap(), event);
}

#[test]
fn approval_timeout_must_be_a_positive_integer() {
    for invalid in ["0", "-1", "1.5", "\"42\"", "null", "true"] {
        let config: ConfigV2 = serde_yaml_ng::from_str(&format!(
            "version: 2\nsettings:\n  approval_timeout_seconds: {invalid}\n"
        ))
        .unwrap();
        assert!(config.validate().is_err(), "{invalid}");
        assert!(config.to_yaml_string().is_err(), "{invalid}");
    }
    assert!(
        ConfigV2::from_yaml_str(
            "version: 2\nsettings:\n  approval_timeout_seconds: 18446744073709551616"
        )
        .is_err()
    );
    for valid in [
        "version: 2",
        "version: 2\nsettings:\n  approval_timeout_seconds: 42",
    ] {
        assert!(ConfigV2::from_yaml_str(valid).is_ok(), "{valid}");
    }
}
