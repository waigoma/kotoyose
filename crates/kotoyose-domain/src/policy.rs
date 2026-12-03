use crate::{
    Alias, ClientPolicy, ConfigV2, DomainError, Placement, Surface,
    approval::effective_alias_ceiling,
};

/// Unix・Windows・UNC・~/ を字句的に正規化する。環境変数や HOME は読まない。
/// Windows は ASCII の大小文字を同一視する。相対パス・root 外への遡行は拒否する。
/// symlink と実ファイルの境界確認は I/O を担当する呼び出し側の責任。
pub fn normalize_path(path: &str) -> Result<String, DomainError> {
    let invalid = || DomainError::Validation("expected an absolute, lexical path".into());
    if path.contains('\0') {
        return Err(invalid());
    }
    let windows =
        path.as_bytes().get(1) == Some(&b':') || path.starts_with("\\\\") || path.starts_with("//");
    let path = if windows {
        path.replace('\\', "/").to_ascii_lowercase()
    } else {
        path.to_owned()
    };
    let (prefix, rest) = if windows && path.as_bytes().get(1) == Some(&b':') {
        if !path.as_bytes()[0].is_ascii_alphabetic() || path.as_bytes().get(2) != Some(&b'/') {
            return Err(invalid());
        }
        (path[..3].to_owned(), &path[3..])
    } else if windows && path.starts_with("//") {
        let mut parts = path[2..].splitn(3, '/');
        let server = parts
            .next()
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .ok_or_else(invalid)?;
        let share = parts
            .next()
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .ok_or_else(invalid)?;
        (format!("//{server}/{share}/"), parts.next().unwrap_or(""))
    } else if path.starts_with('/') {
        ("/".into(), path.trim_start_matches('/'))
    } else if path == "~" || path.starts_with("~/") {
        ("~/".into(), path.strip_prefix("~/").unwrap_or(""))
    } else {
        return Err(invalid());
    };
    let mut components = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if components.pop().is_none() {
                    return Err(invalid());
                }
            }
            _ => {
                if windows && (part.contains(':') || part.ends_with('.') || part.ends_with(' ')) {
                    return Err(invalid());
                }
                components.push(part);
            }
        }
    }
    Ok(format!("{prefix}{}", components.join("/")))
}
/// 正規化後、ディレクトリ要素の境界を含めて root 内か判定する。
pub fn path_within(path: &str, root: &str) -> Result<bool, DomainError> {
    let path = normalize_path(path)?;
    let root = normalize_path(root)?;
    Ok(path == root || path.starts_with(&format!("{}/", root.trim_end_matches('/'))))
}
/// 未指定時は設定 cwd (または None) を返す。変更時は opt-in と許可 root を要求する。
pub fn validate_cwd(
    alias: &Alias,
    requested_cwd: Option<&str>,
) -> Result<Option<String>, DomainError> {
    let Some(requested) = requested_cwd else {
        return alias.cwd.as_deref().map(normalize_path).transpose();
    };
    let requested = normalize_path(requested)?;
    if alias
        .cwd
        .as_deref()
        .map(normalize_path)
        .transpose()?
        .as_ref()
        == Some(&requested)
    {
        return Ok(Some(requested));
    }
    if !alias.allow_cwd_override {
        return Err(DomainError::PermissionDenied(
            "cwd override disabled".into(),
        ));
    }
    for root in &alias.cwd_allowed_roots {
        if path_within(&requested, root)? {
            return Ok(Some(requested));
        }
    }
    Err(DomainError::PermissionDenied(
        "cwd outside allowed roots".into(),
    ))
}
/// 具体的な alias を認可する。pool 経由の許可・place・surface を照合する。
/// compose alias は事前に展開する。YAML から読み込む際は展開済みの設定が返る。
/// alias 設定の cwd は管理者の決定として信頼し、client workspace_roots では制限しない (v1 と同じ)。
/// リクエストで指定された cwd は別途 validate_cwd と client workspace_roots の両方で検証する。
pub fn authorize_alias<'a>(
    client: &ClientPolicy,
    alias_name: &str,
    config: &'a ConfigV2,
) -> Result<&'a Alias, DomainError> {
    let alias = config
        .aliases
        .get(alias_name)
        .ok_or_else(|| DomainError::NotFound("alias".into()))?;
    if alias.compose.is_some() && alias.connection.is_empty() {
        return Err(DomainError::Validation(
            "alias compose must be materialized before authorization".into(),
        ));
    }
    if !client_grants_alias(client, alias_name, config)
        || !client.places.contains(&alias.place)
        || !ceiling_allowed(client, effective_alias_ceiling(alias))
    {
        return Err(DomainError::PermissionDenied(
            "alias exceeds client policy".into(),
        ));
    }
    Ok(alias)
}
pub(crate) fn ceiling_allowed(client: &ClientPolicy, ceiling: Surface) -> bool {
    ceiling <= client.max_surface && (ceiling != Surface::Full || client.allow_full)
}
/// Scope は完全一致で確認する。空リストや未知の scope に暗黙の権限は与えない。
pub fn authorize_scope(client: &ClientPolicy, scope: &str) -> Result<(), DomainError> {
    if client.scopes.iter().any(|s| s == scope) {
        Ok(())
    } else {
        Err(DomainError::PermissionDenied("missing client scope".into()))
    }
}
/// 対象 alias または pool 全候補への履歴転送を検証する。
/// origin 未指定・不明時は安全側に倒し、学習リスクのある接続を拒否する。
pub fn check_handoff_data_policy(
    config: &ConfigV2,
    target_alias: &str,
    origin_hint: Option<&str>,
) -> Result<(), DomainError> {
    let mut pending = vec![target_alias];
    let mut visited = std::collections::BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        if let Some(pool) = config.pools.get(name) {
            if pool.candidates.is_empty() {
                return Err(DomainError::Validation("empty handoff pool".into()));
            }
            pending.extend(pool.candidates.iter().map(String::as_str));
            continue;
        }
        let alias = config
            .aliases
            .get(name)
            .ok_or_else(|| DomainError::NotFound("target alias".into()))?;
        let connection = config
            .connections
            .get(&alias.connection)
            .ok_or_else(|| DomainError::NotFound("connection".into()))?;
        if !connection.data_policy.can_send(origin_hint) {
            return Err(DomainError::PolicyViolation(
                "handoff requires no_training or explicitly public/personal origin".into(),
            ));
        }
    }
    // 無効な循環 pool だけで判定が成功することを防ぐ。
    if !visited
        .iter()
        .any(|name| config.aliases.contains_key(*name))
    {
        return Err(DomainError::Validation(
            "handoff pool has no aliases".into(),
        ));
    }
    Ok(())
}
pub(crate) fn client_grants_alias(client: &ClientPolicy, alias: &str, config: &ConfigV2) -> bool {
    let mut pending: Vec<&str> = client.aliases.iter().map(String::as_str).collect();
    let mut visited = std::collections::BTreeSet::new();
    while let Some(name) = pending.pop() {
        if name == "*" || name == alias {
            return true;
        }
        if visited.insert(name)
            && let Some(pool) = config.pools.get(name)
        {
            pending.extend(pool.candidates.iter().map(String::as_str));
        }
    }
    false
}

pub(crate) fn validate_placement(place: &Placement) -> Result<(), DomainError> {
    if let Placement::Child(name) = place
        && !crate::config::valid_slug(name)
    {
        return Err(DomainError::Validation("invalid child name".into()));
    }
    Ok(())
}
