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

#[tokio::test]
async fn memory_rename_merge_keeps_first_spelling() {
    let store = TagStore::new(StoragePool::memory());
    exercise_rename_merge_keeps_first_spelling(&store, "mem").await;
}

#[tokio::test]
async fn postgres_rename_merge_keeps_first_spelling() {
    let Ok(url) = std::env::var("KOTOYOSE_TEST_DATABASE_URL") else {
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    init_schema(&pool).await.unwrap();
    let prefix = format!("pg-{}", uuid::Uuid::new_v4());
    let store = TagStore::new(pool.clone());
    exercise_rename_merge_keeps_first_spelling(&store, &prefix).await;
    sqlx::query("DELETE FROM kotoyose.tags WHERE name LIKE $1")
        .bind(format!("{prefix}%"))
        .execute(&pool)
        .await
        .unwrap();
}
