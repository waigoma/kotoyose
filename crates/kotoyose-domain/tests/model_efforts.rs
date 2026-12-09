//! モデルが受け付ける effort 段階。上書きの指定が無ければ driver の既定段階を使う。
use kotoyose_domain::{
    ConfigV2,
    resolve::{Combination, combination_alias, effort_choices, model_offers_effort},
};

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

/// ACP の driver には決まった段階が無い (agent が報告する) ので、上書きの段階は driver の段階で絞らない。
#[test]
fn acp_model_overrides_keep_agent_reported_efforts() {
    let config = ConfigV2::from_yaml_str(
        "
version: 2
connections:
  agent-cli: {driver: acp, provider: agent, on: local, auth: {kind: subscription}}
models:
  agent/model-a: {effort: think, efforts: [quick, think]}
",
    );
    assert!(config.is_ok(), "{config:?}");
}

#[test]
fn acp_model_offers_saved_efforts_and_resolves_the_compose_default() {
    let config = ConfigV2::from_yaml_str(
        "
version: 2
connections:
  agent-cli: {driver: acp, provider: agent, on: local, auth: {kind: subscription}}
models:
  agent/model-a: {effort: think, efforts: [quick, think]}
places:
  host: {on: host}
aliases:
  sample: {compose: {model: agent/model-a, place: host}}
",
    )
    .expect("config");
    let model = "agent/model-a";
    assert_eq!(effort_choices(&config, model), ["quick", "think"]);
    assert!(model_offers_effort(&config, model, "quick"));
    assert!(model_offers_effort(&config, model, "think"));
    assert!(!model_offers_effort(&config, model, "deep"));

    let compose = config.aliases["sample"].compose.as_ref().expect("compose");
    let selection = Combination::from(compose);
    let alias = combination_alias(&config, &selection).expect("compose alias");
    assert_eq!(alias.reasoning_effort.as_deref(), Some("think"));
    let unoffered = Combination {
        effort: Some("deep"),
        ..selection
    };
    assert!(combination_alias(&config, &unoffered).is_err());
}

#[test]
fn fixed_step_drivers_still_reject_unknown_efforts() {
    let config = ConfigV2::from_yaml_str(
        "
version: 2
connections:
  claude-cli: {driver: claude, provider: claude, on: local, auth: {kind: subscription}}
models:
  claude/claude-opus-5-5: {effort: think}
",
    );
    assert!(config.is_err());
}

#[test]
fn acp_effort_must_still_be_one_of_its_efforts() {
    let config = ConfigV2::from_yaml_str(
        "
version: 2
connections:
  agent-cli: {driver: acp, provider: agent, on: local, auth: {kind: subscription}}
models:
  agent/model-a: {effort: deep, efforts: [quick, think]}
",
    );
    assert!(config.is_err());
}
