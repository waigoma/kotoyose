//! `KOTOYOSE_TEST_DATABASE_URL` に明示した使い捨て DB だけで実行する。
use kotoyose_storage::*;
use serde_json::json;
#[tokio::test]
async fn postgres_schema_preserves_v1_data_and_repository_lifecycle() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let key = format!("test-{}", uuid::Uuid::new_v4());
    sqlx::query("INSERT INTO kotoyose.sessions(conversation_key,claude_session_id,model,metadata) VALUES($1,'legacy-id','old-model','{\"extra\":true}')").bind(&key).execute(&pool).await.unwrap();
    init_schema(&pool).await.unwrap();
    init_schema(&pool).await.unwrap();
    let old: (String, serde_json::Value) = sqlx::query_as(
        "SELECT runtime_session_id,metadata FROM kotoyose.sessions WHERE conversation_key=$1",
    )
    .bind(&key)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(old.0, "legacy-id");
    assert_eq!(old.1["extra"], true);
    let repo = SessionRepository::new(pool.clone());
    assert_eq!(
        repo.lookup_session(&key, Some("claude"), None, None)
            .await
            .unwrap()
            .as_deref(),
        Some("legacy-id")
    );
    let id = repo
        .record_received(InteractionRecord {
            conversation_key: Some(key.clone()),
            prompt: "first prompt".into(),
            model: "model".into(),
            api_key_name: Some("scope-a".into()),
            metadata: json!({"session_title":"native"}),
            ..Default::default()
        })
        .await
        .unwrap();
    repo.record_received(InteractionRecord {
        conversation_key: Some(key.clone()),
        prompt: "foreign private".into(),
        api_key_name: Some("scope-b".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    assert!(
        repo.get_session_detail(&key, None, None, None)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.list_sessions(100, 0, Some("foreign private"), true, Some("scope-a"))
            .await
            .unwrap()
            .is_empty()
    );
    let detail = repo
        .get_session_detail(&key, None, None, Some("scope-a"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.summary.title.as_deref(), Some("native"));
    assert_eq!(detail.interactions.len(), 1);
    repo.set_session_title(&key, Some("custom")).await.unwrap();
    assert_eq!(
        repo.get_session_title(&key).await.unwrap().as_deref(),
        Some("custom")
    );
    repo.record_completed(id, "reply", Some(5), Some(9))
        .await
        .unwrap();
    assert!(repo.find_by_id(id).await.unwrap().is_some());
    assert!(
        !repo
            .exists_duplicate(&key, chrono::Utc::now(), "first prompt")
            .await
            .unwrap()
    );
    let (page, total) = repo
        .list_paginated(
            &InteractionListFilter {
                owners: vec!["scope-a".into()],
                conversation_key: Some(key.clone()),
                ..Default::default()
            },
            1,
            0,
        )
        .await
        .unwrap();
    assert_eq!(total, 1);
    assert_eq!(page[0].id, id);
    assert_eq!(
        repo.list_paginated(
            &InteractionListFilter {
                owners: vec!["scope-a".into()],
                conversation_key: Some(key.clone()),
                ..Default::default()
            },
            1,
            5
        )
        .await
        .unwrap()
        .1,
        1
    );
    let event = InteractionEventRow {
        id: 0,
        interaction_id: id,
        seq: 1,
        ts: chrono::Utc::now(),
        kind: "text".into(),
        tool_name: None,
        summary: None,
        payload: Some(json!({"x":1})),
    };
    repo.append_event(event.clone()).await.unwrap();
    assert!(repo.append_event(event).await.is_err());
    assert_eq!(repo.list_events(id).await.unwrap().len(), 1);
    let exported = repo
        .export_interactions(None, 100, Some("scope-a"))
        .await
        .unwrap();
    assert!(exported.iter().any(|r| r.id == id));
    assert!(repo.compute_stats().await.unwrap().completed >= 1);
    assert_eq!(repo.compute_hourly_stats(2).await.unwrap().len(), 2);
    assert_eq!(
        repo.soft_delete_session(&key, None, None, Some("scope-a"))
            .await
            .unwrap(),
        1
    );
    assert!(
        repo.get_session_detail(&key, None, None, Some("scope-b"))
            .await
            .unwrap()
            .is_some()
    );
    repo.upsert_session(SessionRecord {
        conversation_key: key.clone(),
        claude_session_id: "new".into(),
        runtime_session_id: Some("new".into()),
        provider: "codex".into(),
        model: "model".into(),
        metadata: json!({"session_identity":"who"}),
    })
    .await
    .unwrap();
    assert_eq!(
        repo.lookup_session(&key, Some("codex"), None, Some("who"))
            .await
            .unwrap()
            .as_deref(),
        Some("new")
    );
    let keys = ApiKeyStore::new(pool.clone());
    let name = format!("test-{}", uuid::Uuid::new_v4());
    let (_, token) = keys.create(&name, None).await.unwrap();
    assert_eq!(keys.authenticate(&token).await.unwrap().unwrap().name, name);
    assert!(!keys.delete(&name).await.unwrap());
    assert!(keys.list().await.unwrap().iter().any(|k| k.name == name));
    keys.revoke(&name).await.unwrap();
    assert!(keys.authenticate(&token).await.unwrap().is_none());
    assert!(keys.delete(&name).await.unwrap());
    pool.close().await;
}

#[tokio::test]
async fn stale_in_progress_marked_failed_on_startup() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = StoragePool::connect(Some(&url)).await.unwrap();
    let repo = SessionRepository::new(pool.pg_pool().unwrap());
    let started_at = chrono::DateTime::from_timestamp_secs(chrono::Utc::now().timestamp()).unwrap();
    let before_start = started_at - chrono::TimeDelta::seconds(1);
    let after_start = started_at + chrono::TimeDelta::seconds(1);
    let record = |received_at| InteractionRecord {
        received_at,
        ..InteractionRecord::default()
    };
    let stale = repo.record_received(record(before_start)).await.unwrap();
    let completed = repo.record_received(record(before_start)).await.unwrap();
    let at_start = repo.record_received(record(started_at)).await.unwrap();
    let after_start = repo.record_received(record(after_start)).await.unwrap();
    repo.record_completed(completed, "complete", None, None)
        .await
        .unwrap();

    let reason = "server restarted during turn";
    repo.fail_stale_in_progress(started_at, reason)
        .await
        .unwrap();
    let row = repo.find_by_id(stale).await.unwrap().unwrap();
    assert_eq!(row.status, "failed");
    assert_eq!(row.error_message.as_deref(), Some(reason));
    assert!(row.completed_at.is_some());
    assert_eq!(
        repo.find_by_id(completed).await.unwrap().unwrap().status,
        "completed"
    );
    for id in [at_start, after_start] {
        let row = repo.find_by_id(id).await.unwrap().unwrap();
        assert_eq!(row.status, "in_progress");
        assert!(row.error_message.is_none());
        assert!(row.completed_at.is_none());
    }
}

#[tokio::test]
async fn delete_session_removes_rows() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let key = format!("test-{}", uuid::Uuid::new_v4());
    let repo = SessionRepository::new(pool.clone());
    let id = repo
        .record_received(InteractionRecord {
            conversation_key: Some(key.clone()),
            api_key_name: Some("admin".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    repo.append_event(InteractionEventRow {
        id: 0,
        interaction_id: id,
        seq: 1,
        ts: chrono::Utc::now(),
        kind: "text".into(),
        tool_name: None,
        summary: None,
        payload: None,
    })
    .await
    .unwrap();
    let cached = format!("5:admin:{key}:4:fast");
    let other_conversation = format!("{key}:other");
    let other = ResumeKey::encode("admin", &other_conversation, "fast");
    for session_key in [&key, &cached, &other] {
        repo.upsert_session(SessionRecord {
            conversation_key: session_key.clone(),
            claude_session_id: "native".into(),
            runtime_session_id: None,
            provider: "claude".into(),
            model: "fast".into(),
            metadata: json!({}),
        })
        .await
        .unwrap();
    }
    repo.set_session_title(&key, Some("title")).await.unwrap();
    for effort in ["low", "high"] {
        repo.patch_session_settings(
            &key,
            &SessionSettingsPatch {
                cwd: Some(Some("/tmp".into())),
                reasoning_effort: Some(Some(effort.into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }
    let settings = repo.get_session_settings(&key).await.unwrap();
    assert_eq!(settings.cwd.as_deref(), Some("/tmp"));
    assert_eq!(settings.reasoning_effort.as_deref(), Some("high"));
    repo.delete_session(&key).await.unwrap();
    assert!(
        repo.lookup_session(&other, None, None, None)
            .await
            .unwrap()
            .is_some()
    );
    assert!(repo.find_by_id(id).await.unwrap().is_none());
    assert!(repo.list_events(id).await.unwrap().is_empty());
    assert!(repo.get_session_title(&key).await.unwrap().is_none());
    assert!(repo.get_session_settings(&key).await.unwrap().cwd.is_none());
    for session_key in [&key, &cached] {
        assert!(
            repo.lookup_session(session_key, None, None, None)
                .await
                .unwrap()
                .is_none()
        );
    }
    repo.delete_session(&other_conversation).await.unwrap();
}

#[tokio::test]
async fn postgres_record_route_resolves_null_provider_once() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let repo = SessionRepository::new(pool.clone());
    let id = repo
        .record_received(InteractionRecord {
            model: "pool".into(),
            provider: None,
            ..Default::default()
        })
        .await
        .unwrap();
    let read = || {
        sqlx::query_as::<_, (Option<String>, String)>(
            "SELECT provider, model FROM kotoyose.interactions WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&pool)
    };
    assert_eq!(read().await.unwrap(), (None, "pool".into()));
    assert!(repo.record_route(id, "codex", "member").await.unwrap());
    assert!(!repo.record_route(id, "codex", "member").await.unwrap());
    assert_eq!(
        read().await.unwrap(),
        (Some("codex".into()), "member".into())
    );
    sqlx::query("DELETE FROM kotoyose.interactions WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn postgres_cancelled_interactions_join_the_runtime_group() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let repo = SessionRepository::new(pool.clone());
    let key = uuid::Uuid::new_v4().to_string();
    let start = chrono::Utc::now();
    for (offset, runtime) in [(0, None), (1, None), (2, Some("main"))] {
        let id = repo
            .record_received(InteractionRecord {
                conversation_key: Some(key.clone()),
                api_key_name: Some(key.clone()),
                runtime_session_id: runtime.map(str::to_owned),
                provider: runtime.map(|_| "claude".into()),
                received_at: start + chrono::Duration::seconds(offset),
                ..Default::default()
            })
            .await
            .unwrap();
        if offset == 1 {
            repo.append_event(InteractionEventRow {
                id: 0,
                interaction_id: id,
                seq: 0,
                ts: start,
                kind: "text_delta".into(),
                tool_name: None,
                summary: None,
                payload: Some(serde_json::json!({"text":"partial"})),
            })
            .await
            .unwrap();
        }
        if runtime.is_none() {
            repo.record_failed(id, "cancelled").await.unwrap();
        }
    }
    let rows = repo
        .list_sessions(10, 0, Some(&key), false, None)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].runtime_session_id.as_deref(), Some("main"));
    assert_eq!(rows[0].turn_count, 3);
    let detail = repo
        .get_session_detail(&key, Some("main"), Some("claude"), Some(key.as_str()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.summary.runtime_session_id.as_deref(), Some("main"));
    assert_eq!(detail.interactions.len(), rows[0].turn_count);
    let runtimes: Vec<_> = detail
        .interactions
        .iter()
        .map(|row| row.runtime_session_id.as_deref())
        .collect();
    assert_eq!(runtimes, [None, None, Some("main")]);
    let partial = repo.list_events(detail.interactions[1].id).await.unwrap();
    assert_eq!(partial[0].payload.as_ref().unwrap()["text"], "partial");
    repo.record_received(InteractionRecord {
        conversation_key: Some(key.clone()),
        api_key_name: Some(key.clone()),
        runtime_session_id: Some("older-fork".into()),
        received_at: start - chrono::Duration::seconds(1),
        ..Default::default()
    })
    .await
    .unwrap();

    assert_eq!(
        repo.soft_delete_session(&key, Some("main"), Some("claude"), Some(key.as_str()))
            .await
            .unwrap(),
        3
    );
    let remaining = repo
        .list_sessions(10, 0, Some(&key), false, None)
        .await
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(
        remaining[0].runtime_session_id.as_deref(),
        Some("older-fork")
    );
    assert_eq!(remaining[0].turn_count, 1);
    assert_eq!(
        repo.soft_delete_session(&key, Some("older-fork"), Some("claude"), Some(key.as_str()))
            .await
            .unwrap(),
        1
    );
    assert!(
        repo.list_sessions(10, 0, Some(&key), false, None)
            .await
            .unwrap()
            .is_empty()
    );
    sqlx::query("DELETE FROM kotoyose.interactions WHERE conversation_key=$1")
        .bind(&key)
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn postgres_source_store_upsert() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let store = SourceStore::new(pool.clone());
    assert_eq!(store.backend(), "postgres");
    let id = format!("test-{}", uuid::Uuid::new_v4());
    store.put(&id, &json!({"n":1})).await.unwrap();
    store.put(&id, &json!({"n":2})).await.unwrap();
    assert_eq!(store.get(&id).await.unwrap().unwrap().record["n"], 2);
    assert!(store.list().await.unwrap().iter().any(|r| r.id == id));
    assert!(store.delete(&id).await.unwrap());
    assert!(!store.delete(&id).await.unwrap());
}

#[tokio::test]
async fn postgres_source_store_lists_ids_in_byte_order() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let store = SourceStore::new(pool);
    let prefix = format!("test-{}-", uuid::Uuid::new_v4());
    let [a, upper_b, underscore_x] = ["a", "B", "_x"].map(|id| format!("{prefix}{id}"));
    for id in [&a, &upper_b, &underscore_x] {
        store.put(id, &json!({})).await.unwrap();
    }
    let listed_ids: Vec<_> = store
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .filter(|id| id.starts_with(&prefix))
        .collect();
    for id in &listed_ids {
        assert!(store.delete(id).await.unwrap());
    }
    assert_eq!(listed_ids, [upper_b, underscore_x, a]);
}

#[tokio::test]
async fn postgres_persists_generation_metrics_on_completion_and_failure() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let repo = SessionRepository::new(pool.clone());
    for status in [
        "completed",
        "failed",
        "cancelled",
        "stale",
        "imported",
        "malformed",
        "empty",
    ] {
        let key = format!("metrics-{}", uuid::Uuid::new_v4());
        let received_at =
            chrono::DateTime::from_timestamp_millis(chrono::Utc::now().timestamp_millis()).unwrap();
        let record = InteractionRecord {
            conversation_key: Some(key.clone()),
            received_at,
            ..Default::default()
        };
        let id = repo.record_received(record).await.unwrap();
        assert!(
            repo.find_by_id(id)
                .await
                .unwrap()
                .unwrap()
                .metrics
                .is_none()
        );
        for (seq, ms) in [(0, 100), (1, 600)] {
            if status == "empty" {
                break;
            }
            let payload = if status == "malformed" {
                json!({"type":"text_delta"})
            } else {
                json!({"type":"text_delta","text":"abcde"})
            };
            repo.append_event(InteractionEventRow {
                id: 0,
                interaction_id: id,
                seq,
                ts: received_at + chrono::Duration::milliseconds(ms),
                kind: "text_delta".into(),
                tool_name: None,
                summary: None,
                payload: Some(payload),
            })
            .await
            .unwrap();
        }
        let expected = match status {
            "imported" | "malformed" | "empty" => serde_json::Value::Null,
            _ => {
                json!({"ttft_ms":100,"gen_ms":500,"tokens":3,"estimated":true,"tokens_per_second":6.0})
            }
        };
        match status {
            "completed" | "malformed" | "empty" => {
                let metrics = repo
                    .record_live_completion_with_reference(
                        id,
                        "abcdeabcde",
                        None,
                        None,
                        kotoyose_storage::RuntimeCompletion {
                            session_id: Some("session"),
                            turn_ref: Some("runtime-turn"),
                        },
                    )
                    .await
                    .unwrap();
                assert_eq!(json!(metrics), expected);
                assert_eq!(
                    repo.find_by_id(id)
                        .await
                        .unwrap()
                        .unwrap()
                        .runtime_turn_ref
                        .as_deref(),
                    Some("runtime-turn")
                );
            }
            "stale" => {
                // 復旧対象の行だけを古くし、共有テスト DB の他の行に触れない。
                let original = received_at - chrono::Duration::days(36500);
                sqlx::query("UPDATE kotoyose.interactions SET received_at=$2 WHERE id=$1")
                    .bind(id)
                    .bind(original)
                    .execute(&pool)
                    .await
                    .unwrap();
                sqlx::query("UPDATE kotoyose.interaction_events SET ts=ts-interval '36500 days' WHERE interaction_id=$1")
                    .bind(id).execute(&pool).await.unwrap();
                assert_eq!(
                    repo.fail_stale_in_progress(original + chrono::Duration::seconds(2), status)
                        .await
                        .unwrap(),
                    1
                );
            }
            "imported" => assert!(
                repo.record_completed(id, "imported", None, None)
                    .await
                    .unwrap()
            ),
            _ => {
                let metrics = repo
                    .record_failed_at(id, status, received_at + chrono::Duration::seconds(2))
                    .await
                    .unwrap();
                assert_eq!(json!(metrics), expected);
            }
        }
        let record = repo.find_by_id(id).await.unwrap().unwrap();
        assert_eq!(record.tokens_out, None);
        if matches!(status, "failed" | "cancelled" | "stale") {
            assert_eq!(record.status, "failed");
            assert_eq!(record.duration_ms, None);
        } else {
            assert_eq!(record.status, "completed");
        }
        assert_eq!(json!(record.metrics), expected);
        let detail = repo
            .get_session_detail(&key, None, None, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            json!(detail.interactions[0].metrics),
            expected,
            "{status}: session detail"
        );
        let (page, total) = repo
            .list_paginated(
                &InteractionListFilter {
                    conversation_key: Some(key),
                    ..Default::default()
                },
                10,
                0,
            )
            .await
            .unwrap();
        assert_eq!(total, 1);
        assert_eq!(json!(page[0].metrics), expected, "{status}: paginated list");
        sqlx::query("DELETE FROM kotoyose.interactions WHERE id=$1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn postgres_handoff_is_scoped_by_owner_and_removed_by_session_deletion() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let repo = SessionRepository::new(pool);
    let key = format!("test-{}", uuid::Uuid::new_v4());
    let record = HandoffRecord {
        kept: None,
        kept_truncated: false,
        fork_from: None,
        fork_driver: None,
        kind: Default::default(),
        mode: Default::default(),
        cut_before: None,
        cut_preview: None,
        source_session: "source".into(),
        source_owner: None,
        source_provider: None,
        source_runtime_session_id: None,
        from: "A".into(),
        to: "B".into(),
        turns_total: 1,
        turns_included: 1,
        tail_bytes: 4,
        tail: "tail".into(),
        file: None,
        file_reason: Some("no working directory".into()),
        cwd: None,
        place: "local".into(),
        origins: Default::default(),
        created_at: chrono::Utc::now(),
    };
    assert!(
        repo.insert_handoff(&key, "owner", record.clone())
            .await
            .unwrap()
    );
    assert!(!repo.insert_handoff(&key, "owner", record).await.unwrap());
    assert!(repo.handoff(&key, "other").await.unwrap().is_none());
    assert_eq!(
        repo.handoff(&key, "owner").await.unwrap().unwrap().tail,
        "tail"
    );
    let current = repo.handoff(&key, "owner").await.unwrap().unwrap();
    let previous = current.created_at;
    let newer = HandoffRecord {
        kind: kotoyose_storage::ForkKind::Rewind,
        mode: kotoyose_storage::ForkMode::Native,
        cut_before: Some(42),
        created_at: previous + chrono::Duration::seconds(1),
        ..current
    };
    assert!(
        repo.update_handoff(&key, "owner", previous, newer.clone())
            .await
            .unwrap()
    );
    let round_trip = repo.handoff(&key, "owner").await.unwrap().unwrap();
    assert_eq!(round_trip.kind, kotoyose_storage::ForkKind::Rewind);
    assert_eq!(round_trip.mode, kotoyose_storage::ForkMode::Native);
    assert_eq!(round_trip.cut_before, Some(42));
    assert!(
        !repo
            .update_handoff(&key, "owner", previous, newer.clone())
            .await
            .unwrap()
    );
    assert!(
        repo.remove_handoff_generation(&key, "owner", previous)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.remove_handoff_generation(&key, "owner", newer.created_at)
            .await
            .unwrap()
            .is_some()
    );
    assert!(repo.insert_handoff(&key, "owner", newer).await.unwrap());
    repo.record_received(InteractionRecord {
        conversation_key: Some(key.clone()),
        api_key_name: Some("owner".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    repo.soft_delete_session(&key, None, None, Some("owner"))
        .await
        .unwrap();
    assert!(repo.handoff(&key, "owner").await.unwrap().is_none());
    repo.delete_session(&key).await.unwrap();
}
