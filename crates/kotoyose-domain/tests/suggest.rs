//! suggest_components の命名規則: 隔離 Place と、モデル参照・接続の固定。
use kotoyose_domain::{ConfigV2, Isolation, Machine, suggest_components};

#[test]
fn isolated_aliases_get_a_host_isolated_place() {
    let config = ConfigV2::from_yaml_str(
        "
version: 2
connections:
  plain: {driver: claude, auth: {kind: subscription}}
  sandboxed: {driver: claude, on: isolated, auth: {kind: subscription, config_dir: /tmp/kotoyose-config}}
aliases:
  open: {connection: plain, model: m}
  closed: {connection: sandboxed, model: m, place: isolated}
",
    )
    .unwrap();
    let suggested = suggest_components(&config);
    assert_eq!(suggested.compose["open"].place, "host");
    assert_eq!(suggested.compose["closed"].place, "host-isolated");
    let isolated = &suggested.places["host-isolated"];
    assert_eq!(isolated.on, Machine::Host);
    assert_eq!(isolated.isolation, Isolation::Isolated);
    assert_eq!(suggested.places["host"].isolation, Isolation::Local);
}

#[test]
fn model_refs_carry_the_provider_and_effort_and_pin_ambiguous_connections() {
    let config = ConfigV2::from_yaml_str(
        "
version: 2
connections:
  cli: {driver: claude, provider: claude, auth: {kind: subscription}}
  other: {driver: claude, provider: claude, auth: {kind: subscription}}
  router: {driver: openai, provider: openrouter, auth: {kind: api_key, env: KEY}}
aliases:
  a: {connection: other, model: claude-opus-5-5, reasoning_effort: high}
  b: {connection: router, model: openai/gpt-x}
",
    )
    .unwrap();
    let suggested = suggest_components(&config);
    assert_eq!(suggested.compose["a"].model, "claude/claude-opus-5-5");
    assert_eq!(suggested.compose["a"].effort.as_deref(), Some("high"));
    assert_eq!(suggested.compose["b"].model, "openrouter/openai/gpt-x");
    // 同じ provider の接続が複数ある参照だけ、alias の接続を `models:` に固定する。
    assert_eq!(suggested.models.len(), 1);
    assert_eq!(
        suggested.models["claude/claude-opus-5-5"].connections,
        ["other"]
    );
}

#[test]
fn a_second_alias_needing_another_connection_stays_flat_with_a_warning() {
    let config = ConfigV2::from_yaml_str(
        "
version: 2
connections:
  one: {driver: claude, provider: claude, auth: {kind: subscription}}
  two: {driver: claude, provider: claude, auth: {kind: subscription}}
aliases:
  a: {connection: one, model: claude-opus-5-5}
  b: {connection: two, model: claude-opus-5-5}
",
    )
    .unwrap();
    let suggested = suggest_components(&config);
    assert_eq!(
        suggested.models["claude/claude-opus-5-5"].connections,
        ["one"]
    );
    assert!(suggested.compose.contains_key("a"));
    assert!(!suggested.compose.contains_key("b"));
    assert_eq!(suggested.warnings.len(), 1);
    assert!(
        suggested.warnings[0].contains("'b'"),
        "{:?}",
        suggested.warnings
    );
    let json = serde_json::to_value(&suggested).unwrap();
    assert!(json.get("warnings").is_some());
    let clean = suggest_components(&ConfigV2::from_yaml_str(
        "version: 2\nconnections:\n  one: {driver: claude, auth: {kind: subscription}}\naliases:\n  a: {connection: one, model: m}\n",
    ).unwrap());
    assert!(
        serde_json::to_value(&clean)
            .unwrap()
            .get("warnings")
            .is_none()
    );
}
