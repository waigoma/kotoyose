//! 最近使ったフォルダの並びは、cwd が変わった時刻だけで決まる (グラントや付け替えでは動かない)。
use kotoyose_storage::{SessionRepository, SessionSettingsPatch, StoragePool, init_schema};
use std::time::Duration;

fn cwd_patch(cwd: &str, place: &str) -> SessionSettingsPatch {
    SessionSettingsPatch {
        cwd: Some(Some(cwd.into())),
        place: Some(Some(place.into())),
        ..Default::default()
    }
}

async fn paths(sessions: &SessionRepository, place: &str) -> Vec<String> {
    sessions
        .recent_folders(place, 8)
        .await
        .unwrap()
        .into_iter()
        .map(|folder| folder.path)
        .collect()
}

async fn pause() {
    tokio::time::sleep(Duration::from_millis(15)).await;
}

async fn exercise(sessions: &SessionRepository, prefix: &str) {
    let place = format!("{prefix}-place");
    let (k1, k2) = (format!("{prefix}-k1"), format!("{prefix}-k2"));
    sessions
        .patch_session_settings(&k1, &cwd_patch("/a", &place))
        .await
        .unwrap();
    pause().await;
    sessions
        .patch_session_settings(&k2, &cwd_patch("/b", &place))
        .await
        .unwrap();
    assert_eq!(paths(sessions, &place).await, vec!["/b", "/a"]);
    pause().await;

    // グラントの追加・承認や effort の更新では、/a は新しくならない。
    sessions.add_approval_grant(&k1, "write").await.unwrap();
    pause().await;
    sessions
        .patch_session_settings(
            &k1,
            &SessionSettingsPatch {
                approval: Some(Some("edit-auto-ask".into())),
                reasoning_effort: Some(Some("low".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    // 同じ cwd を送り直しても cwd は変わっていない。
    pause().await;
    sessions
        .patch_session_settings(&k1, &cwd_patch("/a", &place))
        .await
        .unwrap();
    assert_eq!(paths(sessions, &place).await, vec!["/b", "/a"]);

    // project の紐付けを外しても動かない。
    pause().await;
    sessions
        .patch_session_settings(
            &k1,
            &SessionSettingsPatch {
                project: Some(Some("p".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(paths(sessions, &place).await, vec!["/b", "/a"]);

    // cwd を実際に変えたときだけ、そのフォルダが先頭になる。
    pause().await;
    sessions
        .patch_session_settings(&k1, &cwd_patch("/c", &place))
        .await
        .unwrap();
    assert_eq!(paths(sessions, &place).await, vec!["/c", "/b"]);
    pause().await;
    sessions
        .patch_session_settings(&k1, &cwd_patch("/a", &place))
        .await
        .unwrap();
    assert_eq!(paths(sessions, &place).await, vec!["/a", "/b"]);
}

#[tokio::test]
async fn memory_recent_folders_follow_cwd_changes_only() {
    exercise(&SessionRepository::new(StoragePool::memory()), "mem").await;
}

#[tokio::test]
async fn postgres_recent_folders_follow_cwd_changes_only() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let prefix = format!("pg-{}", uuid::Uuid::new_v4());
    let sessions = SessionRepository::new(pool.clone());
    exercise(&sessions, &prefix).await;

    // cwd_used_at を持たない既存の行は updated_at で並ぶ。
    let place = format!("{prefix}-legacy");
    sqlx::query(
        "INSERT INTO kotoyose.session_settings(conversation_key, cwd, place, updated_at)
         VALUES($1, '/legacy', $2, NOW())",
    )
    .bind(format!("{prefix}-legacy"))
    .bind(&place)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(paths(&sessions, &place).await, vec!["/legacy"]);

    sqlx::query("DELETE FROM kotoyose.session_settings WHERE conversation_key LIKE $1")
        .bind(format!("{prefix}%"))
        .execute(&pool)
        .await
        .unwrap();
}
