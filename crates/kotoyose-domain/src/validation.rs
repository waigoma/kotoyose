use crate::{
    approval::alias_ceiling,
    config::valid_slug,
    policy::{normalize_path, validate_placement},
    resolve::{effective_preset, is_combo_name, provider_key},
    *,
};
use std::collections::BTreeSet;

/// 非同期委譲の設定値が許容範囲に収まることを確かめる。
fn validate_background(background: &BackgroundSettings) -> Result<(), DomainError> {
    if background.auto_wake > 200 {
        return Err(invalid("background.auto_wake: must be between 0 and 200"));
    }
    if !(1..=1440).contains(&background.timeout_minutes) {
        return Err(invalid(
            "background.timeout_minutes: must be between 1 and 1440",
        ));
    }
    Ok(())
}

fn invalid(message: &str) -> DomainError {
    DomainError::Validation(message.into())
}
pub(crate) fn warnings(config: &ConfigV2) -> Vec<String> {
    let isolated_connections: BTreeSet<_> = config
        .aliases
        .values()
        .filter(|alias| alias.place == Placement::Isolated)
        .map(|alias| alias.connection.as_str())
        .collect();
    config
        .connections
        .iter()
        .filter(|(name, connection)| {
            matches!(connection.driver, Driver::Claude | Driver::Codex | Driver::Acp)
                && matches!(connection.auth, AuthConfig::Subscription { config_dir: None, home: None })
                && (connection.on == Placement::Isolated || isolated_connections.contains(name.as_str()))
                && !has_setup_token(config, name, connection)
        })
        .map(|(name, _)| format!("connection '{name}' runs isolated with subscription auth but has no config_dir; log in with the official CLI into a Kotoyose-only config_dir (see the usage guide)"))
        .collect()
}

/// Claude の setup-token が保存済みなら、config_dir がなくても隔離実行できる (execution_secrets と同じ参照)。
fn has_setup_token(config: &ConfigV2, name: &str, connection: &Connection) -> bool {
    connection.driver == Driver::Claude
        && provider_key(connection) == "claude"
        && config
            .settings
            .get("migration_v1_subscription_secrets")
            .and_then(|entries| entries.get(name))
            .is_some_and(|entry| entry.as_str().is_some())
}

pub(crate) fn validate(config: &ConfigV2) -> Result<(), DomainError> {
    if config.version != 2 {
        return Err(invalid("version must be 2"));
    }
    let names = config
        .connections
        .keys()
        .chain(config.aliases.keys())
        .chain(config.pools.keys())
        .chain(config.clients.keys())
        .chain(config.mcps.keys())
        .chain(config.prompts.keys())
        .chain(config.skills.keys());
    if names.into_iter().any(|name| !valid_slug(name)) {
        return Err(invalid("names must be non-empty slugs without traversal"));
    }
    for connection in config.connections.values() {
        validate_placement(&connection.on)?;
        if let AuthConfig::LocalLlm { base_url } = &connection.auth
            && base_url.trim().is_empty()
        {
            return Err(invalid("local_llm requires base_url"));
        }
    }
    for (name, alias) in &config.aliases {
        if config.pools.contains_key(name) {
            return Err(invalid("alias and pool names must be distinct"));
        }
        // combo を指す compose alias は実行時に候補ごとに展開する (接続などの flat 項目を持たない)。
        // 場所とツールセットは alias 自身のものなので、子の場所の全許可だけここで確かめる。
        if alias.connection.is_empty()
            && let Some(compose) = alias
                .compose
                .as_ref()
                .filter(|compose| is_combo_name(&compose.model))
        {
            if let Some(place) = config.places.get(&compose.place)
                && matches!(place.placement(), Placement::Child(_))
            {
                let preset = effective_preset(
                    compose.approval,
                    compose
                        .toolset
                        .as_ref()
                        .and_then(|name| config.toolsets.get(name))
                        .and_then(|toolset| toolset.approval),
                );
                let ceiling = approval::ApprovalPolicy::preset(preset).ceiling;
                for client in config
                    .clients
                    .values()
                    .filter(|c| crate::policy::client_grants_alias(c, name))
                {
                    if ceiling == Surface::Full && !client.allow_full {
                        return Err(invalid("child full surface requires client allow_full"));
                    }
                }
            }
            validate_tool_references(
                config,
                &alias.mcps,
                &alias.prompts,
                &alias.skills,
                &alias.delegates,
            )?;
            continue;
        }
        let connection = config
            .connections
            .get(&alias.connection)
            .ok_or_else(|| invalid("alias connection does not exist"))?;
        validate_placement(&alias.place)?;
        if alias.model.trim().is_empty() {
            return Err(invalid("alias model cannot be empty"));
        }
        if matches!(connection.on, Placement::Child(_)) && connection.on != alias.place {
            return Err(invalid(
                "child connection requires matching alias placement",
            ));
        }
        if let Placement::Child(_) = alias.place {
            if connection.on != alias.place {
                return Err(invalid("child placement mismatch"));
            }
            for client in config
                .clients
                .values()
                .filter(|c| crate::policy::client_grants_alias(c, name))
            {
                if alias_ceiling(alias) == Surface::Full && !client.allow_full {
                    return Err(invalid("child full surface requires client allow_full"));
                }
            }
        }
        if alias.allow_cwd_override && alias.cwd_allowed_roots.is_empty() {
            return Err(invalid("cwd override requires allowed roots"));
        }
        for path in alias.cwd.iter().chain(&alias.cwd_allowed_roots) {
            normalize_path(path)?;
        }
        if alias.timeout_seconds == Some(0) {
            return Err(invalid("timeout must be positive"));
        }
        validate_tool_references(
            config,
            &alias.mcps,
            &alias.prompts,
            &alias.skills,
            &alias.delegates,
        )?;
    }
    for pool in config.pools.values() {
        if pool.candidates.is_empty() {
            return Err(invalid("combo candidates cannot be empty"));
        }
    }
    let mut visiting = BTreeSet::new();
    let mut visited = BTreeSet::new();
    for name in config.aliases.keys() {
        visit(name, config, &mut visiting, &mut visited)?;
    }
    for client in config.clients.values() {
        for place in &client.places {
            validate_placement(place)?;
        }
        for name in &client.aliases {
            if config.pools.contains_key(name) && !config.aliases.contains_key(name) {
                return Err(invalid(
                    "a client cannot list a combo; grant an alias that uses it",
                ));
            }
            if name != "*" && !config.aliases.contains_key(name) {
                return Err(invalid("unknown client alias"));
            }
        }
        for root in &client.workspace_roots {
            normalize_path(root)?;
        }
        if client
            .scopes
            .iter()
            .any(|s| !matches!(s.as_str(), "sessions:export" | "sessions:continue"))
        {
            return Err(invalid("unknown client scope"));
        }
    }
    for mcp in config.mcps.values() {
        let value = match mcp {
            McpServer::Stdio { command, .. } => command,
            McpServer::Http { url, .. } | McpServer::Sse { url, .. } => url,
        };
        if value.trim().is_empty() {
            return Err(invalid("MCP command or URL is empty"));
        }
    }
    // path 省略は管理型。指定する場合は空文字を許可しない。
    let empty = |path: &Option<String>| path.as_deref().is_some_and(|p| p.trim().is_empty());
    if config.prompts.values().any(|p| empty(&p.path))
        || config.skills.values().any(|s| empty(&s.path))
    {
        return Err(invalid("resource path is empty"));
    }
    Ok(())
}
fn visit<'a>(
    name: &'a str,
    config: &'a ConfigV2,
    visiting: &mut BTreeSet<&'a str>,
    visited: &mut BTreeSet<&'a str>,
) -> Result<(), DomainError> {
    if visited.contains(name) {
        return Ok(());
    }
    if !visiting.insert(name) {
        return Err(invalid("cycle in delegation"));
    }
    if let Some(edges) = config.aliases.get(name).map(|a| &a.delegates) {
        for edge in edges {
            visit(edge, config, visiting, visited)?;
        }
    }
    visiting.remove(name);
    visited.insert(name);
    Ok(())
}

fn validate_tool_references(
    config: &ConfigV2,
    mcps: &[String],
    prompts: &[String],
    skills: &[String],
    delegates: &[String],
) -> Result<(), DomainError> {
    for reference in mcps {
        if !config.mcps.contains_key(reference) {
            return Err(invalid("unknown MCP reference"));
        }
    }
    for reference in prompts {
        if !config.prompts.contains_key(reference) {
            return Err(invalid("unknown prompt reference"));
        }
    }
    for reference in skills {
        if !config.skills.contains_key(reference) {
            return Err(invalid("unknown skill reference"));
        }
    }
    for reference in delegates {
        if !config.aliases.contains_key(reference) {
            return Err(invalid("unknown delegate"));
        }
    }
    Ok(())
}

pub(crate) fn validate_components(config: &ConfigV2) -> Result<(), DomainError> {
    use crate::{
        delegation::RESERVED_MCP,
        resolve::{ADHOC_PREFIX, model_driver_for},
    };

    if config.mcps.contains_key(RESERVED_MCP) {
        return Err(invalid(&format!("{RESERVED_MCP:?} is a reserved MCP name")));
    }
    for frame in config
        .aliases
        .values()
        .filter_map(|alias| alias.team.as_ref())
        .chain(
            config
                .toolsets
                .values()
                .filter_map(|toolset| toolset.team.as_ref()),
        )
    {
        validate_team_frame(config, frame)?;
    }
    for background in config
        .aliases
        .values()
        .filter_map(|alias| alias.background.as_ref())
        .chain(
            config
                .toolsets
                .values()
                .filter_map(|toolset| toolset.background.as_ref()),
        )
    {
        validate_background(background)?;
    }

    if config
        .toolsets
        .keys()
        .chain(config.places.keys())
        .any(|name| !valid_slug(name))
    {
        return Err(invalid("component names must be slugs"));
    }
    if config
        .aliases
        .keys()
        .chain(config.pools.keys())
        .any(|name| name.starts_with(ADHOC_PREFIX) || name.starts_with("adhoc."))
    {
        return Err(invalid("adhoc alias prefix is reserved"));
    }
    let mut seen_models = BTreeSet::new();
    for (key, over) in &config.models {
        let model = ModelRef::parse(key)?;
        if !seen_models.insert(model.canonical()) {
            return Err(invalid(&format!(
                "models.{key:?}: duplicates another key for the same model (provider aliases are the same provider)"
            )));
        }
        if over.context_window == Some(0) {
            return Err(invalid("model context_window must be positive"));
        }
        if over.price.is_some_and(|price| !price.is_valid()) {
            return Err(invalid("model price must be finite and not negative"));
        }
        if over
            .connections
            .iter()
            .any(|name| !config.connections.contains_key(name))
        {
            return Err(invalid("unknown model connection reference"));
        }
        if over.connections.iter().any(|name| {
            config.connections.get(name).is_some_and(|connection| {
                resolve::provider_key(connection) != model.canonical().provider
            })
        }) {
            return Err(invalid(&format!(
                "models.{key:?}: connections must serve the model's provider"
            )));
        }
        let driver = model_driver_for(config, &model, Some(over));
        if !over.connections.is_empty() && driver.is_none() {
            return Err(invalid("model connections must share one driver"));
        }
        if over.effort.is_none() && over.efforts.is_empty() {
            continue;
        }
        let provider = model.canonical().provider;
        if !over.efforts.is_empty()
            && over
                .effort
                .as_ref()
                .is_some_and(|effort| !over.efforts.contains(effort))
        {
            return Err(invalid(&format!(
                "models.{key:?}: effort must be one of its efforts"
            )));
        }
        let driver = driver.ok_or_else(|| {
            if config
                .connections
                .values()
                .any(|connection| resolve::provider_key(connection) == provider)
            {
                invalid(&format!(
                    "models.{key:?}: effort requires connections of provider {provider:?} to share one driver"
                ))
            } else {
                invalid(&format!(
                    "models.{key:?}: effort needs a connection for provider {provider:?}"
                ))
            }
        })?;
        let steps = approval::effort_steps(driver);
        // 段階を持たない driver (ACP) は agent が段階を報告するので、ここでは絞らない。
        // 報告された段階で検査すると、agent 側が段階を変えたときに既存の設定が読めなくなる。
        if !steps.is_empty()
            && over
                .effort
                .iter()
                .chain(&over.efforts)
                .any(|effort| !steps.contains(&effort.as_str()))
        {
            return Err(invalid("model effort must be in driver steps"));
        }
    }
    for alias in config.aliases.values() {
        if let Some(compose) = &alias.compose {
            validate_model_member(config, &compose.model).map_err(|_| {
                invalid("compose model must be a provider/model reference or a combo")
            })?;
            if is_combo_name(&compose.model) {
                // 候補ごとの展開は実行時なので、alias 自身の場所とツールセットはここで確かめる。
                if !config.places.contains_key(&compose.place) {
                    return Err(invalid("unknown place reference"));
                }
                if compose
                    .toolset
                    .as_ref()
                    .is_some_and(|name| !config.toolsets.contains_key(name))
                {
                    return Err(invalid("unknown toolset reference"));
                }
            }
        }
    }
    for (name, pool) in &config.pools {
        for candidate in &pool.candidates {
            validate_combo_candidate(config, candidate)
                .map_err(|reason| invalid(&format!("combo {name:?}: {reason}")))?;
        }
    }
    for toolset in config.toolsets.values() {
        validate_tool_references(
            config,
            &toolset.mcps,
            &toolset.prompts,
            &toolset.skills,
            &toolset.delegates,
        )?;
    }
    for place in config.places.values() {
        validate_placement(&place.placement())?;
        if matches!(place.on, Machine::Child(_)) && place.isolation == Isolation::Isolated {
            return Err(invalid("child place cannot be isolated"));
        }
        for path in place.cwd.iter().chain(&place.roots) {
            normalize_path(path)?;
        }
        if let Some(cwd) = &place.cwd
            && !place.roots.is_empty()
            && !place
                .roots
                .iter()
                .any(|root| matches!(policy::path_within(cwd, root), Ok(true)))
        {
            return Err(invalid("place cwd outside roots"));
        }
    }
    Ok(())
}

/// Combo の候補は、既知のモデル参照で、effort はそのモデルが持つ段階であること。
/// 既知の判定: API の一覧は設定だけでは分からないため使わず、同梱カタログ・`models:` に載る
/// (`available_models` を API なしで引く) か、その provider の接続が 1 つでもあれば既知とする。
/// これで API 由来のモデルを、一覧の取得前でも combo に書ける。入れ子 (combo 名) は参照として読めず弾く。
fn validate_combo_candidate(config: &ConfigV2, candidate: &ComboCandidate) -> Result<(), String> {
    let model = ModelRef::parse(&candidate.model)
        .map_err(|_| format!("{:?} is not a provider/model reference", candidate.model))?;
    let known = models::available_models(config, &Default::default())
        .iter()
        .any(|available| available.model_ref == model.canonical().to_string())
        || config
            .connections
            .values()
            .any(|connection| resolve::provider_key(connection) == model.canonical().provider);
    if !known {
        return Err(format!("unknown model {:?}", candidate.model));
    }
    if let Some(effort) = &candidate.effort
        && !resolve::config_offers_effort(config, &candidate.model, effort)
    {
        return Err(format!(
            "model {:?} does not offer effort {effort:?}",
            candidate.model
        ));
    }
    Ok(())
}

/// `<provider>/<model>` として読めるか、既存の combo 名であること。
fn validate_model_member(config: &ConfigV2, name: &str) -> Result<(), DomainError> {
    if is_combo_name(name) {
        if config.pools.contains_key(name) {
            Ok(())
        } else {
            Err(invalid("unknown combo"))
        }
    } else {
        ModelRef::parse(name).map(|_| ())
    }
}

fn validate_team_frame(config: &ConfigV2, frame: &TeamFrame) -> Result<(), DomainError> {
    fn check<T>(
        names: &[String],
        definitions: &std::collections::BTreeMap<String, T>,
        field: &str,
        kind: &str,
    ) -> Result<(), DomainError> {
        for name in names {
            if name == "*" || !definitions.contains_key(name) {
                return Err(invalid(&format!("team.{field}: unknown {kind} {name:?}")));
            }
        }
        Ok(())
    }

    for name in &frame.models {
        if validate_model_member(config, name).is_err() {
            return Err(invalid(&format!("team.models: unknown model {name:?}")));
        }
    }
    check(&frame.toolsets, &config.toolsets, "toolsets", "toolset")?;
    check(&frame.places, &config.places, "places", "place")
}

#[cfg(test)]
mod warning_tests {
    use super::*;

    #[test]
    fn warns_once_per_isolated_cli_subscription_without_a_directory() {
        let config: ConfigV2 = serde_yaml_ng::from_str(
            r#"
version: 2
connections:
  via-alias: {driver: acp, auth: {kind: subscription}}
  direct: {driver: codex, on: isolated, auth: {kind: subscription}}
  with-home: {driver: codex, on: isolated, auth: {kind: subscription, home: ~/codex}}
  with-dir: {driver: claude, on: isolated, auth: {kind: subscription, config_dir: ~/claude}}
  local: {driver: claude, auth: {kind: subscription}}
  child: {driver: acp, on: "child:win", auth: {kind: subscription}}
  key: {driver: claude, on: isolated, auth: {kind: api_key, env: API_KEY}}
  openai: {driver: openai, on: isolated, auth: {kind: subscription}}
aliases:
  first: {connection: via-alias, model: example, place: isolated}
  second: {connection: via-alias, model: example, place: isolated}
"#,
        )
        .unwrap();
        assert_eq!(
            config.warnings(),
            ["direct", "via-alias"].map(|name| format!(
                "connection '{name}' runs isolated with subscription auth but has no config_dir; log in with the official CLI into a Kotoyose-only config_dir (see the usage guide)"
            ))
        );
    }

    fn warning_for(name: &str) -> String {
        format!(
            "connection '{name}' runs isolated with subscription auth but has no config_dir; log in with the official CLI into a Kotoyose-only config_dir (see the usage guide)"
        )
    }

    #[test]
    fn claude_setup_token_connection_does_not_warn() {
        let config: ConfigV2 = serde_yaml_ng::from_str(
            r#"
version: 2
connections:
  setup: {driver: claude, on: isolated, auth: {kind: subscription}}
settings:
  migration_v1_subscription_secrets:
    setup: "env:CLAUDE_SETUP_TOKEN"
"#,
        )
        .unwrap();
        assert!(config.warnings().is_empty());
    }

    #[test]
    fn non_claude_driver_with_claude_provider_still_warns() {
        let config: ConfigV2 = serde_yaml_ng::from_str(
            r#"
version: 2
connections:
  relay: {driver: acp, provider: claude, on: isolated, auth: {kind: subscription}}
settings:
  migration_v1_subscription_secrets:
    relay: "secret:claude-token"
"#,
        )
        .unwrap();
        assert_eq!(config.warnings(), [warning_for("relay")]);
    }

    #[test]
    fn claude_without_setup_token_entry_still_warns() {
        let config: ConfigV2 = serde_yaml_ng::from_str(
            r#"
version: 2
connections:
  bare: {driver: claude, on: isolated, auth: {kind: subscription}}
  other: {driver: claude, on: isolated, auth: {kind: subscription}}
settings:
  migration_v1_subscription_secrets:
    other: "secret:claude-token"
"#,
        )
        .unwrap();
        assert_eq!(config.warnings(), [warning_for("bare")]);
    }

    #[test]
    fn codex_with_setup_token_entry_still_warns() {
        let config: ConfigV2 = serde_yaml_ng::from_str(
            r#"
version: 2
connections:
  codex-cli: {driver: codex, on: isolated, auth: {kind: subscription}}
settings:
  migration_v1_subscription_secrets:
    codex-cli: "env:CODEX_TOKEN"
"#,
        )
        .unwrap();
        assert_eq!(config.warnings(), [warning_for("codex-cli")]);
    }
}
