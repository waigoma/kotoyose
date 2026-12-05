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

/// policy root の内側に入れた要求 root は、その内側だけを許可 root にする。
#[tokio::test]
async fn folder_list_nested_request_root_narrows_the_allowed_root() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let allowed = base.join("allowed");
    std::fs::create_dir_all(allowed.join("sub/deep")).unwrap();
    std::fs::create_dir_all(allowed.join("sibling")).unwrap();
    let policy = policy(&[&allowed]);
    let roots = json!([allowed.join("sub")]);

    // 要求 root の外側 (policy root 自体) は列挙できない。
    let denied = run(
        Operation::FolderList,
        &policy,
        json!({"path":allowed,"roots":roots}),
    )
    .await
    .unwrap();
    assert_outside(&denied, "folder_list_error");
    let denied = run(
        Operation::FolderList,
        &policy,
        json!({"path":allowed.join("sibling"),"roots":roots}),
    )
    .await
    .unwrap();
    assert_outside(&denied, "folder_list_error");
    // 内側は列挙でき、path 無しは狭い方の root を返す。
    let top = run(Operation::FolderList, &policy, json!({"roots":roots}))
        .await
        .unwrap()
        .payload()
        .unwrap();
    assert_eq!(top["directories"].as_array().unwrap().len(), 1);
    assert_eq!(top["directories"][0]["path"], json!(allowed.join("sub")));
    let listed = run(
        Operation::FolderList,
        &policy,
        json!({"path":allowed.join("sub"),"roots":roots}),
    )
    .await
    .unwrap();
    assert_eq!(listed.payload().unwrap()["directories"][0]["name"], "deep");
}

/// policy root が要求 root の内側にあるときは、policy root の内側だけを許可する。
#[tokio::test]
async fn folder_list_nested_policy_root_narrows_the_allowed_root() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let allowed = base.join("outer/inner");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(base.join("outer/elsewhere")).unwrap();
    let policy = policy(&[&allowed]);
    let roots = json!([base.join("outer")]);

    let denied = run(
        Operation::FolderList,
        &policy,
        json!({"path":base.join("outer/elsewhere"),"roots":roots}),
    )
    .await
    .unwrap();
    assert_outside(&denied, "folder_list_error");
    let top = run(Operation::FolderList, &policy, json!({"roots":roots}))
        .await
        .unwrap()
        .payload()
        .unwrap();
    assert_eq!(top["directories"][0]["path"], json!(allowed));
}

/// policy の外へ向く symlink の要求 root は、実体で判定して捨てる。
#[cfg(unix)]
#[tokio::test]
async fn folder_list_drops_a_symlinked_request_root_that_escapes_the_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let allowed = base.join("allowed");
    let outside = base.join("outside");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(outside.join("secret")).unwrap();
    let link = allowed.join("link");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let policy = policy(&[&allowed]);

    // 要求 root が symlink 経由で policy 外を指す: 見かけは policy 内でも許可 root に残らない。
    for path in [Some(&link), Some(&outside), None] {
        let payload = match path {
            Some(path) => json!({"path":path,"roots":[link]}),
            None => json!({"roots":[link]}),
        };
        let frame = run(Operation::FolderList, &policy, payload).await.unwrap();
        match path {
            Some(_) => assert_outside(&frame, "folder_list_error"),
            None => {
                assert_eq!(frame.envelope.kind, "folder_list_result");
                assert!(
                    frame.payload().unwrap()["directories"]
                        .as_array()
                        .unwrap()
                        .is_empty()
                );
            }
        }
    }
}

/// symlink の policy root は実体へ解決され、返すパスも実体になる。
#[cfg(unix)]
#[tokio::test]
async fn folder_list_resolves_a_symlinked_policy_root_to_its_canonical_path() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let real = base.join("real");
    std::fs::create_dir_all(real.join("sub")).unwrap();
    let link = base.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let policy = policy(&[&link]);

    let top = run(Operation::FolderList, &policy, json!({"roots":[real]}))
        .await
        .unwrap()
        .payload()
        .unwrap();
    assert_eq!(top["directories"][0]["path"], json!(real));
    let listed = run(
        Operation::FolderList,
        &policy,
        json!({"path":real,"roots":[link]}),
    )
    .await
    .unwrap();
    assert_eq!(listed.envelope.kind, "folder_list_result");
    assert_eq!(listed.payload().unwrap()["directories"][0]["name"], "sub");
}

#[tokio::test]
async fn home_folder_listing_is_opt_out_and_confined_to_home() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("user");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(home.join("file"), "").unwrap();
    let settings: crate::state::Settings = serde_json::from_value(json!({"legacy": 1})).unwrap();
    assert!(settings.home_folder_browse);
    assert_eq!(settings.extra["legacy"], 1);
    let list = folders::home_list(1, &settings, &json!({}), || Some(home.clone()))
        .await
        .unwrap();
    assert_eq!(list.envelope.kind, "home_folder_list_result");
    let payload = list.payload().unwrap();
    assert_eq!(payload["directories"].as_array().unwrap().len(), 1);
    assert_eq!(payload["directories"][0]["name"], ".claude");
    assert!(payload["parent"].is_null());

    for path in [
        root.path().to_owned(),
        root.path().join("missing"),
        home.join(".."),
        std::path::PathBuf::from(r"\\example.invalid\share"),
        std::path::PathBuf::from("//example.invalid/share"),
        std::path::PathBuf::from(r"\\?\C:\test"),
        std::path::PathBuf::from(r"\\.\C:\test"),
    ] {
        let frame = folders::home_list(1, &settings, &json!({"path":path}), || Some(home.clone()))
            .await
            .unwrap();
        assert_eq!(frame.envelope.kind, "home_folder_list_error");
        assert_eq!(frame.payload().unwrap()["reason"], "outside_roots");
    }

    let frame = folders::home_list(1, &settings, &json!({}), || None)
        .await
        .unwrap();
    assert_eq!(frame.payload().unwrap()["reason"], "invalid");
    let disabled = serde_json::from_value(json!({"home_folder_browse":false})).unwrap();
    let frame = folders::home_list(1, &disabled, &json!({}), || {
        panic!("home lookup on disabled Child")
    })
    .await
    .unwrap();
    assert_eq!(frame.payload().unwrap()["reason"], "disabled");
}

#[tokio::test]
async fn a_filesystem_root_cannot_be_browsed_as_home() {
    let root = if cfg!(windows) { r"C:\" } else { "/" };
    let frame = folders::home_list(1, &Default::default(), &json!({}), || Some(root.into()))
        .await
        .unwrap();
    assert_eq!(frame.envelope.kind, "home_folder_list_error");
    assert_eq!(frame.payload().unwrap()["reason"], "invalid");
}

#[cfg(unix)]
#[tokio::test]
async fn home_folder_listing_accepts_entries_returned_through_a_symlinked_home() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("real");
    let link = root.path().join("link");
    std::fs::create_dir_all(real.join("child")).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let settings = crate::state::Settings::default();
    let top = folders::home_list(1, &settings, &json!({}), || Some(link.clone()))
        .await
        .unwrap();
    assert_eq!(top.envelope.kind, "home_folder_list_result");
    let path = top.payload().unwrap()["directories"][0]["path"].clone();

    let nested = folders::home_list(2, &settings, &json!({"path": path}), || Some(link))
        .await
        .unwrap();
    assert_eq!(nested.envelope.kind, "home_folder_list_result");
    assert_eq!(nested.payload().unwrap()["path"], path);
}
