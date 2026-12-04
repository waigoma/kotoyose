//! ドメインのタグ正規化を確かめる。サーバがタグ規則の唯一の所有者であり、入力は trim・重複排除・上限検査を通る。
use kotoyose_domain::*;

fn tags(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn normalize_tags_rules() {
    // trim し、大文字小文字を無視して重複を除き、最初の綴りを残す。
    assert_eq!(
        normalize_tags(tags(&["  Review ", "review", "Ops", "OPS", "ops "])).unwrap(),
        tags(&["Review", "Ops"])
    );
    // 空白だけの入力は空タグとして拒否する。
    assert!(normalize_tags(tags(&["   "])).is_err());
    // 長さは文字数で数え、TAG_MAX_CHARS (32) まで許す。
    let max = "a".repeat(TAG_MAX_CHARS);
    assert_eq!(normalize_tags(tags(&[&max])).unwrap(), tags(&[&max]));
    let too_long = "a".repeat(TAG_MAX_CHARS + 1);
    assert!(normalize_tags(tags(&[&too_long])).is_err());
    // 日本語も文字数で数える。
    let japanese = "日".repeat(TAG_MAX_CHARS);
    assert!(normalize_tags(tags(&[&japanese])).is_ok());
    // カンマと制御文字は拒否する。
    assert!(normalize_tags(tags(&["a,b"])).is_err());
    assert!(normalize_tags(tags(&["a\tb"])).is_err());
    assert!(normalize_tags(tags(&["a\u{7}b"])).is_err());
    // 1 件あたりの上限は TAG_MAX_COUNT (16)。重複を除いた後の件数で数える。
    let sixteen: Vec<String> = (0..TAG_MAX_COUNT).map(|i| format!("t{i}")).collect();
    assert_eq!(normalize_tags(sixteen.clone()).unwrap(), sixteen);
    let seventeen: Vec<String> = (0..=TAG_MAX_COUNT).map(|i| format!("t{i}")).collect();
    assert!(normalize_tags(seventeen).is_err());
    let duplicates_only: Vec<String> = std::iter::repeat_n("same".to_owned(), 17).collect();
    assert_eq!(normalize_tags(duplicates_only).unwrap(), tags(&["same"]));
    // 空の入力は空の結果。
    assert!(normalize_tags(Vec::new()).unwrap().is_empty());
}

#[test]
fn tag_kind_names_are_lowercase() {
    assert_eq!(TagKind::Mcp.as_str(), "mcp");
    assert_eq!(TagKind::Prompt.as_str(), "prompt");
    assert_eq!(TagKind::Skill.as_str(), "skill");
    assert_eq!(TagKind::Toolset.as_str(), "toolset");
    assert_eq!(TagKind::Alias.as_str(), "alias");
    for kind in [
        TagKind::Mcp,
        TagKind::Prompt,
        TagKind::Skill,
        TagKind::Toolset,
        TagKind::Alias,
    ] {
        assert_eq!(TagKind::from_name(kind.as_str()), Some(kind));
    }
    assert_eq!(TagKind::from_name("Mcp"), None);
    assert_eq!(TagKind::from_name("unknown"), None);
}

#[test]
fn tag_kind_all_lists_every_kind_once() {
    let mut names: Vec<&str> = TagKind::ALL.iter().map(|kind| kind.as_str()).collect();
    names.sort();
    assert_eq!(names, ["alias", "mcp", "prompt", "skill", "toolset"]);
    for kind in TagKind::ALL {
        assert_eq!(TagKind::from_name(kind.as_str()), Some(kind));
    }
}
