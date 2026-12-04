use super::*;
use crate::{auth::AdminAuthConfig, state::AppState};
use axum::http::StatusCode;
use kotoyose_sources::{
    bundle::{Bundle, LayoutHint, interpret},
    model::{ItemKind, LocalSpec, Pin, Resolved, SourceRecord, SourceSpec},
    policy::Limits,
    tree::FileTree,
};
use kotoyose_storage::{
    StoragePool,
    library::{LibraryKind, MAX_FILE_BYTES, MAX_FILES_PER_ENTRY, MAX_PATH_DEPTH},
};
use std::path::PathBuf;

pub(super) fn state(config_path: Option<PathBuf>) -> std::sync::Arc<AppState> {
    AppState::new(
        Default::default(),
        config_path,
        StoragePool::memory(),
        AdminAuthConfig::new("admin", Some("test".into())),
        None,
    )
}

fn bundle() -> Bundle {
    let mut tree = FileTree::default();
    for name in ["alpha", "beta"] {
        tree.insert(
            format!("{name}/SKILL.md"),
            format!("---\nname: {name}\ndescription: test\n---\nBody\n").into_bytes(),
        );
    }
    interpret(tree, vec![], LayoutHint::Auto, "fallback", &Limits::DEFAULT).unwrap()
}

async fn install_names(
    state: &AppState,
    origin_path: &str,
    names: &[&str],
) -> Result<SourceRecord, crate::error::AppError> {
    let origin = SourceSpec::Local(LocalSpec {
        path: origin_path.into(),
    });
    let resolved = Resolved {
        concrete: origin.clone(),
        pin: Pin::Content {
            sha256: "test".into(),
        },
        catalog_pin: None,
    };
    let skills = ["alpha", "beta"]
        .into_iter()
        .zip(names)
        .map(|(path, name)| apply::SkillPick {
            source_path: path.into(),
            name: (*name).into(),
        })
        .collect();
    apply::install(
        state,
        origin,
        resolved,
        bundle(),
        apply::Selection {
            skills,
            mcp_drafts: vec![],
        },
    )
    .await
}

#[tokio::test]
async fn install_writes_managed_skills_and_record() {
    let state = state(None);
    let record = install_names(&state, "/origin", &["renamed", "beta"])
        .await
        .unwrap();
    assert_eq!(
        load_all(&state).await.unwrap(),
        std::slice::from_ref(&record)
    );
    let config = state.config.read().await;
    assert!(config.skills["renamed"].path.is_none());
    assert_eq!(
        config.skills["renamed"].description.as_deref(),
        Some("test")
    );
    assert!(config.mcps.is_empty());
    let docs = state
        .library
        .get_all(LibraryKind::Skills, "renamed")
        .await
        .unwrap();
    let files = docs
        .into_iter()
        .map(|doc| (doc.path, doc.content))
        .collect::<Vec<_>>();
    let digest = skill_digest(&files);
    assert_eq!(record.items[0].digest.as_deref(), Some(digest.as_str()));
}

#[tokio::test]
async fn install_refuses_existing_name() {
    let state = state(None);
    install_names(&state, "/origin", &["alpha"]).await.unwrap();
    let err = install_names(&state, "/another", &["alpha"])
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::CONFLICT);
    assert_eq!(err.detail, "skills already exist: alpha");
}

#[tokio::test]
async fn install_refuses_same_origin_twice() {
    let state = state(None);
    install_names(&state, "/origin", &["alpha"]).await.unwrap();
    let err = install_names(&state, "/origin/", &["beta"])
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::CONFLICT);
    assert_eq!(err.detail, "already imported; use Update");
}

#[tokio::test]
async fn install_refuses_duplicate_renamed_names_before_writing() {
    let state = state(None);
    let err = install_names(&state, "/origin", &["same", "same"])
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::CONFLICT);
    assert!(state.config.read().await.skills.is_empty());
    assert!(load_all(&state).await.unwrap().is_empty());
    assert!(
        state
            .library
            .get_all(LibraryKind::Skills, "same")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn install_rolls_back_library_when_config_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    // 置換先をディレクトリにすると root でも config の rename が失敗する。
    let state = state(Some(dir.path().to_owned()));
    let err = install_names(&state, "/origin", &["alpha", "beta"])
        .await
        .unwrap_err();
    assert_eq!(err.detail, "config write failed");
    assert!(state.config.read().await.skills.is_empty());
    assert!(load_all(&state).await.unwrap().is_empty());
    for name in ["alpha", "beta"] {
        assert!(
            state
                .library
                .get_all(LibraryKind::Skills, name)
                .await
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test]
async fn follow_rename_updates_item() {
    let state = state(None);
    install_names(&state, "/origin", &["alpha"]).await.unwrap();
    let _config = state.config.write().await;
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        follow_rename(&state, ItemKind::Skill, "alpha", "renamed"),
    )
    .await
    .unwrap();
    let records = load_all(&state).await.unwrap();
    assert!(owner(&records, ItemKind::Skill, "alpha").is_none());
    assert_eq!(owner(&records, ItemKind::Skill, "renamed"), records.first());
}

#[tokio::test]
async fn forget_detaches_items_and_preserves_skill() {
    let state = state(None);
    let record = install_names(&state, "/origin", &["alpha"]).await.unwrap();
    assert_eq!(
        apply::forget(&state, &record.id).await.unwrap(),
        record.items
    );
    assert!(load_all(&state).await.unwrap().is_empty());
    assert!(state.config.read().await.skills.contains_key("alpha"));
    assert_eq!(
        state
            .library
            .get_all(LibraryKind::Skills, "alpha")
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        apply::forget(&state, &record.id).await.unwrap_err().status,
        StatusCode::NOT_FOUND
    );
}

#[test]
fn limits_match_library_constants() {
    assert_eq!(Limits::DEFAULT.file_bytes, MAX_FILE_BYTES);
    assert_eq!(
        Limits::DEFAULT,
        Limits::with_skill_limits(kotoyose_domain::SkillLimits::DEFAULT)
    );
    assert_eq!(Limits::DEFAULT.files_per_skill, MAX_FILES_PER_ENTRY);
    assert_eq!(Limits::DEFAULT.depth, MAX_PATH_DEPTH);
}

#[test]
fn skill_digest_matches_file_tree_digest() {
    let mut tree = FileTree::default();
    tree.insert("SKILL.md".into(), b"body".to_vec());
    tree.insert("a/b.txt".into(), b"x".to_vec());
    let files = [
        ("a/b.txt".to_owned(), "x".into()),
        ("SKILL.md".to_owned(), "body".into()),
    ];
    assert_eq!(skill_digest(&files), tree.digest());
    // バイナリも生のバイトで数える。
    tree.insert("logo.png".into(), vec![0x89, 0xff, 0]);
    let files = [
        ("a/b.txt".to_owned(), "x".into()),
        ("SKILL.md".to_owned(), "body".into()),
        (
            "logo.png".to_owned(),
            kotoyose_domain::SkillContent::Binary(vec![0x89, 0xff, 0]),
        ),
    ];
    assert_eq!(skill_digest(&files), tree.digest());
}

fn github_origin(secret: Option<&str>) -> SourceSpec {
    SourceSpec::Github(kotoyose_sources::model::GithubSpec {
        repo: "o/r".into(),
        path: None,
        reference: None,
        token_secret: secret.map(str::to_owned),
    })
}

#[tokio::test]
async fn credential_is_empty_without_secret_name_or_for_local_origin() {
    let state = state(None);
    let (token, secrets) = credential(&state, &github_origin(None)).await.unwrap();
    assert!(token.is_none() && secrets.is_empty());
    let local = SourceSpec::Local(LocalSpec { path: "/x".into() });
    let (token, secrets) = credential(&state, &local).await.unwrap();
    assert!(token.is_none() && secrets.is_empty());
}

#[tokio::test]
async fn credential_with_a_missing_secret_is_422() {
    let state = state(None);
    let err = credential(&state, &github_origin(Some("gh")))
        .await
        .err()
        .unwrap();
    assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err.detail, "secret 'gh' not found");
}

#[tokio::test]
async fn policy_local_reader_rejects_relative_path() {
    use kotoyose_sources::LocalReader;
    assert!(
        PolicyLocalReader {
            limits: Limits::DEFAULT
        }
        .read("relative/dir")
        .await
        .is_err()
    );
}

fn nul_bundle() -> Bundle {
    let mut bundle = bundle();
    // Library が拒否する内容 (NUL) を 2 件目のスキルに仕込み、ループ途中で失敗させる。
    bundle.skills[1].files = vec![("SKILL.md".into(), "bad\0content".into())];
    bundle
}

fn picks(names: &[&str]) -> apply::Selection {
    apply::Selection {
        skills: ["alpha", "beta"]
            .into_iter()
            .zip(names)
            .map(|(path, name)| apply::SkillPick {
                source_path: path.into(),
                name: (*name).into(),
            })
            .collect(),
        mcp_drafts: vec![],
    }
}

fn local_resolved(origin: &SourceSpec) -> Resolved {
    Resolved {
        concrete: origin.clone(),
        pin: Pin::Content {
            sha256: "test".into(),
        },
        catalog_pin: None,
    }
}

#[tokio::test]
async fn install_rolls_back_when_a_library_write_fails_midway() {
    let state = state(None);
    let origin = SourceSpec::Local(LocalSpec { path: "/o".into() });
    let err = apply::install(
        &state,
        origin.clone(),
        local_resolved(&origin),
        nul_bundle(),
        picks(&["alpha", "beta"]),
    )
    .await
    .unwrap_err();
    assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(state.config.read().await.skills.is_empty());
    assert!(load_all(&state).await.unwrap().is_empty());
    for name in ["alpha", "beta"] {
        assert!(
            state
                .library
                .get_all(LibraryKind::Skills, name)
                .await
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test]
async fn install_rolls_back_when_the_record_cannot_be_saved() {
    let state = state(None);
    let mut bundle = bundle();
    // 直列化後 1 MiB を超える下書きでレコード保存を失敗させる。
    bundle.mcp_drafts.push(kotoyose_sources::model::McpDraft {
        name: "big".into(),
        server: kotoyose_domain::McpServer::Stdio {
            command: "x".into(),
            args: vec![],
            env: [("K".to_owned(), "v".repeat(1024 * 1024 + 1))].into(),
        },
        warnings: vec![],
    });
    let origin = SourceSpec::Local(LocalSpec { path: "/o".into() });
    let mut selection = picks(&["alpha", "beta"]);
    selection.mcp_drafts = vec!["big".into()];
    let err = apply::install(
        &state,
        origin.clone(),
        local_resolved(&origin),
        bundle,
        selection,
    )
    .await
    .unwrap_err();
    assert_eq!(err.detail, "source record too large");
    assert!(state.config.read().await.skills.is_empty());
    assert!(load_all(&state).await.unwrap().is_empty());
    for name in ["alpha", "beta"] {
        assert!(
            state
                .library
                .get_all(LibraryKind::Skills, name)
                .await
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test]
async fn install_refuses_orphan_library_entry() {
    let state = state(None);
    state
        .library
        .replace_all(
            LibraryKind::Skills,
            "alpha",
            &[("SKILL.md".into(), "orphan".into())],
        )
        .await
        .unwrap();
    let err = install_names(&state, "/origin", &["alpha", "beta"])
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::CONFLICT);
    assert_eq!(err.detail, "skills already exist: alpha");
    assert_eq!(
        state
            .library
            .get_all(LibraryKind::Skills, "alpha")
            .await
            .unwrap()[0]
            .content,
        "orphan"
    );
    assert!(
        state
            .library
            .get_all(LibraryKind::Skills, "beta")
            .await
            .unwrap()
            .is_empty()
    );
}
