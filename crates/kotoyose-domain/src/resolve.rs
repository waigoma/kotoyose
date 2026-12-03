use crate::{
    Alias, ApprovalMode, Compose, ConfigV2, Connection, DomainError, Driver, Engine,
    approval::{ApprovalPolicy, DEFAULT_PRESET, PresetId, effort_steps},
};
use std::collections::BTreeMap;

/// 保存済み alias と衝突しない一時 alias の接頭辞。
pub const ADHOC_PREFIX: &str = "adhoc:";

/// 実行に使うコンポーネント名と承認プリセットの上書き。
pub struct Combination<'a> {
    pub engine: &'a str,
    pub toolset: Option<&'a str>,
    pub place: &'a str,
    pub approval: Option<PresetId>,
}

impl<'a> From<&'a Compose> for Combination<'a> {
    fn from(compose: &'a Compose) -> Self {
        Self {
            engine: &compose.engine,
            toolset: compose.toolset.as_deref(),
            place: &compose.place,
            approval: compose.approval,
        }
    }
}

/// 明示された provider を使い、省略時は driver の識別子を使う。
pub fn provider_key(connection: &Connection) -> &str {
    connection
        .provider
        .as_deref()
        .unwrap_or(match connection.driver {
            Driver::Claude => "claude",
            Driver::Codex => "codex",
            Driver::Acp => "acp",
            Driver::Openai => "openai",
        })
}

fn engine_connections<'a>(
    config: &'a ConfigV2,
    engine: &'a Engine,
) -> impl Iterator<Item = (&'a String, &'a Connection)> {
    config
        .connections
        .iter()
        .filter(move |(name, connection)| engine_accepts(engine, name, connection))
}

fn engine_accepts(engine: &Engine, name: &str, connection: &Connection) -> bool {
    if engine.connections.is_empty() {
        provider_key(connection) == engine.provider
    } else {
        engine.connections.iter().any(|candidate| candidate == name)
    }
}

/// engine の候補すべてに共通する driver を返す。
pub fn engine_driver(config: &ConfigV2, engine: &str) -> Option<Driver> {
    let engine = config.engines.get(engine)?;
    let mut drivers = engine_connections(config, engine).map(|(_, connection)| connection.driver);
    let first = drivers.next()?;
    drivers.all(|driver| driver == first).then_some(first)
}

/// engine と同じマシンで使える接続が一意に定まる場合、その名前を返す。
pub fn resolve_connection(
    config: &ConfigV2,
    engine: &str,
    place: &str,
) -> Result<String, DomainError> {
    let engine_def = config
        .engines
        .get(engine)
        .ok_or_else(|| invalid("unknown engine reference"))?;
    let place_def = config
        .places
        .get(place)
        .ok_or_else(|| invalid("unknown place reference"))?;
    if !engine_def.connections.is_empty() {
        return engine_def
            .connections
            .iter()
            .find(|name| {
                config
                    .connections
                    .get(*name)
                    .is_some_and(|connection| place_def.matches_connection(&connection.on))
            })
            .cloned()
            .ok_or_else(|| no_connection(engine, place));
    }
    let names: Vec<_> = engine_connections(config, engine_def)
        .filter(|(_, connection)| place_def.matches_connection(&connection.on))
        .map(|(name, _)| name.as_str())
        .collect();
    match names.as_slice() {
        [] => Err(no_connection(engine, place)),
        [name] => Ok((*name).into()),
        _ => Err(DomainError::Validation(format!(
            "ambiguous connection for engine '{engine}' on place '{place}': {}; set engines.{engine}.connections",
            names.join(", ")
        ))),
    }
}

/// 指定した組み合わせを実行用の flat alias に展開する。
pub fn combination_alias(
    config: &ConfigV2,
    selection: &Combination<'_>,
) -> Result<Alias, DomainError> {
    let connection = resolve_connection(config, selection.engine, selection.place)?;
    let engine = &config.engines[selection.engine];
    let place = &config.places[selection.place];
    let empty = crate::Toolset::default();
    let toolset = match selection.toolset {
        Some(name) => config
            .toolsets
            .get(name)
            .ok_or_else(|| invalid("unknown toolset reference"))?,
        None => &empty,
    };
    let preset = effective_preset(selection.approval, toolset.approval);
    Ok(Alias {
        connection,
        model: engine.model.clone(),
        place: place.placement(),
        cwd: place.cwd.clone(),
        allow_cwd_override: !place.roots.is_empty(),
        cwd_allowed_roots: place.roots.clone(),
        reasoning_effort: engine.effort.clone(),
        mcps: toolset.mcps.clone(),
        prompts: toolset.prompts.clone(),
        skills: toolset.skills.clone(),
        skills_mode: toolset.skills_mode,
        delegates: toolset.delegates.clone(),
        team: toolset.team.clone(),
        approval_preset: Some(preset),
        surface: ApprovalPolicy::preset(preset).ceiling,
        approval: ApprovalMode::Auto,
        ..Alias::default()
    })
}

/// engine が受け付ける effort の一覧。engine に段階の指定がなければ接続 driver の既定段階を返す。
pub fn effort_choices(config: &ConfigV2, engine: &str) -> Vec<String> {
    let Some(engine_def) = config.engines.get(engine) else {
        return Vec::new();
    };
    if engine_def.efforts.is_empty() {
        engine_driver(config, engine)
            .map(driver_effort_choices)
            .unwrap_or_default()
    } else {
        engine_def.efforts.clone()
    }
}

/// driver の既定の effort 段階を所有する一覧で返す。
pub fn driver_effort_choices(driver: Driver) -> Vec<String> {
    effort_steps(driver)
        .iter()
        .map(|step| (*step).into())
        .collect()
}

/// engine が受け付ける effort かどうか。
pub fn engine_offers_effort(config: &ConfigV2, engine: &str, effort: &str) -> bool {
    effort_choices(config, engine)
        .iter()
        .any(|offered| offered == effort)
}

/// 一時 alias 名を返す。承認プリセットの選択は名前に含めない。
pub fn adhoc_alias_name(selection: &Combination<'_>) -> String {
    format!(
        "{ADHOC_PREFIX}{}/{}/{}",
        selection.engine,
        selection.toolset.unwrap_or("-"),
        selection.place
    )
}

impl ConfigV2 {
    /// compose alias を展開する。いずれかの展開に失敗した場合、全 alias を保持する。
    pub fn materialize(&mut self) -> Result<(), DomainError> {
        let expanded = self
            .aliases
            .iter()
            .filter_map(|(name, alias)| {
                let compose = alias.compose.as_ref()?;
                Some(
                    combination_alias(self, &Combination::from(compose)).map(|mut expanded| {
                        expanded.compose = Some(compose.clone());
                        expanded.description = alias.description.clone();
                        expanded.timeout_seconds = alias.timeout_seconds;
                        expanded.fixed_conversation_key = alias.fixed_conversation_key.clone();
                        (name.clone(), expanded)
                    }),
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.aliases.extend(expanded);
        Ok(())
    }

    /// v2.1 形式にない設定を使用しているかを返す。
    pub fn uses_components(&self) -> bool {
        !self.engines.is_empty()
            || !self.toolsets.is_empty()
            || !self.places.is_empty()
            || self.aliases.values().any(|alias| {
                alias.compose.is_some() || alias.approval_preset.is_some() || alias.team.is_some()
            })
    }
}

/// 接続とモデルに対応する engine のコンテキスト上限を返す。
/// 複数の engine が対応する場合は、指定された上限のうち最小値を使う。
pub fn context_window_for(config: &ConfigV2, connection: &str, model: &str) -> Option<u64> {
    let connection_def = config.connections.get(connection)?;
    config
        .engines
        .values()
        .filter(|engine| engine.model == model)
        .filter(|engine| engine_accepts(engine, connection, connection_def))
        .filter_map(|engine| engine.context_window)
        .min()
}

/// engine と place の全組み合わせについて接続名または失敗理由を返す。
pub fn engine_place_matrix(
    config: &ConfigV2,
) -> BTreeMap<String, BTreeMap<String, Result<String, String>>> {
    config
        .engines
        .keys()
        .map(|engine| {
            let places = config
                .places
                .keys()
                .map(|place| {
                    let result =
                        resolve_connection(config, engine, place).map_err(|error| match error {
                            DomainError::Validation(message) => message,
                            other => other.to_string(),
                        });
                    (place.clone(), result)
                })
                .collect();
            (engine.clone(), places)
        })
        .collect()
}

pub(crate) fn effective_preset(requested: Option<PresetId>, toolset: Option<PresetId>) -> PresetId {
    requested.or(toolset).unwrap_or(DEFAULT_PRESET)
}

fn invalid(message: &str) -> DomainError {
    DomainError::Validation(message.into())
}

fn no_connection(engine: &str, place: &str) -> DomainError {
    DomainError::Validation(format!(
        "no connection for engine '{engine}' on place '{place}'"
    ))
}
