use kotoyose_domain::{approval::*, *};

const CLASSES: [ToolClass; 4] = [
    ToolClass::Read,
    ToolClass::Edit,
    ToolClass::Execute,
    ToolClass::Other,
];

#[test]
fn preset_table_matches_spec() {
    use PresetId::*;
    use Rule::*;
    use Surface::{Read, Write};
    let expected = [
        (ReadOnly, "Read only", Read, [Allow, Deny, Deny, Deny]),
        (
            EditAuto,
            "Auto edit, no commands",
            Write,
            [Allow, Allow, Deny, Deny],
        ),
        (
            EditAutoAsk,
            "Auto edit, ask for the rest",
            Write,
            [Allow, Allow, Ask, Ask],
        ),
        (
            AskAll,
            "Ask for everything but reads",
            Write,
            [Allow, Ask, Ask, Ask],
        ),
        (Full, "Allow everything", Surface::Full, [Allow; 4]),
    ];
    assert_eq!(DEFAULT_PRESET, EditAutoAsk);
    assert_eq!(
        PRESETS.map(|row| (
            row.id,
            row.label,
            row.policy.ceiling,
            CLASSES.map(|class| row.policy.rule(class))
        )),
        expected
    );
    for row in PRESETS {
        assert_eq!(ApprovalPolicy::preset(row.id), row.policy);
        assert_eq!(row.policy.has_ask(), matches!(row.id, EditAutoAsk | AskAll));
    }
}

#[test]
fn legacy_mapping() {
    for (surface, id) in [
        (Surface::Read, PresetId::ReadOnly),
        (Surface::Write, PresetId::EditAuto),
        (Surface::Full, PresetId::Full),
    ] {
        assert_eq!(
            ApprovalPolicy::from_legacy(surface, ApprovalMode::Auto),
            ApprovalPolicy::preset(id)
        );
        let client = ApprovalPolicy::from_legacy(surface, ApprovalMode::Client);
        assert_eq!(client.ceiling, surface);
        assert_eq!(CLASSES.map(|class| client.rule(class)), [Rule::Ask; 4]);
    }
}

#[test]
fn tool_kind_classes() {
    use ToolClass::*;
    assert_eq!(
        TOOL_KIND_CLASSES,
        &[
            ("read", Read),
            ("search", Read),
            ("think", Read),
            ("edit", Edit),
            ("write", Edit),
            ("delete", Edit),
            ("move", Edit),
            ("execute", Execute),
        ]
    );
    for &(kind, class) in TOOL_KIND_CLASSES {
        assert_eq!(ToolClass::of_kind(kind), class);
    }
    for kind in ["fetch", "", "READ"] {
        assert_eq!(ToolClass::of_kind(kind), Other);
    }
}

#[test]
fn grants_only_lift_ask() {
    let policy = ApprovalPolicy::preset(PresetId::EditAutoAsk);
    let granted = policy.with_grants(&[ToolClass::Execute].into());
    assert_eq!(granted.ceiling, policy.ceiling);
    assert_eq!(
        CLASSES.map(|class| granted.rule(class)),
        [Rule::Allow, Rule::Allow, Rule::Allow, Rule::Ask]
    );
    let read = ApprovalPolicy::preset(PresetId::ReadOnly);
    assert_eq!(
        read.with_grants(&[ToolClass::Read, ToolClass::Edit].into()),
        read
    );
}

#[test]
fn preset_allowed_by_client_cap() {
    let mut client = ClientPolicy {
        max_surface: Surface::Write,
        ..Default::default()
    };
    assert!(!preset_allowed(&client, PresetId::Full));
    assert!(preset_allowed(&client, PresetId::AskAll));
    client.max_surface = Surface::Read;
    assert!(!preset_allowed(&client, PresetId::EditAuto));
    assert!(preset_allowed(&client, PresetId::ReadOnly));
    client.max_surface = Surface::Full;
    assert!(!preset_allowed(&client, PresetId::Full));
    client.allow_full = true;
    assert!(preset_allowed(&client, PresetId::Full));
}

#[test]
fn flat_alias_preset_respects_client_cap() {
    let mut config = ConfigV2::default();
    let alias = Alias {
        surface: Surface::Read,
        approval: ApprovalMode::Client,
        approval_preset: Some(PresetId::Full),
        ..Default::default()
    };
    assert_eq!(alias_policy(&alias), ApprovalPolicy::preset(PresetId::Full));
    config.aliases.insert("agent".into(), alias);
    let mut client = ClientPolicy {
        aliases: vec!["agent".into()],
        places: vec![Placement::Local],
        max_surface: Surface::Full,
        ..Default::default()
    };
    assert!(matches!(
        authorize_alias(&client, "agent", &config),
        Err(DomainError::PermissionDenied(_))
    ));
    client.allow_full = true;
    assert!(authorize_alias(&client, "agent", &config).is_ok());
}

#[test]
fn child_full_validation_rejects_full_surface_with_read_only_preset() {
    let mut config = ConfigV2::from_yaml_str(
        "version: 2\nconnections:\n  account: {driver: claude, auth: {kind: subscription}, on: 'child:win'}\naliases:\n  agent: {connection: account, model: sonnet, place: 'child:win'}\nclients:\n  app: {aliases: [agent], places: ['child:win'], max_surface: full}\n"
    ).unwrap();
    let alias = config.aliases.get_mut("agent").unwrap();
    alias.approval_preset = Some(PresetId::Full);
    assert_eq!(
        config.validate().unwrap_err().to_string(),
        "validation: child full surface requires client allow_full"
    );
    let alias = config.aliases.get_mut("agent").unwrap();
    alias.surface = Surface::Full;
    alias.approval_preset = Some(PresetId::ReadOnly);
    assert_eq!(
        config.validate().unwrap_err().to_string(),
        "validation: child full surface requires client allow_full"
    );
    config.clients.get_mut("app").unwrap().allow_full = true;
    assert!(config.validate().is_ok());
}

#[test]
fn effort_table_matches_spec() {
    for (driver, steps) in [
        (
            Driver::Claude,
            &["low", "medium", "high", "xhigh", "max"][..],
        ),
        (
            Driver::Codex,
            &["none", "minimal", "low", "medium", "high", "xhigh"][..],
        ),
        (
            Driver::Openai,
            &["none", "minimal", "low", "medium", "high"][..],
        ),
        (Driver::Acp, &[][..]),
    ] {
        assert_eq!(effort_steps(driver), steps);
    }
}

#[test]
fn preset_yaml_is_optional_and_kebab_case() {
    let alias: Alias = serde_yaml_ng::from_str("approval_preset: edit-auto-ask").unwrap();
    assert_eq!(alias.approval_preset, Some(PresetId::EditAutoAsk));
    assert!(
        serde_yaml_ng::to_string(&alias)
            .unwrap()
            .contains("approval_preset: edit-auto-ask")
    );
    assert!(
        !serde_yaml_ng::to_string(&Alias::default())
            .unwrap()
            .contains("approval_preset")
    );
    assert!(serde_yaml_ng::from_str::<Alias>("approval_preset: unknown").is_err());
}

#[test]
fn authorize_alias_rejects_full_surface_with_read_only_preset() {
    let config = ConfigV2::from_yaml_str(
        "version: 2\nconnections:\n  account: {driver: claude, auth: {kind: subscription}}\naliases:\n  agent: {connection: account, model: sonnet, surface: full, approval_preset: read-only}\nclients:\n  app: {aliases: [agent], places: [local], max_surface: read}\n"
    ).unwrap();
    assert!(matches!(
        authorize_alias(&config.clients["app"], "agent", &config),
        Err(DomainError::PermissionDenied(_))
    ));
}

#[test]
fn alias_policy_uses_legacy_fields_without_preset() {
    let alias = Alias {
        surface: Surface::Write,
        approval: ApprovalMode::Client,
        approval_preset: None,
        ..Default::default()
    };
    let policy = alias_policy(&alias);
    assert_eq!(policy.ceiling, Surface::Write);
    assert_eq!(CLASSES.map(|class| policy.rule(class)), [Rule::Ask; 4]);
}

#[test]
fn approval_enum_order_and_wire_values() {
    assert!(Rule::Allow < Rule::Ask && Rule::Ask < Rule::Deny);
    for (class, name) in CLASSES
        .into_iter()
        .zip(["read", "edit", "execute", "other"])
    {
        assert_eq!(serde_json::to_value(class).unwrap(), name);
        assert_eq!(
            serde_json::from_value::<ToolClass>(name.into()).unwrap(),
            class
        );
    }
    for (rule, name) in [
        (Rule::Allow, "allow"),
        (Rule::Ask, "ask"),
        (Rule::Deny, "deny"),
    ] {
        assert_eq!(serde_json::to_value(rule).unwrap(), name);
        assert_eq!(serde_json::from_value::<Rule>(name.into()).unwrap(), rule);
    }
    for (id, name) in [
        (PresetId::ReadOnly, "read-only"),
        (PresetId::EditAuto, "edit-auto"),
        (PresetId::EditAutoAsk, "edit-auto-ask"),
        (PresetId::AskAll, "ask-all"),
        (PresetId::Full, "full"),
    ] {
        assert_eq!(serde_json::to_value(id).unwrap(), name);
        assert_eq!(serde_json::from_value::<PresetId>(name.into()).unwrap(), id);
    }
}
