//! タグの改名で改名先に同じタグ (綴りだけ違う) があるとき、最初の綴りを残して一つにまとめることを確かめる。
//! メモリと PostgreSQL の両方で同じ結果になる。PostgreSQL 側は KOTOYOSE_TEST_DATABASE_URL の使い捨て DB だけで実行する。
use kotoyose_domain::TagKind;
use kotoyose_storage::*;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

async fn exercise_rename_merge_keeps_first_spelling(store: &TagStore, prefix: &str) {
    let from = format!("{prefix}-from");
    let to = format!("{prefix}-to");
    // 改名先の綴り "Ops" が残り、移動元の "ops" は同じタグとして捨てる。
    store
        .replace(TagKind::Mcp, &to, &strings(&["Ops"]))
        .await
        .unwrap();
    store
        .replace(TagKind::Mcp, &from, &strings(&["ops", "Review"]))
        .await
        .unwrap();
    store.rename_entity(TagKind::Mcp, &from, &to).await.unwrap();

    let all = store.all().await.unwrap();
    let merged = &all[&TagKind::Mcp][&to];
    assert_eq!(merged, &strings(&["Ops", "Review"]));
    assert!(!all[&TagKind::Mcp].contains_key(&from));
}

/// 統合後が 16 件を超えるときは、改名は失敗せず、並べ替え後の先頭 16 件を残す。
async fn exercise_rename_merge_keeps_first_sixteen(store: &TagStore, prefix: &str) {
    let from = format!("{prefix}-from");
    let to = format!("{prefix}-to");
    let existing: Vec<String> = (0..10).map(|n| format!("e{n}")).collect();
    let moved: Vec<String> = (0..10).map(|n| format!("m{n}")).collect();
    store.replace(TagKind::Mcp, &to, &existing).await.unwrap();
    store.replace(TagKind::Mcp, &from, &moved).await.unwrap();
    store.rename_entity(TagKind::Mcp, &from, &to).await.unwrap();

    let all = store.all().await.unwrap();
    let mut expected = existing.clone();
    expected.extend(moved.iter().take(6).cloned());
    assert_eq!(&all[&TagKind::Mcp][&to], &expected);
    assert!(!all[&TagKind::Mcp].contains_key(&from));
}

/// 1 件のタグを足す。既にある (綴り違いを含む) か、16 件に達していれば何もしない。他のタグは残す。
async fn exercise_add_keeps_existing_tags(store: &TagStore, prefix: &str) {
    let name = format!("{prefix}-skill");
    store
        .replace(TagKind::Skill, &name, &strings(&["Mine"]))
        .await
        .unwrap();
    store.add(TagKind::Skill, &name, "tsuzuri").await.unwrap();
    store.add(TagKind::Skill, &name, "TSUZURI").await.unwrap();
    let all = store.all().await.unwrap();
    assert_eq!(&all[&TagKind::Skill][&name], &strings(&["Mine", "tsuzuri"]));

    let fresh = format!("{prefix}-fresh");
    store.add(TagKind::Mcp, &fresh, "pack").await.unwrap();
    assert_eq!(
        &store.all().await.unwrap()[&TagKind::Mcp][&fresh],
        &strings(&["pack"])
    );

    let full = format!("{prefix}-full");
    let sixteen: Vec<String> = (0..16).map(|n| format!("t{n:02}")).collect();
    store
        .replace(TagKind::Skill, &full, &sixteen)
        .await
        .unwrap();
    store.add(TagKind::Skill, &full, "extra").await.unwrap();
    assert_eq!(
        &store.all().await.unwrap()[&TagKind::Skill][&full],
        &sixteen
    );
}

#[tokio::test]
async fn memory_add_keeps_existing_tags() {
    let store = TagStore::new(StoragePool::memory());
    exercise_add_keeps_existing_tags(&store, "memadd").await;
}

#[tokio::test]
async fn memory_rename_merge_keeps_first_sixteen() {
    let store = TagStore::new(StoragePool::memory());
    exercise_rename_merge_keeps_first_sixteen(&store, "mem16").await;
}

#[tokio::test]
async fn memory_rename_merge_keeps_first_spelling() {
    let store = TagStore::new(StoragePool::memory());
    exercise_rename_merge_keeps_first_spelling(&store, "mem").await;
}

#[tokio::test]
async fn postgres_rename_merges_keep_the_documented_rules() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let base = format!("pg-{}", uuid::Uuid::new_v4());
    let store = TagStore::new(pool.clone());
    exercise_rename_merge_keeps_first_spelling(&store, &format!("{base}-a")).await;
    exercise_rename_merge_keeps_first_sixteen(&store, &format!("{base}-b")).await;
    exercise_add_keeps_existing_tags(&store, &format!("{base}-c")).await;
    sqlx::query("DELETE FROM kotoyose.tags WHERE name LIKE $1")
        .bind(format!("{base}%"))
        .execute(&pool)
        .await
        .unwrap();
}
