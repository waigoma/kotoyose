//! プラグインカタログの解釈と取得元への変換。

use std::path::Path;

use serde::Deserialize;

use crate::{
    error::SourceError,
    model::{CatalogLocation, GithubSpec, LocalSpec, NpmSpec, Pin, SourceSpec, validate_path},
};

/// カタログの表示名と掲載順のプラグイン一覧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    pub name: String,
    pub plugins: Vec<CatalogPlugin>,
}

/// プラグインの表示用メタデータと取得元。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CatalogPlugin {
    pub name: String,
    pub description: Option<String>,
    pub version: Option<String>,
    #[serde(deserialize_with = "deserialize_source")]
    pub source: PluginSource,
}

/// カタログ内の取得元。未対応の種類も一覧表示のため保持する。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginSource {
    Relative(String),
    Github {
        repo: String,
        reference: Option<String>,
        sha: Option<String>,
        path: Option<String>,
    },
    Npm {
        package: String,
        version: Option<String>,
    },
    Unsupported {
        kind: String,
    },
}

#[derive(Deserialize)]
struct CatalogDocument {
    name: String,
    plugins: Vec<CatalogPlugin>,
    #[serde(default)]
    metadata: CatalogMetadata,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogMetadata {
    plugin_root: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SourceDocument {
    Relative(String),
    Object(serde_json::Value),
}

#[derive(Deserialize)]
struct GitFields {
    #[serde(rename = "ref")]
    reference: Option<String>,
    sha: Option<String>,
    path: Option<String>,
}

impl GitFields {
    fn source(self, repo: String) -> PluginSource {
        PluginSource::Github {
            repo,
            reference: self.reference,
            sha: self.sha,
            path: self.path,
        }
    }
}

#[derive(Deserialize)]
struct GithubDocument {
    repo: String,
    #[serde(flatten)]
    fields: GitFields,
}

#[derive(Deserialize)]
struct UrlDocument {
    url: String,
    #[serde(flatten)]
    fields: GitFields,
}

#[derive(Deserialize)]
struct NpmDocument {
    package: String,
    version: Option<String>,
}

fn deserialize_source<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<PluginSource, D::Error> {
    match SourceDocument::deserialize(deserializer)? {
        SourceDocument::Relative(path) => Ok(PluginSource::Relative(path)),
        SourceDocument::Object(object) => parse_object(object).map_err(serde::de::Error::custom),
    }
}

fn parse_object(object: serde_json::Value) -> Result<PluginSource, serde_json::Error> {
    match object.get("source").and_then(serde_json::Value::as_str) {
        Some("github") => {
            let doc: GithubDocument = serde_json::from_value(object)?;
            Ok(doc.fields.source(doc.repo))
        }
        Some(kind @ ("url" | "git-subdir")) => {
            let doc: UrlDocument = UrlDocument::deserialize(&object)?;
            Ok(github_url_repo(&doc.url)
                .map_or_else(|| unsupported(kind), |repo| doc.fields.source(repo)))
        }
        Some("npm") => {
            let doc: NpmDocument = serde_json::from_value(object)?;
            Ok(PluginSource::Npm {
                package: doc.package,
                version: doc.version,
            })
        }
        kind => Ok(unsupported(kind.unwrap_or("unknown"))),
    }
}

fn unsupported(kind: &str) -> PluginSource {
    PluginSource::Unsupported {
        kind: safe_kind(kind).into(),
    }
}

fn safe_kind(kind: &str) -> &str {
    if (1..=64).contains(&kind.len())
        && kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        kind
    } else {
        // 生の値をエラーに出すと URL のクエリ等を露出し得る。
        "unknown"
    }
}

fn github_url_repo(url: &str) -> Option<String> {
    // URL の正規化で別のパスに化けないよう、生の owner/repo を検証する。
    let repo = url.strip_prefix("https://github.com/")?;
    let repo = repo.strip_suffix(".git").unwrap_or(repo).to_owned();
    let spec = SourceSpec::Github(GithubSpec {
        repo: repo.clone(),
        reference: None,
        path: None,
        token_secret: None,
    });
    spec.validate().ok()?;
    Some(repo)
}

/// JSON のカタログを読み取り、単一名の相対取得元に pluginRoot を適用する。
/// 不正な JSON や設定はエラーとして返す。
pub fn parse_catalog(bytes: &[u8]) -> Result<Catalog, SourceError> {
    let CatalogDocument {
        name,
        mut plugins,
        metadata,
    } = serde_json::from_slice(bytes)
        .map_err(|_| SourceError::Invalid("invalid .claude-plugin/marketplace.json".into()))?;
    if let Some(root) = metadata.plugin_root.as_deref() {
        let root = relative_path(root)?;
        if let Some(root) = root {
            for plugin in &mut plugins {
                if let PluginSource::Relative(path) = &mut plugin.source
                    && !path.is_empty()
                    && !path.contains('/')
                    && !matches!(path.as_str(), "." | "..")
                {
                    *path = format!("{root}/{path}");
                }
            }
        }
    }
    Ok(Catalog { name, plugins })
}

fn relative_path(path: &str) -> Result<Option<&str>, SourceError> {
    if matches!(path, "." | "./") {
        return Ok(None);
    }
    let path = path.strip_prefix("./").unwrap_or(path);
    validate_path(Some(path))?;
    Ok(Some(path.strip_suffix('/').unwrap_or(path)))
}

/// 取得元を検証して具体化する。相対 GitHub 取得元はカタログの SHA に固定する。
/// 未対応または不正な取得元はエラーとして返す。
pub fn concrete_spec(
    at: &CatalogLocation,
    catalog_pin: &Pin,
    plugin: &CatalogPlugin,
) -> Result<SourceSpec, SourceError> {
    let spec = match &plugin.source {
        PluginSource::Relative(path) => relative_spec(at, catalog_pin, relative_path(path)?)?,
        PluginSource::Github {
            repo,
            reference,
            sha,
            path,
        } => {
            let token_secret = match at {
                CatalogLocation::Github(spec) => spec.token_secret.clone(),
                CatalogLocation::Local(_) => None,
            };
            SourceSpec::Github(GithubSpec {
                repo: repo.clone(),
                reference: sha.clone().or_else(|| reference.clone()),
                path: path
                    .as_deref()
                    .map(relative_path)
                    .transpose()?
                    .flatten()
                    .map(str::to_owned),
                token_secret,
            })
        }
        PluginSource::Npm { package, version } => SourceSpec::Npm(NpmSpec {
            package: package.clone(),
            version: version.clone(),
            path: None,
        }),
        PluginSource::Unsupported { kind } => {
            return Err(SourceError::Invalid(format!(
                "plugin source {} is not supported",
                safe_kind(kind)
            )));
        }
    };
    spec.validate()?;
    Ok(spec)
}

fn relative_spec(
    at: &CatalogLocation,
    pin: &Pin,
    path: Option<&str>,
) -> Result<SourceSpec, SourceError> {
    match at {
        CatalogLocation::Github(catalog) => {
            let Pin::Github { sha, .. } = pin else {
                return Err(SourceError::Invalid(
                    "relative plugin source requires a GitHub catalog pin".into(),
                ));
            };
            let mut spec = catalog.clone();
            spec.reference = Some(sha.clone());
            let base = catalog.path.as_deref();
            validate_path(base)?;
            let base = base.map(|base| base.strip_suffix('/').unwrap_or(base));
            spec.path = match (base, path) {
                (Some(base), Some(path)) => Some(format!("{base}/{path}")),
                (base, path) => base.or(path).map(str::to_owned),
            };
            Ok(SourceSpec::Github(spec))
        }
        CatalogLocation::Local(catalog) => {
            let base = Path::new(&catalog.path);
            if !base.is_absolute() {
                return Err(SourceError::Invalid("local path must be absolute".into()));
            }
            let path = path.map_or_else(|| base.to_path_buf(), |path| base.join(path));
            Ok(SourceSpec::Local(LocalSpec {
                path: path
                    .into_os_string()
                    .into_string()
                    .expect("UTF-8 path components"),
            }))
        }
    }
}
