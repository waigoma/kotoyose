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
    /// PostgreSQL 接続プールを共有する。メモリモードでは None。
    pub fn pg_pool(&self) -> Option<sqlx::PgPool> {
        self.0.clone()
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
        let url = resolve_database_url_from_env()?;
        Self::connect(url.as_deref()).await
    }
}

/// `DATABASE_URL` を優先し、未設定時は v1 `.env` 互換の `POSTGRES_*` 変数から DSN を組み立てる。
pub fn resolve_database_url_from_env() -> Result<Option<String>> {
    resolve_database_url(|key| std::env::var(key))
}

fn resolve_database_url(
    mut get: impl FnMut(&str) -> std::result::Result<String, std::env::VarError>,
) -> Result<Option<String>> {
    match get("DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => return Ok(Some(url)),
        Ok(_) | Err(std::env::VarError::NotPresent) => {}
        Err(_) => return Err(crate::StorageError::Invalid("DATABASE_URL encoding")),
    }
    let read_opt =
        |get: &mut dyn FnMut(&str) -> std::result::Result<String, std::env::VarError>,
         key: &str|
         -> Result<Option<String>> {
            match get(key) {
                Ok(v) if !v.trim().is_empty() => Ok(Some(v)),
                Ok(_) | Err(std::env::VarError::NotPresent) => Ok(None),
                Err(_) => Err(crate::StorageError::Invalid("POSTGRES env encoding")),
            }
        };
    let host = read_opt(&mut get, "POSTGRES_URL")?;
    let user = read_opt(&mut get, "POSTGRES_USER")?;
    let password = read_opt(&mut get, "POSTGRES_PASSWORD")?;
    let db = read_opt(&mut get, "POSTGRES_DB")?;
    let port = read_opt(&mut get, "POSTGRES_PORT")?.unwrap_or_else(|| "5432".into());
    match (host, user, password, db) {
        (Some(host), Some(user), Some(password), Some(db)) => {
            if host.starts_with("postgres://") || host.starts_with("postgresql://") {
                return Ok(Some(host));
            }
            Ok(Some(format!(
                "postgresql://{}:{}@{host}:{port}/{}",
                percent_encode_component(&user),
                percent_encode_component(&password),
                percent_encode_component(&db),
            )))
        }
        _ => Ok(None),
    }
}

fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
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
    sqlx::raw_sql(include_str!("runtime_turn_ref.sql"))
        .execute(&mut *transaction)
        .await?;
    sqlx::raw_sql(include_str!("turn_metrics.sql"))
        .execute(&mut *transaction)
        .await?;
    sqlx::raw_sql(include_str!("handoff.sql"))
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}

#[cfg(test)]
mod env_tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn builds_dsn_from_v1_postgres_vars_and_prefers_database_url() {
        let map = HashMap::from([
            ("POSTGRES_URL", "127.0.0.1"),
            ("POSTGRES_PORT", "5432"),
            ("POSTGRES_USER", "kotoyose"),
            ("POSTGRES_PASSWORD", "p@ss/word"),
            ("POSTGRES_DB", "kotoyose_db"),
        ]);
        let dsn = resolve_database_url(|k| {
            map.get(k)
                .map(|v| (*v).to_owned())
                .ok_or(std::env::VarError::NotPresent)
        })
        .unwrap();
        assert_eq!(
            dsn.as_deref(),
            Some("postgresql://kotoyose:p%40ss%2Fword@127.0.0.1:5432/kotoyose_db")
        );

        let mut with_primary = map.clone();
        with_primary.insert("DATABASE_URL", "postgresql://primary/db");
        let primary = resolve_database_url(|k| {
            with_primary
                .get(k)
                .map(|v| (*v).to_owned())
                .ok_or(std::env::VarError::NotPresent)
        })
        .unwrap();
        assert_eq!(primary.as_deref(), Some("postgresql://primary/db"));
    }
}
