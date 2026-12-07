//! フォルダ一覧・作成。許可 root は「要求の roots」と「policy の workspace_roots」の交差だけ。
use super::emit;
use crate::{
    frame::{Frame, Operation},
    runner::Event,
    state::Policy,
};
use anyhow::{Context, Result, bail, ensure};
use kotoyose_protocol::{FolderCreateRequest, FolderErrorPayload, FolderListRequest, folder_kinds};
use kotoyose_runtime::folders::{self, FolderError};
use std::path::{Component, Path, PathBuf};
use tokio::sync::mpsc;

/// 拒否は error 種別の frame にし、文面と構造化した理由を載せる。
fn folder_error(id: u32, kind: &'static str, error: &FolderError) -> Result<Frame> {
    let payload = FolderErrorPayload {
        message: error.to_string(),
        reason: error.reason(),
    };
    Ok(Frame::new(id, kind, serde_json::to_value(payload)?))
}

/// 要求 root と policy root を実パスにして交差を取る。
/// 片方が他方の内側にあるときは内側 (狭い方) を許可 root とし、含まれない組は捨てる。
/// パスの実際の包含判定は runtime の folders が行う。
pub(super) fn effective_roots(requested: &[String], policy: &Policy) -> Result<Vec<PathBuf>> {
    let mut roots = Vec::new();
    for raw in requested {
        let path = Path::new(raw);
        ensure!(path.is_absolute(), "roots must be absolute paths");
        let Ok(request_root) = path.canonicalize() else {
            continue;
        };
        for policy_root in &policy.workspace_roots {
            let Ok(policy_root) = policy_root.canonicalize() else {
                continue;
            };
            let narrower = if request_root.starts_with(&policy_root) {
                request_root.clone()
            } else if policy_root.starts_with(&request_root) {
                policy_root
            } else {
                continue;
            };
            if !roots.contains(&narrower) {
                roots.push(narrower);
            }
        }
    }
    Ok(roots)
}

pub(super) async fn run(
    sender: &mpsc::Sender<Event>,
    id: u32,
    policy: &Policy,
    operation: Operation,
    payload: &serde_json::Value,
) -> Result<()> {
    let frame = match operation {
        Operation::FolderList => {
            let request: FolderListRequest =
                serde_json::from_value(payload.clone()).context("invalid folder_list request")?;
            let roots = effective_roots(&request.roots, policy)?;
            let path = request.path.map(PathBuf::from);
            // 同期 FS 走査は async executor を塞がないよう blocking pool で行う。
            let result =
                tokio::task::spawn_blocking(move || folders::list_dir(path.as_deref(), &roots))
                    .await
                    .context("folder task failed")?;
            match result {
                Ok(result) => {
                    Frame::new(id, folder_kinds::LIST_RESULT, serde_json::to_value(result)?)
                }
                Err(error) => folder_error(id, folder_kinds::LIST_ERROR, &error)?,
            }
        }
        Operation::FolderCreate => {
            let request: FolderCreateRequest =
                serde_json::from_value(payload.clone()).context("invalid folder_create request")?;
            let roots = effective_roots(&request.roots, policy)?;
            let path = PathBuf::from(request.path);
            let result = tokio::task::spawn_blocking(move || folders::create_dir(&path, &roots))
                .await
                .context("folder task failed")?;
            match result {
                Ok(result) => Frame::new(
                    id,
                    folder_kinds::CREATE_RESULT,
                    serde_json::to_value(result)?,
                ),
                Err(error) => folder_error(id, folder_kinds::CREATE_ERROR, &error)?,
            }
        }
        _ => bail!("not a folder operation"),
    };
    emit(sender, frame).await
}

/// 設定で許可された Child のホーム配下を、字句と実パスの両方で検査して一覧する。
pub(super) async fn home_list(
    id: u32,
    settings: &crate::state::Settings,
    payload: &serde_json::Value,
    resolve_home: impl FnOnce() -> Option<PathBuf>,
) -> Result<Frame> {
    use kotoyose_protocol::{FolderErrorReason, HomeFolderListRequest, home_folder_kinds};

    let reject = |reason, message: &str| -> Result<Frame> {
        let payload = FolderErrorPayload {
            reason: Some(reason),
            message: message.into(),
        };
        Ok(Frame::new(
            id,
            home_folder_kinds::LIST_ERROR,
            serde_json::to_value(payload)?,
        ))
    };
    if !settings.home_folder_browse {
        return reject(
            FolderErrorReason::Disabled,
            "home folder browsing is disabled",
        );
    }
    let Some(home) = resolve_home().filter(|path| path.is_absolute() && path.parent().is_some())
    else {
        return reject(FolderErrorReason::Invalid, "user home unavailable");
    };
    let request: HomeFolderListRequest =
        serde_json::from_value(payload.clone()).context("invalid home_folder_list request")?;
    let path = request.path.map_or_else(|| home.clone(), PathBuf::from);
    let raw = path.as_os_str().to_string_lossy();
    // 要求パスは実パスの解決より前に検査する。共有上のホームは利用者自身の設定であり、
    // 表示用の実パスが UNC になっても要求パスの拒否には例外を設けない。
    if raw.starts_with(r"\\")
        || raw.starts_with("//")
        || path.components().any(|part| part == Component::ParentDir)
    {
        return folder_error(
            id,
            home_folder_kinds::LIST_ERROR,
            &FolderError::OutsideRoots,
        );
    }
    let result = tokio::task::spawn_blocking(move || {
        // 一覧から選ばれたパスは実パスの表示形式なので、ホームも同じ形式で照合する。
        if !path.starts_with(&home)
            && !home
                .canonicalize()
                .is_ok_and(|resolved| path.starts_with(folders::shown(&resolved)))
        {
            return Err(FolderError::OutsideRoots);
        }
        folders::list_dir(Some(&path), &[home])
    })
    .await
    .context("folder task failed")?;
    match result {
        Ok(result) => Ok(Frame::new(
            id,
            home_folder_kinds::LIST_RESULT,
            serde_json::to_value(result)?,
        )),
        Err(error) => folder_error(id, home_folder_kinds::LIST_ERROR, &error),
    }
}
