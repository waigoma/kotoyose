use crate::{
    Alias, ConfigV2, Cost, DomainError, Driver, ModelPrice,
    pricing::{family_and_version, price_entry},
    resolve::{
        ModelConnection, model_connection_names, model_connection_options, model_default_effort,
        model_driver_for, model_effort_choices, model_effort_options, provider_key,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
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
    /// 系列の明示。省略時は model ID から求める。
    #[serde(default)]
    pub family: Option<String>,
    /// `YYYY-MM-DD`。確かな場合だけ書く。
    #[serde(default)]
    pub released: Option<String>,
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
    /// 保存済みの許可リストで絞り込む前の effort。
    pub effort_options: Vec<String>,
    pub effort: Option<String>,
    pub context_window: Option<u64>,
    pub cost: Option<Cost>,
    pub price: Option<ModelPrice>,
    pub family: String,
    /// 同じ provider・系列の中で最も新しい版か。
    pub latest_in_family: bool,
    pub released: Option<String>,
    /// 動かせる接続 (既定の優先順)。
    pub connections: Vec<ModelConnection>,
    /// 保存済みの優先接続を適用する前の、同じ provider を提供する接続名 (既定の優先順)。
    pub connection_options: Vec<String>,
    pub sources: Vec<ModelSource>,
    #[serde(skip)]
    version: Vec<u64>,
}

/// 同梱カタログ ∪ API の一覧 ∪ `models:` のキー。接続のある provider のものだけ返す。
/// 並びは provider 順 → 系列の最新版 (出力価格の高い順) → それ以前の版 (出力価格の高い順、新しい順)。
/// 価格が分からないものは各群の末尾。`api_models` は provider → API で得た model ID。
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
    let rows: Vec<_> = found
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
    let mut models: Vec<AvailableModel> = rows
        .into_iter()
        .map(|((provider, model), sources)| {
            let model_ref = ModelRef { provider, model };
            let over = crate::resolve::find_override(config, &model_ref);
            let catalog = catalog_entry(&model_ref);
            let listed_price = price_entry(&model_ref);
            let price = over.and_then(|o| o.price).or_else(|| {
                listed_price.map(|entry| ModelPrice {
                    input: entry.input,
                    output: entry.output,
                })
            });
            let (derived_family, version) = family_and_version(&model_ref.model);
            AvailableModel {
                label: model_label(config, &model_ref),
                driver: model_driver_for(config, &model_ref, over),
                efforts: model_effort_choices(config, &model_ref),
                effort_options: model_effort_options(config, &model_ref, over),
                effort: model_default_effort(config, &model_ref),
                context_window: over
                    .and_then(|o| o.context_window)
                    .or(catalog.and_then(|c| c.context_window)),
                cost: model_cost(config, &model_ref),
                price,
                family: catalog
                    .and_then(|c| c.family.clone())
                    .or_else(|| listed_price.and_then(|p| p.family.clone()))
                    .unwrap_or(derived_family),
                latest_in_family: false,
                released: catalog
                    .and_then(|c| c.released.clone())
                    .or_else(|| listed_price.and_then(|p| p.released.clone()))
                    .or_else(|| crate::pricing::model_date(&model_ref.model)),
                connections: model_connection_options(config, &model_ref.to_string()),
                connection_options: model_connection_names(config, &model_ref),
                sources: sources.into_iter().collect(),
                version,
                model_ref: model_ref.to_string(),
                provider: model_ref.provider,
                model: model_ref.model,
            }
        })
        .collect();
    mark_latest(&mut models);
    models.sort_by(display_order);
    models
}

/// 上書き → 価格 (上書き・価格表) から決めた段階 → 同梱カタログの順のコスト。
pub(crate) fn model_cost(config: &ConfigV2, model: &ModelRef) -> Option<Cost> {
    let over = crate::resolve::find_override(config, model);
    over.and_then(|o| o.cost)
        .or_else(|| {
            over.and_then(|o| o.price)
                .or_else(|| {
                    price_entry(model).map(|entry| ModelPrice {
                        input: entry.input,
                        output: entry.output,
                    })
                })
                .map(|price| Cost::from_output_price(price.output))
        })
        .or_else(|| catalog_entry(model).and_then(|entry| entry.cost))
}

/// provider と系列ごとに、版が最も高いものに印を付ける。版が同じなら `released` が新しい方。
fn mark_latest(models: &mut [AvailableModel]) {
    let mut best: BTreeMap<(String, String), (Vec<u64>, Option<String>)> = BTreeMap::new();
    for model in models.iter() {
        let key = (model.provider.clone(), model.family.clone());
        let rank = (model.version.clone(), model.released.clone());
        if best.get(&key).is_none_or(|current| rank > *current) {
            best.insert(key, rank);
        }
    }
    for model in models.iter_mut() {
        let key = (model.provider.clone(), model.family.clone());
        model.latest_in_family = best.get(&key).is_some_and(|(version, released)| {
            *version == model.version && *released == model.released
        });
    }
}

/// 価格の高い順。分からないものは最後。
fn price_desc(left: Option<f64>, right: Option<f64>) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => right.total_cmp(&left),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn display_order(left: &AvailableModel, right: &AvailableModel) -> Ordering {
    let output = |model: &AvailableModel| model.price.map(|price| price.output);
    let input = |model: &AvailableModel| model.price.map(|price| price.input);
    left.provider
        .cmp(&right.provider)
        .then_with(|| right.latest_in_family.cmp(&left.latest_in_family))
        .then_with(|| price_desc(output(left), output(right)))
        .then_with(|| {
            if left.latest_in_family {
                price_desc(input(left), input(right))
            } else {
                Ordering::Equal
            }
        })
        // 同じ価格なら新しい版から。
        .then_with(|| right.version.cmp(&left.version))
        .then_with(|| right.released.cmp(&left.released))
        .then_with(|| left.model.cmp(&right.model))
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
    // 日付サフィックスは表示名に含めない。規則に乗らない ID は元の ID のまま返す。
    let stripped = crate::pricing::strip_date(model);
    let shaped = stripped.as_deref().unwrap_or(model);
    claude_label(shaped)
        .or_else(|| versioned_label(shaped, "gpt-", "GPT-", ""))
        .or_else(|| versioned_label(shaped, "gemini-", "Gemini", " "))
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
