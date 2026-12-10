use super::apply_tests::state;
use super::*;
use crate::{error::AppError, state::AppState};
use axum::http::StatusCode;
use kotoyose_domain::McpServer;
use kotoyose_sources::{
    bundle::{Bundle, LayoutHint, interpret},
    model::{
        GithubSpec, ItemKind, ItemRef, LocalSpec, McpDraft, NpmSpec, Pin, Provenance, Resolved,
        SourceRecord, SourceSpec,
    },
    policy::Limits,
    tree::FileTree,
};
use kotoyose_storage::library::LibraryKind;

/// (ディレクトリ名, 本文) から SKILL.md だけのバンドルを作る。
fn bundle_of(skills: &[(&str, &str)], drafts: Vec<McpDraft>) -> Bundle {
    let mut tree = FileTree::default();
    // interpret は SKILL.md が 1 つも無いと失敗するので、スキル無しの場合は捨てる仮のスキルを入れる。
    if skills.is_empty() {
        tree.insert("tmp/SKILL.md".into(), b"---\nname: tmp\n---\n".to_vec());
    }
    for (name, body) in skills {
        tree.insert(
            format!("{name}/SKILL.md"),
            format!("---\nname: {name}\ndescription: {body}\n---\n{body}\n").into_bytes(),
        );
    }
    let mut bundle =
        interpret(tree, vec![], LayoutHint::Auto, "fallback", &Limits::DEFAULT).unwrap();
    if skills.is_empty() {
        bundle.skills.clear();
    }
    bundle.mcp_drafts = drafts;
    bundle
}

fn stdio(command: &str) -> McpServer {
    McpServer::Stdio {
        command: command.into(),
        args: vec![],
        env: Default::default(),
    }
}

fn draft(name: &str, command: &str) -> McpDraft {
    McpDraft {
        name: name.into(),
        server: stdio(command),
        warnings: vec![],
    }
}

fn origin() -> SourceSpec {
    SourceSpec::Local(LocalSpec {
        path: "/origin".into(),
    })
}

fn resolved(origin: &SourceSpec) -> Resolved {
    Resolved {
        concrete: origin.clone(),
        pin: Pin::Content {
            sha256: "test".into(),
        },
        catalog_pin: None,
    }
}

fn selection(names: &[&str], drafts: &[&str]) -> apply::Selection {
    apply::Selection {
        skills: names
            .iter()
            .map(|name| apply::SkillPick {
                source_path: (*name).into(),
                name: (*name).into(),
            })
            .collect(),
        mcp_drafts: drafts.iter().map(|name| (*name).into()).collect(),
    }
}

async fn install(
    state: &AppState,
    skills: &[(&str, &str)],
    drafts: Vec<McpDraft>,
    draft_names: &[&str],
) -> SourceRecord {
    let names = skills.iter().map(|(name, _)| *name).collect::<Vec<_>>();
    apply::install(
        state,
        origin(),
        resolved(&origin()),
        bundle_of(skills, drafts),
        selection(&names, draft_names),
    )
    .await
    .unwrap()
}

async fn update(
    state: &AppState,
    id: &str,
    skills: &[(&str, &str)],
    drafts: Vec<McpDraft>,
    draft_names: &[&str],
    local: Option<apply::LocalChanges>,
) -> Result<(SourceRecord, Vec<ItemRef>), AppError> {
    let names = skills.iter().map(|(name, _)| *name).collect::<Vec<_>>();
    apply::update(
        state,
        id,
        resolved(&origin()),
        bundle_of(skills, drafts),
        selection(&names, draft_names),
        local,
    )
    .await
}

async fn skill_text(state: &AppState, name: &str) -> String {
    state
        .library
        .get_all(LibraryKind::Skills, name)
        .await
        .unwrap()
        .into_iter()
        .find(|doc| doc.path == "SKILL.md")
        .and_then(|doc| doc.content.as_text().map(str::to_owned))
        .unwrap_or_default()
}

async fn edit_locally(state: &AppState, name: &str) {
    state
        .library
        .replace_all(
            LibraryKind::Skills,
            name,
            &[("SKILL.md".into(), "local edit".into())],
        )
        .await
        .unwrap();
}

fn digest_of<'a>(record: &'a SourceRecord, name: &str) -> Option<&'a str> {
    record
        .items
        .iter()
        .find(|item| item.name == name)
        .and_then(|item| item.digest.as_deref())
}

#[tokio::test]
async fn update_rewrites_unmodified_skills_and_refreshes_description() {
    let state = state(None);
    let record = install(&state, &[("alpha", "v1")], vec![], &[]).await;
    let (updated, detached) = update(&state, &record.id, &[("alpha", "v2")], vec![], &[], None)
        .await
        .unwrap();
    assert!(detached.is_empty());
    assert_ne!(digest_of(&updated, "alpha"), digest_of(&record, "alpha"));
    assert!(skill_text(&state, "alpha").await.contains("v2"));
    assert_eq!(
        state.config.read().await.skills["alpha"]
            .description
            .as_deref(),
        Some("v2")
    );
    assert_eq!(load_all(&state).await.unwrap(), vec![updated]);
}

/// 選ばなかった候補を記録に残し、次の更新の初期選択に使う。更新で選び直せば記録も変わる。
#[tokio::test]
async fn install_and_update_remember_declined_candidates() {
    let state = state(None);
    let skills = [("a", "A"), ("b", "B"), ("c", "C")];
    let record = apply::install(
        &state,
        origin(),
        resolved(&origin()),
        bundle_of(&skills, vec![draft("d1", "run"), draft("d2", "run")]),
        selection(&["a"], &["d1"]),
    )
    .await
    .unwrap();
    assert_eq!(record.declined.skills, ["b", "c"]);
    assert_eq!(record.declined.mcp_drafts, ["d2"]);

    let (record, _) = apply::update(
        &state,
        &record.id,
        resolved(&origin()),
        bundle_of(&[("a", "A"), ("b", "B"), ("c", "C"), ("new", "N")], vec![]),
        selection(&["a", "b", "new"], &[]),
        None,
    )
    .await
    .unwrap();
    assert_eq!(record.declined.skills, ["c"]);
    assert!(record.declined.mcp_drafts.is_empty());
}

#[tokio::test]
async fn update_refuses_locally_modified_without_choice() {
    let state = state(None);
    let record = install(&state, &[("alpha", "v1")], vec![], &[]).await;
    edit_locally(&state, "alpha").await;
    let err = update(&state, &record.id, &[("alpha", "v2")], vec![], &[], None)
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::CONFLICT);
    assert_eq!(
        err.detail,
        "skills edited locally: alpha; choose keep or overwrite"
    );
    assert_eq!(skill_text(&state, "alpha").await, "local edit");
    assert_eq!(load_all(&state).await.unwrap(), vec![record]);
}

#[tokio::test]
async fn update_keep_preserves_local_edit() {
    let state = state(None);
    let record = install(&state, &[("alpha", "v1"), ("beta", "v1")], vec![], &[]).await;
    edit_locally(&state, "alpha").await;
    let (updated, _) = update(
        &state,
        &record.id,
        &[("alpha", "v2"), ("beta", "v2")],
        vec![],
        &[],
        Some(apply::LocalChanges::Keep),
    )
    .await
    .unwrap();
    assert_eq!(skill_text(&state, "alpha").await, "local edit");
    assert_eq!(digest_of(&updated, "alpha"), digest_of(&record, "alpha"));
    assert!(skill_text(&state, "beta").await.contains("v2"));
    assert_ne!(digest_of(&updated, "beta"), digest_of(&record, "beta"));
    assert_eq!(
        state.config.read().await.skills["alpha"]
            .description
            .as_deref(),
        Some("v1")
    );
}

#[tokio::test]
async fn update_keep_restores_a_kept_skill_missing_from_config() {
    let state = state(None);
    let record = install(&state, &[("alpha", "v1")], vec![], &[]).await;
    edit_locally(&state, "alpha").await;
    // 書き込み途中で落ちた状態: レコードはあるが config にスキルが無い。
    state.config.write().await.skills.remove("alpha");
    update(
        &state,
        &record.id,
        &[("alpha", "v2")],
        vec![],
        &[],
        Some(apply::LocalChanges::Keep),
    )
    .await
    .unwrap();
    assert!(state.config.read().await.skills.contains_key("alpha"));
    // 手元の編集は Library に残る。
    assert_eq!(skill_text(&state, "alpha").await, "local edit");
}

#[tokio::test]
async fn update_overwrite_replaces_local_edit() {
    let state = state(None);
    let record = install(&state, &[("alpha", "v1")], vec![], &[]).await;
    edit_locally(&state, "alpha").await;
    let (updated, _) = update(
        &state,
        &record.id,
        &[("alpha", "v2")],
        vec![],
        &[],
        Some(apply::LocalChanges::Overwrite),
    )
    .await
    .unwrap();
    assert!(skill_text(&state, "alpha").await.contains("v2"));
    assert_ne!(digest_of(&updated, "alpha"), digest_of(&record, "alpha"));
}

#[tokio::test]
async fn update_detaches_skills_dropped_upstream() {
    let state = state(None);
    let record = install(&state, &[("alpha", "v1"), ("beta", "v1")], vec![], &[]).await;
    let (updated, detached) = update(&state, &record.id, &[("alpha", "v2")], vec![], &[], None)
        .await
        .unwrap();
    assert_eq!(detached.len(), 1);
    assert_eq!(detached[0].name, "beta");
    assert_eq!(updated.items.len(), 1);
    assert!(state.config.read().await.skills.contains_key("beta"));
    assert!(skill_text(&state, "beta").await.contains("v1"));
}

#[tokio::test]
async fn update_adds_new_upstream_skill_and_refuses_foreign_name() {
    let state = state(None);
    let record = install(&state, &[("alpha", "v1")], vec![], &[]).await;
    state
        .config
        .write()
        .await
        .skills
        .insert("gamma".into(), Default::default());
    let err = update(
        &state,
        &record.id,
        &[("alpha", "v1"), ("gamma", "v1")],
        vec![],
        &[],
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(err.status, StatusCode::CONFLICT);
    assert_eq!(err.detail, "skills already exist: gamma");
    let (updated, _) = update(
        &state,
        &record.id,
        &[("alpha", "v1"), ("delta", "v1")],
        vec![],
        &[],
        None,
    )
    .await
    .unwrap();
    assert!(owner(&[updated], ItemKind::Skill, "delta").is_some());
    assert!(state.config.read().await.skills.contains_key("delta"));
}

#[tokio::test]
async fn update_unknown_or_declared_source_is_refused() {
    let state = state(None);
    let err = update(&state, "missing", &[], vec![], &[], None)
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::NOT_FOUND);
    state
        .config
        .write()
        .await
        .mcps
        .insert("srv".into(), stdio("x"));
    let declared = apply::set_declared_origin(&state, "srv", npm_origin())
        .await
        .unwrap();
    let err = update(&state, &declared.id, &[], vec![], &[], None)
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn update_never_touches_enabled_mcp() {
    let state = state(None);
    let record = install(
        &state,
        &[("alpha", "v1")],
        vec![draft("srv", "one")],
        &["srv"],
    )
    .await;
    let name = apply::enable_draft(&state, &record.id, "srv", None)
        .await
        .unwrap();
    assert_eq!(name, "srv");
    // 利用者が有効化した MCP を編集した。
    state
        .config
        .write()
        .await
        .mcps
        .insert("srv".into(), stdio("edited"));

    // 上流が同じ下書きを変更しても、有効な MCP は書き換えず、差分のある下書きだけ再登録する。
    let (updated, _) = update(
        &state,
        &record.id,
        &[("alpha", "v2")],
        vec![draft("srv", "two"), draft("other", "o")],
        &["srv", "other"],
        None,
    )
    .await
    .unwrap();
    assert!(matches!(
        &state.config.read().await.mcps["srv"],
        McpServer::Stdio { command, .. } if command == "edited"
    ));
    assert!(
        updated
            .items
            .iter()
            .any(|item| item.kind == ItemKind::Mcp && item.name == "srv")
    );
    let mut names = updated
        .drafts
        .iter()
        .map(|d| d.name.as_str())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["other", "srv"]);

    // 有効な定義と同じ下書きは再登録しない。
    state
        .config
        .write()
        .await
        .mcps
        .insert("srv".into(), stdio("two"));
    let (updated, _) = update(
        &state,
        &record.id,
        &[("alpha", "v3")],
        vec![draft("srv", "two")],
        &["srv"],
        None,
    )
    .await
    .unwrap();
    assert!(updated.drafts.is_empty());
}

#[tokio::test]
async fn update_rolls_back_when_config_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let mut shared = state(None);
    let record = install(&shared, &[("alpha", "v1")], vec![], &[]).await;
    // 以降の config 書き込みだけを失敗させる (置換先がディレクトリ)。
    std::sync::Arc::get_mut(&mut shared).unwrap().config_path = Some(dir.path().to_owned());
    let err = update(&shared, &record.id, &[("alpha", "v2")], vec![], &[], None)
        .await
        .unwrap_err();
    assert_eq!(err.detail, "config write failed");
    assert!(skill_text(&shared, "alpha").await.contains("v1"));
    assert_eq!(load_all(&shared).await.unwrap(), vec![record]);
}

#[tokio::test]
async fn update_does_not_resurrect_a_draft_enabled_under_another_name() {
    let state = state(None);
    let record = install(
        &state,
        &[("alpha", "v1")],
        vec![draft("srv", "one")],
        &["srv"],
    )
    .await;
    let name = apply::enable_draft(&state, &record.id, "srv", Some("renamed".into()))
        .await
        .unwrap();
    assert_eq!(name, "renamed");

    // 同じ内容の下書きは別名で有効化済みなので、更新しても下書きに戻らない。
    let (updated, _) = update(
        &state,
        &record.id,
        &[("alpha", "v2")],
        vec![draft("srv", "one")],
        &["srv"],
        None,
    )
    .await
    .unwrap();
    assert!(updated.drafts.is_empty());
}

#[tokio::test]
async fn update_keeps_a_draft_when_the_same_named_mcp_is_not_managed_by_the_source() {
    let state = state(None);
    let record = install(&state, &[("alpha", "v1")], vec![], &[]).await;
    // 利用者が同名・同内容の MCP を自分で登録した。取り込み元の管理下ではないので下書きは消さない。
    state
        .config
        .write()
        .await
        .mcps
        .insert("srv".into(), stdio("one"));
    let (updated, _) = update(
        &state,
        &record.id,
        &[("alpha", "v2")],
        vec![draft("srv", "one")],
        &["srv"],
        None,
    )
    .await
    .unwrap();
    assert_eq!(updated.drafts.len(), 1);
}

#[tokio::test]
async fn update_rolls_back_when_a_library_write_fails_midway() {
    let state = state(None);
    let record = install(&state, &[("alpha", "v1"), ("beta", "v1")], vec![], &[]).await;
    let mut bundle = bundle_of(&[("alpha", "v2"), ("beta", "v2")], vec![]);
    // Library が拒否する内容 (NUL) を 2 件目に仕込み、ループ途中で失敗させる。
    bundle.skills[1].files = vec![("SKILL.md".into(), "bad\0content".into())];
    let err = apply::update(
        &state,
        &record.id,
        resolved(&origin()),
        bundle,
        selection(&["alpha", "beta"], &[]),
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(skill_text(&state, "alpha").await.contains("v1"));
    assert!(skill_text(&state, "beta").await.contains("v1"));
    assert_eq!(load_all(&state).await.unwrap(), vec![record]);
}

#[tokio::test]
async fn update_restores_a_missing_non_kept_skill_to_config() {
    let state = state(None);
    let record = install(&state, &[("alpha", "v1")], vec![], &[]).await;
    // 書き込み途中で落ちた状態: レコードはあるが config にスキルが無い。
    state.config.write().await.skills.remove("alpha");
    update(&state, &record.id, &[("alpha", "v2")], vec![], &[], None)
        .await
        .unwrap();
    assert!(state.config.read().await.skills.contains_key("alpha"));
}

#[tokio::test]
async fn enable_draft_adds_mcp_and_item() {
    let state = state(None);
    let record = install(&state, &[], vec![draft("srv", "one")], &["srv"]).await;
    let name = apply::enable_draft(&state, &record.id, "srv", Some("renamed".into()))
        .await
        .unwrap();
    assert_eq!(name, "renamed");
    assert!(state.config.read().await.mcps.contains_key("renamed"));
    let records = load_all(&state).await.unwrap();
    assert!(records[0].drafts.is_empty());
    assert_eq!(
        owner(&records, ItemKind::Mcp, "renamed").map(|r| r.id.as_str()),
        Some(record.id.as_str())
    );
}

/// 取り込み・更新・下書きの有効化で、項目に取り込み元の短い名前のタグを足す。手で付けたタグは残す。
#[tokio::test]
async fn imported_items_get_the_source_name_as_a_tag() {
    use kotoyose_domain::TagKind;
    let state = state(None);
    let record = install(
        &state,
        &[("alpha", "v1")],
        vec![draft("srv", "one")],
        &["srv"],
    )
    .await;
    let tags = |kind, name: &'static str| {
        let state = state.clone();
        async move {
            state.tags.all().await.unwrap()[&kind]
                .get(name)
                .cloned()
                .unwrap_or_default()
        }
    };
    assert_eq!(tags(TagKind::Skill, "alpha").await, ["origin"]);

    state
        .tags
        .replace(TagKind::Skill, "alpha", &["mine".into()])
        .await
        .unwrap();
    update(
        &state,
        &record.id,
        &[("alpha", "v2"), ("beta", "v1")],
        vec![draft("srv", "one")],
        &["srv"],
        None,
    )
    .await
    .unwrap();
    assert_eq!(tags(TagKind::Skill, "alpha").await, ["mine", "origin"]);
    assert_eq!(tags(TagKind::Skill, "beta").await, ["origin"]);

    apply::enable_draft(&state, &record.id, "srv", Some("renamed".into()))
        .await
        .unwrap();
    assert_eq!(tags(TagKind::Mcp, "renamed").await, ["origin"]);
}

#[tokio::test]
async fn enable_draft_name_conflict() {
    let state = state(None);
    let record = install(&state, &[], vec![draft("srv", "one")], &["srv"]).await;
    state
        .config
        .write()
        .await
        .mcps
        .insert("srv".into(), stdio("mine"));
    let err = apply::enable_draft(&state, &record.id, "srv", None)
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::CONFLICT);
    assert_eq!(load_all(&state).await.unwrap(), vec![record]);
    let err = apply::enable_draft(&state, "missing", "srv", None)
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn enable_draft_rejects_invalid_name_and_unknown_draft() {
    let state = state(None);
    let record = install(&state, &[], vec![draft("srv", "one")], &["srv"]).await;
    let err = apply::enable_draft(&state, &record.id, "srv", Some("bad name".into()))
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
    let err = apply::enable_draft(&state, &record.id, "nope", None)
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::NOT_FOUND);
    assert!(state.config.read().await.mcps.is_empty());
}

#[tokio::test]
async fn enable_draft_rolls_back_record_when_config_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let mut shared = state(None);
    let record = install(&shared, &[], vec![draft("srv", "one")], &["srv"]).await;
    std::sync::Arc::get_mut(&mut shared).unwrap().config_path = Some(dir.path().to_owned());
    let err = apply::enable_draft(&shared, &record.id, "srv", None)
        .await
        .unwrap_err();
    assert_eq!(err.detail, "config write failed");
    assert!(shared.config.read().await.mcps.is_empty());
    assert_eq!(load_all(&shared).await.unwrap(), vec![record]);
}

#[tokio::test]
async fn discard_draft_removes_only_that_draft() {
    let state = state(None);
    let record = install(
        &state,
        &[],
        vec![draft("a", "x"), draft("b", "y")],
        &["a", "b"],
    )
    .await;
    apply::discard_draft(&state, &record.id, "a").await.unwrap();
    let records = load_all(&state).await.unwrap();
    assert_eq!(records[0].drafts.len(), 1);
    assert_eq!(records[0].drafts[0].name, "b");
    let err = apply::discard_draft(&state, &record.id, "a")
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::NOT_FOUND);
}

fn npm_origin() -> SourceSpec {
    SourceSpec::Npm(NpmSpec {
        package: "pkg".into(),
        version: None,
        path: None,
    })
}

#[tokio::test]
async fn declared_origin_rejected_for_imported_mcp() {
    let state = state(None);
    let record = install(&state, &[], vec![draft("srv", "one")], &["srv"]).await;
    apply::enable_draft(&state, &record.id, "srv", None)
        .await
        .unwrap();
    let err = apply::set_declared_origin(&state, "srv", npm_origin())
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::CONFLICT);
    assert_eq!(err.detail, "MCP comes from an imported source");
}

#[tokio::test]
async fn declared_origin_set_replace_and_clear() {
    let state = state(None);
    let err = apply::set_declared_origin(&state, "srv", npm_origin())
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::NOT_FOUND);
    state
        .config
        .write()
        .await
        .mcps
        .insert("srv".into(), stdio("x"));
    let err = apply::set_declared_origin(&state, "srv", origin())
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);

    let first = apply::set_declared_origin(&state, "srv", npm_origin())
        .await
        .unwrap();
    assert_eq!(first.provenance, Provenance::Declared);
    let github = SourceSpec::Github(GithubSpec {
        repo: "o/r".into(),
        path: None,
        reference: None,
        token_secret: None,
    });
    let second = apply::set_declared_origin(&state, "srv", github.clone())
        .await
        .unwrap();
    let records = load_all(&state).await.unwrap();
    assert_eq!(records, vec![second.clone()]);
    assert_eq!(second.origin, github);
    assert!(apply::clear_declared_origin(&state, "srv").await.unwrap());
    assert!(!apply::clear_declared_origin(&state, "srv").await.unwrap());
    assert!(load_all(&state).await.unwrap().is_empty());
    assert!(state.config.read().await.mcps.contains_key("srv"));
}

#[tokio::test]
async fn clear_declared_origin_refuses_imported_mcp() {
    let state = state(None);
    let record = install(&state, &[], vec![draft("srv", "one")], &["srv"]).await;
    apply::enable_draft(&state, &record.id, "srv", None)
        .await
        .unwrap();
    let err = apply::clear_declared_origin(&state, "srv")
        .await
        .unwrap_err();
    assert_eq!(err.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn record_with_skills_absent_from_config_is_tolerated() {
    // 記録の保存後、config 反映前に落ちた場合の残骸を再現する。
    let state = state(None);
    let record = install(&state, &[("alpha", "v1")], vec![], &[]).await;
    state.config.write().await.skills.clear();
    let records = load_all(&state).await.unwrap();
    assert!(owner(&records, ItemKind::Skill, "alpha").is_some());
    follow_rename(&state, ItemKind::Skill, "alpha", "renamed").await;
    follow_rename(&state, ItemKind::Skill, "renamed", "alpha").await;
    // 更新は欠けたスキルを config へ戻す。
    let (updated, _) = update(&state, &record.id, &[("alpha", "v2")], vec![], &[], None)
        .await
        .unwrap();
    assert!(state.config.read().await.skills.contains_key("alpha"));
    assert!(owner(&[updated], ItemKind::Skill, "alpha").is_some());
    // 忘れる操作も config に依存しない。
    state.config.write().await.skills.clear();
    assert_eq!(apply::forget(&state, &record.id).await.unwrap().len(), 1);
}
