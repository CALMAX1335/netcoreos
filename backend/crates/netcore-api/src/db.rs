use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::Connection;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database is locked")]
    Locked,
    #[error("migration failed: {0}")]
    Migration(String),
    #[error("database operation failed: {0}")]
    Other(String),
}

/// A single-writer SQLite handle.
///
/// The router control plane is low-concurrency by design: a handful of
/// administrators, plus background jobs. WAL mode keeps reads from blocking
/// the writer, and the mutex serialises writes. This is deliberately simpler
/// than a pool and is the right trade at this scale.
#[derive(Clone)]
pub struct Db {
    pub(crate) conn: Arc<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, DbError> {
        let conn = Connection::open(path)?;
        Self::configure(conn)
    }

    pub fn in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        Self::configure(conn)
    }

    fn configure(conn: Connection) -> Result<Self, DbError> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn lock(&self) -> Result<MutexGuard<'_, Connection>, DbError> {
        self.conn.lock().map_err(|_| DbError::Locked)
    }

    pub fn migrate(&self) -> Result<(), DbError> {
        self.migrate_with(include_str!(
            "../../../../database/migrations/agent/0001_init.sql"
        ))
    }

    /// Apply an arbitrary embedded migration script. Used by Central with its
    /// own schema file.
    pub fn migrate_with(&self, sql: &str) -> Result<(), DbError> {
        let conn = self.lock().map_err(|_| DbError::Locked)?;
        conn.execute_batch(sql)
            .map_err(|e| DbError::Migration(e.to_string()))?;
        Ok(())
    }

    /// Run a query returning rows, mapping rusqlite errors.
    pub fn with_conn<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, rusqlite::Error>,
    ) -> Result<T, DbError> {
        let conn = self.lock()?;
        f(&conn).map_err(DbError::from)
    }

    /// Run a unit of work whose error type is domain-specific (backup,
    /// restore, exporters) rather than `rusqlite::Error`.
    pub fn with_conn_t<T, E: std::fmt::Display>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, DbError> {
        let conn = self.lock()?;
        f(&conn).map_err(|e| DbError::Other(e.to_string()))
    }
}

/// Test helper: create a migrated in-memory database.
pub fn test_db() -> Db {
    let db = Db::in_memory().expect("open in-memory db");
    db.migrate().expect("apply migrations");
    db
}
