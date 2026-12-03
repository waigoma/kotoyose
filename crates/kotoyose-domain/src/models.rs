use crate::{
    Alias, ConfigV2, Cost, DomainError, Driver,
    resolve::{model_default_effort, model_driver_for, model_effort_choices, provider_key},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::OnceLock,
};

/// モデルの指し方。`<provider>/<model>` を最初の `/` で分ける (model 側に `/` があってよい)。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

impl ModelRef {
    /// 最初の `/` で provider と model に分ける。どちらかが空ならエラー。
    pub fn parse(input: &str) -> Result<Self, DomainError> {
        input
            .split_once('/')
            .filter(|(provider, model)| {
                [provider, model]
                    .iter()
                    .all(|part| !part.is_empty() && part.trim() == **part)
            })
            .map(|(provider, model)| Self {
                provider: provider.into(),
                model: model.into(),
            })
            .ok_or_else(|| {
                DomainError::Validation(
                    "invalid model reference: expected <provider>/<model>".into(),
                )
            })
    }

    /// provider の別名を正規名に寄せた参照。
    pub fn canonical(&self) -> Self {
        Self {
            provider: normalize_provider(&self.provider).into(),
            model: self.model.clone(),
        }
    }
}

impl fmt::Display for ModelRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.provider, self.model)
    }
}

/// provider の別名表記を正規名にする。未知の名前はそのまま返す。
pub fn normalize_provider(raw: &str) -> &str {
    match raw {
        "anthropic" => "claude",
        "agy" | "agy-cli" | "antigravity" | "antigravity-cli" => "antigravity",
        "cursor" | "cursor-cli" => "cursor",
        "grok" | "grok-cli" | "grok-build" => "grok",
        "local" | "openai" => "openai",
        other => other,
    }
}

/// 同梱カタログの 1 件。`efforts` が空なら driver の段階すべてを受け付ける。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogModel {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub label: Option<String>,
    /// 既定の effort。
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub cost: Option<Cost>,
}

/// 同梱カタログ (`assets/model-catalog.json`)。
pub fn bundled_catalog() -> &'static [CatalogModel] {
    static CATALOG: OnceLock<Vec<CatalogModel>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str(include_str!("../../../assets/model-catalog.json"))
            .expect("bundled model catalog is valid JSON")
    })
}

/// 参照に対応する同梱カタログの項目。
pub(crate) fn catalog_entry(model: &ModelRef) -> Option<&'static CatalogModel> {
    let provider = normalize_provider(&model.provider);
    bundled_catalog()
        .iter()
        .find(|entry| normalize_provider(&entry.provider) == provider && entry.model == model.model)
}

/// 接続先の agent (ACP) が自分で報告した model。`efforts` は agent が受け付ける値そのもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredModel {
    pub id: String,
    pub label: Option<String>,
    pub efforts: Vec<String>,
}

/// provider (正規名) → agent が報告した model。
pub type DiscoveredModels = BTreeMap<String, Vec<DiscoveredModel>>;

/// 参照に対応する agent 報告の model。
pub(crate) fn discovered_entry<'a>(
    config: &'a ConfigV2,
    model: &ModelRef,
) -> Option<&'a DiscoveredModel> {
    let provider = normalize_provider(&model.provider);
    config
        .discovered
        .iter()
        .find(|(known, _)| normalize_provider(known) == provider)?
        .1
        .iter()
        .find(|entry| entry.id == model.model)
}

/// モデルの出どころ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelSource {
    Bundled,
    Api,
    /// 接続先の agent が `session/new` で報告したもの。
    Agent,
    Config,
}

/// 選べるモデル 1 件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AvailableModel {
    pub model_ref: String,
    pub provider: String,
    pub model: String,
    pub label: String,
    pub driver: Option<Driver>,
    pub efforts: Vec<String>,
    pub effort: Option<String>,
    pub context_window: Option<u64>,
    pub cost: Option<Cost>,
    pub sources: Vec<ModelSource>,
}

/// 同梱カタログ ∪ API の一覧 ∪ `models:` のキー。接続のある provider のものだけ返す。
/// 並びは provider 順 → カタログ順 → 名前。`api_models` は provider → API で得た model ID。
pub fn available_models(
    config: &ConfigV2,
    api_models: &BTreeMap<String, Vec<String>>,
) -> Vec<AvailableModel> {
    let connected: BTreeSet<&str> = config.connections.values().map(provider_key).collect();
    // (provider, model) → 出どころ。カタログ順を保つため、カタログ上の位置を持つ。
    let mut found: BTreeMap<(String, String), BTreeSet<ModelSource>> = BTreeMap::new();
    let mut add = |provider: &str, model: &str, source| {
        found
            .entry((normalize_provider(provider).into(), model.into()))
            .or_default()
            .insert(source);
    };
    for entry in bundled_catalog() {
        add(&entry.provider, &entry.model, ModelSource::Bundled);
    }
    for (provider, ids) in api_models {
        for id in ids {
            add(provider, id, ModelSource::Api);
        }
    }
    for (provider, models) in &config.discovered {
        for model in models {
            add(provider, &model.id, ModelSource::Agent);
        }
    }
    for key in config.models.keys() {
        if let Ok(parsed) = ModelRef::parse(key) {
            add(&parsed.provider, &parsed.model, ModelSource::Config);
        }
    }
    let catalog_position = |provider: &str, model: &str| {
        bundled_catalog().iter().position(|entry| {
            normalize_provider(&entry.provider) == provider && entry.model == model
        })
    };
    let mut rows: Vec<_> = found
        .into_iter()
        .filter(|((provider, model), sources)| {
            !folded_into_discovered(config, provider, model, sources)
        })
        .filter(|((provider, model), _)| {
            connected.contains(provider.as_str())
                || crate::resolve::find_override(
                    config,
                    &ModelRef {
                        provider: provider.clone(),
                        model: model.clone(),
                    },
                )
                .is_some_and(|over| !over.connections.is_empty())
        })
        .collect();
    rows.sort_by(|((pa, ma), _), ((pb, mb), _)| {
        pa.cmp(pb).then_with(
            || match (catalog_position(pa, ma), catalog_position(pb, mb)) {
                (Some(a), Some(b)) => a.cmp(&b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => ma.cmp(mb),
            },
        )
    });
    rows.into_iter()
        .map(|((provider, model), sources)| {
            let model_ref = ModelRef { provider, model };
            let over = crate::resolve::find_override(config, &model_ref);
            let catalog = catalog_entry(&model_ref);
            AvailableModel {
                label: model_label(config, &model_ref),
                driver: model_driver_for(config, &model_ref, over),
                efforts: model_effort_choices(config, &model_ref),
                effort: model_default_effort(config, &model_ref),
                context_window: over
                    .and_then(|o| o.context_window)
                    .or(catalog.and_then(|c| c.context_window)),
                cost: over.and_then(|o| o.cost).or(catalog.and_then(|c| c.cost)),
                sources: sources.into_iter().collect(),
                model_ref: model_ref.to_string(),
                provider: model_ref.provider,
                model: model_ref.model,
            }
        })
        .collect()
}

/// 同梱の `<モデル>-<段階>` が、agent の報告したモデルとその effort に畳まれているか。
/// 畳まれたものは一覧から隠す (実行では引き続き使える)。他の出どころがあれば隠さない。
fn folded_into_discovered(
    config: &ConfigV2,
    provider: &str,
    model: &str,
    sources: &BTreeSet<ModelSource>,
) -> bool {
    if sources.len() != 1 || !sources.contains(&ModelSource::Bundled) {
        return false;
    }
    let provider = normalize_provider(provider);
    config
        .discovered
        .iter()
        .filter(|(known, _)| normalize_provider(known) == provider)
        .flat_map(|(_, models)| models)
        .any(|found| {
            model
                .strip_prefix(found.id.as_str())
                .and_then(|rest| rest.strip_prefix('-'))
                .is_some_and(|level| found.efforts.iter().any(|effort| effort == level))
        })
}

/// 表示名。上書きの label → カタログの label → model ID から作る名前。
pub(crate) fn model_label(config: &ConfigV2, model: &ModelRef) -> String {
    crate::resolve::find_override(config, model)
        .and_then(|over| over.label.clone())
        .or_else(|| catalog_entry(model).and_then(|entry| entry.label.clone()))
        .or_else(|| discovered_entry(config, model).and_then(|entry| entry.label.clone()))
        .unwrap_or_else(|| display_label(&model.model))
}

/// alias の model 参照 (compose はその指定、flat は接続の provider と model から作る)。
pub fn alias_model_ref(config: &ConfigV2, alias: &Alias) -> Option<String> {
    match &alias.compose {
        Some(compose) => Some(compose.model.clone()),
        None => {
            let connection = config.connections.get(&alias.connection)?;
            Some(format!("{}/{}", provider_key(connection), alias.model))
        }
    }
}

/// model ID から表示名を作る。`claude-opus-5-5` → `Opus 5.5`、`gpt-6.2-sol` → `GPT-6.2 Sol`。
/// 規則に乗らない ID はそのまま返す。
pub fn display_label(model: &str) -> String {
    claude_label(model)
        .or_else(|| versioned_label(model, "gpt-", "GPT-", ""))
        .or_else(|| versioned_label(model, "gemini-", "Gemini", " "))
        .unwrap_or_else(|| model.into())
}

fn claude_label(model: &str) -> Option<String> {
    let mut parts = model.strip_prefix("claude-")?.split('-');
    let family = parts.next().filter(|part| is_word(part))?;
    let numbers: Vec<_> = parts.collect();
    let ok = (1..=2).contains(&numbers.len())
        && numbers
            .iter()
            .all(|n| !n.is_empty() && n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit()));
    ok.then(|| format!("{} {}", capitalize(family), numbers.join(".")))
}

/// `<prefix><version>[-word]...` を `<head><version> Word ...` にする。
fn versioned_label(model: &str, prefix: &str, head: &str, join: &str) -> Option<String> {
    let mut parts = model.strip_prefix(prefix)?.split('-');
    let version = parts.next().filter(|part| is_version(part))?;
    let words: Vec<_> = parts.collect();
    if !words.iter().all(|word| is_word(word)) {
        return None;
    }
    let mut label = format!("{head}{join}{version}");
    for word in words {
        label.push(' ');
        label.push_str(&capitalize(word));
    }
    Some(label)
}

fn is_word(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_version(part: &str) -> bool {
    !part.is_empty()
        && part
            .split('.')
            .all(|piece| !piece.is_empty() && piece.bytes().all(|b| b.is_ascii_digit()))
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_ascii_uppercase().to_string() + chars.as_str())
        .unwrap_or_default()
}
