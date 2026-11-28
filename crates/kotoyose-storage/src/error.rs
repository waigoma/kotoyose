#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("file operation failed")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON")]
    Json(#[from] serde_json::Error),
    #[error("SQLite operation failed")]
    Sqlite(#[from] rusqlite::Error),
    #[error("cryptographic operation failed")]
    Crypto,
    #[error("invalid storage input: {0}")]
    Invalid(&'static str),
    #[error("storage lock poisoned")]
    Lock,
}
pub type Result<T> = std::result::Result<T, StorageError>;
