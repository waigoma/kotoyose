//! 委譲の記録に対してメモリと PostgreSQL で同じ結果を確かめる。
use chrono::{Duration, Utc};
use kotoyose_storage::{InteractionRecord, SessionRepository, StoragePool, init_schema};
use serde_json::{Value, json};

async fn each_backend(test: impl AsyncFn(SessionRepository, String)) {
    test(
        SessionRepository::new(StoragePool::memory()),
        "test-owner".into(),
    )
    .await;
    if let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") {
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        init_schema(&pool).await.unwrap();
        let owner = uuid::Uuid::new_v4().to_string();
        test(SessionRepository::new(pool.clone()), owner.clone()).await;
        sqlx::query("DELETE FROM kotoyose.interactions WHERE api_key_name IN ($1, $2)")
            .bind(&owner)
            .bind(format!("{owner}-other"))
            .execute(&pool)
            .await
            .unwrap();
    }
}

async fn insert(repo: &SessionRepository, owner: &str, metadata: Value, finished: bool) -> i64 {
    let id = repo
        .record_received(InteractionRecord {
            api_key_name: Some(owner.into()),
            conversation_key: Some("conversation".into()),
            metadata,
            ..Default::default()
        })
        .await
        .unwrap();
    if finished {
        repo.record_completed(id, "result", None, None)
            .await
            .unwrap();
    }
    id
}

fn child(parent: &str) -> Value {
    json!({
        "agent_origin": "subagent",
        "parent_conversation_key": parent,
        "delegation_task_id": uuid::Uuid::new_v4().to_string(),
        "delegation_scope": "grant",
        "delegation_mode": "async"
    })
}

#[tokio::test]
async fn undelivered_async_children_selects_only_finished_async_grant_children() {
    each_backend(async |repo, owner| {
        let since = Utc::now() - Duration::days(7);
        let expected = insert(&repo, &owner, child("parent"), true).await;
        insert(&repo, &owner, child("parent"), false).await;
        for (key, value) in [
            ("delegation_mode", json!("sync")),
            ("delegation_scope", json!("api_key")),
            ("delivered_at", json!(Utc::now())),
        ] {
            let mut metadata = child("parent");
            metadata[key] = value;
            insert(&repo, &owner, metadata, true).await;
        }
        let mut legacy = child("parent");
        legacy.as_object_mut().unwrap().remove("delegation_task_id");
        insert(&repo, &owner, legacy, true).await;
        let rows = repo
            .undelivered_async_children(&owner, since)
            .await
            .unwrap();
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [expected]);
    })
    .await;
}

#[tokio::test]
async fn mark_delegations_delivered_only_touches_undelivered_rows() {
    each_backend(async |repo, owner| {
        let metadata = child("parent");
        let task_ids = [metadata["delegation_task_id"].as_str().unwrap().to_owned()];
        let id = insert(&repo, &owner, metadata, true).await;
        let at = Utc::now();
        assert_eq!(
            repo.mark_delegations_delivered(&task_ids, at)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            repo.mark_delegations_delivered(&task_ids, at + Duration::seconds(1))
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            repo.find_by_id(id).await.unwrap().unwrap().metadata["delivered_at"],
            json!(at)
        );
    })
    .await;
}

#[tokio::test]
async fn find_delegation_returns_the_row_by_task_id() {
    each_backend(async |repo, owner| {
        let metadata = child("parent");
        let task_id = metadata["delegation_task_id"].as_str().unwrap().to_owned();
        let id = insert(&repo, &owner, metadata, false).await;
        assert_eq!(
            repo.find_delegation(&task_id).await.unwrap().unwrap().id,
            id
        );
        assert!(repo.find_delegation("missing").await.unwrap().is_none());
    })
    .await;
}

#[tokio::test]
async fn latest_parent_turn_skips_child_rows() {
    each_backend(async |repo, owner| {
        insert(&repo, &owner, json!({}), true).await;
        let expected = insert(&repo, &owner, json!({}), false).await;
        insert(&repo, &owner, child("parent"), true).await;
        assert_eq!(
            repo.latest_parent_turn(&owner, "conversation")
                .await
                .unwrap()
                .unwrap()
                .id,
            expected
        );
    })
    .await;
}

#[tokio::test]
async fn suppress_children_of_marks_only_that_parents_children() {
    each_backend(async |repo, owner| {
        let id = insert(&repo, &owner, child("parent"), false).await;
        let other = insert(&repo, &owner, child("other"), true).await;
        let at = Utc::now();
        assert_eq!(
            repo.suppress_children_of(&owner, "parent", at)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            repo.find_by_id(id).await.unwrap().unwrap().metadata["delivered_at"],
            json!(at)
        );
        assert!(
            repo.find_by_id(other)
                .await
                .unwrap()
                .unwrap()
                .metadata
                .get("delivered_at")
                .is_none()
        );
    })
    .await;
}

#[tokio::test]
async fn merge_interaction_metadata_keeps_other_keys() {
    each_backend(async |repo, owner| {
        let id = insert(
            &repo,
            &owner,
            json!({"messages": ["hello"], "nested": {"old": true}}),
            false,
        )
        .await;
        repo.merge_interaction_metadata(id, &json!({"nested": {"new": true}}))
            .await
            .unwrap();
        assert_eq!(
            repo.find_by_id(id).await.unwrap().unwrap().metadata,
            json!({"messages": ["hello"], "nested": {"new": true}})
        );
    })
    .await;
}

#[tokio::test]
async fn children_of_returns_only_that_parents_children_newest_first() {
    each_backend(async |repo, owner| {
        let older = insert(&repo, &owner, child("parent"), false).await;
        let mut delivered = child("parent");
        delivered["delivered_at"] = json!(Utc::now());
        let newer = insert(&repo, &owner, delivered, true).await;
        insert(&repo, &owner, child("other"), true).await;
        let mut api = child("parent");
        api["delegation_scope"] = json!("api_key");
        insert(&repo, &owner, api, true).await;
        let mut legacy = child("parent");
        legacy.as_object_mut().unwrap().remove("delegation_task_id");
        insert(&repo, &owner, legacy, true).await;
        let rows = repo.children_of(&owner, "parent", 2).await.unwrap();
        assert_eq!(
            rows.iter().map(|r| r.id).collect::<Vec<_>>(),
            [newer, older]
        );
        assert_eq!(
            repo.children_of(&owner, "parent", 1).await.unwrap()[0].id,
            newer
        );
    })
    .await;
}

#[tokio::test]
async fn child_queries_exclude_other_owners_and_deleted_rows() {
    each_backend(async |repo, owner| {
        // 別の会話キーで記録して、対象の子だけを論理削除する。
        let deleted = repo
            .record_received(InteractionRecord {
                api_key_name: Some(owner.clone()),
                conversation_key: Some("deleted-child".into()),
                metadata: child("parent"),
                ..Default::default()
            })
            .await
            .unwrap();
        repo.record_completed(deleted, "result", None, None)
            .await
            .unwrap();
        assert_eq!(
            repo.soft_delete_session("deleted-child", None, None, Some(&owner))
                .await
                .unwrap(),
            1
        );
        insert(&repo, &format!("{owner}-other"), child("parent"), true).await;
        let since = Utc::now() - Duration::days(7);
        let old = repo
            .record_received(InteractionRecord {
                api_key_name: Some(owner.clone()),
                conversation_key: Some("old-child".into()),
                received_at: since - Duration::seconds(1),
                metadata: child("parent"),
                ..Default::default()
            })
            .await
            .unwrap();
        repo.record_completed(old, "result", None, None)
            .await
            .unwrap();
        let expected = insert(&repo, &owner, child("parent"), true).await;

        let undelivered = repo
            .undelivered_async_children(&owner, since)
            .await
            .unwrap();
        assert_eq!(
            undelivered.iter().map(|row| row.id).collect::<Vec<_>>(),
            [expected]
        );
        let children = repo.children_of(&owner, "parent", 10).await.unwrap();
        assert_eq!(
            children.iter().map(|row| row.id).collect::<Vec<_>>(),
            [expected, old]
        );
    })
    .await;
}
