use chrono::Utc;
use kotoyose_storage::importer::*;
use kotoyose_storage::*;
use serde_json::json;
#[tokio::test]
async fn memory_sessions_scope_titles_search_and_lifecycle() {
    let repo = SessionRepository::default();
    let mut ids = vec![];
    for (scope, prompt, title) in [
        (Some("a"), "first line\nprivate line", Some("native")),
        (Some("b"), "other private prompt", Some("other native")),
        (None, "anonymous", None),
    ] {
        ids.push(
            repo.record_received(InteractionRecord {
                conversation_key: Some("shared".into()),
                runtime_session_id: Some("run".into()),
                api_key_name: scope.map(str::to_owned),
                prompt: prompt.into(),
                metadata: json!({"session_title":title}),
                ..Default::default()
            })
            .await
            .unwrap(),
        );
    }
    assert_eq!(
        repo.list_sessions(10, 0, None, false, Some("a"))
            .await
            .unwrap()[0]
            .turn_count,
        1
    );
    assert!(
        repo.list_sessions(10, 0, Some("other private"), false, Some("a"))
            .await
            .unwrap()
            .is_empty()
    );
    let detail = repo
        .get_session_detail("shared", None, None, Some("a"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.summary.title.as_deref(), Some("native"));
    assert_eq!(detail.interactions.len(), 1);
    assert_eq!(
        repo.get_session_detail("shared", None, None, None)
            .await
            .unwrap()
            .unwrap()
            .interactions[0]
            .prompt,
        "anonymous"
    );
    assert!(
        repo.get_session_detail("shared", None, None, Some("absent"))
            .await
            .unwrap()
            .is_none()
    );
    repo.set_session_title("shared", Some("custom title"))
        .await
        .unwrap();
    assert_eq!(
        repo.get_session_detail("shared", None, None, Some("a"))
            .await
            .unwrap()
            .unwrap()
            .summary
            .title
            .as_deref(),
        Some("custom title")
    );
    repo.set_session_title("shared", None).await.unwrap();
    repo.record_completed(ids[0], "answer", Some(5), Some(7))
        .await
        .unwrap();
    repo.record_failed(ids[1], "failure").await.unwrap();
    let stats = repo.compute_stats().await.unwrap();
    assert_eq!(
        (
            stats.interactions,
            stats.completed,
            stats.failed,
            stats.tokens_out
        ),
        (3, 1, 1, 7)
    );
    assert_eq!(repo.compute_hourly_stats(24).await.unwrap().len(), 24);
    let page = repo.export_interactions(None, 1, Some("a")).await.unwrap();
    assert_eq!(page.len(), 1);
    assert!(
        repo.export_interactions(
            Some((page[0].completed_at.unwrap(), page[0].id)),
            10,
            Some("a")
        )
        .await
        .unwrap()
        .is_empty()
    );
    let event = InteractionEventRow {
        id: 0,
        interaction_id: ids[0],
        seq: 1,
        ts: Utc::now(),
        kind: "tool".into(),
        tool_name: Some("read".into()),
        summary: None,
        payload: Some(json!({"ok":true})),
    };
    repo.append_event(event.clone()).await.unwrap();
    assert!(repo.append_event(event).await.is_err());
    assert_eq!(repo.list_events(ids[0]).await.unwrap().len(), 1);
    assert_eq!(
        repo.soft_delete_session("shared", None, None, Some("a"))
            .await
            .unwrap(),
        1
    );
    assert!(
        repo.get_session_detail("shared", None, None, Some("a"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.get_session_detail("shared", None, None, Some("b"))
            .await
            .unwrap()
            .is_some()
    );
    repo.upsert_session(SessionRecord {
        conversation_key: "shared".into(),
        claude_session_id: "legacy".into(),
        runtime_session_id: Some("new".into()),
        provider: "codex".into(),
        model: "model".into(),
        metadata: json!({"session_identity":"who"}),
    })
    .await
    .unwrap();
    assert_eq!(
        repo.lookup_session("shared", Some("codex"), None, Some("who"))
            .await
            .unwrap()
            .as_deref(),
        Some("new")
    );
    assert!(
        repo.lookup_session("shared", Some("claude"), None, None)
            .await
            .unwrap()
            .is_none()
    );
}
#[tokio::test]
async fn prompt_title_is_unicode_safe_and_subagents_are_optional() {
    let repo = SessionRepository::default();
    for (key, sub) in [("normal", false), ("child", true)] {
        repo.record_received(InteractionRecord {
            conversation_key: Some(key.into()),
            prompt: format!("{}\nsecond", "猫".repeat(150)),
            metadata: if sub {
                json!({"agent_origin":"subagent","parent_conversation_key":"normal","parent_turn_id":"turn-1"})
            } else {
                json!({})
            },
            ..Default::default()
        })
        .await
        .unwrap();
    }
    assert_eq!(
        repo.list_sessions(10, 0, None, false, None)
            .await
            .unwrap()
            .len(),
        1
    );
    let sessions = repo.list_sessions(10, 0, None, true, None).await.unwrap();
    assert_eq!(sessions.len(), 2);
    let child = sessions
        .iter()
        .find(|s| s.conversation_key == "child")
        .unwrap();
    let delegation = child.delegation.as_ref().unwrap();
    assert_eq!(
        delegation.parent_conversation_key.as_deref(),
        Some("normal")
    );
    assert_eq!(delegation.parent_turn_id.as_deref(), Some("turn-1"));
    assert!(
        sessions
            .iter()
            .find(|s| s.conversation_key == "normal")
            .unwrap()
            .delegation
            .is_none()
    );
    assert_eq!(
        repo.get_session_detail("normal", None, None, None)
            .await
            .unwrap()
            .unwrap()
            .summary
            .title
            .unwrap()
            .chars()
            .count(),
        120
    );
}
#[tokio::test]
async fn api_key_lifecycle_and_metadata() {
    let store = ApiKeyStore::default();
    let (meta, token) = store.create("client", Some("caller")).await.unwrap();
    assert!(token.starts_with("kys_"));
    assert_eq!(token.len(), 47);
    assert!(!serde_json::to_string(&meta).unwrap().contains(&token));
    assert!(
        !serde_json::to_string(&store.list().await.unwrap())
            .unwrap()
            .contains("key_hash")
    );
    assert!(store.create("client", None).await.is_err());
    assert_eq!(
        store.authenticate(&token).await.unwrap().unwrap().name,
        "client"
    );
    assert!(store.authenticate("invalid").await.unwrap().is_none());
    assert!(
        store
            .authenticate(&(token.clone() + "x"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(!store.delete("client").await.unwrap());
    store.revoke("client").await.unwrap();
    assert!(store.authenticate(&token).await.unwrap().is_none());
    assert!(store.delete("client").await.unwrap());
    assert!(store.list().await.unwrap().is_empty());
}
#[test]
fn secrets_roundtrip_wrong_key_metadata_and_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secrets.json");
    let store = SecretStore::new(&path, [7; 32]);
    assert!(store.get("x").unwrap().is_none());
    assert_eq!(
        store
            .set("x", "synthetic-private-value", Some("test"))
            .unwrap()
            .version,
        1
    );
    assert_eq!(
        store
            .set("x", "synthetic-private-value", None)
            .unwrap()
            .version,
        2
    );
    assert_eq!(
        SecretStore::new(&path, [7; 32])
            .get("x")
            .unwrap()
            .as_deref(),
        Some("synthetic-private-value")
    );
    assert!(SecretStore::new(&path, [8; 32]).get("x").is_err());
    assert!(
        !serde_json::to_string(&store.list_metadata().unwrap())
            .unwrap()
            .contains("synthetic-private-value")
    );
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("synthetic-private-value")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(store.delete("x").unwrap());
    assert!(!store.delete("x").unwrap());
    assert!(store.list_metadata().unwrap().is_empty());
    assert!(SecretStore::from_encoded_key(&path, "short").is_err());
}
#[test]
fn redaction_and_bounded_decompression() {
    let synthetic_values = [
        format!("{} abc.def-123", "Bearer"),
        format!("{}-secret_123", "sk"),
        format!("{}_secret_123", "kys"),
        format!("{}_secret123", "ghp"),
        format!("{}1234567890123456", "AKIA"),
        format!(
            "-----BEGIN {} PRIVATE KEY-----\nsecret\n-----END {} PRIVATE KEY-----",
            "RSA", "RSA"
        ),
        format!("-----BEGIN {} KEY-----\ntruncated secret", "PRIVATE"),
    ];
    for value in &synthetic_values {
        assert_eq!(redact(value), "[REDACTED]");
    }
    assert_eq!(redact("ordinary words"), "ordinary words");
    assert!(read_bounded(&b"12345"[..], 4).is_err());
    assert_eq!(read_bounded(&b"1234"[..], 4).unwrap(), b"1234");
    let compressed = zstd::stream::encode_all(&b"hello"[..], 1).unwrap();
    assert_eq!(read_zstd(&compressed[..]).unwrap(), b"hello");
    assert!(read_zstd(&b"bad"[..]).is_err());
}
fn write_lines(path: &std::path::Path, values: Vec<serde_json::Value>) {
    std::fs::write(
        path,
        values
            .into_iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
}
#[test]
fn claude_titles_and_turns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.jsonl");
    write_lines(
        &path,
        vec![
            json!({"type":"user","sessionId":"session","message":{"content":"hello sk-test123"}}),
            json!({"type":"assistant","message":{"model":"sonnet","content":[{"type":"text","text":"reply"},{"type":"thinking","thinking":"private"}]}}),
            json!({"type":"custom-title","customTitle":"custom"}),
            json!({"type":"ai-title","aiTitle":"ai"}),
            json!({"type":"summary","summary":"summary"}),
        ],
    );
    let turns = parse_claude(&path).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].session_title.as_deref(), Some("custom"));
    assert_eq!(turns[0].response, "reply");
    assert_eq!(turns[0].prompt, "hello [REDACTED]");
}
#[test]
fn codex_zstd_index_title() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    std::fs::create_dir(&sessions).unwrap();
    let plain = sessions.join("rollout.jsonl");
    write_lines(
        &plain,
        vec![
            json!({"type":"session_meta","payload":{"id":"thread"}}),
            json!({"type":"event_msg","payload":{"type":"user_message","message":"hello"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"reply"}]}}),
        ],
    );
    write_lines(
        &dir.path().join("session_index.jsonl"),
        vec![json!({"id":"thread","thread_name":"thread title"})],
    );
    let compressed = sessions.join("rollout.jsonl.zst");
    std::fs::write(
        &compressed,
        zstd::stream::encode_all(&std::fs::read(&plain).unwrap()[..], 1).unwrap(),
    )
    .unwrap();
    for path in [&plain, &compressed] {
        let turns = parse_codex(path).unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].session_title.as_deref(), Some("thread title"));
        assert_eq!(turns[0].response, "reply");
    }
}
#[test]
fn cursor_sqlite_blob_tree_title() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE meta(key TEXT,value TEXT);CREATE TABLE blobs(id TEXT,data BLOB);",
    )
    .unwrap();
    let root = "00".repeat(32);
    let user = "11".repeat(32);
    let assistant = "22".repeat(32);
    let meta = json!({"agentId":"cursor-id","latestRootBlobId":root,"name":"cursor title"});
    conn.execute(
        "INSERT INTO meta VALUES('0',?1)",
        [hex::encode(meta.to_string())],
    )
    .unwrap();
    let mut refs = vec![10, 32];
    refs.extend([0x11; 32]);
    refs.extend([10, 32]);
    refs.extend([0x22; 32]);
    for (id, data) in [
        (root, refs),
        (
            user,
            json!({"role":"user","content":"hello"})
                .to_string()
                .into_bytes(),
        ),
        (
            assistant,
            json!({"role":"assistant","content":[{"type":"text","text":"answer"}]})
                .to_string()
                .into_bytes(),
        ),
    ] {
        conn.execute(
            "INSERT INTO blobs VALUES(?1,?2)",
            rusqlite::params![id, data],
        )
        .unwrap();
    }
    drop(conn);
    let turns = parse_cursor(&path).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].session_title.as_deref(), Some("cursor title"));
    assert_eq!(turns[0].response, "answer");
}
#[test]
fn grok_summary_title_and_turns() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("summary.json"),
        json!({"generated_title":"grok title","info":{"id":"grok-id"}}).to_string(),
    )
    .unwrap();
    let path = dir.path().join("chat_history.jsonl");
    write_lines(
        &path,
        vec![
            json!({"type":"user","content":"hi"}),
            json!({"type":"assistant","content":"hello"}),
        ],
    );
    let turns = parse_grok(&path).unwrap();
    assert_eq!(turns[0].session_title.as_deref(), Some("grok title"));
    assert_eq!(turns[0].session_id, "grok-id");
    assert_eq!(turns[0].response, "hello");
}

#[test]
fn separate_secret_stores_serialize_versions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secrets.json");
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || {
                let store = SecretStore::new(path, [42; 32]);
                for _ in 0..10 {
                    store.set("counter", "value", None).unwrap();
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(
        SecretStore::new(&path, [42; 32]).list_metadata().unwrap()[0].version,
        40
    );
}

#[tokio::test]
async fn no_database_pool_supports_shared_repository_clones() {
    let pool = StoragePool::connect(None).await.unwrap();
    assert!(pool.postgres().is_none());
    let repo = SessionRepository::new(pool);
    let clone = repo.clone();
    let id = repo
        .record_received(InteractionRecord {
            conversation_key: Some("shared-clone".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        clone
            .get_session_detail("shared-clone", None, None, None)
            .await
            .unwrap()
            .unwrap()
            .interactions[0]
            .id,
        id
    );
}

#[tokio::test]
async fn targeted_interaction_lookup_dedup_and_pagination() {
    let repo = kotoyose_storage::SessionRepository::default();
    let received_at = chrono::Utc::now();
    let mut ids = Vec::new();
    for key in ["a", "b", "a"] {
        ids.push(
            repo.record_received(kotoyose_storage::InteractionRecord {
                conversation_key: Some(key.into()),
                received_at,
                prompt: "same".into(),
                ..Default::default()
            })
            .await
            .unwrap(),
        );
    }
    assert!(repo.find_by_id(ids[0]).await.unwrap().is_some());
    assert!(repo.find_by_id(99999).await.unwrap().is_none());
    assert!(
        repo.exists_duplicate("a", received_at, "same")
            .await
            .unwrap()
    );
    assert!(
        !repo
            .exists_duplicate("a", received_at, "other")
            .await
            .unwrap()
    );
    assert!(
        !repo
            .exists_duplicate("c", received_at, "same")
            .await
            .unwrap()
    );
    assert!(
        !repo
            .exists_duplicate("a", received_at + chrono::Duration::seconds(1), "same")
            .await
            .unwrap()
    );
    for id in &ids {
        repo.record_completed(*id, "ok", None, None).await.unwrap();
    }
    let filter = kotoyose_storage::InteractionListFilter {
        conversation_key: Some("a".into()),
        ..Default::default()
    };
    let (rows, total) = repo.list_paginated(&filter, 1, 1).await.unwrap();
    assert_eq!(total, 2);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, ids[0]);
    assert!(
        repo.list_paginated(&filter, 1, 2)
            .await
            .unwrap()
            .0
            .is_empty()
    );
    repo.soft_delete_session("a", None, None, None)
        .await
        .unwrap();
    assert!(repo.find_by_id(ids[0]).await.unwrap().is_none());
    assert!(
        !repo
            .exists_duplicate("a", received_at, "same")
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn file_secrets_async_metadata_and_key_encodings() {
    use base64::{Engine, prelude::BASE64_STANDARD};
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let key = [7; 32];
    let path = dir.path().join("secrets.json");
    let store = SecretStore::new(&path, key);
    assert_eq!(store.key_id(), hex::encode(Sha256::digest(key))[..8]);
    store.ensure_schema().await.unwrap();
    for (value, hint) in [
        ("abc", ""),
        ("abcd", "abcd"),
        ("秘密あいうえお", "いうえお"),
    ] {
        let metadata = store
            .set_async("token", value, Some("subscription"))
            .await
            .unwrap();
        assert_eq!(metadata.last4.as_deref(), Some(hint));
        assert_eq!(
            store.get_async("token").await.unwrap().as_deref(),
            Some(value)
        );
        assert!(store.list_metadata_async().await.unwrap()[0].decryptable);
    }
    for bytes in [
        key.to_vec(),
        hex::encode(key).into_bytes(),
        BASE64_STANDARD.encode(key).into_bytes(),
    ] {
        let file = dir.path().join("master.key");
        std::fs::write(&file, bytes).unwrap();
        let decoded =
            SecretStore::from_env_or_file(&path, "KOTOYOSE_TEST_UNUSED_KEY_VARIABLE", &file)
                .unwrap();
        assert_eq!(decoded.key_id(), store.key_id());
        assert_eq!(
            decoded.get_async("token").await.unwrap(),
            store.get("token").unwrap()
        );
    }
    assert!(store.delete_async("token").await.unwrap());
    assert!(!store.delete_async("token").await.unwrap());
}

// 使い捨て PostgreSQL が指定された場合、独立に構築した v1 行と相互運用する。
#[tokio::test]
async fn postgres_secrets_exact_v1_aad_roundtrip_and_mismatched_key() {
    use aes_gcm::{
        Aes256Gcm, KeyInit, Nonce,
        aead::{Aead, Payload},
    };
    use sha2::{Digest, Sha256};
    use sqlx::Row;
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    let key = [7; 32];
    let store = SecretStore::new_postgres(pool.clone(), key);
    store.ensure_schema().await.unwrap();
    let name = format!("test-secret-{}", uuid::Uuid::new_v4());
    let key_id = hex::encode(Sha256::digest(key))[..8].to_owned();
    assert_eq!(store.key_id(), key_id);
    let nonce = [42; 12];
    let aad = format!("{name}|3|{key_id}");
    let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
    let value = "v1-秘密-token";
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: value.as_bytes(),
                aad: aad.as_bytes(),
            },
        )
        .unwrap();
    sqlx::query("INSERT INTO kotoyose.secrets(name,purpose,ciphertext,nonce,key_id,last4,created_at,updated_at,version) VALUES($1,'api_key',$2,$3,$4,'oken',now(),now(),3)")
        .bind(&name).bind(&ciphertext).bind(nonce.as_slice()).bind(&key_id).execute(&pool).await.unwrap();
    assert_eq!(
        store.get_async(&name).await.unwrap().as_deref(),
        Some(value)
    );
    let other = SecretStore::new_postgres(pool.clone(), [8; 32]);
    let metadata = other
        .list_metadata_async()
        .await
        .unwrap()
        .into_iter()
        .find(|m| m.name == name)
        .unwrap();
    assert!(!metadata.decryptable);
    assert_eq!(metadata.last4.as_deref(), Some("oken"));
    assert!(other.get_async(&name).await.is_err());
    let updated = store.set_async(&name, "new-token", None).await.unwrap();
    assert_eq!(updated.version, 4);
    let row = sqlx::query("SELECT ciphertext,nonce FROM kotoyose.secrets WHERE name=$1")
        .bind(&name)
        .fetch_one(&pool)
        .await
        .unwrap();
    let nonce: Vec<u8> = row.get("nonce");
    let encrypted: Vec<u8> = row.get("ciphertext");
    assert_eq!(nonce.len(), 12);
    assert_eq!(
        cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &encrypted,
                    aad: format!("{name}|4|{key_id}").as_bytes()
                }
            )
            .unwrap(),
        b"new-token"
    );
    assert!(
        cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &encrypted,
                    aad: aad.as_bytes()
                }
            )
            .is_err()
    );
    let (a, b) = tokio::join!(
        store.set_async(&name, "first", None),
        store.set_async(&name, "second", None)
    );
    let mut versions = [a.unwrap().version, b.unwrap().version];
    versions.sort();
    assert_eq!(versions, [5, 6]);
    assert!(store.get_async(&name).await.unwrap().is_some());
    assert!(store.delete_async(&name).await.unwrap());
    assert!(!store.delete_async(&name).await.unwrap());
}

#[tokio::test]
async fn cancelled_interactions_join_latest_runtime_without_merging_forks() {
    let repo = SessionRepository::default();
    let start = chrono::Utc::now();
    for (offset, runtime, status) in [
        (0, None, "stopped before output"),
        (1, None, "stopped midstream"),
        (2, Some("main"), "completed"),
    ] {
        let id = repo
            .record_received(InteractionRecord {
                conversation_key: Some("conversation".into()),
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
            repo.record_failed(id, status).await.unwrap();
        }
    }
    let rows = repo.list_sessions(10, 0, None, false, None).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].runtime_session_id.as_deref(), Some("main"));
    assert_eq!(rows[0].turn_count, 3);
    let detail = repo
        .get_session_detail("conversation", Some("main"), Some("claude"), None)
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
        conversation_key: Some("conversation".into()),
        runtime_session_id: Some("fork".into()),
        received_at: start + chrono::Duration::seconds(3),
        ..Default::default()
    })
    .await
    .unwrap();
    let rows = repo.list_sessions(10, 0, None, false, None).await.unwrap();
    let groups: Vec<_> = rows
        .iter()
        .map(|row| (row.runtime_session_id.as_deref(), row.turn_count))
        .collect();
    assert_eq!(groups, [(Some("fork"), 3), (Some("main"), 1)]);
    assert_eq!(
        repo.get_session_detail("conversation", Some("main"), Some("claude"), None)
            .await
            .unwrap()
            .unwrap()
            .interactions
            .len(),
        1
    );
    assert_eq!(
        repo.soft_delete_session("conversation", Some("fork"), Some("claude"), None)
            .await
            .unwrap(),
        3
    );
    let remaining = repo.list_sessions(10, 0, None, false, None).await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].runtime_session_id.as_deref(), Some("main"));
    assert_eq!(
        repo.soft_delete_session("conversation", Some("main"), Some("claude"), None)
            .await
            .unwrap(),
        1
    );
    assert!(
        repo.list_sessions(10, 0, None, false, None)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn source_store_memory_roundtrip_and_delete() {
    let store = SourceStore::default();
    assert_eq!(store.backend(), "memory");
    assert!(store.get("b").await.unwrap().is_none());
    store.put("b", &json!({"n":1})).await.unwrap();
    store.put("a", &json!({"n":2})).await.unwrap();
    store.put("b", &json!({"n":3})).await.unwrap();
    let ids: Vec<_> = store
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(store.get("b").await.unwrap().unwrap().record["n"], 3);
    assert!(store.delete("b").await.unwrap());
    assert!(!store.delete("b").await.unwrap());
    assert!(store.get("b").await.unwrap().is_none());
}

#[tokio::test]
async fn source_store_rejects_oversized_record() {
    let store = SourceStore::default();
    let big = json!({"x": "a".repeat(1024 * 1024)});
    assert!(matches!(
        store.put("big", &big).await,
        Err(StorageError::Invalid("source record too large"))
    ));
    assert!(store.get("big").await.unwrap().is_none());
}

#[tokio::test]
async fn source_store_memory_lists_ids_in_byte_order() {
    let store = SourceStore::default();
    for id in ["a", "B", "_x"] {
        store.put(id, &json!({})).await.unwrap();
    }
    let listed_ids: Vec<_> = store
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(listed_ids, ["B", "_x", "a"]);
}

async fn hourly_stats_count_only_recorded_durations(repo: SessionRepository) {
    let key = format!("duration-test-{}", uuid::Uuid::new_v4());
    let received_at = chrono::Utc::now() - chrono::Duration::hours(2);
    let before = repo.compute_hourly_stats(4).await.unwrap();
    let mut expected_sum = 0;
    for complete in [true, true, false] {
        let id = repo
            .record_received(InteractionRecord {
                conversation_key: Some(key.clone()),
                received_at,
                ..Default::default()
            })
            .await
            .unwrap();
        if complete {
            repo.record_completed(id, "reply", None, None)
                .await
                .unwrap();
            let row = repo.find_by_id(id).await.unwrap().unwrap();
            expected_sum += i64::from(row.duration_ms.unwrap());
        } else {
            repo.record_failed(id, "fixture error").await.unwrap();
        }
    }
    let after = repo.compute_hourly_stats(4).await.unwrap();
    repo.delete_session(&key).await.unwrap();
    let bucket = |rows: Vec<HourlyBucket>| {
        rows.into_iter()
            .find(|row| {
                row.hour <= received_at && received_at < row.hour + chrono::Duration::hours(1)
            })
            .unwrap()
            .stats
    };
    let (before, after) = (bucket(before), bucket(after));
    assert_eq!(after.duration_count - before.duration_count, 2);
    assert_eq!(after.duration_sum_ms - before.duration_sum_ms, expected_sum);
}

#[tokio::test]
async fn memory_hourly_duration_stats() {
    hourly_stats_count_only_recorded_durations(SessionRepository::new(StoragePool::memory())).await;
}

#[tokio::test]
async fn postgres_hourly_duration_stats() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    hourly_stats_count_only_recorded_durations(SessionRepository::new(pool)).await;
}
