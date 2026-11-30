use kotoyose_cli::migrate::migrate_v1_yaml;
use kotoyose_domain::*;

#[test]
fn migrates_repository_example_without_secret_diagnostics() {
    let report = migrate_v1_yaml(include_str!("../../../config.example.yml")).unwrap();
    report.config.validate().unwrap();
    assert!(report.config.aliases.contains_key("kotoyose-chat"));
    assert!(report.config.aliases.contains_key("kotoyose-with-refs"));
    assert!(!report.config.aliases.contains_key("cursor-coding"));
    assert_eq!(
        report.config.aliases["kotoyose-with-refs"].skills,
        ["hello-kotoyose"]
    );
    // v1 と同じく SKILL.md の本文を注入する。新規 alias の既定 (index) とは異なる。
    assert!(
        report
            .config
            .aliases
            .values()
            .all(|alias| alias.skills_mode == SkillsMode::Inline)
    );
    assert_eq!(
        report.config.skills["hello-kotoyose"].path.as_deref(),
        Some("./skills/example-bundle/skills/hello-kotoyose/SKILL.md")
    );
    assert!(!format!("{report:?}").contains("YOUR_MCP_TOKEN"));
    assert!(!report.warnings.is_empty());
}
const COMPLEX: &str = r#"
connections:
  claude:
    provider: claude
    kind: subscription
    config_dir: /srv/claude
    home: /srv/home
    data_policy: no_training
    show_quota: false
  codex:
    provider: codex
    kind: api_key
    secret: synthetic-secret-value
    base_url: https://example.invalid/v1
    data_policy: no_training
  win:
    provider: grok
    profile: grok-build
    kind: subscription
    on: child:win
    data_policy: unknown
  openai:
    provider: openai_compat
    kind: endpoint
    endpoint: https://example.invalid/v1
    secret: env:EXAMPLE_KEY
    data_policy: trains
routes:
  claude-route: {driver: claude.agent-sdk, connection: claude, model: sonnet}
  codex-route: {driver: codex.app-server, connection: codex, model: gpt}
  win-route: {driver: cli.acp, connection: win, model: grok}
  http-route: {driver: openai.chat, connection: openai, model: remote}
models:
  coordinator:
    route: claude-route
    description: coordinator
    delegates: [worker]
    mcp_refs: [stdio, http, sse]
    prompt_file_refs: [guide]
    skill_refs: [skill]
    approval: client
    fixed_conversation_key: fixed
    timeout_seconds: 42
    effort: high
    bare: true
  worker:
    route: codex-route
    cwd: /work/app
    allow_cwd_override: true
    cwd_allowed_roots: [/work]
    agent: {place: isolated, surface: write}
  windows:
    route: win-route
    cwd: 'C:\Work\app'
    allow_cwd_override: true
    cwd_allowed_roots: ['C:\Work']
    agent: {place: 'child:win', surface: write}
    allow: {full: true}
  remote: {route: http-route}
  legacy-pool: {candidates: [worker, coordinator], policy: first_available}
pools:
  workers: {candidates: [worker], description: workers}
clients:
  orchestrator:
    models: ['*']
    places: [host, isolated, 'child:win']
    max_surface: full
    allow_full: true
    scopes: [sessions:export, sessions:continue]
    workspace_roots: [/work, 'C:\Work']
mcps:
  stdio:
    server: {type: stdio, command: tool, args: [serve], env: {TOKEN: synthetic-env-value}}
  http:
    server: {type: http, url: 'https://example.invalid/mcp', headers: {Authorization: synthetic-header-value}}
  sse:
    server: {type: sse, url: 'https://example.invalid/sse'}
prompt_files:
  guide: {path: ./guide.md, description: guide}
skill_definitions:
  skill: {plugin: ./bundle, skill: skill, description: skill}
settings: {anthropic_auth_token: synthetic-settings-value, nested: {enabled: true}}
"#;
#[test]
fn preserves_complex_config() {
    let report = migrate_v1_yaml(COMPLEX).unwrap();
    let c = &report.config;
    c.validate().unwrap();
    let round = ConfigV2::from_yaml_str(&c.to_yaml_string().unwrap()).unwrap();
    assert!(round == *c);
    assert_eq!(c.connections["claude"].driver, Driver::Claude);
    assert!(!c.connections["claude"].show_quota);
    assert_eq!(c.connections["codex"].driver, Driver::Codex);
    assert!(
        matches!(&c.connections["codex"].auth,AuthConfig::ApiKey {secret:Some(s),base_url:Some(url),..} if s == "synthetic-secret-value" && url == "https://example.invalid/v1")
    );
    assert_eq!(c.connections["win"].driver, Driver::Acp);
    assert_eq!(c.connections["openai"].driver, Driver::Openai);
    assert!(
        matches!(&c.connections["openai"].auth,AuthConfig::ApiKey {secret:None,env:Some(env),..} if env == "EXAMPLE_KEY")
    );
    assert_eq!(
        c.connections["openai"].data_policy,
        DataPolicy::TrainingAllowed
    );
    let win = &c.aliases["windows"];
    assert_eq!(win.place, Placement::Child("win".into()));
    assert_eq!(win.surface, Surface::Full);
    assert_eq!(win.cwd_allowed_roots, [r"C:\Work"]);
    assert!(validate_cwd(win, Some(r"C:\Work\other")).is_ok());
    let a = &c.aliases["coordinator"];
    assert_eq!(a.approval, ApprovalMode::Client);
    assert_eq!(a.timeout_seconds, Some(42));
    assert_eq!(a.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(a.fixed_conversation_key.as_deref(), Some("fixed"));
    assert_eq!(a.mcps, ["stdio", "http", "sse"]);
    assert_eq!(a.prompts, ["guide"]);
    assert_eq!(a.skills, ["skill"]);
    assert!(a.bare);
    assert_eq!(
        c.clients["orchestrator"].scopes,
        ["sessions:export", "sessions:continue"]
    );
    assert!(authorize_alias(&c.clients["orchestrator"], "windows", c).is_ok());
    for secret in [
        "synthetic-secret-value",
        "synthetic-env-value",
        "synthetic-header-value",
        "synthetic-settings-value",
    ] {
        assert!(!format!("{report:?}").contains(secret));
        assert!(report.warnings.iter().all(|w| !w.contains(secret)));
        assert!(c.to_yaml_string().unwrap().contains(secret));
    }
}
#[test]
fn legacy_driver_conversion_and_skip_are_explicit() {
    for driver in ["cursor.sdk", "cli.print"] {
        let yaml = format!(
            "connections:\n  legacy: {{provider: cursor, kind: subscription}}\nroutes:\n  r: {{driver: '{driver}', connection: legacy, model: auto}}\nmodels:\n  a: {{route: r}}\n"
        );
        let report = migrate_v1_yaml(&yaml).unwrap();
        assert_eq!(report.config.connections["legacy"].driver, Driver::Acp);
        assert!(!report.warnings.is_empty());
        let report = migrate_v1_yaml(&yaml.replace("subscription", "api_key")).unwrap();
        assert!(report.config.aliases.is_empty());
        assert!(report.warnings.iter().any(|w| w.contains("Skipped")));
    }
}
#[test]
fn shared_connection_with_distinct_drivers_is_split() {
    let yaml = "connections: {c: {provider: claude, kind: subscription}}\nroutes:\n  a: {driver: claude.agent-sdk, connection: c, model: a}\n  b: {driver: cli.acp, connection: c, model: b}\nmodels:\n  a: {route: a}\n  b: {route: b}\n";
    let report = migrate_v1_yaml(yaml).unwrap();
    let c = &report.config;
    assert_ne!(c.aliases["a"].connection, c.aliases["b"].connection);
    assert_eq!(
        c.connections[&c.aliases["b"].connection].driver,
        Driver::Acp
    );
}
#[test]
fn invalid_migrations_fail_without_echoing_input() {
    for yaml in [
        "[invalid-secret",
        "version: 2",
        "models: {a: {route: absent}}",
        "connections: {a: {provider: invalid-secret}}",
        "mcps: {a: {server: {type: invalid-secret, headers: {token: invalid-secret}}}}",
        "connections: {a: {provider: claude, kind: invalid-secret}}",
    ] {
        let error = migrate_v1_yaml(yaml).unwrap_err().to_string();
        assert!(!error.contains("invalid-secret"));
    }
    let yaml = COMPLEX.replace("allow_full: true", "allow_full: false");
    assert!(migrate_v1_yaml(&yaml).is_err());
    assert!(
        migrate_v1_yaml(&COMPLEX.replace("cwd_allowed_roots: [/work]", "cwd_allowed_roots: []"))
            .is_err()
    );
}
#[test]
fn subscription_secret_reference_is_retained_but_not_diagnosed() {
    let report = migrate_v1_yaml(
        "connections: {c: {provider: claude, kind: subscription, secret: synthetic-token-ref}}",
    )
    .unwrap();
    assert_eq!(
        report.config.settings["migration_v1_subscription_secrets"]["c"].as_str(),
        Some("synthetic-token-ref")
    );
    assert!(!format!("{report:?}").contains("synthetic-token-ref"));
}

#[test]
fn preserves_inline_mcp_and_allow_workspace() {
    let yaml = r#"
models:
  a:
    provider: claude
    model: sonnet
    allow: {workspace: write}
    mcp_servers:
      local: {command: tool, args: [serve], env: {KEY: synthetic-inline-secret}}
mcps:
  remote: {type: stdio, command: other, env: {KEY: synthetic-top-level-secret}}
"#;
    let report = migrate_v1_yaml(yaml).unwrap();
    assert_eq!(report.config.aliases["a"].surface, Surface::Write);
    let reference = &report.config.aliases["a"].mcps[0];
    assert!(
        matches!(&report.config.mcps[reference],McpServer::Stdio {env,..} if env["KEY"] == "synthetic-inline-secret")
    );
    assert!(!format!("{:?}", report.config).contains("synthetic"));
}
#[test]
fn malformed_types_are_not_silently_defaulted() {
    for yaml in [
        "connections: {c: {provider: claude, data_policy: 42}}",
        "models: {a: {model: sonnet, bare: invalid}}",
        "models: {a: {model: sonnet, allow_cwd_override: invalid}}",
        "models: {a: {model: sonnet, timeout_seconds: -1}}",
        "models: {a: {model: sonnet, agent: []}}",
    ] {
        assert!(migrate_v1_yaml(yaml).is_err());
    }
}

#[test]
fn skipped_legacy_aliases_do_not_leave_broken_references() {
    let report = migrate_v1_yaml(
        r#"
connections: {old: {provider: cursor, kind: api_key, secret: synthetic-reference}}
routes: {r: {driver: cursor.sdk, connection: old, model: auto}}
models:
  old: {route: r}
  pool: {candidates: [old], policy: first_available}
  current: {provider: claude, model: sonnet, delegates: [pool]}
clients: {client: {models: [old, pool, current], places: [host]}}
"#,
    )
    .unwrap();
    report.config.validate().unwrap();
    assert!(report.config.pools.is_empty());
    assert!(report.config.aliases["current"].delegates.is_empty());
    assert_eq!(report.config.clients["client"].aliases, ["current"]);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("Removed references"))
    );
    assert!(!format!("{report:?}").contains("synthetic-reference"));
}

#[test]
fn accepts_positive_integer_and_finite_float_timeouts() {
    for (value, expected) in [
        ("300", 300),
        ("300.0", 300),
        ("120.0", 120),
        ("1.9", 1),
        ("0.9", 1),
        ("1", 1),
    ] {
        let yaml =
            format!("models: {{a: {{provider: claude, model: sonnet, timeout_seconds: {value}}}}}");
        assert_eq!(
            migrate_v1_yaml(&yaml).unwrap().config.aliases["a"].timeout_seconds,
            Some(expected)
        );
    }
    for value in [
        "0",
        "-1",
        ".inf",
        "-.inf",
        ".nan",
        "18446744073709551616.0",
        "true",
        "invalid-secret",
    ] {
        let yaml =
            format!("models: {{a: {{provider: claude, model: sonnet, timeout_seconds: {value}}}}}");
        let error = migrate_v1_yaml(&yaml).unwrap_err().to_string();
        assert!(!error.contains("invalid-secret"));
    }
}

#[test]
fn builtin_delegation_is_not_an_external_mcp() {
    let report=migrate_v1_yaml("models: {a: {provider: claude, model: sonnet, mcp_refs: [kotoyose], delegates: [b]}, b: {provider: claude, model: sonnet}}").unwrap();
    assert!(report.config.aliases["a"].mcps.is_empty());
    assert_eq!(report.config.aliases["a"].delegates, ["b"]);
    assert!(!report.warnings.is_empty());
}
#[test]
fn timeout_normalization_does_not_modify_secret_or_settings_maps() {
    let report=migrate_v1_yaml("models: {a: {provider: claude, model: sonnet, timeout_seconds: 2.9, mcp_servers: {x: {command: tool, env: {timeout_seconds: synthetic-secret}}}}}\nsettings: {timeout_seconds: synthetic-setting}").unwrap();
    assert_eq!(
        report.config.settings["timeout_seconds"],
        "synthetic-setting"
    );
    assert!(
        matches!(&report.config.mcps["inline-a-x"],McpServer::Stdio {env,..} if env["timeout_seconds"]=="synthetic-secret")
    );
}

#[test]
fn child_host_placement_and_restricted_wildcard_are_migrated_without_escalation() {
    let report = migrate_v1_yaml(
        r#"
connections: {child: {provider: claude, on: 'child:worker'}}
routes: {r: {driver: claude.agent-sdk, connection: child, model: sonnet}}
models:
  safe: {route: r, agent: {place: host, surface: write}}
  full: {route: r, agent: {place: host}, allow: {full: true}}
clients: {c: {models: ['*'], max_surface: write}}
"#,
    )
    .unwrap();
    assert_eq!(
        report.config.aliases["safe"].place,
        Placement::Child("worker".into())
    );
    assert_eq!(report.config.clients["c"].aliases, ["safe"]);
    assert!(!report.config.clients["c"].allow_full);
    assert_eq!(report.config.clients["c"].max_surface, Surface::Write);
}
