//! PostgreSQL backend for NetCore Central.
//!
//! Connection pools, TLS, schema application, owner seeding, authentication,
//! users, platform operations, plans, licences and billing. The service holds
//! two `deadpool-postgres` pools. The platform pool logs in as the `BYPASSRLS`
//! role and serves platform staff operations. The tenant pool runs as
//! `netcore_app`, the role row-level security is written for: a dedicated
//! `NETCORE_CENTRAL_APP_DATABASE_URL` logs in as that role directly, otherwise
//! every pooled connection is switched with `SET ROLE netcore_app` before it
//! reaches a request. Authentication runs on the tenant pool through narrow
//! `SECURITY DEFINER` functions owned by `netcore_auth`: a session must be
//! resolved before its tenant is known, and an unscoped `netcore_app` sees
//! zero rows in `users` and `sessions`. Every business-scoped query runs inside
//! a transaction that sets `netcore.business_id` first. The setting is
//! transaction-local, so it cannot leak into the next request on a pooled
//! connection.
//!
//! Transport is rustls. `sslmode` in the URL decides whether TLS is used
//! (`prefer`, the default, uses verified TLS when the server offers it and
//! plaintext only when it does not; `require` refuses plaintext). Server
//! certificates are verified against the bundled Mozilla roots plus any PEM
//! roots named by `NETCORE_CENTRAL_DATABASE_CA`. There is no unverified mode.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use deadpool_postgres::{Manager, ManagerConfig, Pool, PoolError, Runtime};
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client as PgClient, Row};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::CentralError;

type BoxFuture<'a, T> = Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

pub const PG_SCHEMA: &str =
    include_str!("../../../../database/migrations/central/0001_init.postgres.sql");
pub const PG_AUTH_SCHEMA: &str =
    include_str!("../../../../database/migrations/central/0002_auth_functions.postgres.sql");

/// The authentication entry points the service calls on the tenant
/// connection. `postgres_bootstrap.sql` owns them as `netcore_auth` and
/// grants EXECUTE to `netcore_app`.
const AUTH_FUNCTIONS: [&str; 8] = [
    "netcore_authenticate(text)",
    "netcore_user_by_id(text)",
    "netcore_login_lookup(text)",
    "netcore_create_session(text,text,text,text,bigint,text)",
    "netcore_touch_login(text)",
    "netcore_revoke_session(text)",
    "netcore_password_hash(text)",
    "netcore_change_password(text,text,text)",
];

/// Number of retries when the database is still starting. A failed connection
/// after this many attempts fails startup; there is no silent fallback.
const CONNECT_ATTEMPTS: u32 = 10;

/// Runtime database settings read from the environment in `main.rs`.
#[derive(Clone, Debug)]
pub struct PgSettings {
    /// Maximum connections per pool (platform and tenant each get this many).
    pub pool_size: usize,
    /// How long a caller waits for a free connection before the request fails.
    pub acquire_timeout: Duration,
    /// Optional PEM file with additional trusted server certificate roots.
    pub ca_file: Option<PathBuf>,
    /// Production (`NETCORE_DEV` unset): both URLs must request TLS
    /// (`sslmode=require`). Development may use `prefer`/`disable` on loopback.
    pub require_tls: bool,
}

#[derive(Clone)]
pub struct PgDb {
    /// Platform staff operations. Logs in as the `BYPASSRLS` role.
    platform: Pool,
    /// Tenant operations. Runs as `netcore_app`; row-level security applies.
    tenant: Pool,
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
    /// Build the platform pool and the tenant pool. When `app_url` is absent
    /// the tenant pool reuses `url` and each pooled connection switches to
    /// `netcore_app`; that requires a role grant, never a shared superuser.
    /// Startup fails unless both pools hand out a live connection, the tenant
    /// connection resolves to `netcore_app`, and all eight definer functions
    /// are executable. There is no fallback role.
    pub async fn connect(
        url: &str,
        app_url: Option<&str>,
        settings: &PgSettings,
    ) -> Result<Self, CentralError> {
        if settings.pool_size == 0 {
            return Err(CentralError::Config(
                "NETCORE_CENTRAL_DB_POOL_SIZE must be at least 1".into(),
            ));
        }
        let tls = make_tls(settings.ca_file.as_deref())?;
        let platform_config = parse_url(url, "NETCORE_CENTRAL_DATABASE_URL")?;
        let (tenant_config, tenant_name, switch_role) = match app_url {
            Some(app) => (
                parse_url(app, "NETCORE_CENTRAL_APP_DATABASE_URL")?,
                "NETCORE_CENTRAL_APP_DATABASE_URL",
                false,
            ),
            None => (
                platform_config.clone(),
                "NETCORE_CENTRAL_DATABASE_URL",
                true,
            ),
        };
        if settings.require_tls {
            require_ssl(&platform_config, "NETCORE_CENTRAL_DATABASE_URL")?;
            if app_url.is_some() {
                require_ssl(&tenant_config, tenant_name)?;
            }
        }
        let platform = build_pool(platform_config, tls.clone(), false, settings)?;
        let tenant = build_pool(tenant_config, tls, switch_role, settings)?;
        let db = Self { platform, tenant };

        // Both pools must hand out a live connection at startup. The retry
        // loop tolerates a database that is still starting; once the attempts
        // are spent, startup fails and nothing falls back.
        drop(wait_for_pool(&db.platform).await.map_err(|e| {
            CentralError::Config(format!(
                "postgres connection failed: {}",
                pool_error_text(&e)
            ))
        })?);
        let tenant_client = wait_for_pool(&db.tenant).await.map_err(|e| {
            let role_hint = matches!(
                &e,
                PoolError::Backend(pg)
                    if switch_role
                        && pg.as_db_error().is_some_and(|d| {
                            d.code()
                                == &tokio_postgres::error::SqlState::INSUFFICIENT_PRIVILEGE
                        })
            );
            let detail = pool_error_text(&e);
            if role_hint {
                CentralError::Config(format!(
                    "tenant role unavailable: {detail}; grant netcore_app to the service \
                     role or set NETCORE_CENTRAL_APP_DATABASE_URL to a netcore_app login"
                ))
            } else {
                CentralError::Config(format!("tenant connection failed: {detail}"))
            }
        })?;
        let current: String = tenant_client
            .query_one("SELECT current_user::text", &[])
            .await
            .map(|r| r.get(0))
            .map_err(|e| CentralError::Config(format!("tenant role check failed: {e}")))?;
        if current != "netcore_app" {
            return Err(CentralError::Config(format!(
                "tenant connection runs as '{current}', expected netcore_app"
            )));
        }
        // Authentication runs as netcore_app through SECURITY DEFINER
        // functions owned by netcore_auth. Fail startup when they are absent
        // or not executable rather than failing the first sign-in.
        let functions: Vec<String> = AUTH_FUNCTIONS.iter().map(|f| f.to_string()).collect();
        let ready: i64 = tenant_client
            .query_one(
                "SELECT count(*)
                 FROM unnest($1::text[]) AS f(signature)
                 WHERE CASE
                     WHEN to_regprocedure('public.' || f.signature) IS NULL THEN false
                     ELSE has_function_privilege(
                         current_user,
                         to_regprocedure('public.' || f.signature),
                         'EXECUTE')
                 END",
                &[&functions.as_slice()],
            )
            .await
            .map(|r| r.get(0))
            .map_err(|e| CentralError::Config(format!("auth function check failed: {e}")))?;
        if ready != AUTH_FUNCTIONS.len() as i64 {
            return Err(CentralError::Config(
                "authentication functions are not installed: apply \
                 database/migrations/central/0002_auth_functions.postgres.sql and \
                 database/tests/postgres_bootstrap.sql"
                    .into(),
            ));
        }
        drop(tenant_client);
        Ok(db)
    }

    /// The schema is written with `IF NOT EXISTS` and idempotent seeds, so it
    /// can be applied on every boot. That keeps a fresh database and an
    /// upgraded one on the same path until versioned migrations arrive.
    pub async fn apply_schema(&self) -> Result<(), CentralError> {
        let client = self.platform.get().await?;
        client.batch_execute(PG_SCHEMA).await?;
        client.batch_execute(PG_AUTH_SCHEMA).await?;
        Ok(())
    }

    /// Returns true when this call created the owner. The caller prints the
    /// generated password, once.
    pub async fn seed_owner(&self, password: &str) -> Result<bool, CentralError> {
        let client = self.platform.get().await?;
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

    /// Login lookup through the `netcore_auth` definer function, on the
    /// connection that runs as `netcore_app`. The caller runs before any
    /// tenant is known, so row-level security itself would return nothing.
    pub async fn login_user(&self, username: &str) -> Result<Option<LoginRow>, CentralError> {
        let client = self.tenant.get().await?;
        let row = client
            .query_opt(
                "SELECT id, business_id, password_hash, role, active
                 FROM public.netcore_login_lookup($1)",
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
        let client = self.tenant.get().await?;
        client
            .execute(
                "SELECT public.netcore_create_session($1, $2, $3, $4, $5, $6)",
                &[&id, &business_id, &user_id, &token_hash, &expires_at, &ip],
            )
            .await?;
        Ok(())
    }

    pub async fn touch_login(&self, user_id: &str) -> Result<(), CentralError> {
        let client = self.tenant.get().await?;
        client
            .execute("SELECT public.netcore_touch_login($1)", &[&user_id])
            .await?;
        Ok(())
    }

    pub async fn revoke_session(&self, session_id: &str) -> Result<(), CentralError> {
        let client = self.tenant.get().await?;
        client
            .execute("SELECT public.netcore_revoke_session($1)", &[&session_id])
            .await?;
        Ok(())
    }

    /// The caller's own business, read through the tenant connection: the
    /// row-level policy is the second check behind the token's tenant claim.
    pub async fn business_summary(
        &self,
        business_id: &str,
    ) -> Result<Option<(String, String, String)>, CentralError> {
        let row = self
            .tenant_query_opt(
                business_id,
                "SELECT id, name, status FROM businesses WHERE id = $1",
                &[&business_id],
            )
            .await?;
        Ok(row.map(|r| (r.get(0), r.get(1), r.get(2))))
    }

    pub async fn password_hash(&self, user_id: &str) -> Result<Option<String>, CentralError> {
        let client = self.tenant.get().await?;
        let row = client
            .query_one("SELECT public.netcore_password_hash($1)", &[&user_id])
            .await?;
        let hash: Option<String> = row.get(0);
        Ok(hash)
    }

    /// Change a password and revoke that user's other sessions in the same
    /// definer call, so the pair commits or rolls back together.
    pub async fn change_password(
        &self,
        user_id: &str,
        new_hash: &str,
        keep_session_id: &str,
    ) -> Result<(), CentralError> {
        let client = self.tenant.get().await?;
        client
            .execute(
                "SELECT public.netcore_change_password($1, $2, $3)",
                &[&user_id, &new_hash, &keep_session_id],
            )
            .await?;
        Ok(())
    }

    /// List users. Platform staff read every account on the platform
    /// connection. A business session passes its id and reads through the
    /// tenant connection, where the `users` row-level policy is the filter;
    /// the handler keeps a redundant service-side check as well.
    pub async fn list_users(&self, business: Option<&str>) -> Result<Vec<UserRow>, CentralError> {
        const SQL: &str =
            "SELECT id, username, role, active, business_id, created_at, last_login_at
             FROM users ORDER BY created_at";
        let rows = match business {
            None => {
                let client = self.platform.get().await?;
                client.query(SQL, &[]).await?
            }
            Some(id) => self.tenant_query(id, SQL, &[]).await?,
        };
        Ok(rows.into_iter().map(user_row).collect())
    }

    /// Insert a user. A business account is inserted through the tenant
    /// connection; platform accounts use the platform connection.
    pub async fn insert_user(
        &self,
        id: &str,
        business_id: Option<&str>,
        username: &str,
        hash: &str,
        role: &str,
    ) -> Result<(), CentralError> {
        self.scoped_execute(
            business_id,
            "INSERT INTO users
             (id, business_id, username, password_hash, role, active, created_at)
             VALUES ($1, $2, $3, $4, $5, TRUE, now())",
            &[&id, &business_id, &username, &hash, &role],
        )
        .await?;
        Ok(())
    }

    /// Read a user's business, role and state. A named business reads through
    /// the tenant connection, so another tenant's user is simply absent.
    pub async fn user_scope(
        &self,
        user_id: &str,
        business: Option<&str>,
    ) -> Result<Option<(Option<String>, String, bool)>, CentralError> {
        const SQL: &str = "SELECT business_id, role, active FROM users WHERE id = $1";
        let row = match business {
            None => {
                let client = self.platform.get().await?;
                client.query_opt(SQL, &[&user_id]).await?
            }
            Some(id) => self.tenant_query_opt(id, SQL, &[&user_id]).await?,
        };
        Ok(row.map(|r| (r.get(0), r.get(1), r.get(2))))
    }

    pub async fn count_active_owners(&self) -> Result<i64, CentralError> {
        let client = self.platform.get().await?;
        let row = client
            .query_one(
                "SELECT COUNT(*) FROM users
                 WHERE role = 'platform_owner' AND active = TRUE",
                &[],
            )
            .await?;
        Ok(row.get(0))
    }

    /// Execute as the tenant role when a business is named, otherwise on the
    /// platform connection. User-management writes serve both audiences and
    /// use this instead of choosing a connection at the call site.
    async fn scoped_execute(
        &self,
        business: Option<&str>,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, CentralError> {
        match business {
            Some(id) => self.tenant_execute(id, sql, params).await,
            None => self.execute(sql, params).await,
        }
    }

    pub async fn set_user_active(
        &self,
        user_id: &str,
        active: bool,
        business: Option<&str>,
    ) -> Result<(), CentralError> {
        self.scoped_execute(
            business,
            "UPDATE users SET active = $1 WHERE id = $2",
            &[&active, &user_id],
        )
        .await?;
        Ok(())
    }

    pub async fn revoke_user_sessions(
        &self,
        user_id: &str,
        business: Option<&str>,
    ) -> Result<(), CentralError> {
        self.scoped_execute(
            business,
            "UPDATE sessions SET revoked = TRUE WHERE user_id = $1",
            &[&user_id],
        )
        .await?;
        Ok(())
    }

    pub async fn set_user_role(
        &self,
        user_id: &str,
        role: &str,
        business: Option<&str>,
    ) -> Result<(), CentralError> {
        self.scoped_execute(
            business,
            "UPDATE users SET role = $1 WHERE id = $2",
            &[&role, &user_id],
        )
        .await?;
        Ok(())
    }

    /// Reset a password and revoke that user's sessions in one transaction.
    /// A named business runs the pair on the tenant connection so row-level
    /// security covers the target.
    pub async fn reset_user_password(
        &self,
        user_id: &str,
        new_hash: &str,
        business: Option<&str>,
    ) -> Result<(), CentralError> {
        if let Some(id) = business {
            let mut client = self.tenant.get().await?;
            let tx = client.transaction().await?;
            tx.query_one("SELECT set_config('netcore.business_id', $1, true)", &[&id])
                .await?;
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
            return Ok(());
        }
        let mut client = self.platform.get().await?;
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
        let client = self.platform.get().await?;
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
        let client = self.tenant.get().await?;
        let row = client
            .query_opt(
                "SELECT session_id, user_id, expires_at, revoked
                 FROM public.netcore_authenticate($1)",
                &[&token_hash],
            )
            .await?;
        Ok(row.map(|r| (r.get(0), r.get(1), r.get(2), r.get(3))))
    }

    pub async fn user_by_id(
        &self,
        user_id: &str,
    ) -> Result<Option<(String, String, bool)>, CentralError> {
        let client = self.tenant.get().await?;
        let row = client
            .query_opt(
                "SELECT username, role, active FROM public.netcore_user_by_id($1)",
                &[&user_id],
            )
            .await?;
        Ok(row.map(|r| (r.get(0), r.get(1), r.get(2))))
    }

    /// Parameterised read for the platform routes. Each call borrows one
    /// connection from the platform pool for the duration of the query.
    pub async fn query(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, CentralError> {
        let client = self.platform.get().await?;
        Ok(client.query(sql, params).await?)
    }

    pub async fn query_opt(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, CentralError> {
        let client = self.platform.get().await?;
        Ok(client.query_opt(sql, params).await?)
    }

    pub async fn query_one(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Row, CentralError> {
        let client = self.platform.get().await?;
        Ok(client.query_one(sql, params).await?)
    }

    pub async fn execute(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, CentralError> {
        let client = self.platform.get().await?;
        Ok(client.execute(sql, params).await?)
    }

    /// Run one statement as `netcore_app` with the tenant scope set. The
    /// transaction is the unit of scoping: `set_config(..., true)` ends with
    /// it, so the next borrower of this connection starts unscoped and sees
    /// nothing until it sets its own tenant.
    pub async fn tenant_query(
        &self,
        business_id: &str,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, CentralError> {
        let mut client = self.tenant.get().await?;
        let tx = client.transaction().await?;
        tx.query_one(
            "SELECT set_config('netcore.business_id', $1, true)",
            &[&business_id],
        )
        .await?;
        let rows = tx.query(sql, params).await?;
        tx.commit().await?;
        Ok(rows)
    }

    pub async fn tenant_query_opt(
        &self,
        business_id: &str,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, CentralError> {
        let mut client = self.tenant.get().await?;
        let tx = client.transaction().await?;
        tx.query_one(
            "SELECT set_config('netcore.business_id', $1, true)",
            &[&business_id],
        )
        .await?;
        let row = tx.query_opt(sql, params).await?;
        tx.commit().await?;
        Ok(row)
    }

    pub async fn tenant_query_one(
        &self,
        business_id: &str,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Row, CentralError> {
        let mut client = self.tenant.get().await?;
        let tx = client.transaction().await?;
        tx.query_one(
            "SELECT set_config('netcore.business_id', $1, true)",
            &[&business_id],
        )
        .await?;
        let row = tx.query_one(sql, params).await?;
        tx.commit().await?;
        Ok(row)
    }

    pub async fn tenant_execute(
        &self,
        business_id: &str,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, CentralError> {
        let mut client = self.tenant.get().await?;
        let tx = client.transaction().await?;
        tx.query_one(
            "SELECT set_config('netcore.business_id', $1, true)",
            &[&business_id],
        )
        .await?;
        let changed = tx.execute(sql, params).await?;
        tx.commit().await?;
        Ok(changed)
    }

    /// Upsert a settings map in one transaction.
    pub async fn set_settings(&self, entries: &[(String, String)]) -> Result<(), CentralError> {
        let mut client = self.platform.get().await?;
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

    /// Replace the active licence and keep the subscription in step, in one
    /// transaction. Writes the licence row and updates the subscription in step.
    pub async fn write_license(&self, w: &LicenseWrite<'_>) -> Result<(), CentralError> {
        let mut client = self.platform.get().await?;
        let tx = client.transaction().await?;
        tx.execute(
            "UPDATE licenses SET status = 'expired'
             WHERE business_id = $1 AND status = 'active'",
            &[&w.business_id],
        )
        .await?;
        tx.execute(
            "INSERT INTO licenses
             (id, business_id, plan_id, subscription_id, claims_json, signature,
              issued_at, expires_at, status)
             VALUES ($1, $2, $3, NULL, $4::text::jsonb, $5, $6, $7, 'active')",
            &[
                &w.id,
                &w.business_id,
                &w.plan_id,
                &w.claims_json,
                &w.signature,
                &w.issued_at,
                &w.expires_at,
            ],
        )
        .await?;

        let existing: Option<String> = tx
            .query_opt(
                "SELECT id FROM subscriptions WHERE business_id = $1 AND status = 'active'
                 ORDER BY created_at DESC LIMIT 1",
                &[&w.business_id],
            )
            .await?
            .map(|r| r.get(0));
        match existing {
            Some(subscription_id) => {
                tx.execute(
                    "UPDATE subscriptions SET plan_id = $1, billing_period = $2,
                     current_period_end = $3 WHERE id = $4",
                    &[
                        &w.plan_id,
                        &w.billing_period,
                        &w.period_end,
                        &subscription_id,
                    ],
                )
                .await?;
            }
            None => {
                tx.execute(
                    "INSERT INTO subscriptions
                     (id, business_id, plan_id, status, billing_period, started_at, current_period_end)
                     VALUES ($1, $2, $3, 'active', $4, $5, $6)",
                    &[
                        &uuid::Uuid::new_v4().to_string(),
                        &w.business_id,
                        &w.plan_id,
                        &w.billing_period,
                        &w.issued_at,
                        &w.period_end,
                    ],
                )
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// Allocate the next invoice number and insert the row in one transaction.
    /// The advisory lock keeps the per-year sequence single-writer now that
    /// pooled requests can run concurrently.
    pub async fn write_invoice(
        &self,
        w: &InvoiceWrite<'_>,
        prefix: &str,
    ) -> Result<String, CentralError> {
        let mut client = self.platform.get().await?;
        let tx = client.transaction().await?;
        tx.execute("SELECT pg_advisory_xact_lock(hashtext($1))", &[&prefix])
            .await?;
        let last: Option<String> = tx
            .query_opt(
                "SELECT number FROM platform_invoices WHERE number LIKE $1
                 ORDER BY number DESC LIMIT 1",
                &[&format!("{prefix}%")],
            )
            .await?
            .map(|r| r.get(0));
        let seq = last
            .as_deref()
            .and_then(|n| n.rsplit('-').next())
            .and_then(|n| n.parse::<i64>().ok())
            .unwrap_or(0)
            + 1;
        let number = format!("{prefix}{seq:05}");
        tx.execute(
            "INSERT INTO platform_invoices
             (id, business_id, number, amount_cents, currency, status,
              issue_date, due_date, paid_cents)
             VALUES ($1, $2, $3, $4, $5, 'issued', $6, $7, 0)",
            &[
                &w.id,
                &w.business_id,
                &number,
                &w.amount_cents,
                &w.currency,
                &w.issue_date,
                &w.due_date,
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(number)
    }

    /// Record one manual payment under a transaction. The invoice row is locked
    /// before the balance is read, so two confirmations cannot both credit the
    /// same balance. Idempotency is scoped to the invoice's business, matching
    /// the schema's unique key.
    pub async fn write_payment(
        &self,
        p: &PaymentWrite<'_>,
    ) -> Result<PaymentOutcome, CentralError> {
        let mut client = self.platform.get().await?;
        let tx = client.transaction().await?;
        let outcome = payment_tx(&tx, p, None).await?;
        tx.commit().await?;
        Ok(outcome)
    }

    /// Record a payment on the tenant connection. `business_id` is applied to
    /// the invoice lookup, so another business's invoice is `NotFound` even
    /// before row-level security would hide it.
    pub async fn tenant_write_payment(
        &self,
        business_id: &str,
        p: &PaymentWrite<'_>,
    ) -> Result<PaymentOutcome, CentralError> {
        let mut client = self.tenant.get().await?;
        let tx = client.transaction().await?;
        tx.query_one(
            "SELECT set_config('netcore.business_id', $1, true)",
            &[&business_id],
        )
        .await?;
        let outcome = payment_tx(&tx, p, Some(business_id)).await?;
        tx.commit().await?;
        Ok(outcome)
    }

    /// Void only an unpaid invoice, in one statement plus a read to explain a
    /// miss.
    pub async fn void_invoice(&self, id: &str) -> Result<VoidOutcome, CentralError> {
        let client = self.platform.get().await?;
        let changed = client
            .execute(
                "UPDATE platform_invoices SET status = 'void'
                 WHERE id = $1 AND paid_cents = 0",
                &[&id],
            )
            .await?;
        if changed > 0 {
            return Ok(VoidOutcome::Voided);
        }
        let paid: Option<i64> = client
            .query_opt(
                "SELECT paid_cents FROM platform_invoices WHERE id = $1",
                &[&id],
            )
            .await?
            .map(|r| r.get(0));
        Ok(match paid {
            None => VoidOutcome::NotFound,
            Some(_) => VoidOutcome::Paid,
        })
    }
}

pub struct LicenseWrite<'a> {
    pub id: &'a str,
    pub business_id: &'a str,
    pub plan_id: &'a str,
    pub claims_json: &'a str,
    pub signature: &'a str,
    pub issued_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub period_end: DateTime<Utc>,
    pub billing_period: &'a str,
}

pub struct InvoiceWrite<'a> {
    pub id: &'a str,
    pub business_id: &'a str,
    pub amount_cents: i64,
    pub currency: &'a str,
    pub issue_date: NaiveDate,
    pub due_date: NaiveDate,
}

pub struct PaymentWrite<'a> {
    pub invoice_id: &'a str,
    pub amount_cents: i64,
    pub method: &'a str,
    pub reference: Option<&'a str>,
    pub idempotency_key: &'a str,
    pub receipt: &'a str,
    pub now: DateTime<Utc>,
}

pub enum PaymentOutcome {
    Recorded { receipt: String, balance: i64 },
    Replayed { receipt: String, balance: i64 },
    NotFound,
    Rejected,
}

pub enum VoidOutcome {
    Voided,
    Paid,
    NotFound,
}

/// One manual payment, inside a transaction the caller opened. The invoice row
/// is locked before the balance is read, so two confirmations cannot both
/// credit the same balance. `expected_business` adds the tenant filter for the
/// app role; platform staff pass `None`.
async fn payment_tx(
    tx: &tokio_postgres::Transaction<'_>,
    p: &PaymentWrite<'_>,
    expected_business: Option<&str>,
) -> Result<PaymentOutcome, CentralError> {
    let row = match expected_business {
        Some(business) => {
            tx.query_opt(
                "SELECT amount_cents, paid_cents, status, business_id
                 FROM platform_invoices WHERE id = $1 AND business_id = $2 FOR UPDATE",
                &[&p.invoice_id, &business],
            )
            .await?
        }
        None => {
            tx.query_opt(
                "SELECT amount_cents, paid_cents, status, business_id
                 FROM platform_invoices WHERE id = $1 FOR UPDATE",
                &[&p.invoice_id],
            )
            .await?
        }
    };
    let Some(row) = row else {
        return Ok(PaymentOutcome::NotFound);
    };
    let amount: i64 = row.get(0);
    let paid: i64 = row.get(1);
    let status: String = row.get(2);
    let business_id: String = row.get(3);

    let existing = tx
        .query_opt(
            "SELECT receipt_number, invoice_id FROM platform_payments
             WHERE business_id = $1 AND idempotency_key = $2",
            &[&business_id, &p.idempotency_key],
        )
        .await?;
    if let Some(payment) = existing {
        let receipt: String = payment.get(0);
        let existing_invoice: String = payment.get(1);
        return Ok(if existing_invoice == p.invoice_id {
            PaymentOutcome::Replayed {
                receipt,
                balance: amount - paid,
            }
        } else {
            PaymentOutcome::Rejected
        });
    }

    if !["issued", "overdue"].contains(&status.as_str()) {
        return Ok(PaymentOutcome::Rejected);
    }
    let balance = amount - paid;
    if p.amount_cents > balance {
        return Ok(PaymentOutcome::Rejected);
    }
    let new_paid = paid + p.amount_cents;
    let new_status = if new_paid == amount { "paid" } else { &status };
    tx.execute(
        "INSERT INTO platform_payments
         (id, business_id, invoice_id, amount_cents, method, status, gateway,
          reference, idempotency_key, paid_at, receipt_number)
         VALUES ($1, $2, $3, $4, $5, 'confirmed', 'manual', $6, $7, $8, $9)",
        &[
            &uuid::Uuid::new_v4().to_string(),
            &business_id,
            &p.invoice_id,
            &p.amount_cents,
            &p.method,
            &p.reference,
            &p.idempotency_key,
            &p.now,
            &p.receipt,
        ],
    )
    .await?;
    tx.execute(
        "UPDATE platform_invoices SET paid_cents = $1, status = $2 WHERE id = $3",
        &[&new_paid, &new_status, &p.invoice_id],
    )
    .await?;
    Ok(PaymentOutcome::Recorded {
        receipt: p.receipt.to_string(),
        balance: amount - new_paid,
    })
}

impl From<PoolError> for CentralError {
    fn from(e: PoolError) -> Self {
        match e {
            PoolError::Backend(e) => CentralError::from(e),
            other => CentralError::Api(netcore_api::ApiError::internal(format!(
                "database pool unavailable: {other}"
            ))),
        }
    }
}

/// Build the rustls connector. Server certificates are verified against the
/// bundled Mozilla roots plus any PEM roots named by
/// `NETCORE_CENTRAL_DATABASE_CA`. There is no option that skips verification.
fn make_tls(ca_file: Option<&Path>) -> Result<MakeRustlsConnect, CentralError> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(path) = ca_file {
        let file = std::fs::File::open(path).map_err(|e| {
            CentralError::Config(format!(
                "NETCORE_CENTRAL_DATABASE_CA: cannot read {}: {e}",
                path.display()
            ))
        })?;
        let mut reader = std::io::BufReader::new(file);
        let mut added = 0usize;
        for cert in rustls_pemfile::certs(&mut reader) {
            let cert = cert.map_err(|e| {
                CentralError::Config(format!(
                    "NETCORE_CENTRAL_DATABASE_CA: invalid PEM in {}: {e}",
                    path.display()
                ))
            })?;
            roots.add(cert).map_err(|e| {
                CentralError::Config(format!(
                    "NETCORE_CENTRAL_DATABASE_CA: certificate in {} rejected: {e}",
                    path.display()
                ))
            })?;
            added += 1;
        }
        if added == 0 {
            return Err(CentralError::Config(format!(
                "NETCORE_CENTRAL_DATABASE_CA: no certificates in {}",
                path.display()
            )));
        }
    }
    // Only the `ring` provider is compiled in (see Cargo.toml), so the
    // builder resolves that provider and the safe protocol defaults without a
    // process-global install.
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(MakeRustlsConnect::new(config))
}

/// Error text with its `source` chain. `tokio-postgres` keeps the cause out of
/// its own `Display` ("error performing TLS handshake"), so a startup failure
/// would otherwise hide the certificate reason from the operator.
fn error_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(inner) = source {
        let part = inner.to_string();
        if !text.contains(&part) {
            text.push_str(": ");
            text.push_str(&part);
        }
        source = inner.source();
    }
    text
}

fn pool_error_text(e: &PoolError) -> String {
    match e {
        PoolError::Backend(pg) => error_chain(pg),
        other => error_chain(other),
    }
}

fn parse_url(url: &str, name: &str) -> Result<tokio_postgres::Config, CentralError> {
    url.parse()
        .map_err(|e| CentralError::Config(format!("{name} is not a valid PostgreSQL URL: {e}")))
}

/// Outside `NETCORE_DEV=1` a URL must ask for TLS. `sslmode=require` here is
/// verified TLS: rustls checks the certificate chain and hostname, and there
/// is no unverified mode.
fn require_ssl(config: &tokio_postgres::Config, name: &str) -> Result<(), CentralError> {
    if config.get_ssl_mode() != tokio_postgres::config::SslMode::Require {
        return Err(CentralError::Config(format!(
            "{name} must set sslmode=require when NETCORE_DEV is not set; \
             Central refuses plaintext database transport in production"
        )));
    }
    Ok(())
}

fn build_pool(
    pg_config: tokio_postgres::Config,
    tls: MakeRustlsConnect,
    switch_role: bool,
    settings: &PgSettings,
) -> Result<Pool, CentralError> {
    let connect = PgConnect { tls, switch_role };
    let manager = Manager::from_connect(pg_config, connect, ManagerConfig::default());
    Pool::builder(manager)
        .max_size(settings.pool_size)
        .wait_timeout(Some(settings.acquire_timeout))
        .runtime(Runtime::Tokio1)
        .build()
        .map_err(|e| CentralError::Config(format!("database pool configuration failed: {e}")))
}

/// One connection attempt from a deadpool manager. When `switch_role` is set,
/// the new connection runs `SET ROLE netcore_app` before deadpool hands it to
/// a caller. `RecyclingMethod::Fast` never re-runs that statement, so it has
/// to happen here on creation.
struct PgConnect {
    tls: MakeRustlsConnect,
    switch_role: bool,
}

impl deadpool_postgres::Connect for PgConnect {
    fn connect(
        &self,
        pg_config: &tokio_postgres::Config,
    ) -> BoxFuture<'_, Result<(PgClient, tokio::task::JoinHandle<()>), tokio_postgres::Error>> {
        let tls = self.tls.clone();
        let pg_config = pg_config.clone();
        let switch_role = self.switch_role;
        Box::pin(async move {
            let (client, connection) = pg_config.connect(tls).await?;
            let task = tokio::spawn(async move {
                if let Err(e) = connection.await {
                    tracing::error!(error = %e, "postgres connection closed");
                }
            });
            if switch_role {
                if let Err(e) = client.batch_execute("SET ROLE netcore_app").await {
                    task.abort();
                    return Err(e);
                }
            }
            Ok((client, task))
        })
    }
}

/// Take one connection from the pool with the retry policy used at startup. A
/// failed connection after these attempts fails startup; there is no fallback.
async fn wait_for_pool(pool: &Pool) -> Result<deadpool_postgres::Client, PoolError> {
    let mut last_error = None;
    for attempt in 0..CONNECT_ATTEMPTS {
        match pool.get().await {
            Ok(client) => return Ok(client),
            Err(e) => {
                last_error = Some(e);
                if attempt + 1 < CONNECT_ATTEMPTS {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or(PoolError::Closed))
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
