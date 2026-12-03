use kotoyose_domain::{approval::PresetId, resolve::*, *};

const BASE: &str = "
version: 2
connections:
  claude-cli: {driver: claude, provider: claude, on: local, auth: {kind: subscription}}
models:
  claude/claude-opus-5-5: {effort: high, context_window: 200000}
places:
  host: {on: host, cwd: /work, roots: [/work]}
toolsets:
  coding: {prompts: [p], approval: edit-auto-ask}
prompts:
  p: {}
";
const ALIAS: &str =
    "aliases:\n  dev: {compose: {model: claude/claude-opus-5-5, toolset: coding, place: host}}\n";

#[test]
fn legacy_example_roundtrip_preserves_config_values() {
    let input = include_str!("../../../config.example.yml");
    let config = ConfigV2::from_yaml_str(input).unwrap();
    let saved = config.to_yaml_string().unwrap();
    assert_eq!(ConfigV2::from_yaml_str(&saved).unwrap(), config);
}

#[test]
fn legacy_saved_yaml_is_byte_identical() {
    let saved = include_str!("fixtures/legacy-example-saved.yml");
    let config = ConfigV2::from_yaml_str(saved).unwrap();
    assert_eq!(
        config.to_yaml_string().unwrap().as_bytes(),
        saved.as_bytes()
    );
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
fn compose_unknown_key_errors_as_schema_error() {
    for alias in [
        "compose: {model: claude/claude-opus-5-5, place: host}, conection: cli",
        "conection: cli, compose: {model: claude/claude-opus-5-5, place: host}",
    ] {
        let source = format!("{BASE}aliases:\n  dev: {{{alias}}}");
        assert_eq!(
            ConfigV2::from_yaml_str(&source).unwrap_err(),
            DomainError::Validation("invalid v2 YAML schema".into())
        );
    }
}

#[test]
fn adhoc_prefix_reserved() {
    for name in ["adhoc.saved", "adhoc:claude/claude-opus-5-5/-/host"] {
        let input = ALIAS.replace("dev:", &format!("\"{name}\":"));
        assert!(ConfigV2::from_yaml_str(&format!("{BASE}{input}")).is_err());
    }
    assert_eq!(
        adhoc_alias_name(&Combination {
            model: "claude/claude-opus-5-5",
            effort: None,
            toolset: None,
            place: "host",
            approval: None
        }),
        "adhoc:claude/claude-opus-5-5/-/host"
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
        resolve_connection(&config, "claude/claude-opus-5-5", "host")
            .unwrap_err()
            .to_string()
            .contains("a, b; set models.claude/claude-opus-5-5.connections")
    );
    let config =
        ConfigV2::from_yaml_str(&input.replace("effort: high", "effort: high, connections: [b]"))
            .unwrap();
    assert_eq!(
        resolve_connection(&config, "claude/claude-opus-5-5", "host").unwrap(),
        "b"
    );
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
fn model_effort_must_be_in_driver_steps() {
    let input = BASE.replace("effort: high", "effort: max");
    assert!(ConfigV2::from_yaml_str(&input).is_ok());
    assert!(ConfigV2::from_yaml_str(&input.replace("claude/", "codex/")).is_err());
}

#[test]
fn context_window_for_flat_alias_matches_model() {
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
fn model_place_matrix_reports_reasons() {
    let config =
        ConfigV2::from_yaml_str(&BASE.replace("places:", "places:\n  win: {on: 'child:win'}"))
            .unwrap();
    let matrix = model_place_matrix(&config, &Default::default());
    assert_eq!(
        matrix["claude/claude-opus-5-5"]["host"],
        Ok("claude-cli".into())
    );
    assert_eq!(
        matrix["claude/claude-opus-5-5"]["win"],
        Err("no connection for model 'claude/claude-opus-5-5' on place 'win'".into())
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
fn explicit_connections_skip_earlier_incompatible_placement() {
    let input = BASE
        .replace(
            "  claude-cli:",
            "  first: {driver: claude, on: isolated, auth: {kind: subscription}}\n  claude-cli:",
        )
        .replace(
            "effort: high",
            "effort: high, connections: [claude-cli, first]",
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
        r#"{"compose":{"model":"claude/claude-opus-5-5","place":"host"},"compose":{"model":"claude/claude-opus-5-5","place":"host"}}"#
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
        ("claude/claude-opus-5-5:", "opus:", "model reference"),
        ("prompts: [p]", "prompts: [missing]", "prompt"),
        ("cwd: /work,", "cwd: /outside,", "outside roots"),
        ("cwd: /work,", "cwd: relative,", "absolute"),
    ] {
        let error = ConfigV2::from_yaml_str(&BASE.replace(original, replacement)).unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
}

#[test]
fn flat_approval_preset_requires_new_config_format() {
    let plain = BASE.split("models:").next().unwrap();
    let flat = format!("{plain}aliases:\n  dev: {{connection: claude-cli, model: opus}}");
    assert!(!ConfigV2::from_yaml_str(&flat).unwrap().uses_components());
    let preset = flat.replace("model: opus", "model: opus, approval_preset: read-only");
    assert!(ConfigV2::from_yaml_str(&preset).unwrap().uses_components());
}

#[test]
fn host_isolation_requires_matching_connection_in_both_directions() {
    let input = BASE.replace(
        "places:",
        "places:\n  sandbox: {on: host, isolation: isolated}",
    );
    for (on, matches, mismatch) in [
        ("local", "host", "sandbox"),
        ("isolated", "sandbox", "host"),
    ] {
        for connections in ["", ", connections: [claude-cli]"] {
            let source = input
                .replace("on: local", &format!("on: {on}"))
                .replace("effort: high", &format!("effort: high{connections}"));
            let config = ConfigV2::from_yaml_str(&source).unwrap();
            let matrix = model_place_matrix(&config, &Default::default());
            assert_eq!(
                matrix["claude/claude-opus-5-5"][matches],
                Ok("claude-cli".into())
            );
            let reason =
                format!("no connection for model 'claude/claude-opus-5-5' on place '{mismatch}'");
            assert_eq!(
                matrix["claude/claude-opus-5-5"][mismatch],
                Err(reason.clone())
            );
            assert_eq!(
                resolve_connection(&config, "claude/claude-opus-5-5", mismatch),
                Err(DomainError::Validation(reason))
            );
        }
    }
    let source = input.replace(
        "connections:\n",
        "connections:\n  sandbox-cli: {driver: claude, on: isolated, auth: {kind: subscription}}\n",
    );
    let config = ConfigV2::from_yaml_str(&source).unwrap();
    assert_eq!(
        resolve_connection(&config, "claude/claude-opus-5-5", "host").unwrap(),
        "claude-cli"
    );
    assert_eq!(
        resolve_connection(&config, "claude/claude-opus-5-5", "sandbox").unwrap(),
        "sandbox-cli"
    );
}

#[test]
fn explicit_connections_restrict_context_window_matching() {
    let input = BASE
        .replace(
            "connections:\n",
            "connections:\n  another: {driver: claude, auth: {kind: subscription}}\n",
        )
        .replace("effort: high", "effort: high, connections: [claude-cli]");
    let config = ConfigV2::from_yaml_str(&input).unwrap();
    assert_eq!(
        context_window_for(&config, "claude-cli", "claude-opus-5-5"),
        Some(200000)
    );
    assert_eq!(
        context_window_for(&config, "another", "claude-opus-5-5"),
        None
    );
}

#[test]
fn effort_requires_a_resolvable_driver() {
    let error =
        ConfigV2::from_yaml_str(&BASE.replace("claude/claude-opus-5-5:", "other/claude-opus-5-5:"))
            .unwrap_err();
    assert_eq!(
        error,
        DomainError::Validation(
            "models.\"other/claude-opus-5-5\": effort needs a connection for provider \"other\""
                .into()
        )
    );
}

#[test]
fn authorize_alias_rejects_unmaterialized_compose() {
    let input = ALIAS.replace("place: host", "place: host, approval: full");
    let mut config: ConfigV2 = serde_yaml_ng::from_str(&format!("{BASE}{input}")).unwrap();
    let client = ClientPolicy {
        aliases: vec!["dev".into()],
        places: vec![Placement::Local],
        max_surface: Surface::Read,
        ..Default::default()
    };
    assert!(matches!(
        authorize_alias(&client, "dev", &config),
        Err(DomainError::Validation(_))
    ));
    config.materialize().unwrap();
    assert!(matches!(
        authorize_alias(&client, "dev", &config),
        Err(DomainError::PermissionDenied(_))
    ));
    let client = ClientPolicy {
        max_surface: Surface::Full,
        allow_full: true,
        ..client
    };
    assert!(authorize_alias(&client, "dev", &config).is_ok());
}

#[test]
fn suggest_components_from_flat_aliases() {
    let config = ConfigV2::from_yaml_str(
        "
version: 2
connections:
  cli: {driver: claude, provider: example, auth: {kind: subscription}}
  worker: {driver: claude, provider: example, on: 'child:worker', auth: {kind: subscription}}
prompts:
  p: {}
aliases:
  alpha: {connection: cli, model: Vendor/Model-1.2, prompts: [p]}
  beta: {connection: worker, model: Vendor/Model-1.2, place: 'child:worker', prompts: [p]}
",
    )
    .unwrap();
    let suggestion = suggest_components(&config);
    assert!(suggestion.models.is_empty());
    assert_eq!(suggestion.places.len(), 2);
    assert_eq!(
        suggestion.places["child-worker"].on,
        Machine::Child("worker".into())
    );
    assert_eq!(suggestion.toolsets.len(), 1);
    assert_eq!(suggestion.toolsets["alpha"].prompts, ["p"]);
    assert_eq!(
        suggestion.compose["alpha"].model,
        "example/Vendor/Model-1.2"
    );
    assert_eq!(suggestion.compose["alpha"].place, "host");
    assert_eq!(suggestion.compose["beta"].place, "child-worker");
    assert_eq!(suggestion.compose["beta"].toolset.as_deref(), Some("alpha"));
}

#[test]
fn suggestion_names_places_and_omits_empty_toolsets() {
    let config = ConfigV2::from_yaml_str(
        "
version: 2
connections:
  claude: {driver: claude, auth: {kind: subscription}}
  codex: {driver: codex, auth: {kind: subscription}}
aliases:
  a: {connection: claude, model: Common, cwd: /a}
  b: {connection: codex, model: Common, cwd: /b}
  c: {connection: codex, model: Common, cwd: /b, skills_mode: inline}
",
    )
    .unwrap();
    let suggested = suggest_components(&config);
    assert_eq!(suggested.compose["a"].model, "claude/Common");
    assert_eq!(suggested.compose["b"].model, "codex/Common");
    assert_eq!(suggested.compose["c"].model, "codex/Common");
    assert_eq!(suggested.compose["a"].place, "host");
    assert_eq!(suggested.compose["b"].place, "host-2");
    assert_eq!(suggested.compose["c"].place, "host-2");
    assert_eq!(suggested.compose["a"].toolset, None);
    assert_eq!(suggested.toolsets["c"].skills_mode, SkillsMode::Inline);
}
