//! Skill のファイル内容 (テキストまたはバイナリ) と、設定で変えられるサイズ上限。
//!
//! 内容は Sources・Library・実行時・Child 転送で同じ型を使う。JSON ではテキストを文字列のまま、
//! バイナリを `{"base64": "<標準 base64>"}` で表す。ダイジェストは常に生のバイトで計算するため、
//! テキストだけの skill のダイジェストはバイナリ対応の前後で変わらない。

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{ConfigV2, DomainError};

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

/// `settings` 内の上限設定のキー。
pub const SKILL_LIMITS_KEY: &str = "skill_limits";

/// Skill 1 ファイルの内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillContent {
    Text(String),
    Binary(Vec<u8>),
}

impl SkillContent {
    /// バイト列を分類する。UTF-8 で NUL を含まなければテキスト、それ以外はバイナリ。
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        match String::from_utf8(bytes) {
            Ok(text) if !text.contains('\0') => Self::Text(text),
            Ok(text) => Self::Binary(text.into_bytes()),
            Err(error) => Self::Binary(error.into_bytes()),
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Binary(bytes) => bytes,
        }
    }

    pub fn len(&self) -> usize {
        self.as_bytes().len()
    }

    pub fn is_empty(&self) -> bool {
        self.as_bytes().is_empty()
    }

    pub fn is_binary(&self) -> bool {
        matches!(self, Self::Binary(_))
    }

    /// テキストならその文字列を返す。
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Binary(_) => None,
        }
    }

    /// 生のバイト列。
    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Text(text) => text.into_bytes(),
            Self::Binary(bytes) => bytes,
        }
    }
}

impl From<String> for SkillContent {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<&str> for SkillContent {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl PartialEq<str> for SkillContent {
    fn eq(&self, other: &str) -> bool {
        self.as_text() == Some(other)
    }
}

impl PartialEq<&str> for SkillContent {
    fn eq(&self, other: &&str) -> bool {
        self.as_text() == Some(*other)
    }
}

#[derive(Serialize, Deserialize)]
struct Base64Wire {
    base64: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Wire {
    Text(String),
    Binary(Base64Wire),
}

impl Serialize for SkillContent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text(text) => serializer.serialize_str(text),
            Self::Binary(bytes) => Base64Wire {
                base64: STANDARD.encode(bytes),
            }
            .serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for SkillContent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Wire::deserialize(deserializer)? {
            Wire::Text(text) => Ok(Self::Text(text)),
            Wire::Binary(wire) => STANDARD
                .decode(wire.base64)
                .map(Self::Binary)
                .map_err(|_| serde::de::Error::custom("invalid base64 skill file")),
        }
    }
}

/// Skill のサイズ上限。`settings.skill_limits` で変えられる。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillLimits {
    /// 1 ファイルの上限 (バイト)。
    pub file_bytes: usize,
    /// 1 skill の全ファイル合計の上限 (バイト)。
    pub skill_bytes: usize,
}

impl SkillLimits {
    /// 設定がないときの既定値。
    pub const DEFAULT: Self = Self {
        file_bytes: 2 * MIB,
        skill_bytes: 16 * MIB,
    };
    /// 設定できる最小値。`file_bytes` と `skill_bytes` に共通。
    pub const MIN_FILE_BYTES: usize = 64 * KIB;
    pub const MAX_FILE_BYTES: usize = 64 * MIB;
    pub const MAX_SKILL_BYTES: usize = 256 * MIB;
    /// 設定の最大値。Child が設定と無関係に適用する上限でもある。
    pub const CEILING: Self = Self {
        file_bytes: Self::MAX_FILE_BYTES,
        skill_bytes: Self::MAX_SKILL_BYTES,
    };

    /// 範囲を検証する。`file_bytes` は 64 KiB..=64 MiB、`skill_bytes` は `file_bytes`..=256 MiB。
    pub fn validate(&self) -> Result<(), DomainError> {
        let invalid = |message: String| Err(DomainError::Validation(message));
        if !(Self::MIN_FILE_BYTES..=Self::MAX_FILE_BYTES).contains(&self.file_bytes) {
            return invalid(format!(
                "settings.{SKILL_LIMITS_KEY}.file_bytes must be between {} and {} bytes",
                Self::MIN_FILE_BYTES,
                Self::MAX_FILE_BYTES
            ));
        }
        if !(self.file_bytes..=Self::MAX_SKILL_BYTES).contains(&self.skill_bytes) {
            return invalid(format!(
                "settings.{SKILL_LIMITS_KEY}.skill_bytes must be between file_bytes ({}) and {} bytes",
                self.file_bytes,
                Self::MAX_SKILL_BYTES
            ));
        }
        Ok(())
    }
}

impl Default for SkillLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLimits {
    file_bytes: Option<u64>,
    skill_bytes: Option<u64>,
}

impl ConfigV2 {
    /// `settings.skill_limits` を検証して返す。未設定の項目は既定値になる。
    pub fn try_skill_limits(&self) -> Result<SkillLimits, DomainError> {
        let Some(value) = self.settings.get(SKILL_LIMITS_KEY) else {
            return Ok(SkillLimits::DEFAULT);
        };
        let bad = || {
            DomainError::Validation(format!(
                "settings.{SKILL_LIMITS_KEY} must be a mapping of integer file_bytes and skill_bytes"
            ))
        };
        let raw: RawLimits = serde_yaml_ng::from_value(value.clone()).map_err(|_| bad())?;
        let convert = |value: Option<u64>, default: usize| match value {
            None => Ok(default),
            Some(value) => usize::try_from(value).map_err(|_| bad()),
        };
        let limits = SkillLimits {
            file_bytes: convert(raw.file_bytes, SkillLimits::DEFAULT.file_bytes)?,
            skill_bytes: convert(raw.skill_bytes, SkillLimits::DEFAULT.skill_bytes)?,
        };
        limits.validate()?;
        Ok(limits)
    }

    /// 使用時点の上限。設定が不正な場合は既定値を返す (検証は保存時に済んでいる)。
    pub fn skill_limits(&self) -> SkillLimits {
        self.try_skill_limits().unwrap_or(SkillLimits::DEFAULT)
    }

    /// 検証済みの上限を `settings.skill_limits` に書く。
    pub fn set_skill_limits(&mut self, limits: SkillLimits) -> Result<(), DomainError> {
        limits.validate()?;
        let mut map = serde_yaml_ng::Mapping::new();
        map.insert("file_bytes".into(), (limits.file_bytes as u64).into());
        map.insert("skill_bytes".into(), (limits.skill_bytes as u64).into());
        self.settings
            .insert(SKILL_LIMITS_KEY.into(), serde_yaml_ng::Value::Mapping(map));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config(yaml: &str) -> ConfigV2 {
        serde_yaml_ng::from_str(&format!("version: 2\nsettings:\n{yaml}")).unwrap()
    }

    #[test]
    fn missing_settings_use_the_defaults() {
        let config = ConfigV2::default();
        assert_eq!(config.skill_limits(), SkillLimits::DEFAULT);
        assert_eq!(SkillLimits::DEFAULT.file_bytes, 2 * 1024 * 1024);
        assert_eq!(SkillLimits::DEFAULT.skill_bytes, 16 * 1024 * 1024);
        config.validate().unwrap();
    }

    #[test]
    fn a_partial_mapping_fills_in_the_default_for_the_other_field() {
        let config = config("  skill_limits:\n    skill_bytes: 33554432\n");
        let limits = config.try_skill_limits().unwrap();
        assert_eq!(limits.file_bytes, 2 * 1024 * 1024);
        assert_eq!(limits.skill_bytes, 32 * 1024 * 1024);
    }

    #[test]
    fn bounds_are_inclusive_and_violations_fail_config_validation() {
        let ok = |file: u64, skill: u64| {
            config(&format!(
                "  skill_limits:\n    file_bytes: {file}\n    skill_bytes: {skill}\n"
            ))
            .validate()
        };
        assert!(ok(65_536, 65_536).is_ok());
        assert!(ok(67_108_864, 268_435_456).is_ok());
        for (file, skill) in [
            (65_535, 16_777_216),
            (67_108_865, 268_435_456),
            (2_097_152, 2_097_151),
            (2_097_152, 268_435_457),
        ] {
            let error = ok(file, skill).unwrap_err().to_string();
            assert!(error.contains("skill_limits"), "{error}");
        }
        for bad in [
            "  skill_limits: 5\n",
            "  skill_limits:\n    file_bytes: -1\n",
            "  skill_limits:\n    file_bytes: 1.5\n",
            "  skill_limits:\n    other: 1\n",
        ] {
            assert!(config(bad).validate().is_err(), "{bad}");
        }
    }

    #[test]
    fn set_skill_limits_round_trips_and_rejects_invalid_values() {
        let mut config = ConfigV2::default();
        let limits = SkillLimits {
            file_bytes: 1024 * 1024,
            skill_bytes: 8 * 1024 * 1024,
        };
        config.set_skill_limits(limits).unwrap();
        assert_eq!(config.skill_limits(), limits);
        config.validate().unwrap();
        assert!(
            config
                .set_skill_limits(SkillLimits {
                    file_bytes: 1,
                    skill_bytes: 2
                })
                .is_err()
        );
        assert_eq!(config.skill_limits(), limits);
    }

    #[test]
    fn content_classifies_bytes_and_uses_the_documented_wire_form() {
        assert_eq!(
            SkillContent::from_bytes(b"hello".to_vec()),
            SkillContent::Text("hello".into())
        );
        for bytes in [vec![0x89, b'P', b'N', b'G', 0xff], b"a\0b".to_vec()] {
            assert_eq!(
                SkillContent::from_bytes(bytes.clone()),
                SkillContent::Binary(bytes)
            );
        }
        let text = SkillContent::from("plain");
        assert_eq!(serde_json::to_value(&text).unwrap(), json!("plain"));
        let binary = SkillContent::Binary(vec![0, 1, 2, 255]);
        let wire = serde_json::to_value(&binary).unwrap();
        assert_eq!(wire, json!({"base64": "AAEC/w=="}));
        assert_eq!(
            serde_json::from_value::<SkillContent>(wire).unwrap(),
            binary
        );
        assert_eq!(
            serde_json::from_value::<SkillContent>(json!("plain")).unwrap(),
            text
        );
        assert!(serde_json::from_value::<SkillContent>(json!({"base64": "!!"})).is_err());
        assert!(serde_json::from_value::<SkillContent>(json!(5)).is_err());
    }
}
