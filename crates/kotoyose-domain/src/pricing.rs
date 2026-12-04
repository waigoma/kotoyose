//! モデルの API 価格・系列 (family)・版。表示順と cost の段階づけの元になる。
use crate::{ModelRef, normalize_provider};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// 標準 (短い context) の API 価格。USD / 100 万 token。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
}

// 設定の検証が非有限・負の値を弾くため、NaN は入らない。
impl Eq for ModelPrice {}

impl ModelPrice {
    /// 有限で 0 以上か。
    pub fn is_valid(&self) -> bool {
        [self.input, self.output]
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0)
    }
}

/// 同梱の価格表の 1 件。価格を持つだけではモデルは一覧に現れない。
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriceEntry {
    /// 省略時は model ID だけで照合する。
    #[serde(default)]
    pub provider: Option<String>,
    pub model: String,
    pub input: f64,
    pub output: f64,
    #[serde(default)]
    pub family: Option<String>,
    /// `YYYY-MM-DD`。確かな場合だけ書く。
    #[serde(default)]
    pub released: Option<String>,
}

/// 同梱の価格表 (`assets/model-prices.json`)。
pub fn bundled_prices() -> &'static [PriceEntry] {
    static PRICES: OnceLock<Vec<PriceEntry>> = OnceLock::new();
    PRICES.get_or_init(|| {
        serde_json::from_str(include_str!("../../../assets/model-prices.json"))
            .expect("bundled model prices are valid JSON")
    })
}

/// 参照に対応する価格表の項目。(provider, model) の完全一致を、model ID だけの一致より先に使う。
pub(crate) fn price_entry(model: &ModelRef) -> Option<&'static PriceEntry> {
    let provider = normalize_provider(&model.provider);
    let entries = bundled_prices();
    let lookup = |id: &str| {
        entries
            .iter()
            .find(|entry| {
                entry.model == id
                    && entry
                        .provider
                        .as_deref()
                        .is_some_and(|known| normalize_provider(known) == provider)
            })
            .or_else(|| {
                entries
                    .iter()
                    .find(|entry| entry.model == id && entry.provider.is_none())
            })
    };
    // 完全一致が無ければ、日付サフィックスを除いた ID で引く。
    lookup(&model.model).or_else(|| lookup(&strip_date(&model.model)?))
}

/// model ID から日付トークンを除く。日付が無ければ `None`。
pub fn strip_date(model: &str) -> Option<String> {
    let mut found = false;
    let kept: Vec<_> = model
        .split('-')
        .filter(|token| {
            let date = date_token(token).is_some();
            found |= date;
            !date
        })
        .collect();
    found.then(|| kept.join("-"))
}

/// 8 桁以上の数字だけのトークンは日付 (`20250929`) で、版には数えない。
fn date_token(token: &str) -> Option<String> {
    if token.len() != 8 || !token.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (year, month, day) = (&token[..4], &token[4..6], &token[6..]);
    let valid = (1..=12).contains(&month.parse::<u32>().ok()?)
        && (1..=31).contains(&day.parse::<u32>().ok()?);
    valid.then(|| format!("{year}-{month}-{day}"))
}

/// model ID の日付サフィックス (`claude-sonnet-4-5-20250929` → `2025-09-29`)。
pub fn model_date(model: &str) -> Option<String> {
    model.split('-').find_map(date_token)
}

/// 数字だけ (小数点可) の `-` 区切りトークンか。
fn numeric_token(token: &str) -> Option<Vec<u64>> {
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    token.split('.').map(|piece| piece.parse().ok()).collect()
}

/// model ID から (系列, 版) を求める。数字だけのトークンを除いたものが系列、その数字が版。
/// `claude-opus-5-5` → (`claude-opus`, [5, 5])、`gpt-6.2-sol` → (`gpt-sol`, [6, 2])。
pub fn family_and_version(model: &str) -> (String, Vec<u64>) {
    let mut words = Vec::new();
    let mut version = Vec::new();
    for token in model.split('-') {
        if date_token(token).is_some()
            || (token.len() >= 8 && token.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        match numeric_token(token) {
            Some(numbers) => version.extend(numbers),
            None => words.push(token),
        }
    }
    (words.join("-"), version)
}
