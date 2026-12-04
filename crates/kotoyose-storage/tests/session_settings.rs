//! セッション設定の部分更新と承認グラントの保存を、メモリと PostgreSQL の両方で確かめる。
//! PostgreSQL 側は KOTOYOSE_TEST_DATABASE_URL に明示した使い捨て DB だけで実行する。
use kotoyose_storage::*;

async fn exercise_patch_and_grants(repo: &SessionRepository, key: &str) {
    let first = repo
        .patch_session_settings(
            key,
            &SessionSettingsPatch {
                cwd: Some(Some("/work".into())),
                reasoning_effort: Some(Some("low".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(first.cwd.as_deref(), Some("/work"));
    assert_eq!(first.reasoning_effort.as_deref(), Some("low"));
    assert!(first.approval_grants.is_empty());

    // absent は保持し、null は消す。
    let kept = repo
        .patch_session_settings(
            key,
            &SessionSettingsPatch {
                cwd: Some(Some("/other".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(kept.cwd.as_deref(), Some("/other"));
    assert_eq!(kept.reasoning_effort.as_deref(), Some("low"));
    let cleared = repo
        .patch_session_settings(
            key,
            &SessionSettingsPatch {
                reasoning_effort: Some(None),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(cleared.reasoning_effort.is_none());
    assert_eq!(cleared.cwd.as_deref(), Some("/other"));
    let stored = repo.get_session_settings(key).await.unwrap();
    assert_eq!(stored.cwd.as_deref(), Some("/other"));
    assert!(stored.reasoning_effort.is_none());

    // 承認値の設定は初回の変更として扱われるが、グラントはまだ無い。
    let approval = SessionSettingsPatch {
        approval: Some(Some("edit-auto-ask".into())),
        ..Default::default()
    };
    repo.patch_session_settings(key, &approval).await.unwrap();

    // 同じグラントは重複しない。
    for class in ["write", "write", "read"] {
        repo.add_approval_grant(key, class).await.unwrap();
    }
    let granted = repo.get_session_settings(key).await.unwrap();
    assert_eq!(granted.approval_grants, vec!["write", "read"]);

    // 同じ承認値の再送はグラントを残す。値が変わったときだけ消す。
    let same = repo.patch_session_settings(key, &approval).await.unwrap();
    assert_eq!(same.approval_grants, vec!["write", "read"]);
    let changed = repo
        .patch_session_settings(
            key,
            &SessionSettingsPatch {
                approval: Some(Some("read-only".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(changed.approval.as_deref(), Some("read-only"));
    assert!(changed.approval_grants.is_empty());
}

#[tokio::test]
async fn memory_patch_keeps_absent_clears_null_and_dedups_grants() {
    let repo = SessionRepository::default();
    exercise_patch_and_grants(&repo, "memory-key").await;
}

#[tokio::test]
async fn postgres_patch_keeps_absent_clears_null_and_dedups_grants() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let repo = SessionRepository::new(pool.clone());
    let key = format!("test-{}", uuid::Uuid::new_v4());
    exercise_patch_and_grants(&repo, &key).await;
    sqlx::query("DELETE FROM kotoyose.session_settings WHERE conversation_key=$1")
        .bind(&key)
        .execute(&pool)
        .await
        .unwrap();
}

/// 2.1 の `engine` 列だけを持つ行は、モデル未選択として読む。
#[tokio::test]
async fn postgres_row_with_only_the_old_engine_column_has_no_model() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let key = format!("legacy-{}", uuid::Uuid::new_v4());
    sqlx::query(
        "INSERT INTO kotoyose.session_settings (conversation_key, engine) VALUES ($1, 'opus')",
    )
    .bind(&key)
    .execute(&pool)
    .await
    .unwrap();
    let repo = SessionRepository::new(pool.clone());
    let settings = repo.get_session_settings(&key).await.unwrap();
    assert_eq!(settings.model, None);
    // 後から選んだモデルは model 列に入り、engine 列は読まれないままになる。
    let patched = repo
        .patch_session_settings(
            &key,
            &SessionSettingsPatch {
                model: Some(Some("claude/claude-opus-5-5".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(patched.model.as_deref(), Some("claude/claude-opus-5-5"));
    sqlx::query("DELETE FROM kotoyose.session_settings WHERE conversation_key=$1")
        .bind(&key)
        .execute(&pool)
        .await
        .unwrap();
}
