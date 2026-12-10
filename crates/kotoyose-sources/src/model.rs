//! インポート元の指定、固定版、来歴の永続化形式。

use std::{path::Path, sync::LazyLock};

use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::SourceError;

static REPO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9-]{1,39}/[A-Za-z0-9._-]{1,100}\z").unwrap());
static PACKAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(@[a-z0-9~-][a-z0-9-._~]*/)?[a-z0-9~-][a-z0-9-._~]*\z").unwrap()
});
static DIST_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9][A-Za-z0-9._-]{0,63}\z").unwrap());
static PLUGIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9._-]{1,128}\z").unwrap());

/// ユーザーが指定するインポート元。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceSpec {
    Github(GithubSpec),
    Marketplace(MarketplaceSpec),
    Local(LocalSpec),
    Npm(NpmSpec),
}

/// GitHub リポジトリ内のインポート対象。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GithubSpec {
    pub repo: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "relative_path"
    )]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// Secrets に登録した名前。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_secret: Option<String>,
}

/// サーバー上の絶対パスで指定するインポート元。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalSpec {
    pub path: String,
}

/// npm レジストリのパッケージ内のインポート対象。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NpmSpec {
    pub package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "relative_path"
    )]
    pub path: Option<String>,
}

/// カタログ中のプラグイン指定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarketplaceSpec {
    pub catalog: CatalogLocation,
    pub plugin: String,
}

/// カタログ自体の取得元。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CatalogLocation {
    Github(GithubSpec),
    Local(LocalSpec),
}

/// 取得した版または内容を特定する値。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Pin {
    Github {
        sha: String,
        tracking: GithubTracking,
    },
    Npm {
        version: String,
        integrity: String,
        tracking: NpmTracking,
    },
    Content {
        sha256: String,
    },
}

/// 更新確認で参照する GitHub の追跡対象。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GithubTracking {
    #[serde(alias = "Branch")]
    Branch { name: String },
    #[serde(alias = "Tag")]
    Tag { name: String },
    #[serde(alias = "Commit")]
    Commit,
}

/// 更新確認で参照する npm の追跡対象。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NpmTracking {
    #[serde(alias = "DistTag")]
    DistTag { name: String },
    #[serde(alias = "Exact")]
    Exact,
}

/// 取得時に確定したインポート元と固定版。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resolved {
    /// カタログ指定は解決済みの取得元に置き換わる。
    pub concrete: SourceSpec,
    pub pin: Pin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_pin: Option<Pin>,
}

/// 来歴から参照する Library 項目の種別。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Skill,
    Mcp,
}

/// インポート元に紐づく Library 項目。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemRef {
    pub kind: ItemKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

/// 人が確認した後に有効化する MCP 定義。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpDraft {
    pub name: String,
    pub server: kotoyose_domain::McpServer,
    pub warnings: Vec<DraftWarning>,
}

/// MCP の有効化前に確認が必要な項目。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DraftWarning {
    Secret { name: String },
    PluginRoot,
    Variable { name: String },
    InvalidVariable,
    OmittedFields,
    NeedsRuntime { command: String },
}

/// 実際の取得記録と手動で登録された出所を区別する。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(
    clippy::large_enum_variant,
    reason = "Task 1 specifies Resolved by value in the public API"
)]
pub enum Provenance {
    Imported {
        resolved: Resolved,
        installed_at: DateTime<Utc>,
    },
    Declared,
}

/// インポート元ごとの永続化レコード。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceRecord {
    pub id: String,
    pub origin: SourceSpec,
    pub provenance: Provenance,
    pub items: Vec<ItemRef>,
    pub drafts: Vec<McpDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<CheckResult>,
    /// 前回の取り込み・更新で選ばれなかった候補。次の更新の初期選択に使う。
    #[serde(default, skip_serializing_if = "Declined::is_empty")]
    pub declined: Declined,
}

/// 取り込み・更新で選ばれなかった候補。スキルは取り込み元での位置 (`source_path`)、MCP 下書きは名前で持つ。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Declined {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_drafts: Vec<String>,
}

impl Declined {
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty() && self.mcp_drafts.is_empty()
    }

    /// 前回選ばれなかったスキルか。
    pub fn skill(&self, source_path: &str) -> bool {
        self.skills.iter().any(|path| path == source_path)
    }

    /// 前回選ばれなかった MCP 下書きか。
    pub fn mcp_draft(&self, name: &str) -> bool {
        self.mcp_drafts.iter().any(|draft| draft == name)
    }
}

/// 更新確認の時刻と結果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    pub checked_at: DateTime<Utc>,
    pub state: UpdateState,
}

/// 更新確認時点で分かっている状態。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UpdateState {
    UpToDate,
    Available { latest: String },
    Unpinned { latest: String },
    Unknown { reason: String },
}

impl SourceSpec {
    /// 取得元の構文を検証する。ファイルやリポジトリの存在は確認しない。
    pub fn validate(&self) -> Result<(), SourceError> {
        match self {
            Self::Github(spec) => spec.validate(),
            Self::Local(spec) => spec.validate(),
            Self::Npm(spec) => {
                require(
                    spec.package.len() <= 214 && PACKAGE.is_match(&spec.package),
                    "invalid npm package",
                )?;
                require(
                    spec.version.as_deref().is_none_or(|value| {
                        semver::Version::parse(value).is_ok() || DIST_TAG.is_match(value)
                    }),
                    "invalid npm version",
                )?;
                validate_path(spec.path.as_deref())
            }
            Self::Marketplace(spec) => {
                require(PLUGIN.is_match(&spec.plugin), "invalid marketplace plugin")?;
                match &spec.catalog {
                    CatalogLocation::Github(catalog) => catalog.validate(),
                    CatalogLocation::Local(catalog) => catalog.validate(),
                }
            }
        }
    }

    /// 短い名前: GitHub はリポジトリ名、npm は scope を除いたパッケージ名、ローカルはフォルダー名、
    /// マーケットプレイスはプラグイン名。取り込んだ項目に付けるタグに使う。
    pub fn short_name(&self) -> String {
        let last = |text: &str| {
            text.trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        match self {
            Self::Github(spec) => last(&spec.repo),
            Self::Npm(spec) => last(&spec.package),
            Self::Local(spec) => last(&spec.path),
            Self::Marketplace(spec) => spec.plugin.clone(),
        }
    }

    /// 参照や版を含む表示名を返す。
    pub fn label(&self) -> String {
        self.describe(SourceText::Label)
    }

    /// 参照、版、認証設定を除いた同一性判定用の値を返す。
    pub fn identity(&self) -> String {
        self.describe(SourceText::Identity)
    }

    fn describe(&self, text: SourceText) -> String {
        match self {
            Self::Github(spec) => spec.describe(text),
            Self::Npm(spec) => locator(
                "npm",
                &spec.package,
                &spec.path,
                text.reference(&spec.version),
            ),
            Self::Local(spec) => spec.describe(text),
            Self::Marketplace(spec) => {
                let catalog = match &spec.catalog {
                    CatalogLocation::Github(catalog) => catalog.describe(text),
                    CatalogLocation::Local(catalog) => catalog.describe(text),
                };
                format!("marketplace:{catalog} › {}", spec.plugin)
            }
        }
    }
}

#[derive(Clone, Copy)]
enum SourceText {
    Label,
    Identity,
}

impl SourceText {
    fn reference(self, value: &Option<String>) -> Option<&str> {
        match self {
            Self::Label => value.as_deref(),
            Self::Identity => None,
        }
    }
}

impl GithubSpec {
    pub(crate) fn validate(&self) -> Result<(), SourceError> {
        validate_repo(&self.repo)?;
        validate_path(self.path.as_deref())?;
        require(
            self.reference.as_deref().is_none_or(valid_reference),
            "invalid GitHub reference",
        )?;
        require(
            self.token_secret.as_deref().is_none_or(valid_secret_name),
            "invalid token secret name",
        )
    }

    fn describe(&self, text: SourceText) -> String {
        let repo = match text {
            SourceText::Label => std::borrow::Cow::Borrowed(self.repo.as_str()),
            SourceText::Identity => self.repo.to_ascii_lowercase().into(),
        };
        locator("github", &repo, &self.path, text.reference(&self.reference))
    }
}

pub(crate) fn validate_repo(repo: &str) -> Result<(), SourceError> {
    require(
        REPO.is_match(repo) && !matches!(repo.split_once('/'), Some((_, "." | ".."))),
        "invalid GitHub repository",
    )
}

impl LocalSpec {
    fn describe(&self, text: SourceText) -> String {
        let path = match text {
            SourceText::Label => &self.path,
            SourceText::Identity => {
                let trimmed = self.path.trim_end_matches('/');
                if trimmed.is_empty() && self.path.starts_with('/') {
                    "/"
                } else {
                    trimmed
                }
            }
        };
        format!("local:{path}")
    }

    fn validate(&self) -> Result<(), SourceError> {
        require(
            Path::new(&self.path).is_absolute(),
            "local path must be absolute",
        )
    }
}

fn require(valid: bool, message: &str) -> Result<(), SourceError> {
    if valid {
        Ok(())
    } else {
        Err(SourceError::Invalid(message.into()))
    }
}

pub(crate) fn valid_reference(value: &str) -> bool {
    (1..=255).contains(&value.chars().count())
        && !value.starts_with(['-', '/'])
        && !value.contains("..")
        && !value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c))
}

fn valid_secret_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 128
        && !name.contains(['/', '\\'])
        && !name.contains("..")
}

pub(crate) fn validate_path(path: Option<&str>) -> Result<(), SourceError> {
    require(
        path.is_none_or(|value| {
            let value = relative_path::normalize(value);
            value.len() <= 512
                && !value
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\\' | ':'))
                && value
                    .split('/')
                    .all(|part| !matches!(part, "" | "." | ".."))
        }),
        "invalid relative path",
    )
}

fn locator(kind: &str, name: &str, path: &Option<String>, reference: Option<&str>) -> String {
    let mut result = format!("{kind}:{name}");
    if let Some(path) = path {
        result.push('/');
        result.push_str(relative_path::normalize(path));
    }
    if let Some(reference) = reference {
        result.push('@');
        result.push_str(reference);
    }
    result
}

mod relative_path {
    use super::*;

    pub(super) fn normalize(path: &str) -> &str {
        // 区切りが連続する入力は保持し、検証で拒否する。
        if path.ends_with("//") {
            path
        } else {
            path.strip_suffix('/').unwrap_or(path)
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        de: D,
    ) -> Result<Option<String>, D::Error> {
        Option::<String>::deserialize(de).map(|path| path.map(|value| normalize(&value).to_owned()))
    }

    pub(super) fn serialize<S: Serializer>(
        path: &Option<String>,
        ser: S,
    ) -> Result<S::Ok, S::Error> {
        path.as_deref().map(normalize).serialize(ser)
    }
}

impl Pin {
    /// UI に表示する短い版識別子を返す。
    pub fn display(&self) -> String {
        match self {
            Self::Github { sha, tracking } => {
                let short: String = sha.chars().take(7).collect();
                match tracking {
                    GithubTracking::Branch { name } | GithubTracking::Tag { name } => {
                        format!("{name} @ {short}")
                    }
                    GithubTracking::Commit => short,
                }
            }
            Self::Npm { version, .. } => version.clone(),
            Self::Content { sha256 } => {
                format!("sha256:{}", sha256.chars().take(8).collect::<String>())
            }
        }
    }
}

impl DraftWarning {
    /// 有効化前の確認事項を英語で返す。
    pub fn message(&self) -> String {
        match self {
            Self::Secret { name } => format!("Requires secret: {name}"),
            Self::PluginRoot => "Replace the plugin root placeholder with a local path".into(),
            Self::Variable { name } => format!("Resolve variable: {name}"),
            Self::InvalidVariable => "Resolve invalid variable placeholder".into(),
            Self::OmittedFields => "Some server configuration fields were omitted".into(),
            Self::NeedsRuntime { command } => format!("Requires runtime command: {command}"),
        }
    }
}
