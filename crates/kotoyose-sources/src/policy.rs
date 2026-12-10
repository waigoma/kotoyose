//! インポート先の許可ルールと読み取り上限。

use std::{net::IpAddr, time::Duration};

use kotoyose_domain::SkillLimits;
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

    /// リリース API と配布 CDN への匿名 HTTPS 接続を許可する。
    pub fn releases() -> Self {
        let mut endpoints = Self::public();
        endpoints.rules = [
            "api.github.com",
            "github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com",
        ]
        .into_iter()
        .map(|host| HostRule {
            scheme: Scheme::Https,
            host: host.into(),
            port: 443,
            path_prefix: "/".into(),
            auth: AuthScope::Anonymous,
            addresses: AddressRule::PublicOnly,
        })
        .collect();
        endpoints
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
            ("/releases/", AuthScope::Anonymous),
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
    /// スキル内の相対パスの最大階層数。スキルのルートから数え、Library の格納上限と同じ値にする。
    pub depth: usize,
    /// ソース全体を読むときの最大階層数。スキルのルートより上 (`skills/<name>/` など) の分も含む。
    pub scan_depth: usize,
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
        kept_bytes: SkillLimits::DEFAULT.skill_bytes,
        members: 20_000,
        // Library と実行時の skill の 1 ファイルの既定上限 (SkillLimits::DEFAULT) と同じ値。
        file_bytes: SkillLimits::DEFAULT.file_bytes,
        files_per_skill: 256,
        depth: 8,
        // スキルのルートが 8 階層目までにあれば、その中の 8 階層まで読める。
        scan_depth: 16,
        redirects: 5,
        timeout: Duration::from_secs(60),
    };

    /// 設定の Skill 上限を適用した値。ダウンロード量と走査量は、保持できる量の 2 倍を下限にする。
    pub fn with_skill_limits(skill: SkillLimits) -> Self {
        Self::DEFAULT.applying(skill)
    }

    /// この上限に Skill 上限を重ねる。ダウンロード量と走査量は現在値を下回らない。
    pub fn applying(self, skill: SkillLimits) -> Self {
        let kept = skill.skill_bytes as u64;
        Self {
            download_bytes: self.download_bytes.max(2 * kept),
            scanned_bytes: self.scanned_bytes.max(2 * kept),
            kept_bytes: skill.skill_bytes,
            file_bytes: skill.file_bytes,
            ..self
        }
    }
}

/// 宣言アーティファクト取得と同じ基準で公開 IP アドレスを判定する。
pub fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_documentation()
                || ip.is_unspecified()
                || ip.is_multicast()
                || a == 0
                || a >= 240
                || (a == 100 && (64..=127).contains(&b))
                || (a == 198 && (b == 18 || b == 19))
                || (a == 192 && b == 0 && c == 0))
        }
        IpAddr::V6(ip) => ip
            .to_ipv4_mapped()
            .map(|ip| public_address(IpAddr::V4(ip)))
            .unwrap_or_else(|| {
                let s = ip.segments();
                s[0] & 0xe000 == 0x2000 && !(s[0] == 0x2001 && (s[1] == 0xdb8 || s[1] < 0x200))
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::public_address;

    #[test]
    fn public_address_classifies_ipv4_ipv6_and_mapped_addresses() {
        for (address, expected) in [
            ("10.0.0.1", false),
            ("127.0.0.1", false),
            ("169.254.1.1", false),
            ("100.64.0.1", false),
            ("fc00::1", false),
            ("fe80::1", false),
            ("::1", false),
            ("::ffff:127.0.0.1", false),
            ("::ffff:8.8.8.8", true),
            ("8.8.8.8", true),
            ("2606:4700::1111", true),
        ] {
            assert_eq!(
                public_address(address.parse().unwrap()),
                expected,
                "{address}"
            );
        }
    }
}
