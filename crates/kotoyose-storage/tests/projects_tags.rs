//! projects・tags・recent folders をメモリと PostgreSQL の両方で確かめる。
//! PostgreSQL 側は KOTOYOSE_TEST_DATABASE_URL に明示した使い捨て DB だけで実行し、名前に一意な接頭辞を付けて他の行と分ける。
use kotoyose_domain::TagKind;
use kotoyose_storage::*;
use std::collections::BTreeMap;
use std::time::Duration;

fn project(name: &str, pinned: bool, position: i32) -> Project {
    Project {
        name: name.into(),
        label: format!("label {name}"),
        place: "host".into(),
        folder: "/work".into(),
        model: None,
        effort: None,
        toolset: None,
        approval: None,
        pinned,
        position,
    }
}

/// 接頭辞に一致する項目だけを残す。PostgreSQL は他のテストの行と共有されるため。
fn own_names(projects: Vec<Project>, prefix: &str) -> Vec<String> {
    projects
        .into_iter()
        .map(|project| project.name)
        .filter(|name| name.starts_with(prefix))
        .collect()
}

async fn exercise_projects_order_pinned_first(store: &ProjectStore, prefix: &str) {
    let a = format!("{prefix}-a");
    let b = format!("{prefix}-b");
    let c = format!("{prefix}-c");
    let d = format!("{prefix}-d");
    store.upsert(&project(&a, true, 2)).await.unwrap();
    store.upsert(&project(&b, true, 1)).await.unwrap();
    store.upsert(&project(&c, false, 0)).await.unwrap();
    store.upsert(&project(&d, false, 0)).await.unwrap();
    // 固定を先頭にし、その中は position、同順位は名前で並べる。
    let listed = own_names(store.list().await.unwrap(), prefix);
    assert_eq!(listed, vec![b.clone(), a.clone(), c.clone(), d.clone()]);

    // 同じ名前への upsert は置き換えになり、固定の解除で並びが変わる。
    let mut relabeled = project(&a, false, 0);
    relabeled.label = "renamed".into();
    store.upsert(&relabeled).await.unwrap();
    let listed = store.list().await.unwrap();
    let found = listed.iter().find(|row| row.name == a).unwrap();
    assert_eq!(found.label, "renamed");
    assert!(!found.pinned);
    assert_eq!(
        own_names(listed, prefix),
        vec![b.clone(), a.clone(), c.clone(), d.clone()]
    );
}

async fn exercise_delete_project_unlinks_sessions(
    store: &ProjectStore,
    sessions: &SessionRepository,
    prefix: &str,
) {
    let name = format!("{prefix}-linked");
    store.upsert(&project(&name, false, 0)).await.unwrap();
    let linked = format!("{prefix}-session-1");
    let other = format!("{prefix}-session-2");
    sessions
        .patch_session_settings(
            &linked,
            &SessionSettingsPatch {
                project: Some(Some(name.clone())),
                cwd: Some(Some("/work".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    sessions
        .patch_session_settings(
            &other,
            &SessionSettingsPatch {
                project: Some(Some(format!("{prefix}-unrelated"))),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert!(store.delete(&name).await.unwrap());
    assert!(!store.delete(&name).await.unwrap());
    let unlinked = sessions.get_session_settings(&linked).await.unwrap();
    assert!(unlinked.project.is_none());
    // 他の設定値は残し、無関係なセッションの紐付けも残す。
    assert_eq!(unlinked.cwd.as_deref(), Some("/work"));
    let kept = sessions.get_session_settings(&other).await.unwrap();
    assert_eq!(
        kept.project.as_deref(),
        Some(format!("{prefix}-unrelated").as_str())
    );
    assert!(
        own_names(store.list().await.unwrap(), prefix)
            .iter()
            .all(|listed| *listed != name)
    );
}

/// 接頭辞のエンティティだけを種類ごとに取り出す。
fn own_tags(
    all: &BTreeMap<TagKind, BTreeMap<String, Vec<String>>>,
    kind: TagKind,
    prefix: &str,
) -> BTreeMap<String, Vec<String>> {
    all.get(&kind)
        .into_iter()
        .flatten()
        .filter(|(name, _)| name.starts_with(prefix))
        .map(|(name, tags)| (name.clone(), tags.clone()))
        .collect()
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

async fn exercise_tags_replace_rename_delete(store: &TagStore, prefix: &str) {
    let github = format!("{prefix}-github");
    let gh = format!("{prefix}-gh");
    let alias = format!("{prefix}-alias");
    store
        .replace(TagKind::Mcp, &github, &strings(&["ops", "Review"]))
        .await
        .unwrap();
    store
        .replace(TagKind::Alias, &alias, &strings(&["ops"]))
        .await
        .unwrap();
    // 同じ名前の置き換えは全体を入れ替える。種類が違えば別エンティティ。
    store
        .replace(TagKind::Mcp, &github, &strings(&["Review"]))
        .await
        .unwrap();
    let all = store.all().await.unwrap();
    assert_eq!(
        own_tags(&all, TagKind::Mcp, prefix)[&github],
        strings(&["Review"])
    );
    assert_eq!(
        own_tags(&all, TagKind::Alias, prefix)[&alias],
        strings(&["ops"])
    );

    // 改名はタグを移し、旧名を残さない。
    store
        .rename_entity(TagKind::Mcp, &github, &gh)
        .await
        .unwrap();
    let all = store.all().await.unwrap();
    let mcp = own_tags(&all, TagKind::Mcp, prefix);
    assert!(!mcp.contains_key(&github));
    assert_eq!(mcp[&gh], strings(&["Review"]));

    // 改名先に既にタグがあれば和集合になる。
    store
        .replace(TagKind::Mcp, &github, &strings(&["ops"]))
        .await
        .unwrap();
    store
        .rename_entity(TagKind::Mcp, &github, &gh)
        .await
        .unwrap();
    let all = store.all().await.unwrap();
    assert_eq!(
        own_tags(&all, TagKind::Mcp, prefix)[&gh],
        strings(&["Review", "ops"])
    );

    // 空の置き換えと削除はエンティティを消す。
    store.replace(TagKind::Mcp, &gh, &[]).await.unwrap();
    let all = store.all().await.unwrap();
    assert!(!own_tags(&all, TagKind::Mcp, prefix).contains_key(&gh));
    store
        .replace(TagKind::Mcp, &gh, &strings(&["x"]))
        .await
        .unwrap();
    store.delete_entity(TagKind::Mcp, &gh).await.unwrap();
    let all = store.all().await.unwrap();
    assert!(!own_tags(&all, TagKind::Mcp, prefix).contains_key(&gh));
    // 別種類の同名エンティティは消えない。
    assert_eq!(
        own_tags(&all, TagKind::Alias, prefix)[&alias],
        strings(&["ops"])
    );
}

async fn exercise_recent_folders_distinct_latest_first(sessions: &SessionRepository, prefix: &str) {
    let place = format!("{prefix}-place");
    let other_place = format!("{prefix}-elsewhere");
    let touch = |key: String, cwd: &str, place: &str| {
        let patch = SessionSettingsPatch {
            cwd: Some(Some(cwd.into())),
            place: Some(Some(place.into())),
            ..Default::default()
        };
        async move {
            sessions.patch_session_settings(&key, &patch).await.unwrap();
        }
    };
    touch(format!("{prefix}-k1"), "/a", &place).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    touch(format!("{prefix}-k2"), "/b", &place).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    // 同じ cwd の新しいセッションは重複させず、最新の時刻で並べる。
    touch(format!("{prefix}-k3"), "/a", &place).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    touch(format!("{prefix}-k4"), "/c", &other_place).await;

    let recent = sessions.recent_folders(&place, 8).await.unwrap();
    let paths: Vec<&str> = recent.iter().map(|folder| folder.path.as_str()).collect();
    assert_eq!(paths, vec!["/a", "/b"]);
    assert!(recent[0].last_used_at >= recent[1].last_used_at);

    // limit は件数の上限になる。
    let limited = sessions.recent_folders(&place, 1).await.unwrap();
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].path, "/a");
    assert!(
        sessions
            .recent_folders(&format!("{prefix}-none"), 8)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn memory_projects_order_pinned_first() {
    let sessions = SessionRepository::new(StoragePool::memory());
    let store = ProjectStore::new(sessions);
    exercise_projects_order_pinned_first(&store, "mem").await;
}

#[tokio::test]
async fn postgres_projects_order_pinned_first() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let prefix = format!("pg-{}", uuid::Uuid::new_v4());
    let store = ProjectStore::new(SessionRepository::new(pool.clone()));
    exercise_projects_order_pinned_first(&store, &prefix).await;
    sqlx::query("DELETE FROM kotoyose.projects WHERE name LIKE $1")
        .bind(format!("{prefix}%"))
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn memory_delete_project_unlinks_sessions() {
    let sessions = SessionRepository::new(StoragePool::memory());
    let store = ProjectStore::new(sessions.clone());
    exercise_delete_project_unlinks_sessions(&store, &sessions, "mem").await;
}

#[tokio::test]
async fn postgres_delete_project_unlinks_sessions() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let prefix = format!("pg-{}", uuid::Uuid::new_v4());
    let sessions = SessionRepository::new(pool.clone());
    let store = ProjectStore::new(sessions.clone());
    exercise_delete_project_unlinks_sessions(&store, &sessions, &prefix).await;
    sqlx::query("DELETE FROM kotoyose.session_settings WHERE conversation_key LIKE $1")
        .bind(format!("{prefix}%"))
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn memory_tags_replace_rename_delete() {
    let store = TagStore::new(StoragePool::memory());
    exercise_tags_replace_rename_delete(&store, "mem").await;
}

#[tokio::test]
async fn postgres_tags_replace_rename_delete() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let prefix = format!("pg-{}", uuid::Uuid::new_v4());
    let store = TagStore::new(pool.clone());
    exercise_tags_replace_rename_delete(&store, &prefix).await;
    sqlx::query("DELETE FROM kotoyose.tags WHERE name LIKE $1")
        .bind(format!("{prefix}%"))
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn memory_recent_folders_distinct_latest_first() {
    let sessions = SessionRepository::new(StoragePool::memory());
    exercise_recent_folders_distinct_latest_first(&sessions, "mem").await;
}

#[tokio::test]
async fn postgres_recent_folders_distinct_latest_first() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let prefix = format!("pg-{}", uuid::Uuid::new_v4());
    let sessions = SessionRepository::new(pool.clone());
    exercise_recent_folders_distinct_latest_first(&sessions, &prefix).await;
    sqlx::query("DELETE FROM kotoyose.session_settings WHERE conversation_key LIKE $1")
        .bind(format!("{prefix}%"))
        .execute(&pool)
        .await
        .unwrap();
}

async fn exercise_project_model_and_effort_round_trip(store: &ProjectStore, prefix: &str) {
    let name = format!("{prefix}-model");
    let mut row = project(&name, false, 0);
    row.model = Some("openrouter/openai/gpt-x".into());
    row.effort = Some("high".into());
    store.upsert(&row).await.unwrap();
    let listed = store.list().await.unwrap();
    let found = listed.iter().find(|row| row.name == name).unwrap();
    assert_eq!(found.model.as_deref(), Some("openrouter/openai/gpt-x"));
    assert_eq!(found.effort.as_deref(), Some("high"));
}

#[tokio::test]
async fn memory_project_model_and_effort_round_trip() {
    let store = ProjectStore::new(SessionRepository::new(StoragePool::memory()));
    exercise_project_model_and_effort_round_trip(&store, "mem").await;
}

#[tokio::test]
async fn postgres_project_model_and_effort_round_trip() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let prefix = format!("pg-{}", uuid::Uuid::new_v4());
    let store = ProjectStore::new(SessionRepository::new(pool.clone()));
    exercise_project_model_and_effort_round_trip(&store, &prefix).await;
    sqlx::query("DELETE FROM kotoyose.projects WHERE name LIKE $1")
        .bind(format!("{prefix}%"))
        .execute(&pool)
        .await
        .unwrap();
}
