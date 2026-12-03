use crate::{
    approval::alias_ceiling,
    config::valid_slug,
    policy::{normalize_path, validate_placement},
    *,
};
use std::collections::BTreeSet;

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
        })
        .map(|(name, _)| format!("connection '{name}' runs isolated with subscription auth but has no config_dir; log in with the official CLI into a Kotoyose-only config_dir (see the usage guide)"))
        .collect()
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
                .filter(|c| crate::policy::client_grants_alias(c, name, config))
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
            return Err(invalid("pool candidates cannot be empty"));
        }
        for candidate in &pool.candidates {
            if !config.aliases.contains_key(candidate) && !config.pools.contains_key(candidate) {
                return Err(invalid("unknown pool candidate"));
            }
        }
    }
    let mut visiting = BTreeSet::new();
    let mut visited = BTreeSet::new();
    for name in config.aliases.keys().chain(config.pools.keys()) {
        visit(name, config, &mut visiting, &mut visited)?;
    }
    for client in config.clients.values() {
        for place in &client.places {
            validate_placement(place)?;
        }
        for name in &client.aliases {
            if name != "*" && !config.aliases.contains_key(name) && !config.pools.contains_key(name)
            {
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
        return Err(invalid("cycle in pools or delegation"));
    }
    let edges = config
        .pools
        .get(name)
        .map(|p| &p.candidates)
        .or_else(|| config.aliases.get(name).map(|a| &a.delegates));
    if let Some(edges) = edges {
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
        if !config.aliases.contains_key(reference) && !config.pools.contains_key(reference) {
            return Err(invalid("unknown delegate"));
        }
    }
    Ok(())
}

pub(crate) fn validate_components(config: &ConfigV2) -> Result<(), DomainError> {
    use crate::{
        delegation::RESERVED_MCP,
        resolve::{ADHOC_PREFIX, engine_driver},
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

    if config
        .engines
        .keys()
        .chain(config.toolsets.keys())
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
    for (name, engine) in &config.engines {
        if engine.model.trim().is_empty() || engine.provider.trim().is_empty() {
            return Err(invalid("engine model and provider cannot be empty"));
        }
        if engine.context_window == Some(0) {
            return Err(invalid("engine context_window must be positive"));
        }
        if engine
            .connections
            .iter()
            .any(|name| !config.connections.contains_key(name))
        {
            return Err(invalid("unknown engine connection reference"));
        }
        let driver = engine_driver(config, name);
        if !engine.connections.is_empty() && driver.is_none() {
            return Err(invalid("engine connections must share one driver"));
        }
        if engine.effort.is_none() && engine.efforts.is_empty() {
            continue;
        }
        let driver = driver
            .ok_or_else(|| invalid("engine effort requires connections with a shared driver"))?;
        let steps = approval::effort_steps(driver);
        if engine
            .effort
            .iter()
            .chain(&engine.efforts)
            .any(|effort| !steps.contains(&effort.as_str()))
        {
            return Err(invalid("engine effort must be in driver steps"));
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

    check(&frame.engines, &config.engines, "engines", "engine")?;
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
}
