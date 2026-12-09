use crate::{
    Alias, ApprovalMode, AuthKind, Compose, ConfigV2, Connection, DomainError, Driver,
    ModelOverride, ModelRef,
    approval::{ApprovalPolicy, DEFAULT_PRESET, PresetId, effort_steps},
    models::{available_models, catalog_entry, discovered_entry, normalize_provider},
};
use std::collections::BTreeMap;

/// 保存済み alias と衝突しない一時 alias の接頭辞。
pub const ADHOC_PREFIX: &str = "adhoc:";

/// 実行に使うコンポーネント名と承認プリセットの上書き。
pub struct Combination<'a> {
    /// モデル参照 (`<provider>/<model>`)。
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub toolset: Option<&'a str>,
    pub place: &'a str,
    pub approval: Option<PresetId>,
    /// 実行に使う接続。省略時は既定の優先順で選ぶ。
    pub connection: Option<&'a str>,
}

impl<'a> From<&'a Compose> for Combination<'a> {
    fn from(compose: &'a Compose) -> Self {
        Self {
            model: &compose.model,
            effort: compose.effort.as_deref(),
            toolset: compose.toolset.as_deref(),
            place: &compose.place,
            approval: compose.approval,
            connection: None,
        }
    }
}

/// `Compose.model` などが combo 名 (`/` を含まない) かを返す。
pub fn is_combo_name(model: &str) -> bool {
    !model.contains('/')
}

/// 明示された provider を正規名にして返す。省略時は driver の識別子を使う。
pub fn provider_key(connection: &Connection) -> &str {
    normalize_provider(
        connection
            .provider
            .as_deref()
            .unwrap_or(match connection.driver {
                Driver::Claude => "claude",
                Driver::Codex => "codex",
                Driver::Acp => "acp",
                Driver::Openai => "openai",
            }),
    )
}

/// モデル参照に対応する上書き。provider の別名表記も同じ参照として探す。
pub(crate) fn find_override<'a>(
    config: &'a ConfigV2,
    model: &ModelRef,
) -> Option<&'a ModelOverride> {
    let canonical = model.canonical();
    config
        .models
        .get(&model.to_string())
        .or_else(|| config.models.get(&canonical.to_string()))
        .or_else(|| {
            config.models.iter().find_map(|(key, over)| {
                ModelRef::parse(key)
                    .ok()
                    .filter(|parsed| parsed.canonical() == canonical)
                    .map(|_| over)
            })
        })
}

fn model_accepts(
    model: &ModelRef,
    over: Option<&ModelOverride>,
    name: &str,
    connection: &Connection,
) -> bool {
    // 上書きで接続を並べても、モデルの provider と違う接続は受け付けない。
    provider_key(connection) == normalize_provider(&model.provider)
        && over
            .filter(|over| !over.connections.is_empty())
            .is_none_or(|over| over.connections.iter().any(|candidate| candidate == name))
}

fn model_connections<'a>(
    config: &'a ConfigV2,
    model: &'a ModelRef,
    over: Option<&'a ModelOverride>,
) -> impl Iterator<Item = (&'a String, &'a Connection)> {
    config
        .connections
        .iter()
        .filter(move |(name, connection)| model_accepts(model, over, name, connection))
}

pub(crate) fn model_driver_for(
    config: &ConfigV2,
    model: &ModelRef,
    over: Option<&ModelOverride>,
) -> Option<Driver> {
    let mut drivers =
        model_connections(config, model, over).map(|(_, connection)| connection.driver);
    let first = drivers.next()?;
    drivers.all(|driver| driver == first).then_some(first)
}

/// モデルの候補接続すべてに共通する driver を返す。
pub fn model_driver(config: &ConfigV2, model_ref: &str) -> Option<Driver> {
    let model = ModelRef::parse(model_ref).ok()?;
    model_driver_for(config, &model, find_override(config, &model))
}

/// モデルを動かせる接続を既定の優先順で返す。`models.<ref>.connections` があればその順、
/// なければ subscription → api_key → その他、同じ種類は名前順。
fn ordered_connections<'a>(
    config: &'a ConfigV2,
    model: &'a ModelRef,
    over: Option<&'a ModelOverride>,
) -> Vec<(&'a String, &'a Connection)> {
    if let Some(over) = over.filter(|over| !over.connections.is_empty()) {
        return over
            .connections
            .iter()
            .filter_map(|name| config.connections.get_key_value(name))
            .filter(|(name, connection)| model_accepts(model, Some(over), name, connection))
            .collect();
    }
    let mut found: Vec<_> = model_connections(config, model, over).collect();
    found.sort_by(|(left_name, left), (right_name, right)| {
        left.auth
            .kind()
            .cmp(&right.auth.kind())
            .then_with(|| left_name.cmp(right_name))
    });
    found
}

pub(crate) fn model_connection_names(config: &ConfigV2, model: &ModelRef) -> Vec<String> {
    ordered_connections(config, model, None)
        .into_iter()
        .map(|(name, _)| name.clone())
        .collect()
}

/// モデルを動かせる接続 1 件と、それが動く place。秘密・パス・コマンドは含めない。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ModelConnection {
    pub name: String,
    pub auth: AuthKind,
    pub places: Vec<String>,
}

/// モデルを動かせる接続を既定の優先順で返す。どの place でも動かせない接続も含む (places が空)。
pub fn model_connection_options(config: &ConfigV2, model_ref: &str) -> Vec<ModelConnection> {
    let Ok(model) = ModelRef::parse(model_ref) else {
        return Vec::new();
    };
    let over = find_override(config, &model);
    ordered_connections(config, &model, over)
        .into_iter()
        .map(|(name, connection)| ModelConnection {
            name: name.clone(),
            auth: connection.auth.kind(),
            places: config
                .places
                .iter()
                .filter(|(_, place)| place.matches_connection(&connection.on))
                .map(|(place, _)| place.clone())
                .collect(),
        })
        .collect()
}

/// モデルを place で動かす接続を、既定の優先順で選ぶ。
pub fn resolve_connection(
    config: &ConfigV2,
    model_ref: &str,
    place: &str,
) -> Result<String, DomainError> {
    resolve_connection_as(config, model_ref, place, None)
}

/// `wanted` を指定すると、その接続がモデルを受け付け place で動くことを確かめる。
pub fn resolve_connection_as(
    config: &ConfigV2,
    model_ref: &str,
    place: &str,
    wanted: Option<&str>,
) -> Result<String, DomainError> {
    let model = ModelRef::parse(model_ref)?;
    let over = find_override(config, &model);
    let place_def = config
        .places
        .get(place)
        .ok_or_else(|| invalid("unknown place reference"))?;
    let ordered = ordered_connections(config, &model, over);
    if let Some(wanted) = wanted {
        let (name, connection) = ordered
            .iter()
            .find(|(name, _)| name.as_str() == wanted)
            .ok_or_else(|| {
                DomainError::Validation(format!(
                    "connection '{wanted}' does not serve model '{model_ref}'"
                ))
            })?;
        return place_def
            .matches_connection(&connection.on)
            .then(|| (*name).clone())
            .ok_or_else(|| {
                DomainError::Validation(format!(
                    "connection '{wanted}' cannot run model '{model_ref}' on place '{place}'"
                ))
            });
    }
    ordered
        .into_iter()
        .find(|(_, connection)| place_def.matches_connection(&connection.on))
        .map(|(name, _)| name.clone())
        .ok_or_else(|| no_connection(model_ref, place))
}

/// 指定した組み合わせを実行用の flat alias に展開する。
pub fn combination_alias(
    config: &ConfigV2,
    selection: &Combination<'_>,
) -> Result<Alias, DomainError> {
    let model = ModelRef::parse(selection.model)?;
    let connection = resolve_connection_as(
        config,
        selection.model,
        selection.place,
        selection.connection,
    )?;
    let place = &config.places[selection.place];
    let reasoning_effort = match selection.effort {
        Some(effort) if model_offers_effort(config, selection.model, effort) => Some(effort.into()),
        Some(_) => return Err(invalid("effort is not offered by the model")),
        None => model_default_effort(config, &model),
    };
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
        model: model.model,
        place: place.placement(),
        cwd: place.cwd.clone(),
        allow_cwd_override: !place.roots.is_empty(),
        cwd_allowed_roots: place.roots.clone(),
        reasoning_effort,
        mcps: toolset.mcps.clone(),
        prompts: toolset.prompts.clone(),
        skills: toolset.skills.clone(),
        skills_mode: toolset.skills_mode,
        delegates: toolset.delegates.clone(),
        team: toolset.team.clone(),
        background: toolset.background.clone(),
        approval_preset: Some(preset),
        surface: ApprovalPolicy::preset(preset).ceiling,
        approval: ApprovalMode::Auto,
        ..Alias::default()
    })
}

/// 既定の effort。上書き → 同梱カタログの順。
pub(crate) fn model_default_effort(config: &ConfigV2, model: &ModelRef) -> Option<String> {
    find_override(config, model)
        .and_then(|over| over.effort.clone())
        .or_else(|| catalog_entry(model).and_then(|entry| entry.effort.clone()))
}

pub(crate) fn model_effort_choices(config: &ConfigV2, model: &ModelRef) -> Vec<String> {
    effort_choices_with(config, model, true)
}

fn effort_choices_with(config: &ConfigV2, model: &ModelRef, discovered: bool) -> Vec<String> {
    let over = find_override(config, model);
    if let Some(over) = over.filter(|over| !over.efforts.is_empty()) {
        return over.efforts.clone();
    }
    default_effort_choices(config, model, over, discovered)
}

pub(crate) fn model_effort_options(
    config: &ConfigV2,
    model: &ModelRef,
    over: Option<&ModelOverride>,
) -> Vec<String> {
    default_effort_choices(config, model, over, true)
}

fn default_effort_choices(
    config: &ConfigV2,
    model: &ModelRef,
    over: Option<&ModelOverride>,
    discovered: bool,
) -> Vec<String> {
    // agent が報告した値は、そのまま agent へ渡せる唯一の値なので同梱カタログより先に使う。
    if let Some(entry) =
        discovered_entry(config, model).filter(|entry| discovered && !entry.efforts.is_empty())
    {
        return entry.efforts.clone();
    }
    if let Some(entry) = catalog_entry(model).filter(|entry| !entry.efforts.is_empty()) {
        return entry.efforts.clone();
    }
    model_driver_for(config, model, over)
        .map(driver_effort_choices)
        .unwrap_or_default()
}

/// モデルが受け付ける effort の一覧。段階の指定がなければ接続 driver の既定段階を返す。
pub fn effort_choices(config: &ConfigV2, model_ref: &str) -> Vec<String> {
    ModelRef::parse(model_ref)
        .map(|model| model_effort_choices(config, &model))
        .unwrap_or_default()
}

/// driver の既定の effort 段階を所有する一覧で返す。
pub fn driver_effort_choices(driver: Driver) -> Vec<String> {
    effort_steps(driver)
        .iter()
        .map(|step| (*step).into())
        .collect()
}

/// モデルが受け付ける effort かどうか。
pub fn model_offers_effort(config: &ConfigV2, model_ref: &str, effort: &str) -> bool {
    effort_choices(config, model_ref)
        .iter()
        .any(|offered| offered == effort)
}

/// 設定の検証用。agent の報告 (取得の有無で変わる) には依存させず、`models:` と同梱カタログだけで決める。
/// ACP は共通の段階を持たないため、静的な段階が無ければ受け付ける (厳密な判定は選択・実行の時点でする)。
pub fn config_offers_effort(config: &ConfigV2, model_ref: &str, effort: &str) -> bool {
    let Ok(model) = ModelRef::parse(model_ref) else {
        return false;
    };
    let choices = effort_choices_with(config, &model, false);
    if choices.is_empty()
        && model_driver_for(config, &model, find_override(config, &model)) == Some(Driver::Acp)
    {
        return true;
    }
    choices.iter().any(|offered| offered == effort)
}

/// Combo の候補 1 件と、指定した場所で動かせるか。
#[derive(Debug, PartialEq, Eq)]
pub struct ComboMember {
    pub model_ref: String,
    pub effort: Option<String>,
    /// 動かせるなら接続名、動かせないなら理由。
    pub runnable: Result<String, DomainError>,
}

/// Combo の候補を定義順のまま返す。場所で解決できない候補も理由付きで含める。
/// combo が無ければ空。
pub fn combo_members(config: &ConfigV2, combo: &str, place: &str) -> Vec<ComboMember> {
    let Some(pool) = config.pools.get(combo) else {
        return Vec::new();
    };
    pool.candidates
        .iter()
        .map(|candidate| ComboMember {
            runnable: resolve_connection(config, &candidate.model, place),
            model_ref: candidate.model.clone(),
            effort: candidate.effort.clone(),
        })
        .collect()
}

/// 使用上限の cooldown の鍵。combo をまたいで同じモデル・接続なら共有する。
pub fn cooldown_key(model_ref: &str, connection: &str) -> String {
    format!("{connection}|{model_ref}")
}

/// 一時 alias 名を返す。承認プリセットの選択は名前に含めない。
pub fn adhoc_alias_name(selection: &Combination<'_>) -> String {
    let effort = selection
        .effort
        .map(|effort| format!("@{effort}"))
        .unwrap_or_default();
    // 接続を選んだ場合だけ名前に含める。別の接続では再開用の鍵が分かれ、別の会話として始まる。
    let connection = selection
        .connection
        .map(|connection| format!("#{connection}"))
        .unwrap_or_default();
    format!(
        "{ADHOC_PREFIX}{}/{}/{}{effort}{connection}",
        selection.model,
        selection.toolset.unwrap_or("-"),
        selection.place
    )
}

impl ConfigV2 {
    /// compose alias を展開する。いずれかの展開に失敗した場合、全 alias を保持する。
    /// combo を指す compose alias は実行時に候補ごとに展開するため、ここでは展開しない。
    pub fn materialize(&mut self) -> Result<(), DomainError> {
        let expanded = self
            .aliases
            .iter()
            .filter_map(|(name, alias)| {
                let compose = alias
                    .compose
                    .as_ref()
                    .filter(|c| !is_combo_name(&c.model))?;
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
        !self.models.is_empty()
            || !self.toolsets.is_empty()
            || !self.places.is_empty()
            || self.aliases.values().any(|alias| {
                alias.compose.is_some() || alias.approval_preset.is_some() || alias.team.is_some()
            })
    }
}

/// 接続とモデルに対応する上書き・カタログのコンテキスト上限を返す。
/// 複数の上書きが対応する場合は、指定された上限のうち最小値を使う。
pub fn context_window_for(config: &ConfigV2, connection: &str, model: &str) -> Option<u64> {
    let connection_def = config.connections.get(connection)?;
    let overrides = config
        .models
        .iter()
        .filter_map(|(key, over)| Some((ModelRef::parse(key).ok()?, over)))
        .filter(|(reference, over)| {
            reference.model == model
                && model_accepts(reference, Some(over), connection, connection_def)
        })
        .filter_map(|(_, over)| over.context_window)
        .min();
    overrides.or_else(|| {
        let reference = ModelRef {
            provider: provider_key(connection_def).into(),
            model: model.into(),
        };
        catalog_entry(&reference).and_then(|entry| entry.context_window)
    })
}

/// 選べるモデルと place の全組み合わせについて接続名または失敗理由を返す。
pub fn model_place_matrix(
    config: &ConfigV2,
    api_models: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, BTreeMap<String, Result<String, String>>> {
    available_models(config, api_models)
        .into_iter()
        .map(|available| {
            let places =
                config
                    .places
                    .keys()
                    .map(|place| {
                        let result = resolve_connection(config, &available.model_ref, place)
                            .map_err(|error| match error {
                                DomainError::Validation(message) => message,
                                other => other.to_string(),
                            });
                        (place.clone(), result)
                    })
                    .collect();
            (available.model_ref, places)
        })
        .collect()
}

pub(crate) fn effective_preset(requested: Option<PresetId>, toolset: Option<PresetId>) -> PresetId {
    requested.or(toolset).unwrap_or(DEFAULT_PRESET)
}

fn invalid(message: &str) -> DomainError {
    DomainError::Validation(message.into())
}

fn no_connection(model: &str, place: &str) -> DomainError {
    DomainError::Validation(format!(
        "no connection for model '{model}' on place '{place}'"
    ))
}
