//! engine が受け付ける effort 段階。engine の指定が無ければ driver の既定段階を使う。
use kotoyose_domain::{ConfigV2, resolve::engine_offers_effort};

const YAML: &str = "
version: 2
connections:
  claude-cli: {driver: claude, provider: claude, on: local, auth: {kind: subscription}}
engines:
  opus: {provider: claude, model: claude-opus-5-5}
  narrow: {provider: claude, model: claude-opus-5-5, efforts: [low, high]}
";

#[test]
fn engine_without_efforts_uses_driver_steps() {
    let config = ConfigV2::from_yaml_str(YAML).expect("config");
    assert!(engine_offers_effort(&config, "opus", "xhigh"));
    assert!(!engine_offers_effort(&config, "opus", "minimal"));
}

#[test]
fn engine_efforts_replace_driver_steps() {
    let config = ConfigV2::from_yaml_str(YAML).expect("config");
    assert!(engine_offers_effort(&config, "narrow", "high"));
    assert!(!engine_offers_effort(&config, "narrow", "xhigh"));
}

#[test]
fn unknown_engine_offers_nothing() {
    let config = ConfigV2::from_yaml_str(YAML).expect("config");
    assert!(!engine_offers_effort(&config, "missing", "low"));
}
