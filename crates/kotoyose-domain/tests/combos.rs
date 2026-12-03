//! Combo = モデルの並び。候補の検証・場所ごとの解決・cooldown の鍵・alias 経由の認可。
use kotoyose_domain::{delegation::*, policy::*, resolve::*, *};
use serde_json::json;
use std::collections::BTreeMap;

const BASE: &str = "
version: 2
connections:
  claude-cli: {driver: claude, provider: claude, on: local, auth: {kind: subscription}}
  win-claude: {driver: claude, provider: claude, on: 'child:win', auth: {kind: subscription}}
  codex-cli: {driver: codex, provider: codex, on: local, auth: {kind: subscription}}
places:
  host: {on: host}
  win: {on: 'child:win'}
toolsets:
  reader: {approval: read-only}
pools:
  fast:
    cooldown_seconds: 10
    candidates:
      - {model: claude/claude-sonnet-5-5, effort: low}
      - {model: codex/gpt-6.2-sol}
      - {model: claude/claude-haiku-5-5}
";

fn config(extra: &str) -> ConfigV2 {
    ConfigV2::from_yaml_str(&format!("{BASE}{extra}")).expect("config")
}

fn pool_with(candidates: &str) -> String {
    format!(
        "{}\n  bad:\n    candidates: [{candidates}]\n",
        BASE.trim_end()
    )
}

fn error_of(source: &str) -> String {
    ConfigV2::from_yaml_str(source).unwrap_err().to_string()
}

#[test]
fn candidates_must_be_known_models_with_offered_efforts() {
    for bad in [
        "{model: nope}",
        "{model: 'claude/'}",
        "{model: unknown-provider/some-model}",
        "{model: claude/claude-sonnet-5-5, effort: none}",
        "{model: codex/gpt-6.2-sol, effort: max}",
    ] {
        assert!(
            ConfigV2::from_yaml_str(&pool_with(bad)).is_err(),
            "{bad} must be rejected"
        );
    }
    // 同梱カタログに無くても、その provider の接続があれば書ける (API 由来のモデルを一覧の取得前に書ける)。
    ConfigV2::from_yaml_str(&pool_with(
        "{model: claude/claude-future-9, effort: high}, {model: anthropic/claude-haiku-5-5}",
    ))
    .expect("connected provider");
    assert!(ConfigV2::from_yaml_str(&pool_with("")).is_err(), "empty");
}

#[test]
fn combos_do_not_nest() {
    // 候補は参照 (`provider/model`) だけ。combo 名は参照として読めず弾く。
    let message = error_of(&pool_with("{model: fast}"));
    assert!(message.contains("provider/model"), "{message}");
}

#[test]
fn old_string_candidates_are_rejected() {
    assert!(ConfigV2::from_yaml_str(&pool_with("some-alias")).is_err());
}

#[test]
fn combo_names_stay_distinct_from_aliases() {
    let source = format!("{BASE}aliases:\n  fast: {{connection: claude-cli, model: m}}\n");
    assert!(ConfigV2::from_yaml_str(&source).is_err());
}

#[test]
fn members_keep_order_and_explain_what_cannot_run() {
    let config = config("");
    let host = combo_members(&config, "fast", "host");
    assert_eq!(
        host.iter()
            .map(|m| (m.model_ref.as_str(), m.effort.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("claude/claude-sonnet-5-5", Some("low")),
            ("codex/gpt-6.2-sol", None),
            ("claude/claude-haiku-5-5", None),
        ]
    );
    assert_eq!(host[0].runnable.as_deref(), Ok("claude-cli"));
    assert_eq!(host[1].runnable.as_deref(), Ok("codex-cli"));
    // win には claude の接続だけ。codex の候補は理由付きの Err で、順番は保たれる。
    let win = combo_members(&config, "fast", "win");
    assert_eq!(win[0].runnable.as_deref(), Ok("win-claude"));
    assert!(win[1].runnable.is_err());
    assert_eq!(win[2].runnable.as_deref(), Ok("win-claude"));
    // 場所が無ければ全候補が Err。combo が無ければ空。
    assert!(
        combo_members(&config, "fast", "nowhere")
            .iter()
            .all(|m| m.runnable.is_err())
    );
    assert!(combo_members(&config, "missing", "host").is_empty());
}

#[test]
fn cooldown_key_is_shared_by_model_and_connection() {
    assert_eq!(
        cooldown_key("openrouter/openai/gpt-x", "router"),
        "router|openrouter/openai/gpt-x"
    );
}

#[test]
fn clients_cannot_list_a_combo() {
    let source = format!("{BASE}clients:\n  c: {{aliases: [fast], places: [local]}}\n");
    let message = error_of(&source);
    assert!(message.contains("combo"), "{message}");
}

const COMBO_ALIAS: &str = "
aliases:
  lead: {compose: {model: fast, toolset: reader, place: host}}
  risky: {compose: {model: fast, place: host, approval: full}}
  remote: {compose: {model: fast, place: win}}
";

fn client(aliases: &[&str], places: &[Placement], surface: Surface) -> ClientPolicy {
    ClientPolicy {
        aliases: aliases.iter().map(|name| (*name).into()).collect(),
        places: places.to_vec(),
        max_surface: surface,
        ..ClientPolicy::default()
    }
}

#[test]
fn combo_alias_is_authorized_by_its_own_toolset_and_place() {
    let config = config(COMBO_ALIAS);
    assert!(config.aliases["lead"].connection.is_empty());
    let reader = client(
        &["lead", "risky", "remote"],
        &[Placement::Local],
        Surface::Read,
    );
    assert!(authorize_alias(&reader, "lead", &config).is_ok());
    // alias 自身の承認 (full) が client の上限を超える。候補ではなく alias で判定する。
    assert!(authorize_alias(&reader, "risky", &config).is_err());
    // alias の place (child:win) が client の places に無い。
    assert!(authorize_alias(&reader, "remote", &config).is_err());
    let win = client(
        &["remote"],
        &[Placement::Child("win".into())],
        Surface::Write,
    );
    assert!(authorize_alias(&win, "remote", &config).is_ok());
    // 許可リストに無い alias は拒否される。
    assert!(
        authorize_alias(
            &client(&[], &[Placement::Local], Surface::Full),
            "lead",
            &config
        )
        .is_err()
    );
}

#[test]
fn combo_alias_in_a_child_place_needs_allow_full_on_granting_clients() {
    let aliases = "aliases:\n  remote: {compose: {model: fast, place: win, approval: full}}\n";
    let granting = |allow_full: bool| {
        format!(
            "{aliases}clients:\n  c: {{aliases: [remote], places: ['child:win'], max_surface: full, allow_full: {allow_full}}}\n"
        )
    };
    assert!(ConfigV2::from_yaml_str(&format!("{BASE}{}", granting(false))).is_err());
    assert!(ConfigV2::from_yaml_str(&format!("{BASE}{}", granting(true))).is_ok());
}

#[test]
fn combo_alias_needs_an_existing_place_toolset_and_combo() {
    for bad in [
        "{model: fast, place: nowhere}",
        "{model: fast, place: host, toolset: nope}",
        "{model: nope, place: host}",
    ] {
        let source = format!("{BASE}aliases:\n  a: {{compose: {bad}}}\n");
        assert!(ConfigV2::from_yaml_str(&source).is_err(), "{bad}");
    }
}

#[test]
fn handoff_checks_every_runnable_member_of_a_combo_alias() {
    let mut config = config(COMBO_ALIAS);
    assert!(check_handoff_data_policy(&config, "lead", Some("work")).is_ok());
    // 候補の 1 つの接続が学習に使われうるなら拒否する。
    config.connections.get_mut("codex-cli").unwrap().data_policy = DataPolicy::Unknown;
    assert!(check_handoff_data_policy(&config, "lead", Some("work")).is_err());
    // その接続が動かない場所 (win) の alias は影響を受けない。
    assert!(check_handoff_data_policy(&config, "remote", Some("work")).is_ok());
    // combo 名そのものは対象にならない。
    assert!(check_handoff_data_policy(&config, "fast", Some("work")).is_err());
}

#[test]
fn combo_alias_card_names_the_combo_and_offers_no_efforts() {
    let config = config(COMBO_ALIAS);
    let names = vec!["lead".to_string(), "fast".to_string()];
    let cards = serde_json::to_value(agent_cards(&config, &names, &BTreeMap::new())).unwrap();
    // combo 自体は委譲先のカードにならない。alias のカードだけが出る。
    assert_eq!(cards.as_array().unwrap().len(), 1);
    assert_eq!(cards[0]["name"], "lead");
    assert_eq!(cards[0]["kind"], "alias");
    assert_eq!(cards[0]["model"], "fast");
    assert_eq!(cards[0]["efforts"], json!([]));
    assert!(cards[0].get("cost").is_none());
}

#[test]
fn combos_are_not_delegation_targets() {
    let mut config = config(COMBO_ALIAS);
    config.aliases.get_mut("lead").unwrap().delegates = vec!["fast".into()];
    assert!(config.validate().is_err());
    config.aliases.get_mut("lead").unwrap().delegates.clear();
    config.aliases.get_mut("risky").unwrap().delegates = vec!["lead".into()];
    config.aliases.get_mut("lead").unwrap().delegates = vec!["risky".into(), "fast".into()];
    let all = client(&["*"], &[], Surface::Read);
    assert_eq!(
        named_targets(&config, "lead", Some(&all)),
        ["risky"],
        "the combo name is not a target"
    );
    assert_eq!(client_targets(&config, &all), ["lead", "remote", "risky"]);
}
