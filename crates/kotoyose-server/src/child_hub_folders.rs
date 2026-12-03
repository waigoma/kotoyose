//! Child 上のフォルダ一覧・作成。hello に `folders/1` が無い Child へは何も送らない。
use crate::child_hub::ChildHub;
use kotoyose_protocol::{
    FOLDERS_FEATURE, FolderCreateRequest, FolderCreateResult, FolderErrorPayload,
    FolderErrorReason, FolderListRequest, FolderListResult, folder_kinds,
};
use kotoyose_runtime::RuntimeError;
use serde::{Serialize, de::DeserializeOwned};
use std::{sync::Arc, time::Duration};

/// フォルダ要求の待ち時間。
const FOLDER_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildFolderError {
    /// Child が接続していない。
    Offline,
    /// Child の hello に `folders/1` が無い。
    Unsupported,
    /// Child が拒否した。`reason` は新しい Child だけが付け、古い Child では `None`。
    /// `message` は Child の返した文面で、利用者へは返さずログに残す。
    Rejected {
        reason: Option<FolderErrorReason>,
        message: String,
    },
    Timeout,
}

/// 要求 kind と、その成功・失敗・cancel の kind。
struct FolderCall {
    kind: &'static str,
    result: &'static str,
    cancel: &'static str,
}

const LIST: FolderCall = FolderCall {
    kind: folder_kinds::LIST,
    result: folder_kinds::LIST_RESULT,
    cancel: folder_kinds::LIST_CANCEL,
};
const CREATE: FolderCall = FolderCall {
    kind: folder_kinds::CREATE,
    result: folder_kinds::CREATE_RESULT,
    cancel: folder_kinds::CREATE_CANCEL,
};

impl ChildHub {
    pub async fn list_folders(
        self: &Arc<Self>,
        child: &str,
        request: FolderListRequest,
    ) -> Result<FolderListResult, ChildFolderError> {
        self.folder_call(child, &LIST, &request).await
    }

    pub async fn create_folder(
        self: &Arc<Self>,
        child: &str,
        request: FolderCreateRequest,
    ) -> Result<FolderCreateResult, ChildFolderError> {
        self.folder_call(child, &CREATE, &request).await
    }

    async fn folder_call<T: DeserializeOwned>(
        self: &Arc<Self>,
        child: &str,
        call: &FolderCall,
        request: &impl Serialize,
    ) -> Result<T, ChildFolderError> {
        if !self.names().iter().any(|name| name == child) {
            return Err(ChildFolderError::Offline);
        }
        let supported = self
            .child_info(child)
            .is_some_and(|info| info.features.iter().any(|f| f == FOLDERS_FEATURE));
        if !supported {
            return Err(ChildFolderError::Unsupported);
        }
        let payload = serde_json::to_value(request).map_err(|e| ChildFolderError::Rejected {
            reason: None,
            message: e.to_string(),
        })?;
        let (kind, reply) = self
            .request_control_typed(child, call.kind, payload, FOLDER_TIMEOUT, Some(call.cancel))
            .await
            .map_err(|error| match error {
                RuntimeError::Timeout => ChildFolderError::Timeout,
                RuntimeError::ChildUnavailable(_) | RuntimeError::Cancelled => {
                    ChildFolderError::Offline
                }
                other => ChildFolderError::Rejected {
                    reason: None,
                    message: other.to_string(),
                },
            })?;
        if kind == call.result {
            return serde_json::from_value(reply).map_err(|e| ChildFolderError::Rejected {
                reason: None,
                message: e.to_string(),
            });
        }
        let payload = serde_json::from_value::<FolderErrorPayload>(reply).unwrap_or_else(|_| {
            FolderErrorPayload {
                message: "folder operation failed".into(),
                reason: None,
            }
        });
        Err(ChildFolderError::Rejected {
            reason: payload.reason,
            message: payload.message,
        })
    }
}
