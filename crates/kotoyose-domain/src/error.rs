use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
/// ドメインの失敗分類。設定解析・検証時は秘密を含む入力値をメッセージへ入れない。
pub enum DomainError {
    #[error("validation: {0}")]
    Validation(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("policy violation: {0}")]
    PolicyViolation(String),
    #[error("unsupported capability: {0}")]
    UnsupportedCapability(String),
}
