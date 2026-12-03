//! インポート先の許可ルールと読み取り上限。

use std::time::Duration;

use url::Url;

/// 許可する URL スキーム。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Https,
    Http,
}

/// 宛先に適用できる認証。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthScope {
    GithubToken,
    Anonymous,
}

/// 接続時に許可する IP アドレスの範囲。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressRule {
    PublicOnly,
    LoopbackOnly,
}

/// オリジンとパス接頭辞に対する許可ルール。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostRule {
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    pub path_prefix: String,
    pub auth: AuthScope,
    pub addresses: AddressRule,
}

/// 取得 API のベース URL とリクエスト先の許可ルール。
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub github_api: Url,
    pub npm_registry: Url,
    pub rules: Vec<HostRule>,
}

impl Endpoints {
    /// 公開 GitHub と npm レジストリへの HTTPS 接続を許可する。
    pub fn public() -> Self {
        const GITHUB_API: &str = "api.github.com";
        const NPM_REGISTRY: &str = "registry.npmjs.org";
        let rules = [
            (GITHUB_API, AuthScope::GithubToken),
            ("codeload.github.com", AuthScope::Anonymous),
            (NPM_REGISTRY, AuthScope::Anonymous),
        ]
        .into_iter()
        .map(|(host, auth)| HostRule {
            scheme: Scheme::Https,
            host: host.into(),
            port: 443,
            path_prefix: "/".into(),
            auth,
            addresses: AddressRule::PublicOnly,
        })
        .collect();
        Self {
            github_api: Url::parse(&format!("https://{GITHUB_API}/")).unwrap(),
            npm_registry: Url::parse(&format!("https://{NPM_REGISTRY}/")).unwrap(),
            rules,
        }
    }

    /// テスト用の HTTP オリジン。接続先の IP はループバックに限定する。
    ///
    /// # Panics
    ///
    /// ベース URL にホストまたは既定ポートがない場合。
    pub fn loopback(base: &Url) -> Self {
        let rules = [
            ("/github/", AuthScope::GithubToken),
            ("/codeload/", AuthScope::Anonymous),
            ("/npm/", AuthScope::Anonymous),
        ]
        .into_iter()
        .map(|(path_prefix, auth)| HostRule {
            scheme: Scheme::Http,
            host: base.host_str().expect("test endpoint host").into(),
            port: base.port_or_known_default().expect("test endpoint port"),
            path_prefix: path_prefix.into(),
            auth,
            addresses: AddressRule::LoopbackOnly,
        })
        .collect();
        Self {
            github_api: base.join("/github/").unwrap(),
            npm_registry: base.join("/npm/").unwrap(),
            rules,
        }
    }

    /// URL に一致する最長のパス接頭辞のルールを返す。IP の判定は接続時に行う。
    pub fn rule_for(&self, url: &Url) -> Option<&HostRule> {
        let scheme = match url.scheme() {
            "https" => Scheme::Https,
            "http" => Scheme::Http,
            _ => return None,
        };
        if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
            return None;
        }
        self.rules
            .iter()
            .filter(|rule| {
                rule.scheme == scheme
                    && url.host_str() == Some(rule.host.as_str())
                    && url.port_or_known_default() == Some(rule.port)
                    && url.path().starts_with(&rule.path_prefix)
            })
            .max_by_key(|rule| rule.path_prefix.len())
    }
}

/// 取得、展開、ファイル選別の各段階に適用する上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub download_bytes: u64,
    pub json_bytes: u64,
    pub catalog_bytes: u64,
    pub scanned_bytes: u64,
    pub kept_bytes: usize,
    pub members: usize,
    pub file_bytes: usize,
    pub files_per_skill: usize,
    pub depth: usize,
    pub redirects: usize,
    pub timeout: Duration,
}

impl Limits {
    /// 本番の取得と Library 格納に適用する既定値。
    pub const DEFAULT: Self = Self {
        download_bytes: 64 * 1024 * 1024,
        json_bytes: 16 * 1024 * 1024,
        catalog_bytes: 1024 * 1024,
        scanned_bytes: 256 * 1024 * 1024,
        kept_bytes: 16 * 1024 * 1024,
        members: 20_000,
        file_bytes: 512 * 1024,
        files_per_skill: 256,
        depth: 8,
        redirects: 5,
        timeout: Duration::from_secs(60),
    };
}
