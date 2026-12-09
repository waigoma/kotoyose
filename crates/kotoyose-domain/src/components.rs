use crate::{
    ModelPrice, Placement, SkillsMode,
    approval::{DEFAULT_PRESET, PresetId},
    config::valid_slug,
};
use serde::{Deserialize, Serialize};

/// モデル (`"<provider>/<model>"`) ごとの上書き。省略した項目は同梱カタログと driver の既定に従う。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// 委譲先の選択に使う相対的なコスト。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Cost>,
    /// API 価格 (USD / 100 万 token)。省略時は同梱の価格表に従う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<ModelPrice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<String>,
}

/// 実行時に利用するツール設定と既定の承認プリセット。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Toolset {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcps: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "SkillsMode::is_default")]
    pub skills_mode: SkillsMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delegates: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<PresetId>,
    /// 組み合わせによる委譲を許可する範囲。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<TeamFrame>,
    /// 非同期委譲の自動起床と実行時間の設定。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundSettings>,
}

/// 連続して自動で起こす回数の既定値。
pub const DEFAULT_AUTO_WAKE: u32 = 30;
/// 非同期の子の実行時間の既定値 (分)。
pub const DEFAULT_CHILD_TIMEOUT_MINUTES: u32 = 60;

/// 非同期委譲の自動起床と実行時間の設定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackgroundSettings {
    /// 連続して自動で起こせる回数。0 で無効。
    pub auto_wake: u32,
    /// 子の alias に実行時間の指定がない場合の上限 (分)。
    pub timeout_minutes: u32,
}

impl Default for BackgroundSettings {
    fn default() -> Self {
        Self {
            auto_wake: DEFAULT_AUTO_WAKE,
            timeout_minutes: DEFAULT_CHILD_TIMEOUT_MINUTES,
        }
    }
}

/// モデルの相対的なコスト (1 = 最も安い、5 = 最も高い)。
/// 設定では旧表記 (`low` = 1、`medium` = 3、`high` = 5) も受け付け、保存時は数値にする。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Cost(u8);

impl Cost {
    /// コストの低い順に並べた全段階。
    pub const ALL: [Self; 5] = [Self(1), Self(2), Self(3), Self(4), Self(5)];

    /// 1〜5 の段階。範囲外は `None`。
    pub fn new(tier: u8) -> Option<Self> {
        (1..=5).contains(&tier).then_some(Self(tier))
    }

    pub fn tier(self) -> u8 {
        self.0
    }

    /// 出力 token の価格 (USD / 100 万 token) から段階を決める。
    pub fn from_output_price(output: f64) -> Self {
        match output {
            o if o <= 1.0 => Self(1),
            o if o <= 5.0 => Self(2),
            o if o <= 15.0 => Self(3),
            o if o <= 30.0 => Self(4),
            _ => Self(5),
        }
    }
}

impl<'de> Deserialize<'de> for Cost {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Tier(u64),
            Word(String),
        }
        let invalid = || serde::de::Error::custom("cost must be 1-5 (or low, medium, high)");
        match Raw::deserialize(deserializer)? {
            Raw::Tier(tier) => u8::try_from(tier)
                .ok()
                .and_then(Self::new)
                .ok_or_else(invalid),
            Raw::Word(word) => match word.as_str() {
                "low" => Ok(Self(1)),
                "medium" => Ok(Self(3)),
                "high" => Ok(Self(5)),
                _ => Err(invalid()),
            },
        }
    }
}

/// 組み合わせによる委譲で選べるコンポーネントと承認の上限。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamFrame {
    /// モデル参照 (`<provider>/<model>`) または combo 名。
    pub models: Vec<String>,
    pub toolsets: Vec<String>,
    pub places: Vec<String>,
    /// 省略時はドメイン既定の承認プリセット。
    #[serde(default = "default_preset")]
    pub max_approval: PresetId,
}

fn default_preset() -> PresetId {
    DEFAULT_PRESET
}

/// マシン上の実行場所と作業ディレクトリの境界。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub on: Machine,
    #[serde(default, skip_serializing_if = "Isolation::is_default")]
    pub isolation: Isolation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// 保存する alias のコンポーネント参照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compose {
    /// モデル参照 (`<provider>/<model>`)。`/` を含まなければ combo 名。
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolset: Option<String>,
    pub place: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<PresetId>,
}

/// 実行マシン。保存形式は `host` または `child:<slug>`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Machine {
    Host,
    Child(String),
}

impl Serialize for Machine {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Host => serializer.serialize_str("host"),
            Self::Child(name) => serializer.serialize_str(&format!("child:{name}")),
        }
    }
}

impl<'de> Deserialize<'de> for Machine {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        match value.as_str() {
            "host" => Ok(Self::Host),
            _ => value
                .strip_prefix("child:")
                .filter(|name| valid_slug(name))
                .map(|name| Self::Child(name.into()))
                .ok_or_else(|| serde::de::Error::custom("invalid machine")),
        }
    }
}

/// ホスト上の隔離方式。Child は Local のみ指定可能。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Isolation {
    #[default]
    Local,
    Isolated,
}

impl Isolation {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Place {
    pub(crate) fn placement(&self) -> Placement {
        match (&self.on, self.isolation) {
            (Machine::Host, Isolation::Local) => Placement::Local,
            (Machine::Host, Isolation::Isolated) => Placement::Isolated,
            (Machine::Child(name), _) => Placement::Child(name.clone()),
        }
    }

    pub(crate) fn matches_connection(&self, on: &Placement) -> bool {
        match (&self.on, self.isolation, on) {
            (Machine::Host, Isolation::Local, Placement::Local)
            | (Machine::Host, Isolation::Isolated, Placement::Isolated) => true,
            (Machine::Child(machine), Isolation::Local, Placement::Child(connection)) => {
                machine == connection
            }
            _ => false,
        }
    }
}
