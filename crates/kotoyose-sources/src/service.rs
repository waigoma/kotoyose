//! インポート処理の組み立て。

use std::path::Path;

use async_trait::async_trait;
use kotoyose_domain::SkillLimits;
use semver::Version;

use crate::{
    archive::extract_tar_gz,
    bundle::{Bundle, LayoutHint, interpret},
    error::{SourceError, Token},
    github,
    http::SourceHttp,
    marketplace::{Catalog, CatalogPlugin, PluginSource, concrete_spec, parse_catalog},
    model::{
        CatalogLocation, GithubSpec, LocalSpec, MarketplaceSpec, NpmSpec, NpmTracking, Pin,
        Provenance, Resolved, SourceRecord, SourceSpec, UpdateState,
    },
    npm,
    policy::{Endpoints, Limits},
    tree::{FileTree, Skipped},
};

const CATALOG_PATH: &str = ".claude-plugin/marketplace.json";
const ARCHIVE_STRIP: usize = 1;
const LATEST: &str = "latest";

type FetchedTree<'a> = ((FileTree, Vec<Skipped>), &'a str);

/// ローカルの読み取り権限とファイル選別を呼び出し側に委ねる。
#[async_trait]
pub trait LocalReader: Send + Sync {
    /// 絶対パスのフォルダを読み取り、検証済みツリーと除外された項目を返す。
    async fn read(&self, path: &str) -> Result<(FileTree, Vec<Skipped>), SourceError>;
}

/// 取得元の解決、固定版の取得、プレビュー、更新確認を行う。
pub struct SourceClient {
    http: SourceHttp,
}

impl SourceClient {
    /// 指定した宛先に既定の取得上限を適用する。
    pub fn new(endpoints: Endpoints) -> Self {
        Self::with_limits(endpoints, Limits::DEFAULT)
    }

    /// 指定した宛先と取得上限を各操作に適用する。
    pub fn with_limits(endpoints: Endpoints, limits: Limits) -> Self {
        Self {
            http: SourceHttp::new(endpoints, limits),
        }
    }

    /// 同じ宛先に、設定の Skill 上限を重ねた取得クライアントを返す。使用時の設定を反映するために使う。
    pub fn with_skill_limits(&self, skill: SkillLimits) -> Self {
        Self::with_limits(
            self.http.endpoints().clone(),
            self.http.limits().applying(skill),
        )
    }

    /// 現在のカタログと、その取得内容を固定するピンを返す。
    pub async fn catalog(
        &self,
        at: &CatalogLocation,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<(Catalog, Pin), SourceError> {
        self.read_catalog(at, None, token, local)
            .await
            .map_err(|err| err.redacted(token))
    }

    async fn read_catalog(
        &self,
        at: &CatalogLocation,
        pinned: Option<&Pin>,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<(Catalog, Pin), SourceError> {
        match at {
            CatalogLocation::Github(spec) => {
                spec.validate()?;
                let pin = match pinned {
                    Some(pin @ Pin::Github { .. }) => pin.clone(),
                    Some(_) => return Err(SourceError::Mismatch),
                    None => github::resolve(&self.http, spec, token).await?,
                };
                let sha = github_sha(&pin)?;
                let path = match spec.path.as_deref() {
                    Some(base) => format!("{}/{CATALOG_PATH}", base.trim_end_matches('/')),
                    None => CATALOG_PATH.into(),
                };
                let bytes = github::raw_file(&self.http, &spec.repo, sha, &path, token).await?;
                Ok((parse_catalog(&bytes)?, pin))
            }
            CatalogLocation::Local(spec) => {
                SourceSpec::Local(spec.clone()).validate()?;
                let (tree, _) = local.read(&spec.path).await?;
                let pin = content_pin(&tree);
                if let Some(pinned) = pinned {
                    verify_content(pinned, &pin)?;
                }
                let bytes = tree
                    .get(CATALOG_PATH)
                    .ok_or_else(|| SourceError::NotFound(CATALOG_PATH.into()))?;
                if bytes.len() as u64 > self.http.limits().catalog_bytes {
                    return Err(SourceError::TooLarge("catalog".into()));
                }
                Ok((parse_catalog(bytes)?, pin))
            }
        }
    }

    /// 取得元を検証し、カタログを含めてプレビュー対象の版を固定する。
    pub async fn resolve(
        &self,
        origin: &SourceSpec,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<Resolved, SourceError> {
        self.resolve_inner(origin, token, local)
            .await
            .map_err(|err| err.redacted(token))
    }

    async fn resolve_inner(
        &self,
        origin: &SourceSpec,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<Resolved, SourceError> {
        origin.validate()?;
        let (concrete, catalog_pin) = match origin {
            SourceSpec::Marketplace(spec) => {
                let (catalog, pin) = self.read_catalog(&spec.catalog, None, token, local).await?;
                (
                    concrete_spec(&spec.catalog, &pin, find_plugin(&catalog, spec)?)?,
                    Some(pin),
                )
            }
            spec => (spec.clone(), None),
        };
        let pin = match &concrete {
            SourceSpec::Github(spec) => github::resolve(&self.http, spec, token).await?,
            SourceSpec::Npm(spec) => {
                let (release, tracking) = npm::resolve(&self.http, spec).await?;
                Pin::Npm {
                    version: release.version,
                    integrity: release.integrity,
                    tracking,
                }
            }
            SourceSpec::Local(spec) => content_pin(&local.read(&spec.path).await?.0),
            SourceSpec::Marketplace(_) => return Err(SourceError::Mismatch),
        };
        Ok(Resolved {
            concrete,
            pin,
            catalog_pin,
        })
    }

    /// プレビューと取得元が一致することを検証し、固定版をバンドルに変換する。
    pub async fn fetch(
        &self,
        origin: &SourceSpec,
        resolved: &Resolved,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<Bundle, SourceError> {
        self.fetch_inner(origin, resolved, token, local)
            .await
            .map_err(|err| err.redacted(token))
    }

    async fn fetch_inner(
        &self,
        origin: &SourceSpec,
        resolved: &Resolved,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<Bundle, SourceError> {
        let hint = self.verify_origin(origin, resolved, token, local).await?;
        let ((tree, skipped), fallback) = self.fetch_tree(resolved, token, local).await?;
        interpret(tree, skipped, hint, fallback, self.http.limits())
    }

    async fn verify_origin(
        &self,
        origin: &SourceSpec,
        resolved: &Resolved,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<LayoutHint, SourceError> {
        origin.validate()?;
        resolved.concrete.validate()?;
        match origin {
            SourceSpec::Marketplace(spec) => {
                let pin = resolved.catalog_pin.as_ref().ok_or(SourceError::Mismatch)?;
                let (catalog, _) = self
                    .read_catalog(&spec.catalog, Some(pin), token, local)
                    .await?;
                let plugin = find_plugin(&catalog, spec).map_err(|_| SourceError::Mismatch)?;
                if concrete_spec(&spec.catalog, pin, plugin)? != resolved.concrete {
                    return Err(SourceError::Mismatch);
                }
                Ok(LayoutHint::Plugin)
            }
            origin => {
                if origin.identity() != resolved.concrete.identity() {
                    return Err(SourceError::Mismatch);
                }
                Ok(LayoutHint::Auto)
            }
        }
    }

    async fn fetch_tree<'a>(
        &self,
        resolved: &'a Resolved,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<FetchedTree<'a>, SourceError> {
        let limits = self.http.limits();
        let fetched = match &resolved.concrete {
            SourceSpec::Github(GithubSpec { repo, path, .. }) => {
                let sha = github_sha(&resolved.pin)?;
                let bytes = github::tarball(&self.http, repo, sha, token).await?;
                let select = path.as_deref().unwrap_or_default();
                (
                    extract_tar_gz(&bytes, ARCHIVE_STRIP, select, limits)?,
                    fallback_name(select, repo),
                )
            }
            SourceSpec::Npm(spec) => {
                let Pin::Npm {
                    version, integrity, ..
                } = &resolved.pin
                else {
                    return Err(SourceError::Mismatch);
                };
                let exact = NpmSpec {
                    version: Some(version.clone()),
                    ..spec.clone()
                };
                Version::parse(version).map_err(|_| SourceError::Mismatch)?;
                let (release, _) = npm::resolve(&self.http, &exact).await?;
                if release.integrity != *integrity {
                    return Err(SourceError::Integrity);
                }
                let bytes = npm::download(&self.http, &release).await?;
                let select = spec.path.as_deref().unwrap_or_default();
                (
                    extract_tar_gz(&bytes, ARCHIVE_STRIP, select, limits)?,
                    fallback_name(select, &spec.package),
                )
            }
            SourceSpec::Local(LocalSpec { path }) => {
                let (tree, skipped) = local.read(path).await?;
                verify_content(&resolved.pin, &content_pin(&tree))?;
                let name = Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default();
                ((tree, skipped), name)
            }
            SourceSpec::Marketplace(_) => return Err(SourceError::Mismatch),
        };
        Ok(fetched)
    }

    /// 更新の有無を調べ、失敗時は理由を含む Unknown を返す。
    pub async fn check(
        &self,
        record: &SourceRecord,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> UpdateState {
        self.check_inner(record, token, local)
            .await
            .unwrap_or_else(|err| UpdateState::Unknown {
                reason: err.redacted(token).to_string(),
            })
    }

    async fn check_inner(
        &self,
        record: &SourceRecord,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<UpdateState, SourceError> {
        record.origin.validate()?;
        match &record.provenance {
            Provenance::Declared => match &record.origin {
                SourceSpec::Github(spec) => github::declared_check(&self.http, spec, token).await,
                SourceSpec::Npm(spec) => {
                    let installed = match spec.version.as_deref() {
                        Some(value) if Version::parse(value).is_err() => {
                            Some(npm::latest_version(&self.http, &spec.package, value).await?)
                        }
                        value => value.map(str::to_owned),
                    };
                    self.check_npm(spec, LATEST, installed.as_deref()).await
                }
                SourceSpec::Local(_) | SourceSpec::Marketplace(_) => Err(SourceError::Invalid(
                    "declared source does not identify a tracked version".into(),
                )),
            },
            Provenance::Imported { resolved, .. } => {
                if let SourceSpec::Marketplace(spec) = &record.origin {
                    return self.check_marketplace(spec, resolved, token, local).await;
                }
                if record.origin.identity() != resolved.concrete.identity() {
                    return Err(SourceError::Mismatch);
                }
                self.check_concrete(&resolved.concrete, &resolved.pin, token, local)
                    .await
            }
        }
    }

    async fn check_marketplace(
        &self,
        spec: &MarketplaceSpec,
        resolved: &Resolved,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<UpdateState, SourceError> {
        let (catalog, head) = self.read_catalog(&spec.catalog, None, token, local).await?;
        let plugin = find_plugin(&catalog, spec)?;
        let pinned = resolved.catalog_pin.as_ref().ok_or(SourceError::Mismatch)?;
        // 相対 GitHub ソースでは、カタログの SHA の変化を取得先の変更と区別する。
        let concrete = concrete_spec(&spec.catalog, pinned, plugin)?;
        if concrete != resolved.concrete {
            let latest = concrete_spec(&spec.catalog, &head, plugin)?.label();
            return Ok(UpdateState::Available {
                latest: format!("catalog now points to {latest}"),
            });
        }
        if let (PluginSource::Relative(_), SourceSpec::Github(_)) = (&plugin.source, &concrete) {
            return self.check_concrete(&concrete, pinned, token, local).await;
        }
        self.check_concrete(&concrete, &resolved.pin, token, local)
            .await
    }

    async fn check_concrete(
        &self,
        concrete: &SourceSpec,
        pin: &Pin,
        token: Option<&Token>,
        local: &dyn LocalReader,
    ) -> Result<UpdateState, SourceError> {
        concrete.validate()?;
        match (concrete, pin) {
            (SourceSpec::Github(spec), Pin::Github { .. }) => {
                github::check(&self.http, spec, pin, token).await
            }
            (
                SourceSpec::Npm(spec),
                Pin::Npm {
                    version, tracking, ..
                },
            ) => {
                let tag = match tracking {
                    NpmTracking::Exact => LATEST,
                    NpmTracking::DistTag { name } => name,
                };
                self.check_npm(spec, tag, Some(version)).await
            }
            (SourceSpec::Local(spec), Pin::Content { .. }) => {
                let current = content_pin(&local.read(&spec.path).await?.0);
                Ok(if current == *pin {
                    UpdateState::UpToDate
                } else {
                    UpdateState::Available {
                        latest: current.display(),
                    }
                })
            }
            _ => Err(SourceError::Mismatch),
        }
    }

    async fn check_npm(
        &self,
        spec: &NpmSpec,
        tag: &str,
        installed: Option<&str>,
    ) -> Result<UpdateState, SourceError> {
        let latest = npm::latest_version(&self.http, &spec.package, tag).await?;
        let Some(installed) = installed else {
            return Ok(UpdateState::Unpinned { latest });
        };
        let parse = |s: &str| {
            Version::parse(s).map_err(|_| SourceError::Invalid("invalid npm version".into()))
        };
        Ok(
            if parse(&latest)?.cmp_precedence(&parse(installed)?).is_gt() {
                UpdateState::Available { latest }
            } else {
                UpdateState::UpToDate
            },
        )
    }
}

fn find_plugin<'a>(
    catalog: &'a Catalog,
    spec: &MarketplaceSpec,
) -> Result<&'a CatalogPlugin, SourceError> {
    catalog
        .plugins
        .iter()
        .find(|plugin| plugin.name == spec.plugin)
        .ok_or_else(|| SourceError::NotFound("marketplace plugin not found".into()))
}

fn github_sha(pin: &Pin) -> Result<&str, SourceError> {
    match pin {
        Pin::Github { sha, .. } if github::is_sha(sha) => Ok(sha),
        _ => Err(SourceError::Mismatch),
    }
}

fn content_pin(tree: &FileTree) -> Pin {
    Pin::Content {
        sha256: tree.digest(),
    }
}

fn verify_content(expected: &Pin, actual: &Pin) -> Result<(), SourceError> {
    match expected {
        Pin::Content { .. } if expected == actual => Ok(()),
        Pin::Content { .. } => Err(SourceError::Changed),
        _ => Err(SourceError::Mismatch),
    }
}

fn fallback_name<'a>(select: &'a str, root: &'a str) -> &'a str {
    let path = if select.is_empty() { root } else { select };
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}
