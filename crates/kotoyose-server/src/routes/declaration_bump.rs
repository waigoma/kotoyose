//! 宣言が許可する HTTPS ホストだけから取得し、版と配布物のハッシュを更新する。
use crate::{auth::RequireAdmin, error::AppError, state::AppState};
use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, request::Parts},
};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, SocketAddr},
    time::Duration,
};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BumpBody {
    version: String,
    #[serde(default)]
    apply: bool,
    #[serde(default)]
    url_overrides: BTreeMap<String, Vec<String>>,
}
fn invalid(message: &str) -> AppError {
    AppError::new(StatusCode::UNPROCESSABLE_ENTITY, message)
}
fn public_address(ip: IpAddr) -> bool {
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
async fn hash_url(url: &str, hosts: &[String]) -> Result<String, AppError> {
    let mut url = reqwest::Url::parse(url).map_err(|_| invalid("invalid artifact URL"))?;
    let original = url
        .host_str()
        .ok_or_else(|| invalid("missing download host"))?
        .to_owned();
    for _ in 0..5 {
        let host = url
            .host_str()
            .ok_or_else(|| invalid("missing download host"))?;
        if url.scheme() != "https"
            || host != original
            || !hosts.iter().any(|allowed| allowed == host)
            || url.port().is_some_and(|p| p != 443)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid("artifact URL is outside declared HTTPS hosts"));
        }
        let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, 443))
            .await
            .map_err(|_| invalid("download DNS failed"))?
            .collect();
        if addresses.is_empty() || addresses.iter().any(|addr| !public_address(addr.ip())) {
            return Err(invalid("download DNS is not public"));
        }
        // 検査したアドレスへ接続を固定し、環境 proxy と redirect による境界迂回を防ぐ。
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(host, &addresses)
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|_| invalid("download client failed"))?;
        let response = client
            .get(url.clone())
            .header("accept-encoding", "identity")
            .send()
            .await
            .map_err(|_| invalid("artifact download failed"))?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| invalid("invalid download redirect"))?;
            url = url
                .join(location)
                .map_err(|_| invalid("invalid download redirect"))?;
            continue;
        }
        if response.status() != StatusCode::OK {
            return Err(invalid("artifact download failed"));
        }
        let mut size = 0u64;
        let mut hash = Sha256::new();
        let mut body = response.bytes_stream();
        while let Some(chunk) = body.next().await {
            let bytes = chunk.map_err(|_| invalid("artifact body failed"))?;
            size += bytes.len() as u64;
            if size > 256 * 1024 * 1024 {
                return Err(invalid("artifact exceeds limit"));
            }
            hash.update(bytes);
        }
        if size == 0 {
            return Err(invalid("empty artifact"));
        }
        return Ok(hex::encode(hash.finalize()));
    }
    Err(invalid("too many artifact redirects"))
}
pub async fn bump(
    _admin: RequireAdmin,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    parts: Parts,
    Json(body): Json<BumpBody>,
) -> Result<Json<Value>, AppError> {
    bump_with_hasher(state, id, parts, body, |url, hosts| async move {
        hash_url(&url, &hosts).await
    })
    .await
}

async fn bump_with_hasher<F, Fut>(
    state: Arc<AppState>,
    id: String,
    parts: Parts,
    body: BumpBody,
    hasher: F,
) -> Result<Json<Value>, AppError>
where
    F: Fn(String, Vec<String>) -> Fut,
    Fut: std::future::Future<Output = Result<String, AppError>>,
{
    super::chat::require_admin_csrf(&parts)?;
    semver::Version::parse(&body.version).map_err(|_| invalid("invalid version"))?;
    let old = state
        .declarations
        .read()
        .await
        .iter()
        .find(|d| d.id == id)
        .cloned()
        .or_else(|| {
            kotoyose_protocol::bundled_declarations()
                .into_iter()
                .find(|d| d.id == id)
        })
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "declaration not found"))?;
    if old
        .platforms
        .iter()
        .all(|platform| platform.install.is_none())
    {
        return Err(invalid("declaration has no pinned install"));
    }
    let mut document: Value =
        serde_json::from_str(&old.document).map_err(|_| invalid("invalid declaration"))?;
    let platforms = document["platforms"]
        .as_object_mut()
        .ok_or_else(|| invalid("missing platforms"))?;
    for key in body.url_overrides.keys() {
        let platform = platforms
            .get(key)
            .ok_or_else(|| invalid("unknown platform override"))?;
        if platform.get("install").is_none() {
            return Err(invalid("platform override requires a pinned install"));
        }
    }
    for (key, platform) in platforms.iter_mut() {
        let Some(pin) = platform.get_mut("install") else {
            continue;
        };
        let urls = if let Some(urls) = body.url_overrides.get(key) {
            urls.clone()
        } else {
            let urls = pin["urls"]
                .as_array()
                .ok_or_else(|| invalid("missing URLs"))?;
            if !urls
                .iter()
                .any(|url| url.as_str().is_some_and(|u| u.contains(&old.version)))
            {
                return Err(invalid("URL override required"));
            }
            urls.iter()
                .map(|url| {
                    url.as_str()
                        .unwrap_or_default()
                        .replace(&old.version, &body.version)
                })
                .collect()
        };
        if urls.is_empty()
            || urls.len() > 4
            || urls.iter().collect::<BTreeSet<_>>().len() != urls.len()
        {
            return Err(invalid("invalid download URLs"));
        }
        pin["version"] = json!(body.version);
        pin["urls"] = json!(urls);
    }
    // 全 URL と宣言を検証した後でのみネットワークへ接続する。
    let preview = serde_json::to_vec(&document).map_err(|_| invalid("encode failed"))?;
    if kotoyose_protocol::parse_declaration(&preview).is_err() {
        document
            .as_object_mut()
            .expect("document")
            .remove("native_skill_layout");
    }
    kotoyose_protocol::parse_declaration(
        &serde_json::to_vec(&document).map_err(|_| invalid("encode failed"))?,
    )
    .map_err(|_| invalid("invalid updated declaration"))?;
    let mut results = Vec::new();
    for (key, platform) in document["platforms"].as_object_mut().expect("platforms") {
        let Some(pin) = platform.get_mut("install") else {
            continue;
        };
        let mut hash = None;
        for url in pin["urls"].as_array().expect("URLs") {
            if let Ok(value) = hasher(
                url.as_str().expect("URL").to_owned(),
                old.download_hosts.clone(),
            )
            .await
            {
                hash = Some(value);
                break;
            }
        }
        let hash = hash.ok_or_else(|| invalid("artifact download failed"))?;
        pin["sha256"] = json!(hash);
        results.push(json!({"platform":key,"sha256":hash,"urls":pin["urls"]}));
    }
    let text = serde_json::to_string_pretty(&document).map_err(|_| invalid("encode failed"))?;
    let updated = kotoyose_protocol::parse_declaration(text.as_bytes())
        .map_err(|_| invalid("updated declaration failed validation"))?;
    let digest = updated.sha256.clone();
    let warnings = state.config.read().await.warnings();
    let mut rows = state.declarations.write().await;
    if body.apply {
        if let Some(current) = rows.iter().find(|d| d.id == id)
            && current.sha256 != old.sha256
        {
            return Err(AppError::new(
                StatusCode::CONFLICT,
                "declaration changed during download",
            ));
        }
        crate::state::persist_declaration(&state.declarations_dir, &id, Some(&updated))?;
        rows.retain(|d| d.id != id && d.profile_id != updated.profile_id);
        rows.push(updated);
    }
    let result = json!({"version":body.version,"document":text,"sha256":digest,"applied":body.apply,"platforms":results,"catalog":super::admin_api::catalog(&rows, &warnings)});
    drop(rows);
    if body.apply {
        super::admin_api::push_declarations(state.clone());
    }
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn bump_apply_persists_new_document() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let mut state = AppState::new(
            kotoyose_domain::ConfigV2::default(),
            None,
            kotoyose_storage::StoragePool::memory(),
            crate::auth::AdminAuthConfig::new("admin", None),
            None,
        );
        Arc::get_mut(&mut state).unwrap().declarations_dir =
            dir.path().join("provider-declarations");
        let old = kotoyose_protocol::bundled_declarations()
            .into_iter()
            .find(|d| d.id == "grok-build")
            .unwrap();
        state.declarations.write().await.clear();
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("http://localhost/admin/provider-declarations/grok-build/bump-version")
            .header("origin", "http://localhost")
            .header("x-kotoyose-admin", "1")
            .body(())
            .unwrap();
        let (parts, _) = request.into_parts();
        let Json(result) = bump_with_hasher(
            state.clone(),
            old.id.clone(),
            parts,
            BumpBody {
                version: "99.0.0".into(),
                apply: true,
                url_overrides: BTreeMap::new(),
            },
            |_, _| async { Ok("ab".repeat(32)) },
        )
        .await
        .unwrap();
        let raw = std::fs::read(state.declarations_dir.join("grok-build.json")).unwrap();
        let saved = kotoyose_protocol::parse_declaration(&raw).unwrap();
        assert_eq!(saved.document, result["document"].as_str().unwrap());
        assert_eq!(saved.sha256, result["sha256"].as_str().unwrap());
        assert_ne!(saved.sha256, old.sha256);
        assert_eq!(state.declarations.read().await[0].sha256, saved.sha256);
    }
}
