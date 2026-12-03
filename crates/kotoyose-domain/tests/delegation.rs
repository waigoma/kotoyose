use kotoyose_domain::{approval::PresetId, delegation::*, *};
use serde_json::json;
use std::collections::BTreeMap;

const BASE: &str = "
version: 2
connections:
  cli: {driver: codex, auth: {kind: subscription}}
engines:
  fast: {provider: codex, model: example, cost: low}
places:
  local: {on: host}
toolsets:
  coding:
    approval: read-only
    team: {engines: [fast], toolsets: [coding], places: [local]}
aliases:
  parent: {compose: {engine: fast, toolset: coding, place: local}}
  legacy: {connection: cli, model: example, description: Legacy}
  flat:
    connection: cli
    model: example
    team: {engines: [fast], toolsets: [coding], places: [local]}
";

fn config() -> ConfigV2 {
    ConfigV2::from_yaml_str(BASE).unwrap()
}

fn request() -> ComposeRequest {
    ComposeRequest {
        engine: "fast".into(),
        toolset: Some("coding".into()),
        place: "local".into(),
        approval: None,
    }
}

#[test]
fn toolset_team_round_trips_and_compose_copies_it() {
    let config = config();
    let team = TeamFrame {
        engines: vec!["fast".into()],
        toolsets: vec!["coding".into()],
        places: vec!["local".into()],
        max_approval: PresetId::EditAutoAsk,
    };
    assert_eq!(config.toolsets["coding"].team.as_ref(), Some(&team));
    assert_eq!(config.aliases["parent"].team.as_ref(), Some(&team));
    assert_eq!(config.aliases["flat"].team.as_ref(), Some(&team));
    assert_eq!(config.engines["fast"].cost, Some(Cost::Low));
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
        serde_json::to_value(team_card(&config, &team)).unwrap(),
        json!({
            "engines": [{"name":"fast", "model":"example", "cost":"low", "description":null}],
            "toolsets": [{"name":"coding", "description":null}],
            "places": [{"name":"local", "on":"host"}],
            "max_approval":"edit-auto-ask"
        })
    );
}

#[test]
fn team_frame_rejects_unknown_member() {
    for (field, member, kind) in [
        ("engines", "fast", "engine"),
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
    let source = BASE.replace("engines: [fast]", "engines: ['*']");
    assert_eq!(
        ConfigV2::from_yaml_str(&source).unwrap_err(),
        DomainError::Validation("team.engines: unknown engine \"*\"".into())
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
    config.pools.insert(
        "group".into(),
        Pool {
            candidates: vec!["legacy".into()],
            ..Pool::default()
        },
    );
    config.aliases.get_mut("parent").unwrap().delegates =
        ["parent", "legacy", "group", "removed", "legacy"]
            .map(String::from)
            .to_vec();
    let client = ClientPolicy {
        aliases: vec!["group".into()],
        ..ClientPolicy::default()
    };
    assert_eq!(named_targets(&config, "parent", None), ["group", "legacy"]);
    assert_eq!(named_targets(&config, "parent", Some(&client)), ["group"]);
}

#[test]
fn check_compose_defaults_approval_from_toolset_then_default() {
    let config = config();
    let frame = config.toolsets["coding"].team.as_ref().unwrap();
    let mut request = request();
    assert_eq!(
        check_compose(&config, frame, &request),
        Ok(PresetId::ReadOnly)
    );
    request.toolset = None;
    assert_eq!(
        check_compose(&config, frame, &request),
        Ok(PresetId::EditAutoAsk)
    );
    request.engine = "outside".into();
    assert_eq!(
        check_compose(&config, frame, &request),
        Err("engine \"outside\" is outside the team frame".into())
    );
    request.engine = "fast".into();
    request.toolset = Some("outside".into());
    assert_eq!(
        check_compose(&config, frame, &request),
        Err("toolset \"outside\" is outside the team frame".into())
    );
    request.toolset = None;
    request.place = "outside".into();
    assert_eq!(
        check_compose(&config, frame, &request),
        Err("place \"outside\" is outside the team frame".into())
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
        check_compose(&config, &frame, &request),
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
        check_compose(&config, &frame, &request),
        Err("approval \"edit-auto-ask\" is above the team limit \"ask-all\"".into())
    );
    // edit-auto はコマンドを拒否するので、edit-auto-ask の上限に収まる。
    frame.max_approval = PresetId::EditAutoAsk;
    request.approval = Some(PresetId::EditAuto);
    assert_eq!(
        check_compose(&config, &frame, &request),
        Ok(PresetId::EditAuto)
    );
}

fn legacy_card(config: &ConfigV2) -> serde_json::Value {
    let tags = BTreeMap::from([("legacy".into(), vec!["coding".into()])]);
    serde_json::to_value(agent_cards(config, &["legacy".into()], &tags)).unwrap()
}

#[test]
fn agent_card_fills_engine_and_cost_for_legacy_alias_with_one_match() {
    assert_eq!(
        legacy_card(&config()),
        json!([{
            "name":"legacy", "kind":"alias", "description":"Legacy", "tags":["coding"],
            "engine":"fast", "model":"example", "cost":"low", "place":"local",
            "approval":"legacy:read/auto"
        }])
    );
}

#[test]
fn agent_card_omits_engine_when_two_engines_match() {
    let mut config = config();
    config
        .engines
        .insert("other".into(), config.engines["fast"].clone());
    assert_eq!(
        legacy_card(&config),
        json!([{
            "name":"legacy", "kind":"alias", "description":"Legacy", "tags":["coding"],
            "model":"example", "place":"local", "approval":"legacy:read/auto"
        }])
    );
}
