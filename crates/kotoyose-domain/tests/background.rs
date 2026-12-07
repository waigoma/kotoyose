//! 非同期委譲の設定を読み込み、解決し、検証する。

use kotoyose_domain::{ConfigV2, DomainError, Toolset};

const BASE: &str = "
version: 2
connections:
  cli: {driver: codex, auth: {kind: subscription}}
models:
  codex/example: {cost: low}
places:
  local: {on: host}
toolsets:
  lead: {background: {auto_wake: 5}}
aliases:
  parent: {compose: {model: codex/example, toolset: lead, place: local}}
  flat: {connection: cli, model: example}
";

#[test]
fn background_defaults_to_30_wakes_and_60_minutes() {
    let toolset: Toolset = serde_yaml_ng::from_str("background: {}").unwrap();
    let b = toolset.background.unwrap();
    assert_eq!((b.auto_wake, b.timeout_minutes), (30, 60));
}

#[test]
fn compose_alias_inherits_background_from_its_toolset() {
    let config = ConfigV2::from_yaml_str(BASE).unwrap();
    let background = config.aliases["parent"].background.as_ref().unwrap();
    assert_eq!((background.auto_wake, background.timeout_minutes), (5, 60));

    let flat = serde_yaml_ng::to_value(&config.aliases["flat"]).unwrap();
    assert!(flat.get("background").is_none());
    let toolset = serde_yaml_ng::to_value(Toolset::default()).unwrap();
    assert!(toolset.get("background").is_none());
    assert_eq!(
        ConfigV2::from_yaml_str(&config.to_yaml_string().unwrap()).unwrap(),
        config
    );
}

#[test]
fn validation_rejects_out_of_range_background() {
    let flat = BASE
        .replace("lead: {background: {auto_wake: 5}}", "lead: {}")
        .replace(
            "model: example}",
            "model: example, background: {auto_wake: 5}}",
        );
    for base in [BASE, flat.as_str()] {
        for (settings, field) in [
            ("auto_wake: 201", "auto_wake"),
            ("timeout_minutes: 0", "timeout_minutes"),
            ("timeout_minutes: 1441", "timeout_minutes"),
        ] {
            let source = base.replace("auto_wake: 5", settings);
            assert!(matches!(
                ConfigV2::from_yaml_str(&source),
                Err(DomainError::Validation(message))
                    if message.starts_with(&format!("background.{field}:"))
            ));
        }
        for settings in [
            "auto_wake: 0, timeout_minutes: 1440",
            "auto_wake: 200, timeout_minutes: 1",
        ] {
            ConfigV2::from_yaml_str(&base.replace("auto_wake: 5", settings)).unwrap();
        }
    }
}
