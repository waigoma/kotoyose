//! 管理型 Library のメモリ実装を検証する。PostgreSQL 版は KOTOYOSE_TEST_DATABASE_URL を
//! 明示した使い捨て DB でのみ同じ手順を実行する。
use kotoyose_domain::{SkillContent, SkillLimits};
use kotoyose_storage::{
    LibraryKind, LibraryStore, StoragePool,
    library::{MAX_FILE_BYTES, MAX_FILES_PER_ENTRY, validate_relative_path},
};

async fn lifecycle(store: &LibraryStore, prefix: &str) {
    let prompt = format!("{prefix}prompt");
    let skill = format!("{prefix}skill");
    let renamed = format!("{prefix}renamed");
    let p = LibraryKind::Prompts;
    let s = LibraryKind::Skills;
    assert!(store.get(p, &prompt, "").await.unwrap().is_none());
    store.put(p, &prompt, "", "hello").await.unwrap();
    assert_eq!(
        store.get(p, &prompt, "").await.unwrap().unwrap().content,
        "hello"
    );
    // prompt は単一文書。パス付きは拒否する。
    assert!(store.put(p, &prompt, "x.md", "no").await.is_err());
    store.put(p, &prompt, "", "updated").await.unwrap();
    assert_eq!(
        store.get(p, &prompt, "").await.unwrap().unwrap().content,
        "updated"
    );

    store.put(s, &skill, "SKILL.md", "# skill").await.unwrap();
    store
        .put(s, &skill, "references/a.md", "reference")
        .await
        .unwrap();
    let files = store.list_files(s, &skill).await.unwrap();
    assert_eq!(
        files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        ["SKILL.md", "references/a.md"]
    );
    assert_eq!(files[1].size, "reference".len() as u64);
    let all = store.get_all(s, &skill).await.unwrap();
    assert_eq!(
        all.iter()
            .map(|d| (d.path.as_str(), d.content.as_text().unwrap()))
            .collect::<Vec<_>>(),
        [("SKILL.md", "# skill"), ("references/a.md", "reference")]
    );
    // 同名の prompt と skill は種類で分かれる。
    assert!(store.list_files(p, &skill).await.unwrap().is_empty());

    for bad in [
        "",
        "/abs",
        "../x",
        "a/../b",
        "a//b",
        "./a",
        "a\\b",
        "C:x",
        "a/\u{0}",
        " a",
        "1/2/3/4/5/6/7/8/9",
    ] {
        assert!(store.put(s, &skill, bad, "x").await.is_err(), "{bad:?}");
        assert!(validate_relative_path(bad).is_err(), "{bad:?}");
    }
    assert!(
        store
            .put(s, &skill, "big.md", &"x".repeat(MAX_FILE_BYTES + 1))
            .await
            .is_err()
    );
    assert!(store.put(s, "../escape", "SKILL.md", "x").await.is_err());

    assert!(
        store
            .delete_file(s, &skill, "references/a.md")
            .await
            .unwrap()
    );
    assert!(
        !store
            .delete_file(s, &skill, "references/a.md")
            .await
            .unwrap()
    );

    assert_eq!(store.rename(s, &skill, &renamed).await.unwrap(), 1);
    assert!(store.list_files(s, &skill).await.unwrap().is_empty());
    assert_eq!(
        store
            .get(s, &renamed, "SKILL.md")
            .await
            .unwrap()
            .unwrap()
            .content,
        "# skill"
    );
    store.put(s, &skill, "SKILL.md", "other").await.unwrap();
    assert!(store.rename(s, &skill, &renamed).await.is_err());
    assert_eq!(
        store
            .get(s, &renamed, "SKILL.md")
            .await
            .unwrap()
            .unwrap()
            .content,
        "# skill"
    );

    // replace_all は検証に失敗すると既存の文書を残す。
    let invalid: Vec<(String, SkillContent)> = vec![
        ("SKILL.md".to_owned(), "new".into()),
        ("../bad".to_owned(), "x".into()),
    ];
    assert!(store.replace_all(s, &renamed, &invalid).await.is_err());
    assert_eq!(store.list_files(s, &renamed).await.unwrap().len(), 1);
    let valid: Vec<(String, SkillContent)> = vec![
        ("SKILL.md".to_owned(), "new".into()),
        ("scripts/run.sh".to_owned(), "echo".into()),
    ];
    store.replace_all(s, &renamed, &valid).await.unwrap();
    assert_eq!(store.list_files(s, &renamed).await.unwrap().len(), 2);

    assert_eq!(store.delete_all(s, &renamed).await.unwrap(), 2);
    assert_eq!(store.delete_all(s, &skill).await.unwrap(), 1);
    assert_eq!(store.delete_all(p, &prompt).await.unwrap(), 1);
}

/// バイナリの保存・列挙・読み出しと、設定した上限の適用を確かめる。
async fn binary_and_configured_limits(store: &LibraryStore, prefix: &str) {
    let s = LibraryKind::Skills;
    let name = format!("{prefix}binary");
    let png = vec![0x89, b'P', b'N', b'G', 0, 0xff, 0xfe, 0x00];
    let limits = SkillLimits::DEFAULT;
    store
        .put_with(s, &name, "SKILL.md", &"# skill".into(), &limits)
        .await
        .unwrap();
    let file = store
        .put_with(
            s,
            &name,
            "assets/logo.png",
            &SkillContent::Binary(png.clone()),
            &limits,
        )
        .await
        .unwrap();
    assert!(file.binary);
    assert_eq!(file.size, png.len() as u64);
    let doc = store
        .get(s, &name, "assets/logo.png")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(doc.content, SkillContent::Binary(png.clone()));
    let listed = store.list_files(s, &name).await.unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|f| (f.path.as_str(), f.size, f.binary))
            .collect::<Vec<_>>(),
        [
            ("SKILL.md", 7, false),
            ("assets/logo.png", png.len() as u64, true)
        ]
    );
    // 上書きでテキストへ戻せる。
    store
        .put_with(s, &name, "assets/logo.png", &"text".into(), &limits)
        .await
        .unwrap();
    assert!(
        !store
            .list_files(s, &name)
            .await
            .unwrap()
            .iter()
            .any(|f| f.binary)
    );
    // replace_all もバイナリを保つ。
    let files: Vec<(String, SkillContent)> = vec![
        ("SKILL.md".into(), "# skill".into()),
        ("logo.png".into(), SkillContent::Binary(png.clone())),
    ];
    store.replace_all(s, &name, &files).await.unwrap();
    let all = store.get_all(s, &name).await.unwrap();
    assert_eq!(all[1].content, SkillContent::Binary(png.clone()));

    // 1 ファイルの上限は設定に従う。
    let small = SkillLimits {
        file_bytes: SkillLimits::MIN_FILE_BYTES,
        skill_bytes: 3 * SkillLimits::MIN_FILE_BYTES,
    };
    let big = SkillContent::Binary(vec![1; small.file_bytes + 1]);
    assert!(
        store
            .put_with(s, &name, "big.bin", &big, &small)
            .await
            .is_err()
    );
    let wide = SkillLimits {
        file_bytes: 3 * 1024 * 1024,
        skill_bytes: 16 * 1024 * 1024,
    };
    let three = SkillContent::Binary(vec![1; 3 * 1024 * 1024]);
    store
        .put_with(s, &name, "three.bin", &three, &wide)
        .await
        .unwrap();
    assert!(
        store
            .put_with(s, &name, "three.bin", &three, &limits)
            .await
            .is_err()
    );
    // 1 skill の合計の上限。上書き分は差し引いて数える。
    let exact = SkillContent::Binary(vec![1; small.file_bytes]);
    let total = format!("{prefix}total");
    for index in 0..3 {
        store
            .put_with(s, &total, &format!("f{index}.bin"), &exact, &small)
            .await
            .unwrap();
    }
    assert!(
        store
            .put_with(s, &total, "f3.bin", &SkillContent::Binary(vec![1]), &small)
            .await
            .is_err()
    );
    store
        .put_with(s, &total, "f0.bin", &exact, &small)
        .await
        .unwrap();
    let over: Vec<(String, SkillContent)> = (0..4)
        .map(|i| (format!("f{i}.bin"), exact.clone()))
        .collect();
    assert!(
        store
            .replace_all_with(s, &total, &over, &small)
            .await
            .is_err()
    );
    assert_eq!(store.list_files(s, &total).await.unwrap().len(), 3);
    store.delete_all(s, &name).await.unwrap();
    store.delete_all(s, &total).await.unwrap();
}

#[tokio::test]
async fn memory_library_lifecycle_and_limits() {
    let store = LibraryStore::new(StoragePool::memory());
    assert_eq!(store.backend(), "memory");
    lifecycle(&store, "").await;
    binary_and_configured_limits(&store, "").await;
    // clone はメモリデータを共有する。
    let clone = store.clone();
    store
        .put(LibraryKind::Prompts, "shared", "", "x")
        .await
        .unwrap();
    assert!(
        clone
            .get(LibraryKind::Prompts, "shared", "")
            .await
            .unwrap()
            .is_some()
    );
    for index in 0..MAX_FILES_PER_ENTRY {
        store
            .put(LibraryKind::Skills, "many", &format!("f{index}.md"), "x")
            .await
            .unwrap();
    }
    assert!(
        store
            .put(LibraryKind::Skills, "many", "overflow.md", "x")
            .await
            .is_err()
    );
    // 既存ファイルの上書きは上限に数えない。
    store
        .put(LibraryKind::Skills, "many", "f0.md", "y")
        .await
        .unwrap();
}

#[tokio::test]
async fn postgres_library_lifecycle() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    kotoyose_storage::init_schema(&pool).await.unwrap();
    let store = LibraryStore::new(pool.clone());
    assert_eq!(store.backend(), "postgres");
    let prefix = format!("test-{}-", uuid::Uuid::new_v4());
    lifecycle(&store, &prefix).await;
    binary_and_configured_limits(&store, &prefix).await;
    pool.close().await;
}
