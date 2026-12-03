//! タグの種類と正規化。規則はサーバだけが持ち、Console は結果をそのまま表示する。
use crate::error::DomainError;
use serde::{Deserialize, Serialize};

/// タグ 1 件の最大文字数 (文字数で数える)。
pub const TAG_MAX_CHARS: usize = 32;
/// 1 つの項目に付けられるタグの最大件数 (重複を除いた後)。
pub const TAG_MAX_COUNT: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
/// タグを付けられる項目の種類。保存時の名前と一致する。
pub enum TagKind {
    Mcp,
    Prompt,
    Skill,
    Toolset,
    Alias,
}

impl TagKind {
    /// 全種類。一覧 API が種類を欠かさず返すために使う。
    pub const ALL: [Self; 5] = [
        Self::Mcp,
        Self::Prompt,
        Self::Skill,
        Self::Toolset,
        Self::Alias,
    ];

    /// 保存と HTTP パスで使う小文字の名前。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Prompt => "prompt",
            Self::Skill => "skill",
            Self::Toolset => "toolset",
            Self::Alias => "alias",
        }
    }

    /// 保存された名前から種類へ戻す。未知の名前は None (黙って既定値にしない)。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "mcp" => Some(Self::Mcp),
            "prompt" => Some(Self::Prompt),
            "skill" => Some(Self::Skill),
            "toolset" => Some(Self::Toolset),
            "alias" => Some(Self::Alias),
            _ => None,
        }
    }
}

/// 前後の空白を除き、大文字小文字を無視して重複を除く。残すのは最初の綴り。
/// 空、長すぎる、カンマや制御文字を含むタグ、件数超過は入力全体を拒否する。
pub fn normalize_tags(input: Vec<String>) -> Result<Vec<String>, DomainError> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    for raw in input {
        let tag = raw.trim();
        validate_tag(tag)?;
        let folded = tag.to_lowercase();
        if seen.contains(&folded) {
            continue;
        }
        seen.push(folded);
        out.push(tag.to_owned());
    }
    if out.len() > TAG_MAX_COUNT {
        return Err(DomainError::Validation(format!(
            "a tag list takes at most {TAG_MAX_COUNT} tags"
        )));
    }
    Ok(out)
}

fn validate_tag(tag: &str) -> Result<(), DomainError> {
    if tag.is_empty() {
        return Err(DomainError::Validation("a tag cannot be empty".into()));
    }
    if tag.chars().count() > TAG_MAX_CHARS {
        return Err(DomainError::Validation(format!(
            "a tag takes at most {TAG_MAX_CHARS} characters"
        )));
    }
    if tag.chars().any(|ch| ch == ',' || ch.is_control()) {
        return Err(DomainError::Validation(
            "a tag cannot contain commas or control characters".into(),
        ));
    }
    Ok(())
}
