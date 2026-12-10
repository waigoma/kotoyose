//! 取り込んだ項目に、取り込み元の短い名前 ([`SourceSpec::short_name`]) をタグとして足す。
//! タグは設定の保存の後に行う付随情報なので、失敗は記録だけして取り込みの成功を返す。

use kotoyose_domain::{TAG_MAX_CHARS, TagKind, normalize_tags};
use kotoyose_sources::model::{ItemKind, ItemRef, SourceSpec};

use crate::{routes::tags::warn_tag_failure, state::AppState};

/// 各項目に取り込み元のタグを足す。手で付けたタグは残し、同じタグがあれば何もしない。
pub(crate) async fn tag_items(state: &AppState, origin: &SourceSpec, items: &[ItemRef]) {
    let Some(tag) = source_tag(origin) else {
        return;
    };
    for item in items {
        let kind = match item.kind {
            ItemKind::Skill => TagKind::Skill,
            ItemKind::Mcp => TagKind::Mcp,
        };
        warn_tag_failure(
            state.tags.add(kind, &item.name, &tag).await,
            "add",
            kind,
            &item.name,
        );
    }
}

/// タグの規則 (32 文字まで、カンマと制御文字なし) に合わせた取り込み元の名前。作れなければ None。
fn source_tag(origin: &SourceSpec) -> Option<String> {
    let name: String = origin
        .short_name()
        .chars()
        .filter(|ch| *ch != ',' && !ch.is_control())
        .take(TAG_MAX_CHARS)
        .collect();
    normalize_tags(vec![name]).ok()?.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotoyose_sources::model::LocalSpec;

    #[test]
    fn source_tag_fits_the_tag_rules() {
        let local = |path: &str| SourceSpec::Local(LocalSpec { path: path.into() });
        assert_eq!(source_tag(&local("/a/kit")).as_deref(), Some("kit"));
        let long = format!("/a/{}", "x".repeat(40));
        assert_eq!(
            source_tag(&local(&long)).map(|tag| tag.chars().count()),
            Some(32)
        );
        assert_eq!(source_tag(&local("/a/b,c")).as_deref(), Some("bc"));
        assert_eq!(source_tag(&local("/")), None);
    }
}
