//! suggest_components の命名規則: 隔離 Place と、Engine 名の衝突を接尾辞で避ける規則。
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
fn engine_names_fall_back_to_a_numeric_suffix_after_the_provider_suffix() {
    // 3 つの別のモデル名が同じ slug になり、同じ provider の下で衝突し続ける。
    let config = ConfigV2::from_yaml_str(
        "
version: 2
connections:
  cli: {driver: claude, provider: example, auth: {kind: subscription}}
aliases:
  a: {connection: cli, model: A/B}
  b: {connection: cli, model: a-b}
  c: {connection: cli, model: a b}
",
    )
    .unwrap();
    let suggested = suggest_components(&config);
    assert_eq!(suggested.compose["a"].engine, "a-b");
    assert_eq!(suggested.compose["b"].engine, "a-b-example");
    assert_eq!(suggested.compose["c"].engine, "a-b-example-2");
    assert_eq!(suggested.engines.len(), 3);
    assert_eq!(suggested.engines["a-b-example-2"].model, "a b");
}
