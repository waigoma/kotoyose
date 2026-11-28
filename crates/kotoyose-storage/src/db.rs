use crate::error::Result;
#[derive(Clone, Default)]
/// Postgres 接続を任意で保持する。未設定時は各リポジトリのメモリストアを使う。
pub struct StoragePool(pub Option<sqlx::PgPool>);
impl StoragePool {
    pub fn memory() -> Self {
        Self(None)
    }
    pub fn new(pool: Option<sqlx::PgPool>) -> Self {
        Self(pool)
    }
    pub fn postgres(&self) -> Option<&sqlx::PgPool> {
        self.0.as_ref()
    }
    /// URL が空または未指定ならメモリモード。接続・DDL の失敗は呼び出し元へ返す。
    pub async fn connect(url: Option<&str>) -> Result<Self> {
        match url.filter(|url| !url.trim().is_empty()) {
            Some(url) => {
                let pool = sqlx::postgres::PgPoolOptions::new()
                    .max_connections(5)
                    .connect(url)
                    .await?;
                init_schema(&pool).await?;
                Ok(Self(Some(pool)))
            }
            None => Ok(Self::memory()),
        }
    }
    pub async fn from_env() -> Result<Self> {
        let url = match std::env::var("DATABASE_URL") {
            Ok(url) => Some(url),
            Err(std::env::VarError::NotPresent) => None,
            Err(_) => return Err(crate::StorageError::Invalid("DATABASE_URL encoding")),
        };
        Self::connect(url.as_deref()).await
    }
}
impl From<sqlx::PgPool> for StoragePool {
    fn from(pool: sqlx::PgPool) -> Self {
        Self(Some(pool))
    }
}
impl From<Option<sqlx::PgPool>> for StoragePool {
    fn from(pool: Option<sqlx::PgPool>) -> Self {
        Self(pool)
    }
}
/// v1 の行を削除せず、トランザクションと advisory lock 内でスキーマを初期化する。
pub async fn init_schema(pool: &sqlx::PgPool) -> Result<()> {
    let mut transaction = pool.begin().await?;
    sqlx::raw_sql(include_str!("schema.sql"))
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}
