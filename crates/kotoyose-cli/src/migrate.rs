use anyhow::{Result, bail};
use kotoyose_domain::*;
use serde_yaml_ng::{Mapping, Value};

/// 設定の秘密値は保持するが、Debug と診断には公開しない。
pub struct MigrationReport {
    pub config: ConfigV2,
    pub warnings: Vec<String>,
}
impl std::fmt::Debug for MigrationReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MigrationReport")
            .field("config", &"<redacted>")
            .field("warnings", &self.warnings)
            .finish()
    }
}
fn get<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&Value::Null)
}
fn string(value: &Value, key: &str) -> Option<String> {
    get(value, key).as_str().map(str::to_owned)
}
fn text<'a>(value: &'a Value, key: &str, default: &'a str) -> &'a str {
    get(value, key).as_str().unwrap_or(default)
}
fn entries(value: &Value) -> Result<Vec<(&str, &Value)>> {
    if value.is_null() {
        return Ok(vec![]);
    }
    value
        .as_mapping()
        .ok_or_else(|| anyhow::anyhow!("expected mapping"))?
        .iter()
        .map(|(k, v)| {
            k.as_str()
                .map(|k| (k, v))
                .ok_or_else(|| anyhow::anyhow!("expected string key"))
        })
        .collect()
}
fn strings(value: &Value) -> Result<Vec<String>> {
    if value.is_null() {
        return Ok(vec![]);
    }
    value
        .as_sequence()
        .ok_or_else(|| anyhow::anyhow!("expected string list"))?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| anyhow::anyhow!("expected string list item"))
        })
        .collect()
}
fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_yaml_ng::from_value(value)
        .map_err(|_| anyhow::anyhow!("invalid legacy field schema (values redacted)"))
}
fn place(value: &str) -> Result<Placement> {
    parse(Value::String(
        match value {
            "host" => "local",
            "jail" => "isolated",
            other => other,
        }
        .into(),
    ))
}
fn driver(value: &str, subscription: bool, warnings: &mut Vec<String>) -> Result<Option<Driver>> {
    Ok(Some(match value {
        "claude.agent-sdk" => Driver::Claude,
        "codex.app-server" => Driver::Codex,
        "cli.acp" => Driver::Acp,
        "openai.chat" => Driver::Openai,
        "cursor.sdk" | "cli.print" => {
            if !subscription {
                warnings.push("Skipped unsupported legacy cursor.sdk/cli.print non-subscription connection and its aliases".into());
                return Ok(None);
            }
            warnings.push("Legacy cursor.sdk/cli.print subscription mapped to ACP; verify provider CLI compatibility".into());
            Driver::Acp
        }
        _ => bail!("unsupported legacy driver (value redacted)"),
    }))
}
fn provider_driver(provider: &str) -> Result<&'static str> {
    match provider {
        "claude" => Ok("claude.agent-sdk"),
        "codex" => Ok("codex.app-server"),
        "cursor" => Ok("cursor.sdk"),
        "antigravity" | "agy" | "grok" => Ok("cli.print"),
        "openai" | "openai_compat" => Ok("openai.chat"),
        _ => bail!("unsupported legacy provider (value redacted)"),
    }
}
fn connection(value: &Value, driver: Driver) -> Result<Connection> {
    let kind = text(value, "kind", "subscription");
    let auth = match kind {
        "subscription" => AuthConfig::Subscription {
            config_dir: string(value, "config_dir"),
            home: string(value, "home"),
        },
        "api_key" | "endpoint" => {
            let mut secret = string(value, "secret");
            let mut env: Option<String> = parse(get(value, "env").clone())?;
            // v1 の env: 参照を、v2 の明示的な環境変数参照へ変換する。
            if let Some(reference) = secret.as_deref().and_then(|s| s.strip_prefix("env:")) {
                if reference.is_empty() || env.as_deref().is_some_and(|name| name != reference) {
                    bail!("invalid or conflicting environment secret reference");
                }
                env = Some(reference.into());
                secret = None;
            }
            AuthConfig::ApiKey {
                secret,
                env,
                base_url: string(value, "base_url").or_else(|| string(value, "endpoint")),
            }
        }
        "local_llm" => AuthConfig::LocalLlm {
            base_url: string(value, "base_url")
                .or_else(|| string(value, "local_llm"))
                .ok_or_else(|| anyhow::anyhow!("local_llm URL missing"))?,
        },
        _ => bail!("unsupported legacy authentication kind (value redacted)"),
    };
    let data_policy = match text(
        value,
        "data_policy",
        if kind == "subscription" {
            "no_training"
        } else {
            "unknown"
        },
    ) {
        "no_training" => DataPolicy::NoTraining,
        "trains" | "training_allowed" => DataPolicy::TrainingAllowed,
        "unknown" => DataPolicy::Unknown,
        _ => bail!("invalid data policy (value redacted)"),
    };
    Ok(Connection {
        driver,
        auth,
        on: place(text(value, "on", "local"))?,
        provider: string(value, "profile").or_else(|| string(value, "provider")),
        data_policy,
        show_quota: get(value, "show_quota").as_bool().unwrap_or(true),
    })
}

/// v1 YAML を純粋に変換・検証する。ファイルや環境変数の読み取りは行わない。
/// 移行できない driver は警告し、構文・参照の不整合は値を伏せて失敗させる。
pub fn migrate_v1_yaml(yaml_str: &str) -> Result<MigrationReport> {
    let mut source: Value = serde_yaml_ng::from_str(yaml_str)
        .map_err(|_| anyhow::anyhow!("invalid legacy YAML (values redacted)"))?;
    if !source.is_mapping() {
        bail!("legacy configuration must be a mapping");
    }
    if !get(&source, "version").is_null() && get(&source, "version").as_u64() != Some(1) {
        bail!("expected v1 configuration");
    }
    normalize_timeouts(&mut source)?;
    crate::legacy::validate_shapes(&source)?;
    let mut report = MigrationReport {
        config: ConfigV2::default(),
        warnings: vec![],
    };
    let config = &mut report.config;
    let connections = get(&source, "connections");
    let routes = get(&source, "routes");
    // Route ごとの driver 差分は別 connection に分離し、元の認証設定を複製する。
    let mut route_connections = std::collections::BTreeMap::new();
    let mut skipped_routes = std::collections::BTreeSet::new();
    let mut skipped_aliases = std::collections::BTreeSet::new();
    for (name, route) in entries(routes)? {
        let conn_name = string(route, "connection")
            .ok_or_else(|| anyhow::anyhow!("route connection missing"))?;
        let conn = get(connections, &conn_name);
        if conn.is_null() {
            bail!("route refers to missing connection");
        }
        let Some(drv) = driver(
            text(route, "driver", ""),
            text(conn, "kind", "subscription") == "subscription",
            &mut report.warnings,
        )?
        else {
            skipped_routes.insert(name);
            continue;
        };
        let mut migrated = connection(conn, drv)?;
        if let Some(profile) = string(route, "profile") {
            migrated.provider = Some(profile);
        }
        let mut target = conn_name.clone();
        if let Some(existing) = config.connections.get(&target)
            && existing != &migrated
        {
            target = format!("{conn_name}-{name}");
            if !get(connections, &target).is_null() {
                bail!("generated connection name collision");
            }
        }
        if config
            .connections
            .get(&target)
            .is_some_and(|c| c != &migrated)
        {
            bail!("generated connection name collision");
        }
        config.connections.insert(target.clone(), migrated);
        route_connections.insert(name, target);
    }
    for (name, conn) in entries(connections)? {
        if config.connections.contains_key(name) {
            continue;
        }
        let drv_name = match string(conn, "driver") {
            Some(driver) => driver,
            None => provider_driver(text(conn, "provider", "claude"))?.into(),
        };
        if let Some(drv) = driver(
            &drv_name,
            text(conn, "kind", "subscription") == "subscription",
            &mut report.warnings,
        )? {
            config
                .connections
                .insert(name.into(), connection(conn, drv)?);
        }
    }
    for (name, model) in entries(get(&source, "models"))? {
        if !get(model, "candidates").is_null() {
            config.pools.insert(
                name.into(),
                Pool {
                    candidates: strings(get(model, "candidates"))?,
                    description: string(model, "description"),
                    cooldown_seconds: None,
                },
            );
            if !get(model, "policy").is_null() || !get(model, "requires").is_null() {
                report
                    .warnings
                    .push("Legacy pool policy/requires need runtime review in v2".into());
            }
            continue;
        }
        let route_name = string(model, "route");
        if route_name
            .as_deref()
            .is_some_and(|r| skipped_routes.contains(r))
        {
            skipped_aliases.insert(name.to_owned());
            continue;
        }
        let (conn_name, model_id) = if let Some(route_name) = &route_name {
            let route = get(routes, route_name);
            let conn = route_connections
                .get(route_name.as_str())
                .ok_or_else(|| anyhow::anyhow!("model refers to missing route"))?;
            (
                conn.clone(),
                string(model, "model")
                    .or_else(|| string(route, "model"))
                    .ok_or_else(|| anyhow::anyhow!("model identifier missing"))?,
            )
        } else {
            let provider = text(model, "provider", "claude");
            let matching = entries(connections)?
                .into_iter()
                .find(|(_, c)| text(c, "provider", "") == provider);
            let (conn_name, conn) = if let Some((n, c)) = matching {
                (n.to_owned(), c.clone())
            } else {
                let mut c = Mapping::new();
                c.insert("provider".into(), provider.into());
                c.insert("kind".into(), "subscription".into());
                (format!("legacy-{provider}"), Value::Mapping(c))
            };
            let Some(drv) = driver(
                provider_driver(provider)?,
                text(&conn, "kind", "subscription") == "subscription",
                &mut report.warnings,
            )?
            else {
                skipped_aliases.insert(name.to_owned());
                continue;
            };
            let migrated = connection(&conn, drv)?;
            let mut target = conn_name;
            if config
                .connections
                .get(&target)
                .is_some_and(|c| c != &migrated)
            {
                target = format!("{target}-{name}");
                if !get(connections, &target).is_null() {
                    bail!("generated connection name collision");
                }
            }
            if config
                .connections
                .get(&target)
                .is_some_and(|c| c != &migrated)
            {
                bail!("generated connection name collision");
            }
            config.connections.insert(target.clone(), migrated);
            (
                target,
                string(model, "model")
                    .ok_or_else(|| anyhow::anyhow!("model identifier missing"))?,
            )
        };
        let agent = get(model, "agent");
        let allow = if get(model, "allow").is_null() {
            get(agent, "allow")
        } else {
            get(model, "allow")
        };
        let surface = if get(allow, "full").as_bool() == Some(true) {
            Surface::Full
        } else {
            parse(Value::String(
                text(
                    allow,
                    "workspace",
                    text(agent, "surface", text(model, "surface", "read")),
                )
                .into(),
            ))?
        };
        let default_place = match &config.connections[&conn_name].on {
            Placement::Child(c) => format!("child:{c}"),
            _ => "local".into(),
        };
        let legacy_place = text(agent, "place", text(model, "place", &default_place));
        // v1 の host は connection が置かれた子機自身を指す。v2 の配置名は子機名まで含める。
        let alias_place = if matches!(config.connections[&conn_name].on, Placement::Child(_))
            && matches!(legacy_place, "host" | "local")
        {
            config.connections[&conn_name].on.clone()
        } else {
            place(legacy_place)?
        };
        let mut mcp_refs = strings(get(model, "mcp_refs"))?;
        // v1 の組み込み委譲ツールは外部 MCP 定義ではない。v2 では delegates が参照を保持する。
        if mcp_refs.iter().any(|reference| reference == "kotoyose") {
            mcp_refs.retain(|reference| reference != "kotoyose");
            report.warnings.push("Legacy built-in delegation MCP omitted from external MCP references; delegates retained for v2 runtime review".into());
        }
        let mut alias = Alias {
            connection: conn_name,
            model: model_id,
            description: string(model, "description"),
            place: alias_place,
            surface,
            approval: parse(get(model, "approval").as_str().unwrap_or("auto").into())?,
            cwd: string(model, "cwd"),
            allow_cwd_override: get(model, "allow_cwd_override").as_bool().unwrap_or(false),
            cwd_allowed_roots: strings(get(model, "cwd_allowed_roots"))?,
            reasoning_effort: string(model, "reasoning_effort").or_else(|| string(model, "effort")),
            timeout_seconds: get(model, "timeout_seconds").as_u64(),
            fixed_conversation_key: string(model, "fixed_conversation_key"),
            mcps: mcp_refs,
            prompts: strings(get(model, "prompt_file_refs"))?,
            skills: strings(get(model, "skill_refs"))?,
            // v1 は SKILL.md の本文を注入していた。移行後も同じ挙動にするため inline を明示する。
            skills_mode: SkillsMode::Inline,
            delegates: strings(get(model, "delegates"))?,
            bare: get(model, "bare").as_bool().unwrap_or(false),
        };
        if !get(model, "deny").is_null()
            || !get(model, "tools").is_null()
            || !get(model, "permission_mode").is_null()
        {
            report.warnings.push("Legacy tools/deny/permission_mode have no exact v2 equivalent; review alias permissions before use".into());
        }
        for (mcp_name, server) in entries(get(model, "mcp_servers"))? {
            let generated = format!("inline-{name}-{mcp_name}");
            if config.mcps.contains_key(&generated)
                || !get(get(&source, "mcps"), &generated).is_null()
            {
                bail!("inline MCP name collision");
            }
            config.mcps.insert(generated.clone(), parse_mcp(server)?);
            alias.mcps.retain(|reference| reference != mcp_name);
            alias.mcps.push(generated);
        }
        if !get(model, "codex").is_null()
            || !get(model, "cursor").is_null()
            || !get(model, "antigravity").is_null()
            || !get(allow, "capabilities").is_null()
            || !get(allow, "egress").is_null()
        {
            report.warnings.push("Legacy provider options/capabilities/egress have no exact v2 equivalent; review runtime permissions before use".into());
        }
        config.aliases.insert(name.into(), alias);
    }
    for (name, pool) in entries(get(&source, "pools"))? {
        config.pools.insert(
            name.into(),
            Pool {
                candidates: strings(get(pool, "candidates"))?,
                description: string(pool, "description"),
                cooldown_seconds: get(pool, "cooldown_seconds").as_u64(),
            },
        );
    }
    for (name, client) in entries(get(&source, "clients"))? {
        let places = if get(client, "places").is_null() {
            vec!["isolated".into()]
        } else {
            strings(get(client, "places"))?
        }
        .into_iter()
        .map(|s| place(&s))
        .collect::<Result<_>>()?;
        config.clients.insert(
            name.into(),
            ClientPolicy {
                aliases: strings(if get(client, "aliases").is_null() {
                    get(client, "models")
                } else {
                    get(client, "aliases")
                })?,
                places,
                max_surface: parse(text(client, "max_surface", "read").into())?,
                allow_full: get(client, "allow_full").as_bool().unwrap_or(false),
                scopes: strings(get(client, "scopes"))?,
                workspace_roots: strings(get(client, "workspace_roots"))?,
            },
        );
    }
    for (name, mcp) in entries(get(&source, "mcps"))? {
        config.mcps.insert(
            name.into(),
            parse_mcp(if get(mcp, "server").is_null() {
                mcp
            } else {
                get(mcp, "server")
            })?,
        );
    }
    for (name, prompt) in entries(get(&source, "prompt_files"))? {
        config.prompts.insert(name.into(), parse(prompt.clone())?);
    }
    for (name, skill) in entries(get(&source, "skill_definitions"))? {
        let path = if let Some(path) = string(skill, "path") {
            path
        } else {
            let plugin =
                string(skill, "plugin").ok_or_else(|| anyhow::anyhow!("skill plugin missing"))?;
            let skill_name =
                string(skill, "skill").ok_or_else(|| anyhow::anyhow!("skill name missing"))?;
            if skill_name.contains(['/', '\\']) || skill_name.contains("..") {
                bail!("invalid skill name");
            }
            format!(
                "{}/skills/{skill_name}/SKILL.md",
                plugin.trim_end_matches('/')
            )
        };
        config.skills.insert(
            name.into(),
            SkillDef {
                path: Some(path),
                description: string(skill, "description"),
            },
        );
    }
    if !get(&source, "settings").is_null() {
        config.settings = parse(get(&source, "settings").clone())?;
    }
    // Subscription の token 等、v2 auth に未定義の設定も失わず保管する。
    let mut legacy_auth = Mapping::new();
    for (name, conn) in entries(connections)? {
        if text(conn, "kind", "subscription") == "subscription" && !get(conn, "secret").is_null() {
            legacy_auth.insert(name.into(), get(conn, "secret").clone());
        }
    }
    if !legacy_auth.is_empty() {
        if config
            .settings
            .contains_key("migration_v1_subscription_secrets")
        {
            bail!("reserved migration settings key collision");
        }
        config.settings.insert(
            "migration_v1_subscription_secrets".into(),
            Value::Mapping(legacy_auth),
        );
        report.warnings.push("Subscription secret references retained in settings.migration_v1_subscription_secrets; v2 subscription auth requires manual review".into());
    }
    if !skipped_aliases.is_empty() {
        loop {
            for pool in config.pools.values_mut() {
                pool.candidates
                    .retain(|candidate| !skipped_aliases.contains(candidate));
            }
            let empty: Vec<_> = config
                .pools
                .iter()
                .filter(|(_, pool)| pool.candidates.is_empty())
                .map(|(name, _)| name.clone())
                .collect();
            if empty.is_empty() {
                break;
            }
            for name in empty {
                config.pools.remove(&name);
                skipped_aliases.insert(name);
            }
        }
        for alias in config.aliases.values_mut() {
            alias
                .delegates
                .retain(|name| !skipped_aliases.contains(name));
        }
        for client in config.clients.values_mut() {
            client
                .aliases
                .retain(|name| !skipped_aliases.contains(name));
        }
        report.warnings.push(
            "Removed references to skipped legacy aliases and pools with no remaining candidates"
                .into(),
        );
    }
    // max_surface が full 未満の wildcard に full alias を残すと、v2 の構造検証に通らない。
    // 元から実行不可の候補だけを除き、権限を引き上げずに明示的な参照へ展開する。
    let mut blocked: std::collections::BTreeSet<String> = config
        .aliases
        .iter()
        .filter(|(_, alias)| alias.surface == Surface::Full)
        .map(|(name, _)| name.clone())
        .collect();
    loop {
        let previous = blocked.len();
        for (name, pool) in &config.pools {
            if pool.candidates.iter().any(|name| blocked.contains(name)) {
                blocked.insert(name.clone());
            }
        }
        if previous == blocked.len() {
            break;
        }
    }
    for client in config.clients.values_mut() {
        if client.max_surface < Surface::Full
            && !client.allow_full
            && client.aliases.iter().any(|name| name == "*")
        {
            client.aliases = config
                .aliases
                .keys()
                .chain(config.pools.keys())
                .filter(|name| !blocked.contains(*name))
                .cloned()
                .collect();
            report.warnings.push("Expanded legacy wildcard client grants without full-surface aliases; existing surface limits retained".into());
        }
    }
    config.validate()?;
    report.warnings.sort();
    report.warnings.dedup();
    Ok(report)
}

fn parse_mcp(server: &Value) -> Result<McpServer> {
    let mut server = server.clone();
    if get(&server, "type").is_null() && !get(&server, "command").is_null() {
        let mapping = server
            .as_mapping_mut()
            .ok_or_else(|| anyhow::anyhow!("invalid MCP mapping"))?;
        mapping.insert("type".into(), "stdio".into());
    }
    parse(server)
}

fn normalize_timeouts(source: &mut Value) -> Result<()> {
    for section in [
        "connections",
        "routes",
        "models",
        "pools",
        "clients",
        "mcps",
        "prompt_files",
        "skill_definitions",
    ] {
        if let Some(records) = source.get_mut(section).and_then(Value::as_mapping_mut) {
            for record in records.values_mut() {
                normalize_record_timeout(record)?;
            }
        }
    }
    Ok(())
}
fn normalize_record_timeout(record: &mut Value) -> Result<()> {
    if let Some(child) = record.get_mut("timeout_seconds").filter(|v| !v.is_null()) {
        let seconds = child
            .as_u64()
            .filter(|v| *v > 0)
            .or_else(|| {
                child
                    .as_f64()
                    .filter(|v| v.is_finite() && *v > 0.0 && *v < u64::MAX as f64)
                    .map(|v| (v.trunc() as u64).max(1))
            })
            .ok_or_else(|| anyhow::anyhow!("timeout_seconds must be positive and finite"))?;
        *child = Value::Number(seconds.into());
    }
    for key in ["agent", "allow"] {
        if let Some(nested) = record.get_mut(key) {
            normalize_record_timeout(nested)?;
        }
    }
    Ok(())
}
