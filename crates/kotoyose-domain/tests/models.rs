//! モデル参照 (`provider/model`)・同梱カタログ・上書き・接続の解決。
use kotoyose_domain::{approval::*, models::*, resolve::*, *};
use std::collections::BTreeMap;

const BASE: &str = "
version: 2
connections:
  claude-cli: {driver: claude, provider: claude, on: local, auth: {kind: subscription}}
  router: {driver: openai, provider: openrouter, auth: {kind: api_key, env: ROUTER_KEY}}
places:
  host: {on: host}
";

fn config(extra: &str) -> ConfigV2 {
    ConfigV2::from_yaml_str(&format!("{BASE}{extra}")).expect("config")
}

fn no_api() -> BTreeMap<String, Vec<String>> {
    BTreeMap::new()
}

fn find<'a>(models: &'a [AvailableModel], model_ref: &str) -> &'a AvailableModel {
    models
        .iter()
        .find(|model| model.model_ref == model_ref)
        .unwrap_or_else(|| panic!("{model_ref} not listed"))
}

#[test]
fn model_ref_splits_at_the_first_slash() {
    let parsed = ModelRef::parse("openrouter/openai/gpt-x").unwrap();
    assert_eq!(parsed.provider, "openrouter");
    assert_eq!(parsed.model, "openai/gpt-x");
    assert_eq!(parsed.to_string(), "openrouter/openai/gpt-x");
    for bad in ["claude", "/x", "x/", "", " / "] {
        assert!(ModelRef::parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn provider_aliases_normalize_to_one_name() {
    for (raw, expected) in [
        ("anthropic", "claude"),
        ("agy", "antigravity"),
        ("agy-cli", "antigravity"),
        ("cursor-cli", "cursor"),
        ("grok-build", "grok"),
        ("local", "openai"),
        ("openrouter", "openrouter"),
    ] {
        assert_eq!(normalize_provider(raw), expected);
    }
}

#[test]
fn display_label_follows_the_known_id_shapes() {
    for (id, label) in [
        ("claude-opus-5-5", "Opus 5.5"),
        ("claude-haiku-5-5", "Haiku 5.5"),
        ("gpt-6.2-sol", "GPT-6.2 Sol"),
        ("gemini-4-hydrogen-high", "Gemini 4 Hydrogen High"),
        ("auto", "auto"),
        ("claude-3-5-sonnet-20241022", "claude-3-5-sonnet-20241022"),
        ("openai/gpt-x", "openai/gpt-x"),
    ] {
        assert_eq!(display_label(id), label, "{id}");
    }
}

#[test]
fn bundled_catalog_is_well_formed() {
    let catalog = bundled_catalog();
    assert!(
        catalog
            .iter()
            .any(|m| m.provider == "claude" && m.model == "claude-opus-5-5")
    );
    for entry in catalog {
        assert_eq!(normalize_provider(&entry.provider), entry.provider);
        assert!(ModelRef::parse(&format!("{}/{}", entry.provider, entry.model)).is_ok());
    }
}

#[test]
fn available_models_only_lists_connected_providers() {
    let models = available_models(&config(""), &no_api());
    assert!(
        models
            .iter()
            .any(|m| m.model_ref == "claude/claude-opus-5-5")
    );
    assert!(models.iter().all(|m| m.provider != "codex"));
    let opus = find(&models, "claude/claude-opus-5-5");
    assert_eq!(opus.label, "Opus 5.5");
    assert_eq!(opus.driver, Some(Driver::Claude));
    assert_eq!(opus.sources, [ModelSource::Bundled]);
    assert_eq!(opus.efforts, ["low", "medium", "high", "xhigh", "max"]);
}

#[test]
fn api_ids_are_added_for_connected_providers_only() {
    let api = BTreeMap::from([
        (
            "openrouter".to_string(),
            vec!["openai/gpt-x".to_string(), "b/model".to_string()],
        ),
        ("codex".to_string(), vec!["ignored".to_string()]),
        ("claude".to_string(), vec!["claude-opus-5-5".to_string()]),
    ]);
    let models = available_models(&config(""), &api);
    let routed = find(&models, "openrouter/openai/gpt-x");
    assert_eq!(routed.model, "openai/gpt-x");
    assert_eq!(routed.sources, [ModelSource::Api]);
    assert!(models.iter().all(|m| m.model != "ignored"));
    assert_eq!(
        find(&models, "claude/claude-opus-5-5").sources,
        [ModelSource::Bundled, ModelSource::Api]
    );
    // provider 順、そのなかでカタログ順 → 名前順。
    let order: Vec<_> = models.iter().map(|m| m.provider.as_str()).collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);
    let routed: Vec<_> = models
        .iter()
        .filter(|m| m.provider == "openrouter")
        .map(|m| m.model.as_str())
        .collect();
    assert_eq!(routed, ["b/model", "openai/gpt-x"]);
}

#[test]
fn config_only_models_and_labels() {
    let extra = "
models:
  claude/claude-opus-5-5: {label: Big one}
  claude/custom-1: {effort: high, cost: low}
  codex/not-connected: {}
";
    let models = available_models(&config(extra), &no_api());
    assert_eq!(find(&models, "claude/claude-opus-5-5").label, "Big one");
    let custom = find(&models, "claude/custom-1");
    assert_eq!(custom.sources, [ModelSource::Config]);
    assert_eq!(custom.label, "custom-1");
    assert_eq!(custom.effort.as_deref(), Some("high"));
    assert_eq!(custom.cost, Cost::new(1));
    assert!(models.iter().all(|m| m.model != "not-connected"));
}

#[test]
fn nested_model_ids_resolve_and_round_trip() {
    let extra = "models:\n  openrouter/openai/gpt-x: {label: Routed, context_window: 1000}\n";
    let config = config(extra);
    assert_eq!(
        resolve_connection(&config, "openrouter/openai/gpt-x", "host").unwrap(),
        "router"
    );
    assert_eq!(
        context_window_for(&config, "router", "openai/gpt-x"),
        Some(1000)
    );
    let saved = config.to_yaml_string().unwrap();
    assert_eq!(ConfigV2::from_yaml_str(&saved).unwrap(), config);
}

const THREE: &str = "
version: 2
connections:
  claude-cli: {driver: claude, provider: claude, on: local, auth: {kind: subscription}}
  claude-token: {driver: claude, provider: claude, on: local, auth: {kind: subscription}}
  claude-apikey: {driver: claude, provider: claude, on: local, auth: {kind: api_key, env: K}}
  win-claude: {driver: claude, provider: claude, on: 'child:win', auth: {kind: subscription}}
places:
  host: {on: host}
  win: {on: 'child:win'}
";

#[test]
fn several_connections_default_to_subscription_then_api_key_then_name() {
    let config = ConfigV2::from_yaml_str(THREE).unwrap();
    let model = "claude/claude-opus-5-5";
    assert_eq!(
        resolve_connection(&config, model, "host").unwrap(),
        "claude-cli"
    );
    assert_eq!(
        resolve_connection(&config, model, "win").unwrap(),
        "win-claude"
    );
    let options = model_connection_options(&config, model);
    let names: Vec<_> = options.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(
        names,
        ["claude-cli", "claude-token", "win-claude", "claude-apikey"]
    );
    let apikey = options.iter().find(|o| o.name == "claude-apikey").unwrap();
    assert_eq!(apikey.auth, AuthKind::ApiKey);
    assert_eq!(apikey.places, ["host"]);
    assert_eq!(
        serde_json::to_value(&options[0]).unwrap(),
        serde_json::json!({"name": "claude-cli", "auth": "subscription", "places": ["host"]})
    );
}

#[test]
fn catalog_connection_options_include_unselected_connections_in_default_order() {
    let router = config("").connections["router"].clone();
    let mut config = ConfigV2::from_yaml_str(&format!(
        "{THREE}models:\n  anthropic/claude-opus-5-5: {{connections: [claude-apikey]}}\n"
    ))
    .unwrap();
    config.connections.insert("router".into(), router);
    let models = available_models(&config, &no_api());
    let model = find(&models, "claude/claude-opus-5-5");
    assert_eq!(model.connections.len(), 1);
    assert_eq!(model.connections[0].name, "claude-apikey");
    assert_eq!(
        model.connection_options,
        ["claude-cli", "claude-token", "win-claude", "claude-apikey"]
    );
}

#[test]
fn configured_connection_order_wins_and_a_choice_must_serve_the_place() {
    let config = ConfigV2::from_yaml_str(&format!(
        "{THREE}models:\n  claude/claude-opus-5-5: {{connections: [claude-apikey, claude-cli]}}\n"
    ))
    .unwrap();
    let model = "claude/claude-opus-5-5";
    assert_eq!(
        resolve_connection(&config, model, "host").unwrap(),
        "claude-apikey"
    );
    assert_eq!(
        resolve_connection_as(&config, model, "host", Some("claude-cli")).unwrap(),
        "claude-cli"
    );
    let off_place = resolve_connection_as(&config, model, "win", Some("claude-cli"))
        .unwrap_err()
        .to_string();
    assert!(off_place.contains("cannot run"), "{off_place}");
    let unlisted = resolve_connection_as(&config, model, "host", Some("claude-token"))
        .unwrap_err()
        .to_string();
    assert!(unlisted.contains("does not serve"), "{unlisted}");
}

#[test]
fn a_chosen_connection_gives_its_own_adhoc_name() {
    let selection = |connection| Combination {
        model: "claude/claude-opus-5-5",
        effort: None,
        toolset: None,
        place: "host",
        approval: None,
        connection,
    };
    assert_eq!(
        adhoc_alias_name(&selection(None)),
        "adhoc:claude/claude-opus-5-5/-/host"
    );
    assert_eq!(
        adhoc_alias_name(&selection(Some("claude-apikey"))),
        "adhoc:claude/claude-opus-5-5/-/host#claude-apikey"
    );
}

#[test]
fn family_and_version_come_from_the_model_id() {
    for (id, family, version) in [
        ("claude-opus-5-5", "claude-opus", vec![5, 5]),
        ("gpt-6.2-sol", "gpt-sol", vec![6, 2]),
        ("grok-4.7-build-fast", "grok-build-fast", vec![4, 7]),
        ("gemini-4-hydrogen", "gemini-hydrogen", vec![4]),
        ("auto", "auto", vec![]),
    ] {
        assert_eq!(family_and_version(id), (family.to_owned(), version), "{id}");
    }
}

#[test]
fn cost_tiers_follow_the_output_price() {
    for (output, tier) in [
        (0.5, 1),
        (1.0, 1),
        (5.0, 2),
        (10.0, 3),
        (15.0, 3),
        (20.0, 4),
        (30.0, 4),
        (40.0, 5),
    ] {
        assert_eq!(
            Cost::from_output_price(output),
            Cost::new(tier).unwrap(),
            "{output}"
        );
    }
}

#[test]
fn cost_accepts_numbers_and_legacy_words_and_saves_numbers() {
    let parse = |text: &str| serde_json::from_str::<Cost>(text);
    assert_eq!(parse("3").unwrap().tier(), 3);
    assert_eq!(parse("\"low\"").unwrap().tier(), 1);
    assert_eq!(parse("\"medium\"").unwrap().tier(), 3);
    assert_eq!(parse("\"high\"").unwrap().tier(), 5);
    assert!(parse("0").is_err() && parse("6").is_err() && parse("\"huge\"").is_err());
    assert_eq!(serde_json::to_string(&Cost::new(4).unwrap()).unwrap(), "4");
    assert_eq!(Cost::ALL.map(Cost::tier), [1, 2, 3, 4, 5]);
}

fn api(provider: &str, ids: &[&str]) -> BTreeMap<String, Vec<String>> {
    BTreeMap::from([(provider.into(), ids.iter().map(|id| (*id).into()).collect())])
}

#[test]
fn models_are_ordered_by_family_recency_then_price() {
    let config = config("");
    let listed = available_models(
        &config,
        &api(
            "claude",
            &[
                "claude-fable-5",
                "claude-opus-4-8",
                "claude-sonnet-4-6",
                "claude-mystery-9",
            ],
        ),
    );
    let order: Vec<_> = listed
        .iter()
        .filter(|m| m.provider == "claude")
        .map(|m| (m.model.as_str(), m.latest_in_family))
        .collect();
    assert_eq!(
        order,
        [
            ("claude-fable-5-2", true),
            ("claude-opus-5-5", true),
            ("claude-sonnet-5-5", true),
            ("claude-haiku-5-5", true),
            // 価格不明の最新は最新群の末尾。
            ("claude-mystery-9", true),
            ("claude-fable-5", false),
            ("claude-opus-4-8", false),
            ("claude-sonnet-4-6", false),
        ]
    );
}

#[test]
fn price_and_cost_come_from_the_bundled_table_and_config_overrides() {
    let config = config(
        "models:\n  claude/claude-haiku-5-5: {cost: 4}\n  claude/custom-1: {price: {input: 1, output: 31}}\n",
    );
    let listed = available_models(&config, &api("claude", &["custom-1"]));
    let opus = find(&listed, "claude/claude-opus-5-5");
    assert_eq!(
        opus.price,
        Some(ModelPrice {
            input: 4.0,
            output: 20.0
        })
    );
    assert_eq!(opus.cost, Cost::new(4));
    assert_eq!(opus.family, "claude-opus");
    assert_eq!(opus.released, None);
    assert_eq!(
        find(&listed, "claude/claude-haiku-5-5").cost,
        Cost::new(4),
        "config cost wins"
    );
    assert_eq!(
        find(&listed, "claude/custom-1").cost,
        Cost::new(5),
        "config price sets the tier"
    );
    let unpriced = find(
        &available_models(&config, &api("claude", &["mystery"])),
        "claude/mystery",
    )
    .clone();
    assert_eq!((unpriced.price, unpriced.cost), (None, None));
}

#[test]
fn a_price_alone_does_not_list_a_model_and_other_providers_share_the_id_lookup() {
    let config = config("");
    let listed = available_models(&config, &BTreeMap::new());
    assert!(listed.iter().all(|m| m.model != "claude-opus-4-8"));
    let cursor = ConfigV2::from_yaml_str(
        "version: 2\nconnections:\n  cur: {driver: acp, provider: cursor, auth: {kind: subscription}}\n",
    );
    // cursor/grok-4.7 は model ID だけの照合で価格を得る。
    let listed = available_models(&cursor.unwrap(), &BTreeMap::new());
    assert_eq!(
        find(&listed, "cursor/grok-4.7").price,
        Some(ModelPrice {
            input: 2.0,
            output: 6.0
        })
    );
    assert_eq!(find(&listed, "cursor/auto").price, None);
}

#[test]
fn invalid_prices_are_rejected() {
    let source = format!("{BASE}models:\n  claude/x: {{price: {{input: -1, output: 1}}}}\n");
    assert!(ConfigV2::from_yaml_str(&source).is_err());
}

#[test]
fn engines_section_points_at_models() {
    let source = format!("{BASE}engines:\n  opus: {{provider: claude, model: x}}\n");
    let message = ConfigV2::from_yaml_str(&source).unwrap_err().to_string();
    assert!(message.contains("engines"), "{message}");
    assert!(message.contains("models"), "{message}");
}

#[test]
fn model_override_keys_and_values_are_validated() {
    for (extra, reason) in [
        ("models:\n  not-a-ref: {}\n", "model reference"),
        (
            "models:\n  claude/x: {context_window: 0}\n",
            "context_window",
        ),
        (
            "models:\n  claude/x: {connections: [missing]}\n",
            "connection",
        ),
        ("models:\n  claude/x: {efforts: [low, nope]}\n", "effort"),
        (
            "models:\n  claude/x: {connections: [router]}\n",
            "serve the model's provider",
        ),
        (
            "models:\n  claude/x: {connections: [claude-cli, router]}\n",
            "serve the model's provider",
        ),
    ] {
        let error = ConfigV2::from_yaml_str(&format!("{BASE}{extra}")).unwrap_err();
        assert!(error.to_string().contains(reason), "{extra}: {error}");
    }
}

#[test]
fn combination_alias_takes_model_and_effort() {
    let config = config("models:\n  claude/claude-opus-5-5: {effort: medium}\n");
    let pick = |effort| {
        combination_alias(
            &config,
            &Combination {
                model: "claude/claude-opus-5-5",
                effort,
                toolset: None,
                place: "host",
                approval: None,
                connection: None,
            },
        )
    };
    let alias = pick(None).unwrap();
    assert_eq!(alias.model, "claude-opus-5-5");
    assert_eq!(alias.reasoning_effort.as_deref(), Some("medium"));
    assert_eq!(
        pick(Some("max")).unwrap().reasoning_effort.as_deref(),
        Some("max")
    );
    assert!(pick(Some("minimal")).is_err());
    assert_eq!(
        adhoc_alias_name(&Combination {
            model: "openrouter/openai/gpt-x",
            effort: Some("low"),
            toolset: Some("coding"),
            place: "host",
            approval: None,
            connection: None
        }),
        "adhoc:openrouter/openai/gpt-x/coding/host@low"
    );
}

#[test]
fn model_place_matrix_covers_listed_models() {
    let matrix = model_place_matrix(&config(""), &no_api());
    assert_eq!(
        matrix["claude/claude-opus-5-5"]["host"],
        Ok("claude-cli".into())
    );
}

#[test]
fn presets_are_listed_from_strict_to_open() {
    let order: Vec<_> = PRESETS.iter().map(|row| row.id).collect();
    assert_eq!(
        order,
        [
            PresetId::ReadOnly,
            PresetId::AskAll,
            PresetId::EditAuto,
            PresetId::EditAutoAsk,
            PresetId::Full
        ]
    );
    assert_eq!(DEFAULT_PRESET, PresetId::EditAutoAsk);
    for row in PRESETS {
        assert_eq!(ApprovalPolicy::preset(row.id), row.policy);
    }
}

#[test]
fn compose_model_is_a_reference_or_an_existing_combo() {
    let flat = "aliases:\n  base: {connection: claude-cli, model: m}\n";
    let pool = "pools:\n  fast: {candidates: [{model: claude/m}]}\n";
    let alias =
        |model: &str| format!("{flat}  dev: {{compose: {{model: {model}, place: host}}}}\n");
    // combo を指す compose alias は展開されず、そのまま検証を通る。
    let config = config(&format!("{pool}{}", alias("fast")));
    assert!(config.aliases["dev"].connection.is_empty());
    for bad in ["nope", "claude/"] {
        let source = format!("{BASE}{pool}{}", alias(bad));
        assert!(ConfigV2::from_yaml_str(&source).is_err(), "{bad}");
    }
    let old = format!("{BASE}aliases:\n  dev: {{compose: {{engine: x, place: host}}}}\n");
    let message = ConfigV2::from_yaml_str(&old).unwrap_err().to_string();
    assert!(message.contains("`models`"), "{message}");
}

#[test]
fn model_ref_rejects_surrounding_whitespace() {
    for bad in [
        " claude/x",
        "claude /x",
        "claude/ x",
        "claude/x ",
        "claude/x\n",
    ] {
        assert!(ModelRef::parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn provider_aliases_match_connections_and_override_keys() {
    let source = "
version: 2
connections:
  anth: {driver: claude, provider: anthropic, auth: {kind: subscription}}
places:
  host: {on: host}
models:
  anthropic/x: {label: Aliased, effort: low}
";
    let config = ConfigV2::from_yaml_str(source).unwrap();
    assert_eq!(
        resolve_connection(&config, "claude/x", "host").unwrap(),
        "anth"
    );
    let listed = available_models(&config, &no_api());
    let x = find(&listed, "claude/x");
    assert_eq!(x.label, "Aliased");
    assert_eq!(x.effort.as_deref(), Some("low"));
    // 別名違いの同じモデルを 2 つ書くと、どちらが効くか決まらないので弾く。
    let twice = format!("{source}  claude/x: {{label: Again}}\n");
    let message = ConfigV2::from_yaml_str(&twice).unwrap_err().to_string();
    assert!(message.contains("duplicates"), "{message}");
}

#[test]
fn team_models_must_be_refs_or_known_combos() {
    let team = |model: &str| {
        format!(
            "{BASE}pools:\n  fast: {{candidates: [{{model: claude/m}}]}}\ntoolsets:\n  t: {{team: {{models: [{model}], toolsets: [], places: [host]}}}}\n"
        )
    };
    assert!(ConfigV2::from_yaml_str(&team("fast")).is_ok());
    assert!(ConfigV2::from_yaml_str(&team("claude/m")).is_ok());
    for bad in ["unknown", "claude/", "' claude/m'"] {
        let message = ConfigV2::from_yaml_str(&team(bad)).unwrap_err().to_string();
        assert!(message.contains("team.models"), "{bad}: {message}");
    }
}

#[test]
fn same_provider_connections_on_different_machines_are_not_ambiguous() {
    let source = "
version: 2
connections:
  local-claude: {driver: claude, provider: claude, on: local, auth: {kind: subscription}}
  win-claude: {driver: claude, provider: claude, on: 'child:win', auth: {kind: subscription}}
places:
  host: {on: host}
  win: {on: 'child:win'}
";
    let config = ConfigV2::from_yaml_str(source).unwrap();
    assert_eq!(
        resolve_connection(&config, "claude/claude-opus-5-5", "host").unwrap(),
        "local-claude"
    );
    assert_eq!(
        resolve_connection(&config, "claude/claude-opus-5-5", "win").unwrap(),
        "win-claude"
    );
}

#[test]
fn default_effort_prefers_the_override_then_the_request_then_nothing() {
    // カタログに無いモデルで、上書きの既定 → 明示指定 → 何も無し、の順を確かめる。
    let config = config("models:\n  claude/claude-future-9: {effort: medium}\n");
    let alias = |model: &str, effort: Option<&str>| {
        combination_alias(
            &config,
            &Combination {
                model,
                effort,
                toolset: None,
                place: "host",
                approval: None,
                connection: None,
            },
        )
        .unwrap()
        .reasoning_effort
    };
    assert_eq!(
        alias("claude/claude-future-9", None).as_deref(),
        Some("medium")
    );
    assert_eq!(
        alias("claude/claude-future-9", Some("high")).as_deref(),
        Some("high")
    );
    assert_eq!(alias("claude/claude-future-8", None), None);
}

#[test]
fn override_effort_errors_name_the_problem() {
    let message = ConfigV2::from_yaml_str(&format!("{BASE}models:\n  codex/x: {{effort: high}}\n"))
        .unwrap_err()
        .to_string();
    assert!(
        message.contains("needs a connection for provider \"codex\""),
        "{message}"
    );
    let message = ConfigV2::from_yaml_str(&format!(
        "{BASE}models:\n  claude/x: {{effort: low, efforts: [high, max]}}\n"
    ))
    .unwrap_err()
    .to_string();
    assert!(message.contains("one of its efforts"), "{message}");
    assert!(
        ConfigV2::from_yaml_str(&format!(
            "{BASE}models:\n  claude/x: {{effort: high, efforts: [high, max]}}\n"
        ))
        .is_ok()
    );
}

#[test]
fn team_frame_matches_models_by_canonical_provider() {
    let config =
        config("toolsets:\n  t: {team: {models: [anthropic/x], toolsets: [t], places: [host]}}\n");
    let frame = config.toolsets["t"].team.as_ref().unwrap();
    let request = |model: &str| delegation::ComposeRequest {
        model: model.into(),
        effort: None,
        toolset: Some("t".into()),
        place: Some("host".into()),
        approval: None,
    };
    assert!(delegation::check_compose(&config, frame, &request("claude/x"), "local").is_ok());
    assert!(delegation::check_compose(&config, frame, &request("claude/y"), "local").is_err());
}

fn with_agent(levels: &[&str]) -> ConfigV2 {
    let mut config = ConfigV2::from_yaml_str(
        "version: 2\nconnections:\n  agy: {driver: acp, provider: agy, on: local, auth: {kind: subscription}}\nplaces:\n  host: {on: host}\n",
    )
    .expect("config");
    config.discovered.insert(
        "antigravity".into(),
        vec![DiscoveredModel {
            id: "gemini-4-hydrogen".into(),
            label: Some("Gemini 4 Hydrogen".into()),
            efforts: levels.iter().map(|l| (*l).into()).collect(),
        }],
    );
    config
}

#[test]
fn catalog_effort_options_include_discovered_and_driver_steps_after_narrowing() {
    let mut agent = with_agent(&["low", "high"]);
    let agent_model = "antigravity/gemini-4-hydrogen";
    agent.models.insert(
        agent_model.into(),
        ModelOverride {
            efforts: vec!["low".into()],
            ..ModelOverride::default()
        },
    );
    let models = available_models(&agent, &no_api());
    let discovered = find(&models, agent_model);
    assert_eq!(discovered.efforts, ["low"]);
    assert_eq!(discovered.effort_options, ["low", "high"]);

    let claude = config("models:\n  claude/custom: {efforts: [low]}\n");
    let models = available_models(&claude, &no_api());
    let from_driver = find(&models, "claude/custom");
    assert_eq!(from_driver.efforts, ["low"]);
    assert_eq!(
        from_driver.effort_options,
        driver_effort_choices(Driver::Claude)
    );
}

#[test]
fn agent_reported_models_are_listed_with_their_own_efforts_and_keep_bundled_ones() {
    let config = with_agent(&["low", "medium"]);
    let models = available_models(&config, &no_api());
    let found = find(&models, "antigravity/gemini-4-hydrogen");
    assert_eq!(found.sources, [ModelSource::Agent]);
    assert_eq!(found.label, "Gemini 4 Hydrogen");
    assert_eq!(found.efforts, ["low", "medium"]);
    assert_eq!(found.driver, Some(Driver::Acp));
    // 同梱の項目は agent が報告しなくても残る。
    assert!(
        find(&models, "antigravity/gemini-4-hydrogen-high")
            .sources
            .contains(&ModelSource::Bundled)
    );
    assert_eq!(
        serde_json::to_value(ModelSource::Agent).unwrap(),
        serde_json::json!("agent")
    );
}

#[test]
fn acp_effort_is_accepted_only_when_the_agent_reported_it() {
    let config = with_agent(&["low", "high"]);
    let model = "agy/gemini-4-hydrogen";
    assert_eq!(effort_choices(&config, model), ["low", "high"]);
    assert!(model_offers_effort(&config, model, "high"));
    assert!(!model_offers_effort(&config, model, "ultra"));
    // 報告が無ければ ACP に共通の段階は無い。
    assert!(effort_choices(&with_agent(&[]), model).is_empty());

    let selection = |effort| Combination {
        model: "antigravity/gemini-4-hydrogen",
        effort: Some(effort),
        toolset: None,
        place: "host",
        approval: None,
        connection: None,
    };
    let alias = combination_alias(&config, &selection("high")).expect("reported effort");
    assert_eq!(alias.reasoning_effort.as_deref(), Some("high"));
    assert!(combination_alias(&config, &selection("ultra")).is_err());
}

#[test]
fn folded_bundled_levels_are_hidden_and_config_validation_ignores_discovery() {
    let config = with_agent(&["high"]);
    let models = available_models(&config, &no_api());
    // `gemini-4-hydrogen-high` は `gemini-4-hydrogen` + effort `high` に畳まれる。
    assert!(
        models
            .iter()
            .all(|m| m.model_ref != "antigravity/gemini-4-hydrogen-high")
    );
    // 報告が無ければ同梱のまま出る。
    let bare = with_agent(&[]);
    assert!(
        available_models(&bare, &no_api())
            .iter()
            .any(|m| m.model_ref == "antigravity/gemini-4-hydrogen-high")
    );
    // 設定の検証は取得の有無に依存しない。ACP は静的な段階が無いので受け付ける。
    for config in [&config, &bare] {
        assert!(config_offers_effort(
            config,
            "agy/gemini-4-hydrogen",
            "ultra"
        ));
    }
    // 選択の時点では、報告された値だけを受け付ける。
    assert!(!model_offers_effort(
        &config,
        "agy/gemini-4-hydrogen",
        "ultra"
    ));
}

#[test]
fn date_suffixed_ids_keep_their_version_and_only_the_dated_one_is_latest() {
    assert_eq!(
        family_and_version("claude-sonnet-4-5-20250929"),
        ("claude-sonnet".to_owned(), vec![4, 5])
    );
    let listed = available_models(
        &config(""),
        &api(
            "claude",
            &[
                "claude-sonnet-4-5",
                "claude-sonnet-4-5-20250929",
                "claude-sonnet-4-6",
            ],
        ),
    );
    let dated = find(&listed, "claude/claude-sonnet-4-5-20250929");
    assert_eq!(dated.released.as_deref(), Some("2025-09-29"));
    let latest: Vec<_> = listed
        .iter()
        .filter(|m| m.family == "claude-sonnet" && m.latest_in_family)
        .map(|m| m.model.as_str())
        .collect();
    assert_eq!(latest, ["claude-sonnet-5-5"]);
    let same_version = available_models(
        &config(""),
        &api("claude", &["claude-zeta-1", "claude-zeta-1-20250929"]),
    );
    let latest: Vec<_> = same_version
        .iter()
        .filter(|m| m.family == "claude-zeta" && m.latest_in_family)
        .map(|m| m.model.as_str())
        .collect();
    assert_eq!(latest, ["claude-zeta-1-20250929"]);
}

#[test]
fn equal_priced_older_models_read_newest_first_and_dated_ids_get_prices_and_labels() {
    let listed = available_models(
        &config(""),
        &api(
            "claude",
            &[
                "claude-opus-4-6",
                "claude-opus-4-7",
                "claude-opus-4-8",
                "claude-opus-5",
                "claude-opus-4-5-20251101",
                "claude-haiku-4-5-20251001",
            ],
        ),
    );
    let older: Vec<_> = listed
        .iter()
        .filter(|m| m.family == "claude-opus" && !m.latest_in_family)
        .map(|m| m.model.as_str())
        .collect();
    assert_eq!(
        older,
        [
            "claude-opus-5",
            "claude-opus-4-8",
            "claude-opus-4-7",
            "claude-opus-4-6",
            "claude-opus-4-5-20251101"
        ]
    );
    let opus = find(&listed, "claude/claude-opus-4-5-20251101");
    assert_eq!(
        opus.price,
        Some(ModelPrice {
            input: 5.0,
            output: 25.0
        })
    );
    assert_eq!(opus.label, "Opus 4.5");
    let haiku = find(&listed, "claude/claude-haiku-4-5-20251001");
    assert_eq!(
        haiku.price,
        Some(ModelPrice {
            input: 1.0,
            output: 5.0
        })
    );
    assert_eq!(haiku.label, "Haiku 4.5");
}
