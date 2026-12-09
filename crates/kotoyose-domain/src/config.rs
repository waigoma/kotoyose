use crate::{
    DomainError,
    approval::PresetId,
    components::{BackgroundSettings, Compose, ModelOverride, Place, TeamFrame, Toolset},
};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap};

/// 拡張設定を YAML 値のまま保持する。秘密値を含み得るためログへ出力しない。
pub type Settings = BTreeMap<String, serde_yaml_ng::Value>;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
/// v2 設定全体。構造体を直接組み立てた場合も、利用前に validate を呼ぶ。
pub struct ConfigV2 {
    pub version: u32,
    #[serde(default)]
    pub connections: BTreeMap<String, Connection>,
    #[serde(default)]
    pub aliases: BTreeMap<String, Alias>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    /// モデル参照 (`<provider>/<model>`) をキーにした上書き。
    pub models: BTreeMap<String, ModelOverride>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub toolsets: BTreeMap<String, Toolset>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub places: BTreeMap<String, Place>,
    #[serde(default)]
    pub pools: BTreeMap<String, Pool>,
    #[serde(default)]
    pub clients: BTreeMap<String, ClientPolicy>,
    #[serde(default)]
    pub mcps: BTreeMap<String, McpServer>,
    #[serde(default)]
    pub prompts: BTreeMap<String, PromptFile>,
    #[serde(default)]
    pub skills: BTreeMap<String, SkillDef>,
    #[serde(default)]
    pub settings: Settings,
    /// 接続先の agent が報告した model と effort。保存せず、サーバが取得結果から差し込む。
    #[serde(skip)]
    pub discovered: crate::models::DiscoveredModels,
}

impl Default for ConfigV2 {
    fn default() -> Self {
        Self {
            version: 2,
            connections: BTreeMap::new(),
            aliases: BTreeMap::new(),
            models: BTreeMap::new(),
            toolsets: BTreeMap::new(),
            places: BTreeMap::new(),
            pools: BTreeMap::new(),
            clients: BTreeMap::new(),
            mcps: BTreeMap::new(),
            prompts: BTreeMap::new(),
            skills: BTreeMap::new(),
            settings: BTreeMap::new(),
            discovered: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
/// Runtime adapter の選択。認証方式と実行場所は別の軸で指定する。
pub enum Driver {
    Claude,
    Codex,
    Acp,
    Openai,
}

// 秘密情報を診断出力へ漏らさないため Debug は値を伏せる。
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
/// 認証情報の参照。環境変数やファイルは解決せず、秘密値は Debug に公開しない。
pub enum AuthConfig {
    Subscription {
        #[serde(default)]
        config_dir: Option<String>,
        #[serde(default)]
        home: Option<String>,
    },
    ApiKey {
        #[serde(default)]
        secret: Option<String>,
        #[serde(default)]
        env: Option<String>,
        #[serde(default)]
        base_url: Option<String>,
    },
    LocalLlm {
        base_url: String,
    },
}

/// 接続の認証の種類。モデルの接続選択の表示に使う (秘密は含まない)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    Subscription,
    ApiKey,
    Other,
}

impl AuthConfig {
    pub fn kind(&self) -> AuthKind {
        match self {
            Self::Subscription { .. } => AuthKind::Subscription,
            Self::ApiKey { .. } => AuthKind::ApiKey,
            Self::LocalLlm { .. } => AuthKind::Other,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
/// 学習利用リスク。省略時は NoTraining とし、移行時の不明な API 接続は Unknown とする。
pub enum DataPolicy {
    #[default]
    NoTraining,
    #[serde(alias = "trains")]
    TrainingAllowed,
    Unknown,
}

impl DataPolicy {
    /// NoTraining は常に許可。それ以外は明示的な public/personal の入力だけ許可する。
    pub fn can_send(self, origin_hint: Option<&str>) -> bool {
        self == Self::NoTraining || matches!(origin_hint, Some("public" | "personal"))
    }
    /// 学習リスクのある接続への workspace・tool 等の自動公開を拒否する。
    pub fn allows_capabilities(self) -> bool {
        self == Self::NoTraining
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
/// 実行場所。Child の名前は validate により安全な slug に制限する。
pub enum Placement {
    #[default]
    Local,
    Isolated,
    Child(String),
}
impl Placement {
    /// 設定と表示で使う実行場所の名前。
    pub fn name(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Local => "local".into(),
            Self::Isolated => "isolated".into(),
            Self::Child(name) => format!("child:{name}").into(),
        }
    }
}
impl Serialize for Placement {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.name())
    }
}
impl<'de> Deserialize<'de> for Placement {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = String::deserialize(d)?;
        match value.as_str() {
            "local" => Ok(Self::Local),
            "isolated" => Ok(Self::Isolated),
            _ => value
                .strip_prefix("child:")
                .filter(|name| valid_slug(name))
                .map(|name| Self::Child(name.into()))
                .ok_or_else(|| serde::de::Error::custom("invalid placement")),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
/// 権限の上限。Read < Write < Full の順で、Full は無制限アクセスを示す。
pub enum Surface {
    #[default]
    Read,
    Write,
    Full,
}

impl Surface {
    /// 権限の弱い順に並べた全種別。
    pub const ALL: [Self; 3] = [Self::Read, Self::Write, Self::Full];
}
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
/// Auto は自動判断、Client は呼び出し元による個別承認を要求する。
pub enum ApprovalMode {
    #[default]
    Auto,
    Client,
}

impl ApprovalMode {
    /// 宣言順に並べた全種別。
    pub const ALL: [Self; 2] = [Self::Auto, Self::Client];
}
fn yes() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
/// 認証・driver・実行先の組。秘密情報を持つため Debug では値を伏せる。
pub struct Connection {
    pub driver: Driver,
    pub auth: AuthConfig,
    #[serde(default)]
    pub on: Placement,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub data_policy: DataPolicy,
    #[serde(default = "yes")]
    pub show_quota: bool,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(remote = "Self", default, deny_unknown_fields)]
/// 公開する model と実行ポリシー。cwd の上書きは明示許可と roots の両方が必要。
pub struct Alias {
    /// 保存時に使うコンポーネント参照。展開後も保持する。
    #[serde(skip)]
    pub compose: Option<Compose>,
    pub connection: String,
    pub model: String,
    pub description: Option<String>,
    pub place: Placement,
    pub surface: Surface,
    pub approval: ApprovalMode,
    /// 明示時は旧 surface と approval より優先する。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_preset: Option<PresetId>,
    pub cwd: Option<String>,
    pub allow_cwd_override: bool,
    pub cwd_allowed_roots: Vec<String>,
    pub reasoning_effort: Option<String>,
    pub timeout_seconds: Option<u64>,
    pub fixed_conversation_key: Option<String>,
    pub mcps: Vec<String>,
    pub prompts: Vec<String>,
    pub skills: Vec<String>,
    /// skill をシステムプロンプトへ渡す方式。省略時は index。
    pub skills_mode: SkillsMode,
    pub delegates: Vec<String>,
    /// flat alias の委譲範囲。compose alias は toolset から引き継ぐ。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<TeamFrame>,
    /// 非同期委譲の自動起床と実行時間の設定。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundSettings>,
    pub bare: bool,
}
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
/// Skill の注入方式。Index は名前・説明・`SKILL.md` のパスだけを渡し、本文はエージェントが必要時に読む。
/// Inline は `SKILL.md` の本文をそのまま注入する。ファイルを読めない driver では常に Inline として扱う。
pub enum SkillsMode {
    #[default]
    Index,
    Inline,
}
impl SkillsMode {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
/// Combo (設定キーは `pools`)。モデルの並びで、先頭から順に試す。候補は非空で入れ子にしない。
pub struct Pool {
    /// 制限された候補を除外する秒数。未設定時は 30 秒。
    pub cooldown_seconds: Option<u64>,
    pub candidates: Vec<ComboCandidate>,
    pub description: Option<String>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
/// Combo の候補。`model` はモデル参照 (`<provider>/<model>`)、`effort` は省略時にモデルの既定。
pub struct ComboCandidate {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
/// 呼び出し元の権限上限。空の許可リストは拒否を意味し、Full は別途 allow_full が必要。
pub struct ClientPolicy {
    pub aliases: Vec<String>,
    pub places: Vec<Placement>,
    pub max_surface: Surface,
    pub allow_full: bool,
    pub scopes: Vec<String>,
    pub workspace_roots: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
/// MCP の接続定義。env と headers は値を保持するだけで解決・送信しない。
pub enum McpServer {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
    Sse {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
/// Prompt の定義。`path` があればリンク型 (外部ファイルが正本)、なければ管理型 (本文を Kotoyose が保存)。
/// パスの実在確認や本文の読み込みは行わない。
pub struct PromptFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
/// Skill の定義。`path` (ディレクトリまたは SKILL.md) があればリンク型、なければ管理型。
/// パスの実在確認や本文の読み込みは行わない。
pub struct SkillDef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// 設定の項目名に使える slug かを判定する。空文字・パス区切り・traversal は許可しない。
pub fn valid_slug(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && !name.contains("..")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

const ENGINES_REPLACED: &str = "`engines` was replaced by `models` in 2.2: reference models as \"<provider>/<model>\" and put overrides under `models:`";

impl ConfigV2 {
    /// 正の整数で指定された承認待機上限を秒で返す。省略時は None を返す。
    pub fn approval_timeout_seconds(&self) -> Result<Option<u64>, DomainError> {
        self.settings
            .get("approval_timeout_seconds")
            .map(|value| {
                value
                    .as_u64()
                    .filter(|&seconds| seconds > 0)
                    .ok_or_else(|| {
                        DomainError::Validation(
                            "approval_timeout_seconds must be a positive integer".into(),
                        )
                    })
            })
            .transpose()
    }

    /// YAML を解析して不変条件も検証する。エラーには入力値を含めない。
    pub fn from_yaml_str(input: &str) -> Result<Self, DomainError> {
        let config = serde_yaml_ng::from_str(input).map_err(|error| {
            let text = error.to_string();
            let message = if text.contains(crate::alias_serde::MIXED_FIELDS) {
                crate::alias_serde::MIXED_FIELDS
            } else if text.contains("unknown field `engine") {
                ENGINES_REPLACED
            } else {
                "invalid v2 YAML schema"
            };
            DomainError::Validation(message.into())
        })?;
        Ok(Self::validated_config(Cow::Owned(config))?.into_owned())
    }
    /// 検証後に設定を YAML 化する。戻り値は秘密情報を含み得る。
    pub fn to_yaml_string(&self) -> Result<String, DomainError> {
        self.validate()?;
        self.serialize_yaml()
    }

    /// 検証・展開済みの設定と、compose 形式を保持する保存用 YAML を返す。
    /// YAML には秘密情報が含まれ得る。
    pub fn into_materialized_yaml(self) -> Result<(Self, String), DomainError> {
        let config = Self::validated_config(Cow::Owned(self))?.into_owned();
        let yaml = config.serialize_yaml()?;
        Ok((config, yaml))
    }

    fn serialize_yaml(&self) -> Result<String, DomainError> {
        serde_yaml_ng::to_string(self)
            .map_err(|_| DomainError::Validation("cannot serialize v2 configuration".into()))
    }
    /// 検証結果に影響しない隔離実行の認証警告を、接続名順に返す。
    pub fn warnings(&self) -> Vec<String> {
        crate::validation::warnings(self)
    }
    /// バージョン・参照・循環・実行場所・権限・字句パスを I/O なしで検証する。
    pub fn validate(&self) -> Result<(), DomainError> {
        Self::validated_config(Cow::Borrowed(self)).map(|_| ())
    }

    fn validated_config(mut config: Cow<'_, Self>) -> Result<Cow<'_, Self>, DomainError> {
        config.approval_timeout_seconds()?;
        config.try_skill_limits()?;
        crate::validation::validate_components(&config)?;
        if config.aliases.values().any(|alias| alias.compose.is_some()) {
            config.to_mut().materialize()?;
        }
        crate::validation::validate(&config)?;
        Ok(config)
    }
}

impl std::fmt::Debug for ConfigV2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigV2")
            .field("version", &self.version)
            .field("connections", &self.connections.len())
            .field("aliases", &self.aliases.len())
            .field("contents", &"<redacted>")
            .finish()
    }
}
impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("driver", &self.driver)
            .field("auth", &"<redacted>")
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for AuthConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Subscription { .. } => "Subscription(<redacted>)",
            Self::ApiKey { .. } => "ApiKey(<redacted>)",
            Self::LocalLlm { .. } => "LocalLlm(<redacted>)",
        })
    }
}
impl std::fmt::Debug for McpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Stdio { .. } => "Stdio(<redacted>)",
            Self::Http { .. } => "Http(<redacted>)",
            Self::Sse { .. } => "Sse(<redacted>)",
        })
    }
}
