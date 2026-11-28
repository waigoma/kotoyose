use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use kotoyose_domain::DomainError;
use kotoyose_storage::StorageError;
use serde_json::json;
use thiserror::Error;

/// HTTP 応答へ落とす失敗。詳細文は秘密値を含めない。
#[derive(Debug, Error)]
#[error("{detail}")]
pub struct AppError {
    pub status: StatusCode,
    pub detail: String,
}

impl AppError {
    pub fn new(status: StatusCode, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
        }
    }
}

impl From<StorageError> for AppError {
    fn from(err: StorageError) -> Self {
        match err {
            StorageError::Invalid(message) => Self::new(StatusCode::UNPROCESSABLE_ENTITY, message),
            other => {
                tracing::error!(error = %other, "storage failure");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "storage error")
            }
        }
    }
}

impl From<DomainError> for AppError {
    fn from(err: DomainError) -> Self {
        let status = match err {
            DomainError::NotFound(_) => StatusCode::NOT_FOUND,
            DomainError::PermissionDenied(_) | DomainError::PolicyViolation(_) => {
                StatusCode::FORBIDDEN
            }
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        };
        Self::new(status, err.to_string())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "detail": self.detail }))).into_response()
    }
}
