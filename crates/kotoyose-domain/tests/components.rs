use kotoyose_domain::{approval::PresetId, resolve::*, *};

const BASE: &str = "
version: 2
connections:
  claude-cli: {driver: claude, provider: claude, on: local, auth: {kind: subscription}}
engines:
  opus: {provider: claude, model: claude-opus-5-5, effort: high, context_window: 200000}
places:
  host: {on: host, cwd: /work, roots: [/work]}
toolsets:
  coding: {prompts: [p], approval: edit-auto-ask}
prompts:
  p: {}
";
const ALIAS: &str = "aliases:\n  dev: {compose: {engine: opus, toolset: coding, place: host}}\n";

#[test]
fn existing_config_roundtrips_unchanged() {
    let input = include_str!("../../../config.example.yml");
    let output = ConfigV2::from_yaml_str(input)
        .unwrap()
        .to_yaml_string()
        .unwrap();
    let parse = |s| serde_yaml_ng::from_str::<serde_yaml_ng::Value>(s).unwrap();
    assert_eq!(parse(input), parse(&output));
    for key in ["engines:", "toolsets:", "places:\n", "compose:"] {
        assert!(!output.lines().any(|line| line.starts_with(key)));
    }
}

#[test]
fn compose_alias_materializes_flat_fields() {
    let config = ConfigV2::from_yaml_str(&format!("{BASE}{ALIAS}")).unwrap();
    let alias = &config.aliases["dev"];
    assert_eq!(alias.connection, "claude-cli");
    assert_eq!(alias.model, "claude-opus-5-5");
    assert_eq!(alias.place, Placement::Local);
    assert_eq!(alias.cwd.as_deref(), Some("/work"));
    assert!(alias.allow_cwd_override);
    assert_eq!(alias.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(alias.prompts, ["p"]);
    assert_eq!(alias.approval_preset, Some(PresetId::EditAutoAsk));
    let yaml = serde_yaml_ng::to_string(alias).unwrap();
    assert!(yaml.contains("compose:"));
    assert!(!yaml.contains("connection:"));
}

#[test]
fn compose_mixed_with_flat_fields_rejected() {
    for flat in [
        "connection: claude-cli",
        "cwd: null",
        "bare: false",
        "approval_preset: null",
    ] {
        let input = ALIAS.replace("place: host}}", &format!("place: host}}, {flat}}}"));
        let error = ConfigV2::from_yaml_str(&format!("{BASE}{input}")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("alias compose cannot be mixed with flat fields")
        );
    }
}

#[test]
fn adhoc_prefix_reserved() {
    for name in ["adhoc.saved", "adhoc:opus/-/host"] {
        let input = ALIAS.replace("dev:", &format!("\"{name}\":"));
        assert!(ConfigV2::from_yaml_str(&format!("{BASE}{input}")).is_err());
    }
    assert_eq!(
        adhoc_alias_name(&Combination {
            engine: "opus",
            toolset: None,
            place: "host",
            approval: None
        }),
        "adhoc:opus/-/host"
    );
}

#[test]
fn child_place_rejects_isolated() {
    let input = BASE.replace("on: host", "on: 'child:win', isolation: isolated");
    assert!(
        ConfigV2::from_yaml_str(&input)
            .unwrap_err()
            .to_string()
            .contains("child")
    );
}

#[test]
fn ambiguous_connection_lists_candidates() {
    let input = BASE.replace(
        "  claude-cli:",
        "  a: {driver: claude, auth: {kind: subscription}}\n  b:",
    );
    let config = ConfigV2::from_yaml_str(&input).unwrap();
    assert!(
        resolve_connection(&config, "opus", "host")
            .unwrap_err()
            .to_string()
            .contains("a, b; set engines.opus.connections")
    );
    let config =
        ConfigV2::from_yaml_str(&input.replace("effort: high", "effort: high, connections: [b]"))
            .unwrap();
    assert_eq!(resolve_connection(&config, "opus", "host").unwrap(), "b");
}

#[test]
fn child_place_picks_child_connection() {
    let input = BASE.replace("  claude-cli:", "  claude-child-win: {driver: claude, on: 'child:win', auth: {kind: subscription}}\n  claude-cli:").replace("  host: {on: host,", "  win: {on: 'child:win',");
    let config = ConfigV2::from_yaml_str(&format!(
        "{input}{}",
        ALIAS.replace("place: host", "place: win")
    ))
    .unwrap();
    assert_eq!(config.aliases["dev"].connection, "claude-child-win");
    assert_eq!(config.aliases["dev"].place, Placement::Child("win".into()));
}

#[test]
fn engine_effort_must_be_in_driver_steps() {
    let input = BASE.replace("effort: high", "effort: max");
    assert!(ConfigV2::from_yaml_str(&input).is_ok());
    assert!(ConfigV2::from_yaml_str(&input.replace("claude", "codex")).is_err());
}

#[test]
fn context_window_for_flat_alias_matches_engine() {
    let config = ConfigV2::from_yaml_str(&format!(
        "{BASE}aliases:\n  dev: {{connection: claude-cli, model: claude-opus-5-5}}"
    ))
    .unwrap();
    let alias = &config.aliases["dev"];
    assert_eq!(
        context_window_for(&config, &alias.connection, &alias.model),
        Some(200000)
    );
    assert_eq!(
        context_window_for(&config, &alias.connection, "other"),
        None
    );
}

#[test]
fn engine_place_matrix_reports_reasons() {
    let config =
        ConfigV2::from_yaml_str(&BASE.replace("places:", "places:\n  win: {on: 'child:win'}"))
            .unwrap();
    let matrix = engine_place_matrix(&config);
    assert_eq!(matrix["opus"]["host"], Ok("claude-cli".into()));
    assert_eq!(
        matrix["opus"]["win"],
        Err("no connection for engine 'opus' on place 'win'".into())
    );
}

#[test]
fn compose_alias_respects_client_cap() {
    let input = ALIAS.replace("place: host", "place: host, approval: full");
    let config = ConfigV2::from_yaml_str(&format!("{BASE}{input}")).unwrap();
    let client = ClientPolicy {
        aliases: vec!["dev".into()],
        places: vec![Placement::Local],
        max_surface: Surface::Full,
        ..Default::default()
    };
    assert!(authorize_alias(&client, "dev", &config).is_err());
}

#[test]
fn explicit_connections_use_first_matching_machine() {
    let input = BASE
        .replace(
            "  claude-cli:",
            "  first: {driver: claude, on: isolated, auth: {kind: subscription}}\n  claude-cli:",
        )
        .replace(
            "effort: high",
            "effort: high, connections: [first, claude-cli]",
        )
        .replace("on: host,", "on: host, isolation: isolated,");
    let config = ConfigV2::from_yaml_str(&format!("{input}{ALIAS}")).unwrap();
    assert_eq!(config.aliases["dev"].connection, "first");
    assert_eq!(config.aliases["dev"].place, Placement::Isolated);
}

#[test]
fn serde_preserves_metadata_scalar_types_and_duplicate_checks() {
    let alias: Alias = serde_yaml_ng::from_str("{connection: cli, model: 123}").unwrap();
    assert_eq!(alias.model, "123");
    assert!(serde_json::from_str::<Alias>(r#"{"model":"a","model":"b"}"#).is_err());
    assert!(serde_json::from_str::<Alias>(
        r#"{"compose":{"engine":"opus","place":"host"},"compose":{"engine":"opus","place":"host"}}"#
    ).is_err());
    let source = ALIAS.replace(
        "place: host}}",
        "place: host, approval: read-only}, description: Dev, timeout_seconds: 10, fixed_conversation_key: thread}",
    );
    let config = ConfigV2::from_yaml_str(&format!("{BASE}{source}")).unwrap();
    let alias = &config.aliases["dev"];
    assert_eq!(alias.surface, Surface::Read);
    assert_eq!(alias.approval, ApprovalMode::Auto);
    assert_eq!(alias.timeout_seconds, Some(10));
    assert_eq!(alias.fixed_conversation_key.as_deref(), Some("thread"));
    let json = serde_json::to_value(alias).unwrap();
    assert_eq!(json["description"], "Dev");
    assert_eq!(json["timeout_seconds"], 10);
    assert_eq!(json["fixed_conversation_key"], "thread");
    assert_eq!(json["compose"]["approval"], "read-only");
    assert!(json.get("approval_preset").is_none());
    assert!(json.get("connection").is_none());
}

#[test]
fn materialization_is_atomic_and_validation_accepts_raw_compose() {
    let mut config: ConfigV2 = serde_yaml_ng::from_str(&format!("{BASE}{ALIAS}")).unwrap();
    config.validate().unwrap();
    assert!(config.aliases["dev"].connection.is_empty());
    let mut invalid = config.aliases["dev"].clone();
    invalid.compose.as_mut().unwrap().place = "missing".into();
    config.aliases.insert("other".into(), invalid);
    let original = config.clone();
    assert!(config.materialize().is_err());
    assert_eq!(config, original);
    config.aliases.remove("other");
    config.materialize().unwrap();
    let expanded = config.clone();
    config.materialize().unwrap();
    assert_eq!(config, expanded);
}

#[test]
fn validates_unused_component_values_and_references() {
    for (original, replacement, reason) in [
        (
            "context_window: 200000",
            "context_window: 0",
            "context_window",
        ),
        ("effort: high", "efforts: [max, invalid]", "effort"),
        ("effort: high", "connections: [missing]", "connection"),
        ("prompts: [p]", "prompts: [missing]", "prompt"),
        ("cwd: /work,", "cwd: /outside,", "outside roots"),
        ("cwd: /work,", "cwd: relative,", "absolute"),
        ("model: claude-opus-5-5", "model: ' '", "cannot be empty"),
    ] {
        let error = ConfigV2::from_yaml_str(&BASE.replace(original, replacement)).unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
}

#[test]
fn flat_approval_preset_requires_new_config_format() {
    let plain = BASE.split("engines:").next().unwrap();
    let flat = format!("{plain}aliases:\n  dev: {{connection: claude-cli, model: opus}}");
    assert!(!ConfigV2::from_yaml_str(&flat).unwrap().uses_components());
    let preset = flat.replace("model: opus", "model: opus, approval_preset: read-only");
    assert!(ConfigV2::from_yaml_str(&preset).unwrap().uses_components());
}
