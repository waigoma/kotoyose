//! モデルが受け付ける effort 段階。上書きの指定が無ければ driver の既定段階を使う。
use kotoyose_domain::{ConfigV2, resolve::model_offers_effort};

const YAML: &str = "
version: 2
connections:
  claude-cli: {driver: claude, provider: claude, on: local, auth: {kind: subscription}}
models:
  claude/claude-opus-5-5: {}
  claude/narrow: {efforts: [low, high]}
";

#[test]
fn model_without_efforts_uses_driver_steps() {
    let config = ConfigV2::from_yaml_str(YAML).expect("config");
    assert!(model_offers_effort(
        &config,
        "claude/claude-opus-5-5",
        "xhigh"
    ));
    assert!(!model_offers_effort(
        &config,
        "claude/claude-opus-5-5",
        "minimal"
    ));
}

#[test]
fn model_efforts_replace_driver_steps() {
    let config = ConfigV2::from_yaml_str(YAML).expect("config");
    assert!(model_offers_effort(&config, "claude/narrow", "high"));
    assert!(!model_offers_effort(&config, "claude/narrow", "xhigh"));
}

#[test]
fn unknown_model_offers_nothing() {
    let config = ConfigV2::from_yaml_str(YAML).expect("config");
    assert!(!model_offers_effort(&config, "missing", "low"));
    assert!(!model_offers_effort(&config, "codex/gpt-6-luna", "low"));
}
