//! GitHub REST API からの取得と更新確認。

use bytes::Bytes;
use semver::Version;
use serde::{Deserialize, de::DeserializeOwned};
use url::Url;

use crate::{
    error::{SourceError, Token},
    http::SourceHttp,
    model::{GithubSpec, GithubTracking, Pin, UpdateState, validate_repo},
};

const JSON: &str = "application/vnd.github+json";
const SHA: &str = "application/vnd.github.sha";
const RAW: &str = "application/vnd.github.raw+json";
const SHORT_SHA_LEN: usize = 7;
const COMPARE_FILE_LIMIT: usize = 300;

/// リポジトリの既定ブランチ、タグ、ブランチ、または完全な SHA をコミットに固定する。
pub async fn resolve(
    http: &SourceHttp,
    spec: &GithubSpec,
    token: Option<&Token>,
) -> Result<Pin, SourceError> {
    spec.validate()?;
    let api = Repository::new(http, &spec.repo, token)?;
    let (sha, tracking) = match spec.reference.as_deref() {
        None => {
            let name = api.default_branch().await?;
            let sha = api
                .confirm_repo_on_404(api.branch_head(&name).await)
                .await?;
            (sha, GithubTracking::Branch { name })
        }
        Some(reference) => match api.resolve_reference(reference).await {
            Err(SourceError::NotFound(_)) => {
                api.metadata().await?;
                return Err(SourceError::NotFound(format!("reference {reference}")).redacted(token));
            }
            result => result?,
        },
    };
    Ok(Pin::Github { sha, tracking })
}

/// 固定したコミットのアーカイブを取得する。リダイレクト先の認証とバイト上限は取得ポリシーに従う。
pub async fn tarball(
    http: &SourceHttp,
    repo: &str,
    sha: &str,
    token: Option<&Token>,
) -> Result<Bytes, SourceError> {
    let api = Repository::new(http, repo, token)?;
    let result = http
        .get(
            api.url(&["tarball", sha])?,
            JSON,
            token,
            http.limits().download_bytes,
            "repository archive",
        )
        .await;
    api.confirm_repo_on_404(result).await
}

/// 指定したリポジトリ内の相対パスから、カタログのバイト上限までファイルを取得する。
pub async fn raw_file(
    http: &SourceHttp,
    repo: &str,
    sha: &str,
    path: &str,
    token: Option<&Token>,
) -> Result<Bytes, SourceError> {
    let api = Repository::new(http, repo, token)?;
    let segments: Vec<_> = std::iter::once("contents").chain(path.split('/')).collect();
    let mut url = api.url(&segments)?;
    url.query_pairs_mut().append_pair("ref", sha);
    let result = http
        .get(url, RAW, token, http.limits().catalog_bytes, "catalog")
        .await;
    api.confirm_repo_on_404(result).await
}

/// GitHub の固定版を追跡対象の現行版と比較する。フォルダ指定があれば、その配下の変更を調べる。
pub async fn check(
    http: &SourceHttp,
    spec: &GithubSpec,
    pin: &Pin,
    token: Option<&Token>,
) -> Result<UpdateState, SourceError> {
    spec.validate()?;
    let Pin::Github { sha, tracking } = pin else {
        return Err(SourceError::Mismatch);
    };
    let api = Repository::new(http, &spec.repo, token)?;
    let branch = match tracking {
        GithubTracking::Tag { name } => return api.check_tag(Some(name)).await,
        GithubTracking::Branch { name } => name.clone(),
        GithubTracking::Commit => api.default_branch().await?,
    };
    let head = api
        .confirm_repo_on_404(api.branch_head(&branch).await)
        .await?;
    api.confirm_repo_on_404(api.compare(sha, &head, spec.path.as_deref()).await)
        .await
}

/// 宣言された参照を最新タグと比較し、参照の指定がなければ Unpinned を返す。
pub async fn declared_check(
    http: &SourceHttp,
    spec: &GithubSpec,
    token: Option<&Token>,
) -> Result<UpdateState, SourceError> {
    spec.validate()?;
    Repository::new(http, &spec.repo, token)?
        .check_tag(spec.reference.as_deref())
        .await
}

struct Repository<'a> {
    http: &'a SourceHttp,
    token: Option<&'a Token>,
    base: Url,
}

impl<'a> Repository<'a> {
    fn new(
        http: &'a SourceHttp,
        repo: &str,
        token: Option<&'a Token>,
    ) -> Result<Self, SourceError> {
        validate_repo(repo)?;
        let mut base = http.endpoints().github_api.clone();
        append_segments(&mut base, &["repos"])?;
        let (owner, name) = repo.split_once('/').expect("validated repository");
        append_segments(&mut base, &[owner, name])?;
        Ok(Self { http, token, base })
    }

    fn url(&self, segments: &[&str]) -> Result<Url, SourceError> {
        let mut url = self.base.clone();
        append_segments(&mut url, segments)?;
        Ok(url)
    }

    async fn json_body(&self, url: Url) -> Result<Bytes, SourceError> {
        self.http
            .get(
                url,
                JSON,
                self.token,
                self.http.limits().json_bytes,
                "GitHub metadata",
            )
            .await
    }

    async fn json<T: DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        serde_json::from_slice(&self.json_body(url).await?).map_err(|_| invalid_response())
    }

    async fn metadata(&self) -> Result<Bytes, SourceError> {
        match self.json_body(self.base.clone()).await {
            Err(SourceError::NotFound(_)) => Err(SourceError::repo_not_found()),
            result => result,
        }
    }

    async fn confirm_repo_on_404<T>(
        &self,
        result: Result<T, SourceError>,
    ) -> Result<T, SourceError> {
        // 下位リソースの 404 は、リポジトリそのものが見えない場合にも返る。
        if matches!(&result, Err(SourceError::NotFound(_))) {
            self.metadata().await?;
        }
        result
    }

    async fn default_branch(&self) -> Result<String, SourceError> {
        let metadata: Metadata =
            serde_json::from_slice(&self.metadata().await?).map_err(|_| invalid_response())?;
        Ok(metadata.default_branch)
    }

    fn ref_url(&self, namespace: &str, name: &str) -> Result<Url, SourceError> {
        let segments: Vec<_> = ["git", "ref", namespace]
            .into_iter()
            .chain(name.split('/'))
            .collect();
        self.url(&segments)
    }

    async fn branch_head(&self, name: &str) -> Result<String, SourceError> {
        let branch: GitRef = self.json(self.ref_url("heads", name)?).await?;
        checked_sha(&branch.object.sha)
    }

    async fn commit_sha(&self, reference: &str) -> Result<String, SourceError> {
        let bytes = self
            .http
            .get(
                self.url(&["commits", reference])?,
                SHA,
                self.token,
                self.http.limits().json_bytes,
                "GitHub commit",
            )
            .await?;
        checked_sha(
            std::str::from_utf8(&bytes)
                .map_err(|_| invalid_response())?
                .trim(),
        )
    }

    async fn resolve_reference(
        &self,
        reference: &str,
    ) -> Result<(String, GithubTracking), SourceError> {
        if is_sha(reference) {
            return Ok((self.commit_sha(reference).await?, GithubTracking::Commit));
        }
        let tag = self
            .http
            .get(
                self.ref_url("tags", reference)?,
                JSON,
                self.token,
                self.http.limits().json_bytes,
                "GitHub tag",
            )
            .await;
        let name = reference.to_owned();
        match tag {
            Ok(_) => Ok((
                self.commit_sha(&format!("refs/tags/{reference}")).await?,
                GithubTracking::Tag { name },
            )),
            Err(SourceError::NotFound(_)) => Ok((
                self.branch_head(reference).await?,
                GithubTracking::Branch { name },
            )),
            Err(error) => Err(error),
        }
    }

    async fn compare(
        &self,
        installed: &str,
        head: &str,
        path: Option<&str>,
    ) -> Result<UpdateState, SourceError> {
        if !is_sha(installed) {
            return Err(SourceError::Invalid("invalid installed GitHub SHA".into()));
        }
        let range = format!("{installed}...{head}");
        let result: Comparison = self.json(self.url(&["compare", &range])?).await?;
        let changed = match path {
            None => result.ahead_by > 0,
            // 不完全な一覧から、対象フォルダに変更がないとは判定できない。
            Some(_) if result.truncated => true,
            Some(path) => {
                let prefix = format!("{}/", path.trim_end_matches('/'));
                let files = result.files.ok_or_else(invalid_response)?;
                files.len() >= COMPARE_FILE_LIMIT
                    || files.iter().any(|file| file.filename.starts_with(&prefix))
            }
        };
        Ok(if changed {
            UpdateState::Available {
                latest: head[..SHORT_SHA_LEN].into(),
            }
        } else {
            UpdateState::UpToDate
        })
    }

    async fn latest_tag(&self) -> Result<String, SourceError> {
        match self
            .json::<Release>(self.url(&["releases", "latest"])?)
            .await
        {
            Ok(release) => Ok(release.tag_name),
            Err(SourceError::NotFound(_)) => {
                let mut url = self.url(&["tags"])?;
                url.query_pairs_mut().append_pair("per_page", "100");
                let tags: Vec<Tag> = self.confirm_repo_on_404(self.json(url).await).await?;
                tags.into_iter()
                    .filter_map(|tag| tag_version(&tag.name).map(|version| (version, tag.name)))
                    .max_by(|(a, _), (b, _)| a.cmp_precedence(b))
                    .map(|(_, name)| name)
                    .ok_or_else(|| {
                        SourceError::NotFound("no GitHub release or semver tag found".into())
                    })
            }
            Err(error) => Err(error),
        }
    }

    async fn check_tag(&self, installed: Option<&str>) -> Result<UpdateState, SourceError> {
        let latest = self.latest_tag().await?;
        Ok(match installed {
            None => UpdateState::Unpinned { latest },
            Some(installed) => {
                let newer = match (tag_version(installed), tag_version(&latest)) {
                    (Some(installed), Some(latest)) => latest.cmp_precedence(&installed).is_gt(),
                    _ => latest != installed,
                };
                if newer {
                    UpdateState::Available { latest }
                } else {
                    UpdateState::UpToDate
                }
            }
        })
    }
}

fn append_segments(url: &mut Url, segments: &[&str]) -> Result<(), SourceError> {
    // URL ライブラリはドットセグメントを無視するため、送信前に拒否する。
    if segments.iter().any(|part| matches!(*part, "" | "." | "..")) {
        return Err(SourceError::Invalid("invalid GitHub API path".into()));
    }
    url.path_segments_mut()
        .map_err(|_| SourceError::Invalid("invalid GitHub API URL".into()))?
        .pop_if_empty()
        .extend(segments);
    Ok(())
}

pub(crate) fn is_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn checked_sha(value: &str) -> Result<String, SourceError> {
    if is_sha(value) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err(invalid_response())
    }
}

fn tag_version(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

fn invalid_response() -> SourceError {
    SourceError::Invalid("invalid GitHub API response".into())
}

#[derive(Deserialize)]
struct Metadata {
    default_branch: String,
}

#[derive(Deserialize)]
struct GitRef {
    object: GitObject,
}

#[derive(Deserialize)]
struct GitObject {
    sha: String,
}

#[derive(Deserialize)]
struct Comparison {
    ahead_by: u64,
    #[serde(default, alias = "files_truncated")]
    truncated: bool,
    files: Option<Vec<ChangedFile>>,
}

#[derive(Deserialize)]
struct ChangedFile {
    filename: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
}
