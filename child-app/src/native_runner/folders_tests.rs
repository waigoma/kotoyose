//! Child のフォルダ操作。要求 root と policy の workspace root の両方に入るパスだけを扱う。
use super::folders;
use crate::{
    frame::{Frame, Operation},
    runner::Event,
    state::Policy,
};
use serde_json::{Value, json};
use std::path::Path;
use tokio::sync::mpsc;

fn policy(roots: &[&Path]) -> Policy {
    Policy {
        workspace_roots: roots.iter().map(|p| p.to_path_buf()).collect(),
        ..Policy::default()
    }
}

/// 範囲外の拒否は error 種別の frame で、理由は構造化して載る。
fn assert_outside(frame: &Frame, error_kind: &str) {
    assert_eq!(frame.envelope.kind, error_kind);
    assert_eq!(frame.payload().unwrap()["reason"], "outside_roots");
}

async fn run(operation: Operation, policy: &Policy, payload: Value) -> Result<Frame, String> {
    let (tx, mut rx) = mpsc::channel(4);
    folders::run(&tx, 7, policy, operation, &payload)
        .await
        .map_err(|e| e.to_string())?;
    match rx.recv().await {
        Some(Event::Read(Ok(Some(frame)))) => Ok(frame),
        _ => panic!("no frame emitted"),
    }
}

#[test]
fn features_include_folders() {
    assert!(super::features("linux-x64", false).contains(&kotoyose_protocol::FOLDERS_FEATURE));
}

#[test]
fn folder_operations_terminal_kinds() {
    for (kind, cancel, result, error, op) in [
        (
            "folder_list",
            "folder_list_cancel",
            "folder_list_result",
            "folder_list_error",
            Operation::FolderList,
        ),
        (
            "folder_create",
            "folder_create_cancel",
            "folder_create_result",
            "folder_create_error",
            Operation::FolderCreate,
        ),
    ] {
        assert_eq!(Operation::start(kind), Some(op));
        assert_eq!(op.cancel(), cancel);
        assert_eq!(op.output(result), Some(true));
        assert_eq!(op.output(error), Some(true));
        assert_eq!(op.output("result"), None);
        let frame = op.error(3, "boom", "");
        assert_eq!(frame.envelope.kind, error);
        assert_eq!(frame.payload().unwrap(), json!({"message":"boom"}));
    }
}

#[tokio::test]
async fn folder_list_intersects_policy_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let allowed = base.join("allowed");
    let other = base.join("other");
    std::fs::create_dir_all(allowed.join("sub")).unwrap();
    std::fs::create_dir_all(other.join("secret")).unwrap();
    let policy = policy(&[&allowed]);
    let roots = json!([base, allowed]);

    // 要求 root だけに入る親ディレクトリは policy 外なので拒否する。
    for path in [&base, &other] {
        let denied = run(
            Operation::FolderList,
            &policy,
            json!({"path":path,"roots":roots}),
        )
        .await
        .unwrap();
        assert_outside(&denied, "folder_list_error");
    }
    // policy root にだけ入るパス (要求 root に無い) も拒否する。
    let denied = run(
        Operation::FolderList,
        &policy,
        json!({"path":allowed,"roots":[other]}),
    )
    .await
    .unwrap();
    assert_outside(&denied, "folder_list_error");

    // 両方に入るパスは列挙でき、path 無しは交差した root 自体を返す。
    let listed = run(
        Operation::FolderList,
        &policy,
        json!({"path":allowed,"roots":roots}),
    )
    .await
    .unwrap();
    assert_eq!(listed.envelope.kind, "folder_list_result");
    assert_eq!(listed.payload().unwrap()["directories"][0]["name"], "sub");
    let top = run(Operation::FolderList, &policy, json!({"roots":roots}))
        .await
        .unwrap()
        .payload()
        .unwrap();
    assert_eq!(top["directories"].as_array().unwrap().len(), 1);
    assert_eq!(top["directories"][0]["path"], json!(allowed));

    // 作成も同じ交差を使う。
    let denied = run(
        Operation::FolderCreate,
        &policy,
        json!({"path":other.join("new"),"roots":roots}),
    )
    .await
    .unwrap();
    assert_outside(&denied, "folder_create_error");
    let created = run(
        Operation::FolderCreate,
        &policy,
        json!({"path":allowed.join("new"),"roots":roots}),
    )
    .await
    .unwrap();
    assert_eq!(created.envelope.kind, "folder_create_result");
    assert_eq!(created.payload().unwrap()["created"], true);
    assert!(allowed.join("new").is_dir());
    assert!(!other.join("new").exists());
}
