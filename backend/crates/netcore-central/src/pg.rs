//! PostgreSQL backend for NetCore Central.
//!
//! Phase 2 of the port: connection, schema application, owner seeding and the
//! authentication and user-management queries. Platform routes are not served
//! on this backend yet; `run()` builds a reduced router and answers 501 for
//! everything outside auth and users.
//!
//! The service connects as the platform role (`BYPASSRLS`). That is required
//! to authenticate a session before its tenant is known and to read platform
//! accounts, whose `business_id` is NULL. Business-scoped routes move to the
//! RLS role with `SET LOCAL netcore.business_id` in phases 3-4.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use tokio::sync::Mutex;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, NoTls, Row};

use crate::{CentralConfig, CentralError};

pub const PG_SCHEMA: &str =
    include_str!("../../../../database/migrations/central/0001_init.postgres.sql");

/// Number of retries when the database is still starting. A failed connection
/// after this many attempts fails startup; there is no silent fallback.
const CONNECT_ATTEMPTS: u32 = 10;

#[derive(Clone)]
pub struct PgDb {
    client: Arc<Mutex<Client>>,
}

pub struct LoginRow {
    pub id: String,
    pub business_id: Option<String>,
    pub password_hash: String,
    pub role: String,
    pub active: bool,
}

pub struct UserRow {
    pub id: String,
    pub username: String,
    pub role: String,
    pub active: bool,
    pub business_id: Option<String>,
    pub created_at: String,
    pub last_login_at: Option<String>,
}

impl PgDb {
    pub async fn connect(url: &str) -> Result<Self, CentralError> {
        let mut last_error = None;
        for attempt in 0..CONNECT_ATTEMPTS {
            match tokio_postgres::connect(url, NoTls).await {
                Ok((client, connection)) => {
                    tokio::spawn(async move {
                        if let Err(e) = connection.await {
                            tracing::error!(error = %e, "postgres connection closed");
                        }
                    });
                    return Ok(Self {
                        client: Arc::new(Mutex::new(client)),
                    });
                }
                Err(e) => {
                    last_error = Some(e);
                    if attempt + 1 < CONNECT_ATTEMPTS {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    }
                }
            }
        }
        Err(CentralError::Config(format!(
            "postgres connection failed: {}",
            last_error
                .map(|e| e.to_string())
                .unwrap_or_else(|| "unknown error".into())
        )))
    }

    /// The schema is written with `IF NOT EXISTS` and idempotent seeds, so it
    /// can be applied on every boot. That keeps a fresh database and an
    /// upgraded one on the same path until versioned migrations arrive.
    pub async fn apply_schema(&self) -> Result<(), CentralError> {
        let client = self.client.lock().await;
        client.batch_execute(PG_SCHEMA).await?;
        Ok(())
    }

    /// Returns true when this call created the owner. The caller prints the
    /// generated password, once.
    pub async fn seed_owner(&self, password: &str) -> Result<bool, CentralError> {
        let client = self.client.lock().await;
        let count: i64 = client
            .query_one("SELECT COUNT(*) FROM users", &[])
            .await?
            .get(0);
        if count > 0 {
            return Ok(false);
        }
        let hash = netcore_api::auth::hash_password(password).map_err(CentralError::Api)?;
        client
            .execute(
                "INSERT INTO users
                 (id, business_id, username, password_hash, role, active, created_at)
                 VALUES ($1, NULL, 'owner', $2, 'platform_owner', TRUE, now())",
                &[&uuid::Uuid::new_v4().to_string(), &hash],
            )
            .await?;
        Ok(true)
    }

    pub async fn login_user(&self, username: &str) -> Result<Option<LoginRow>, CentralError> {
        let client = self.client.lock().await;
        let row = client
            .query_opt(
                "SELECT id, business_id, password_hash, role, active
                 FROM users WHERE username = $1",
                &[&username],
            )
            .await?;
        Ok(row.map(|r| LoginRow {
            id: r.get(0),
            business_id: r.get(1),
            password_hash: r.get(2),
            role: r.get(3),
            active: r.get(4),
        }))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_session(
        &self,
        id: &str,
        business_id: Option<&str>,
        user_id: &str,
        token_hash: &str,
        expires_at: i64,
        ip: &str,
    ) -> Result<(), CentralError> {
        let client = self.client.lock().await;
        client
            .execute(
                "INSERT INTO sessions
                 (id, business_id, user_id, token_hash, expires_at, revoked, created_at, ip)
                 VALUES ($1, $2, $3, $4, $5, FALSE, now(), $6)",
                &[&id, &business_id, &user_id, &token_hash, &expires_at, &ip],
            )
            .await?;
        Ok(())
    }

    pub async fn touch_login(&self, user_id: &str) -> Result<(), CentralError> {
        let client = self.client.lock().await;
        client
            .execute(
                "UPDATE users SET last_login_at = now() WHERE id = $1",
                &[&user_id],
            )
            .await?;
        Ok(())
    }

    pub async fn revoke_session(&self, session_id: &str) -> Result<(), CentralError> {
        let client = self.client.lock().await;
        client
            .execute(
                "UPDATE sessions SET revoked = TRUE WHERE id = $1",
                &[&session_id],
            )
            .await?;
        Ok(())
    }

    pub async fn business_summary(
        &self,
        business_id: &str,
    ) -> Result<Option<(String, String, String)>, CentralError> {
        let client = self.client.lock().await;
        let row = client
            .query_opt(
                "SELECT id, name, status FROM businesses WHERE id = $1",
                &[&business_id],
            )
            .await?;
        Ok(row.map(|r| (r.get(0), r.get(1), r.get(2))))
    }

    pub async fn password_hash(&self, user_id: &str) -> Result<Option<String>, CentralError> {
        let client = self.client.lock().await;
        let row = client
            .query_opt("SELECT password_hash FROM users WHERE id = $1", &[&user_id])
            .await?;
        Ok(row.map(|r| r.get(0)))
    }

    pub async fn change_password(
        &self,
        user_id: &str,
        new_hash: &str,
        keep_session_id: &str,
    ) -> Result<(), CentralError> {
        let mut client = self.client.lock().await;
        let tx = client.transaction().await?;
        tx.execute(
            "UPDATE users SET password_hash = $1 WHERE id = $2",
            &[&new_hash, &user_id],
        )
        .await?;
        tx.execute(
            "UPDATE sessions SET revoked = TRUE WHERE user_id = $1 AND id <> $2",
            &[&user_id, &keep_session_id],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_users(&self) -> Result<Vec<UserRow>, CentralError> {
        let client = self.client.lock().await;
        let rows = client
            .query(
                "SELECT id, username, role, active, business_id, created_at, last_login_at
                 FROM users ORDER BY created_at",
                &[],
            )
            .await?;
        Ok(rows.into_iter().map(user_row).collect())
    }

    pub async fn insert_user(
        &self,
        id: &str,
        business_id: Option<&str>,
        username: &str,
        hash: &str,
        role: &str,
    ) -> Result<(), CentralError> {
        let client = self.client.lock().await;
        client
            .execute(
                "INSERT INTO users
                 (id, business_id, username, password_hash, role, active, created_at)
                 VALUES ($1, $2, $3, $4, $5, TRUE, now())",
                &[&id, &business_id, &username, &hash, &role],
            )
            .await?;
        Ok(())
    }

    pub async fn user_scope(
        &self,
        user_id: &str,
    ) -> Result<Option<(Option<String>, String, bool)>, CentralError> {
        let client = self.client.lock().await;
        let row = client
            .query_opt(
                "SELECT business_id, role, active FROM users WHERE id = $1",
                &[&user_id],
            )
            .await?;
        Ok(row.map(|r| (r.get(0), r.get(1), r.get(2))))
    }

    pub async fn count_active_owners(&self) -> Result<i64, CentralError> {
        let client = self.client.lock().await;
        let row = client
            .query_one(
                "SELECT COUNT(*) FROM users
                 WHERE role = 'platform_owner' AND active = TRUE",
                &[],
            )
            .await?;
        Ok(row.get(0))
    }

    pub async fn set_user_active(&self, user_id: &str, active: bool) -> Result<(), CentralError> {
        let client = self.client.lock().await;
        client
            .execute(
                "UPDATE users SET active = $1 WHERE id = $2",
                &[&active, &user_id],
            )
            .await?;
        Ok(())
    }

    pub async fn revoke_user_sessions(&self, user_id: &str) -> Result<(), CentralError> {
        let client = self.client.lock().await;
        client
            .execute(
                "UPDATE sessions SET revoked = TRUE WHERE user_id = $1",
                &[&user_id],
            )
            .await?;
        Ok(())
    }

    pub async fn set_user_role(&self, user_id: &str, role: &str) -> Result<(), CentralError> {
        let client = self.client.lock().await;
        client
            .execute(
                "UPDATE users SET role = $1 WHERE id = $2",
                &[&role, &user_id],
            )
            .await?;
        Ok(())
    }

    pub async fn reset_user_password(
        &self,
        user_id: &str,
        new_hash: &str,
    ) -> Result<(), CentralError> {
        let mut client = self.client.lock().await;
        let tx = client.transaction().await?;
        tx.execute(
            "UPDATE users SET password_hash = $1 WHERE id = $2",
            &[&new_hash, &user_id],
        )
        .await?;
        tx.execute(
            "UPDATE sessions SET revoked = TRUE WHERE user_id = $1",
            &[&user_id],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_audit(
        &self,
        id: &str,
        business_id: Option<&str>,
        actor_id: Option<&str>,
        actor_name: &str,
        role: &str,
        action: &str,
        target: Option<&str>,
        detail: Option<&str>,
        ip: Option<&str>,
    ) -> Result<(), CentralError> {
        let client = self.client.lock().await;
        client
            .execute(
                "INSERT INTO audit_log
                 (id, business_id, actor_id, actor_name, role, action, target, detail, ip, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, now())",
                &[
                    &id,
                    &business_id,
                    &actor_id,
                    &actor_name,
                    &role,
                    &action,
                    &target,
                    &detail,
                    &ip,
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn session_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<(String, String, i64, bool)>, CentralError> {
        let client = self.client.lock().await;
        let row = client
            .query_opt(
                "SELECT id, user_id, expires_at, revoked
                 FROM sessions WHERE token_hash = $1",
                &[&token_hash],
            )
            .await?;
        Ok(row.map(|r| (r.get(0), r.get(1), r.get(2), r.get(3))))
    }

    pub async fn user_by_id(
        &self,
        user_id: &str,
    ) -> Result<Option<(String, String, bool)>, CentralError> {
        let client = self.client.lock().await;
        let row = client
            .query_opt(
                "SELECT username, role, active FROM users WHERE id = $1",
                &[&user_id],
            )
            .await?;
        Ok(row.map(|r| (r.get(0), r.get(1), r.get(2))))
    }

    /// Parameterised read for the platform routes. Locking is per call; the
    /// platform operations are short and Central's write volume is low.
    pub async fn query(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, CentralError> {
        let client = self.client.lock().await;
        Ok(client.query(sql, params).await?)
    }

    pub async fn query_opt(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, CentralError> {
        let client = self.client.lock().await;
        Ok(client.query_opt(sql, params).await?)
    }

    pub async fn query_one(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Row, CentralError> {
        let client = self.client.lock().await;
        Ok(client.query_one(sql, params).await?)
    }

    pub async fn execute(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, CentralError> {
        let client = self.client.lock().await;
        Ok(client.execute(sql, params).await?)
    }

    /// Upsert a settings map in one transaction, matching the SQLite path.
    pub async fn set_settings(&self, entries: &[(String, String)]) -> Result<(), CentralError> {
        let mut client = self.client.lock().await;
        let tx = client.transaction().await?;
        for (key, value) in entries {
            tx.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES ($1, $2, now())
                 ON CONFLICT (key) DO UPDATE
                 SET value = excluded.value, updated_at = excluded.updated_at",
                &[key, value],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

fn user_row(r: tokio_postgres::Row) -> UserRow {
    let created: DateTime<Utc> = r.get(5);
    let last: Option<DateTime<Utc>> = r.get(6);
    UserRow {
        id: r.get(0),
        username: r.get(1),
        role: r.get(2),
        active: r.get(3),
        business_id: r.get(4),
        created_at: created.to_rfc3339(),
        last_login_at: last.map(|t| t.to_rfc3339()),
    }
}

impl CentralConfig {
    /// True when this process serves the PostgreSQL backend.
    pub fn uses_postgres(&self) -> bool {
        self.database_url.is_some()
    }
}
