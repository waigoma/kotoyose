use kotoyose_domain::{approval::*, *};

fn alias(surface: Surface, approval: ApprovalMode, preset: Option<PresetId>) -> Alias {
    Alias {
        surface,
        approval,
        approval_preset: preset,
        ..Default::default()
    }
}

fn config_with(alias: Alias, client: ClientPolicy) -> ConfigV2 {
    let mut config = ConfigV2::default();
    config.aliases.insert("agent".into(), alias);
    config.clients.insert("app".into(), client);
    config
}

fn client(max_surface: Surface, allow_full: bool) -> ClientPolicy {
    ClientPolicy {
        aliases: vec!["agent".into()],
        places: vec![Placement::Local],
        max_surface,
        allow_full,
        ..Default::default()
    }
}

#[test]
fn approval_decision_serde() {
    for (decision, name) in [
        (ApprovalDecision::AllowOnce, "allow_once"),
        (ApprovalDecision::AllowForSession, "allow_for_session"),
        (ApprovalDecision::RejectOnce, "reject_once"),
    ] {
        assert_eq!(serde_json::to_value(decision).unwrap(), name);
        assert_eq!(
            serde_json::from_value::<ApprovalDecision>(name.into()).unwrap(),
            decision
        );
    }
}

#[test]
fn legacy_alias_keeps_legacy_variant_and_never_becomes_a_policy() {
    for surface in [Surface::Read, Surface::Write, Surface::Full] {
        for approval in [ApprovalMode::Auto, ApprovalMode::Client] {
            assert_eq!(
                alias_approval(&alias(surface, approval, None)),
                TurnApproval::Legacy { surface, approval }
            );
        }
    }
    assert_eq!(
        alias_approval(&alias(
            Surface::Full,
            ApprovalMode::Auto,
            Some(PresetId::EditAutoAsk)
        )),
        TurnApproval::Policy(ApprovalPolicy::preset(PresetId::EditAutoAsk))
    );
}

#[test]
fn turn_approval_ceiling_and_has_ask() {
    let legacy = |surface, approval| TurnApproval::Legacy { surface, approval };
    assert_eq!(
        legacy(Surface::Write, ApprovalMode::Auto).ceiling(),
        Surface::Write
    );
    assert!(!legacy(Surface::Write, ApprovalMode::Auto).has_ask());
    assert!(legacy(Surface::Read, ApprovalMode::Client).has_ask());
    let policy = TurnApproval::Policy(ApprovalPolicy::preset(PresetId::EditAutoAsk));
    assert_eq!(policy.ceiling(), Surface::Write);
    assert!(policy.has_ask());
    assert!(!TurnApproval::Policy(ApprovalPolicy::preset(PresetId::EditAuto)).has_ask());
}

#[test]
fn ceiling_follows_the_path_the_alias_takes() {
    assert_eq!(
        alias_ceiling(&alias(Surface::Write, ApprovalMode::Auto, None)),
        Surface::Write
    );
    assert_eq!(
        alias_ceiling(&alias(
            Surface::Read,
            ApprovalMode::Auto,
            Some(PresetId::Full)
        )),
        Surface::Full
    );
    assert_eq!(
        alias_ceiling(&alias(
            Surface::Full,
            ApprovalMode::Auto,
            Some(PresetId::ReadOnly)
        )),
        Surface::Read
    );
}

#[test]
fn client_without_allow_full_never_gets_a_full_ceiling() {
    for a in [
        alias(Surface::Full, ApprovalMode::Auto, None),
        alias(Surface::Full, ApprovalMode::Client, None),
        alias(Surface::Read, ApprovalMode::Auto, Some(PresetId::Full)),
        alias(Surface::Write, ApprovalMode::Client, Some(PresetId::Full)),
    ] {
        let config = config_with(a, client(Surface::Full, false));
        assert!(matches!(
            authorize_alias(&config.clients["app"], "agent", &config),
            Err(DomainError::PermissionDenied(_))
        ));
        let config = config_with(config.aliases["agent"].clone(), client(Surface::Full, true));
        assert!(authorize_alias(&config.clients["app"], "agent", &config).is_ok());
    }
}

#[test]
fn read_only_preset_runs_at_read_so_a_stale_full_surface_does_not_block_it() {
    let config = config_with(
        alias(Surface::Full, ApprovalMode::Auto, Some(PresetId::ReadOnly)),
        client(Surface::Read, false),
    );
    assert!(authorize_alias(&config.clients["app"], "agent", &config).is_ok());
}

#[test]
fn restricted_approval_is_read_only_for_preset_and_legacy_aliases() {
    assert_eq!(
        restricted_approval(&alias(
            Surface::Full,
            ApprovalMode::Client,
            Some(PresetId::Full)
        )),
        TurnApproval::Policy(ApprovalPolicy::preset(PresetId::ReadOnly))
    );
    assert_eq!(
        restricted_approval(&alias(Surface::Full, ApprovalMode::Client, None)),
        TurnApproval::Legacy {
            surface: Surface::Read,
            approval: ApprovalMode::Auto,
        }
    );
    assert!(
        !restricted_approval(&alias(
            Surface::Full,
            ApprovalMode::Client,
            Some(PresetId::AskAll)
        ))
        .has_ask()
    );
}
