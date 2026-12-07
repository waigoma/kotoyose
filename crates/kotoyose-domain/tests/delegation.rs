use kotoyose_domain::{approval::PresetId, delegation::*, resolve::effort_choices, *};
use serde_json::json;
use std::collections::BTreeMap;

const BASE: &str = "
version: 2
connections:
  cli: {driver: codex, auth: {kind: subscription}}
models:
  codex/example: {cost: low}
places:
  local: {on: host}
toolsets:
  coding:
    approval: read-only
    team: {models: [codex/example], toolsets: [coding], places: [local]}
aliases:
  parent: {compose: {model: codex/example, toolset: coding, place: local}}
  legacy: {connection: cli, model: example, description: Legacy}
  flat:
    connection: cli
    model: example
    team: {models: [codex/example], toolsets: [coding], places: [local]}
";

const CODEX_EFFORTS: [&str; 6] = ["none", "minimal", "low", "medium", "high", "xhigh"];

fn config() -> ConfigV2 {
    ConfigV2::from_yaml_str(BASE).unwrap()
}

fn request() -> ComposeRequest {
    ComposeRequest {
        model: "codex/example".into(),
        effort: None,
        toolset: Some("coding".into()),
        place: Some("local".into()),
        approval: None,
    }
}

#[test]
fn toolset_team_round_trips_and_compose_copies_it() {
    let config = config();
    let team = TeamFrame {
        models: vec!["codex/example".into()],
        toolsets: vec!["coding".into()],
        places: vec!["local".into()],
        max_approval: PresetId::EditAutoAsk,
    };
    assert_eq!(config.toolsets["coding"].team.as_ref(), Some(&team));
    assert_eq!(config.aliases["parent"].team.as_ref(), Some(&team));
    assert_eq!(config.aliases["flat"].team.as_ref(), Some(&team));
    assert_eq!(config.models["codex/example"].cost, Cost::new(1));
    let legacy = include_str!("fixtures/legacy-example-saved.yml");
    let saved = ConfigV2::from_yaml_str(legacy)
        .unwrap()
        .to_yaml_string()
        .unwrap();
    assert_eq!(
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&saved).unwrap(),
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(legacy).unwrap(),
    );
    assert_eq!(
        ConfigV2::from_yaml_str(&config.to_yaml_string().unwrap()).unwrap(),
        config
    );
    assert_eq!(
        serde_json::to_value(team_card(
            &config,
            &team,
            vec![TeamPlace {
                name: "local".into(),
                on: Machine::Host,
                default: true,
                usable: true,
                note: None
            }]
        ))
        .unwrap(),
        json!({
            "models": [{"model_ref":"codex/example", "label":"example", "cost":1,
                "efforts":["none","minimal","low","medium","high","xhigh"]}],
            "toolsets": [{"name":"coding"}],
            "places": [{"name":"local", "on":"host", "default":true, "usable":true, "note":null}],
            "max_approval":"edit-auto-ask"
        })
    );
}

#[test]
fn team_frame_rejects_unknown_member() {
    for (field, member, kind) in [
        ("models", "codex/example", "model"),
        ("toolsets", "coding", "toolset"),
        ("places", "local", "place"),
    ] {
        let source = BASE.replace(&format!("{field}: [{member}]"), &format!("{field}: [x]"));
        assert_eq!(
            ConfigV2::from_yaml_str(&source).unwrap_err(),
            DomainError::Validation(format!("team.{field}: unknown {kind} \"x\""))
        );
    }
}

#[test]
fn team_frame_rejects_star() {
    let source = BASE.replace("models: [codex/example]", "models: ['*']");
    assert_eq!(
        ConfigV2::from_yaml_str(&source).unwrap_err(),
        DomainError::Validation("team.models: unknown model \"*\"".into())
    );
}

#[test]
fn reserved_mcp_name_is_rejected() {
    let source = format!("{BASE}mcps:\n  kotoyose: {{type: stdio, command: example}}\n");
    assert_eq!(
        ConfigV2::from_yaml_str(&source).unwrap_err(),
        DomainError::Validation("\"kotoyose\" is a reserved MCP name".into())
    );
}

#[test]
fn named_targets_exclude_self_and_respect_client_aliases() {
    let mut config = config();
    config.aliases.get_mut("parent").unwrap().delegates = ["parent", "legacy", "removed", "legacy"]
        .map(String::from)
        .to_vec();
    let client = ClientPolicy {
        aliases: vec!["legacy".into()],
        ..ClientPolicy::default()
    };
    assert_eq!(named_targets(&config, "parent", None), ["legacy"]);
    assert_eq!(named_targets(&config, "parent", Some(&client)), ["legacy"]);
    let everything = ClientPolicy {
        aliases: vec!["*".into()],
        ..ClientPolicy::default()
    };
    assert_eq!(
        named_targets(&config, "parent", Some(&everything)),
        ["legacy"]
    );
    let nothing = ClientPolicy::default();
    assert!(named_targets(&config, "parent", Some(&nothing)).is_empty());
}

#[test]
fn check_compose_defaults_approval_from_toolset_then_default() {
    let config = config();
    let frame = config.toolsets["coding"].team.as_ref().unwrap();
    let mut request = request();
    assert_eq!(
        check_compose(&config, frame, &request, "local"),
        Ok(PresetId::ReadOnly)
    );
    request.toolset = None;
    assert_eq!(
        check_compose(&config, frame, &request, "local"),
        Ok(PresetId::EditAutoAsk)
    );
    request.model = "outside".into();
    assert_eq!(
        check_compose(&config, frame, &request, "local"),
        Err("model \"outside\" is outside the team frame (allowed: codex/example)".into())
    );
    request.model = "codex/example".into();
    request.toolset = Some("outside".into());
    assert_eq!(
        check_compose(&config, frame, &request, "local"),
        Err("toolset \"outside\" is outside the team frame (allowed: coding)".into())
    );
    request.toolset = None;
    request.place = Some("outside".into());
    assert_eq!(
        check_compose(&config, frame, &request, "local"),
        Err("place \"outside\" is outside the team frame (allowed: local)".into())
    );
}

#[test]
fn check_compose_rejects_approval_above_frame() {
    let config = config();
    let mut frame = config.toolsets["coding"].team.clone().unwrap();
    frame.max_approval = PresetId::ReadOnly;
    let mut request = request();
    request.approval = Some(PresetId::EditAuto);
    assert_eq!(
        check_compose(&config, &frame, &request, "local"),
        Err("approval \"edit-auto\" is above the team limit \"read-only\"".into())
    );
}

#[test]
fn check_compose_rejects_auto_preset_under_ask_limit() {
    // 同じ ceiling でも、上限が確認する分類を自動で許すプリセットは選べない。
    let config = config();
    let mut frame = config.toolsets["coding"].team.clone().unwrap();
    frame.max_approval = PresetId::AskAll;
    let mut request = request();
    request.approval = Some(PresetId::EditAutoAsk);
    assert_eq!(
        check_compose(&config, &frame, &request, "local"),
        Err("approval \"edit-auto-ask\" is above the team limit \"ask-all\"".into())
    );
    // edit-auto はコマンドを拒否するので、edit-auto-ask の上限に収まる。
    frame.max_approval = PresetId::EditAutoAsk;
    request.approval = Some(PresetId::EditAuto);
    assert_eq!(
        check_compose(&config, &frame, &request, "local"),
        Ok(PresetId::EditAuto)
    );
}

fn legacy_card(config: &ConfigV2) -> serde_json::Value {
    let tags = BTreeMap::from([("legacy".into(), vec!["coding".into()])]);
    serde_json::to_value(agent_cards(config, &["legacy".into()], &tags)).unwrap()
}

#[test]
fn agent_card_fills_model_ref_and_cost_for_legacy_alias() {
    assert_eq!(
        legacy_card(&config()),
        json!([{
            "name":"legacy", "kind":"alias", "description":"Legacy", "tags":["coding"],
            "model":"codex/example", "cost":1, "place":"local",
            "approval":"legacy:read/auto", "efforts":CODEX_EFFORTS
        }])
    );
}

#[test]
fn agent_card_omits_cost_for_an_unlisted_model() {
    let mut config = config();
    config.models.clear();
    assert_eq!(
        legacy_card(&config),
        json!([{
            "name":"legacy", "kind":"alias", "description":"Legacy", "tags":["coding"],
            "model":"codex/example", "place":"local", "approval":"legacy:read/auto",
            "efforts":CODEX_EFFORTS
        }])
    );
}

fn cards(config: &ConfigV2, names: &[&str]) -> serde_json::Value {
    let names: Vec<String> = names.iter().map(|name| (*name).into()).collect();
    serde_json::to_value(agent_cards(config, &names, &BTreeMap::new())).unwrap()
}

#[test]
fn compose_alias_card_uses_compose_model_preset_and_place_wire_form() {
    // compose alias: model は compose から、承認は legacy: を付けないプリセット名。
    assert_eq!(
        cards(&config(), &["parent"]),
        json!([{
            "name":"parent", "kind":"alias", "tags":[],
            "model":"codex/example", "cost":1, "place":"local",
            "approval":"read-only", "efforts":CODEX_EFFORTS
        }])
    );
    // place の表記は Placement と同じ (`local` / `isolated` / `child:<slug>`)。
    let mut config = config();
    config.aliases.get_mut("legacy").unwrap().place = Placement::Child("gpu".into());
    assert_eq!(cards(&config, &["legacy"])[0]["place"], "child:gpu");
    config.aliases.get_mut("legacy").unwrap().place = Placement::Isolated;
    assert_eq!(cards(&config, &["legacy"])[0]["place"], "isolated");
}

#[test]
fn model_efforts_come_from_the_override_before_the_driver() {
    let source = BASE.replace("{cost: low}", "{cost: low, efforts: [high, low]}");
    let config = ConfigV2::from_yaml_str(&source).unwrap();
    assert_eq!(
        cards(&config, &["parent"])[0]["efforts"],
        json!(["high", "low"])
    );
    let frame = config.toolsets["coding"].team.as_ref().unwrap();
    assert_eq!(
        serde_json::to_value(team_card(&config, frame, vec![])).unwrap()["models"][0]["efforts"],
        json!(["high", "low"])
    );
    assert_eq!(effort_choices(&config, "codex/example"), ["high", "low"]);
    assert!(effort_choices(&config, "missing").is_empty());
}

#[test]
fn check_compose_accepts_a_request_at_the_frame_limit() {
    let config = config();
    let mut frame = config.toolsets["coding"].team.clone().unwrap();
    let mut request = request();
    for preset in [PresetId::EditAutoAsk, PresetId::AskAll, PresetId::ReadOnly] {
        frame.max_approval = preset;
        request.approval = Some(preset);
        assert_eq!(
            check_compose(&config, &frame, &request, "local"),
            Ok(preset)
        );
    }
    // 同じ ceiling でも、上限より多くの分類を自動で許すプリセットは選べない。
    frame.max_approval = PresetId::AskAll;
    request.approval = Some(PresetId::EditAutoAsk);
    assert!(check_compose(&config, &frame, &request, "local").is_err());
}

#[test]
fn preset_names_match_the_serde_names() {
    for preset in [
        PresetId::ReadOnly,
        PresetId::EditAuto,
        PresetId::EditAutoAsk,
        PresetId::AskAll,
        PresetId::Full,
    ] {
        assert_eq!(serde_json::to_value(preset).unwrap(), preset.as_str());
    }
}

#[test]
fn client_targets_follow_the_policy_aliases() {
    let config = config();
    let named = |aliases: &[&str]| ClientPolicy {
        aliases: aliases.iter().map(|name| (*name).into()).collect(),
        ..ClientPolicy::default()
    };
    assert_eq!(
        client_targets(&config, &named(&["legacy", "missing"])),
        ["legacy"]
    );
    assert_eq!(
        client_targets(&config, &named(&["*"])),
        ["flat", "legacy", "parent"]
    );
    assert!(client_targets(&config, &named(&[])).is_empty());
}

#[test]
fn omitted_place_uses_the_parent_and_an_empty_frame_only_allows_it() {
    let config = config();
    let mut frame = config.toolsets["coding"].team.clone().unwrap();
    let mut request = request();
    request.place = None;
    frame.places.clear();
    assert!(check_compose(&config, &frame, &request, "local").is_ok());
    request.place = Some("other".into());
    assert_eq!(
        check_compose(&config, &frame, &request, "local").unwrap_err(),
        "place \"other\" is outside the team frame (allowed: local)"
    );
    request.place = None;
    frame.places = (1..=13).map(|i| format!("place{i}")).collect();
    let error = check_compose(&config, &frame, &request, "local").unwrap_err();
    assert!(error.ends_with("place11, place12, …)"));
    assert!(!error.contains("place13"));
}
