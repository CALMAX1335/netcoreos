use std::sync::{Arc, RwLock};
use std::time::Instant;

use axum::extract::FromRef;
use chrono::Utc;
use netcore_api::auth::{AuthStore, LoginLimiter, SessionRecord, TokenIssuer, UserRecord};
use netcore_api::Db;
use netcore_core::rbac::Permission;

use crate::pg::PgDb;
use crate::{CentralConfig, CentralError};

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    /// Present when this process serves the PostgreSQL backend. Auth and user
    /// routes branch on it; everything else answers 501.
    pub pg: Option<PgDb>,
    pub issuer: TokenIssuer,
    pub cfg: Arc<CentralConfig>,
    pub limiter: Arc<LoginLimiter>,
    pub started: Instant,
    /// Ed25519 private key for licence signing. Absent means this deployment
    /// is not authorised to issue licences; the endpoint says so rather than
    /// inventing one.
    pub signing_key: Arc<RwLock<Option<ed25519_dalek::SigningKey>>>,
}

#[async_trait::async_trait]
impl AuthStore for AppState {
    fn issuer(&self) -> &TokenIssuer {
        &self.issuer
    }

    async fn session_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<SessionRecord>, netcore_api::ApiError> {
        if let Some(pg) = &self.pg {
            let row = pg
                .session_by_token_hash(token_hash)
                .await
                .map_err(CentralError::into_api)?;
            return Ok(row.map(|(id, user_id, expires_at, revoked)| SessionRecord {
                id,
                user_id,
                expires_at,
                revoked,
            }));
        }
        self.db
            .with_conn(|c| {
                c.query_row(
                    "SELECT id, user_id, expires_at, revoked FROM sessions WHERE token_hash = ?1",
                    [token_hash],
                    |r| {
                        Ok(SessionRecord {
                            id: r.get(0)?,
                            user_id: r.get(1)?,
                            expires_at: r.get(2)?,
                            revoked: r.get::<_, i64>(3)? != 0,
                        })
                    },
                )
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    other => Err(other),
                })
            })
            .map_err(netcore_api::ApiError::from)
    }

    async fn user_by_id(&self, user_id: &str) -> Result<Option<UserRecord>, netcore_api::ApiError> {
        if let Some(pg) = &self.pg {
            let row = pg
                .user_by_id(user_id)
                .await
                .map_err(CentralError::into_api)?;
            return Ok(row.map(|(username, role, active)| UserRecord {
                username,
                role,
                active,
            }));
        }
        self.db
            .with_conn(|c| {
                c.query_row(
                    "SELECT username, role, active FROM users WHERE id = ?1",
                    [user_id],
                    |r| {
                        Ok(UserRecord {
                            username: r.get(0)?,
                            role: r.get(1)?,
                            active: r.get::<_, i64>(2)? != 0,
                        })
                    },
                )
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    other => Err(other),
                })
            })
            .map_err(netcore_api::ApiError::from)
    }
}

impl FromRef<AppState> for Arc<CentralConfig> {
    fn from_ref(state: &AppState) -> Self {
        state.cfg.clone()
    }
}

impl AppState {
    pub fn audit(
        &self,
        user: Option<&netcore_api::AuthUser>,
        business_id: Option<&str>,
        action: &str,
        target: Option<&str>,
        detail: Option<&str>,
        ip: Option<&str>,
    ) {
        let id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let (actor_id, actor_name, role) = match user {
            Some(u) => (
                Some(u.user_id.clone()),
                u.username.clone(),
                netcore_api::auth::role_to_str(u.role).to_string(),
            ),
            None => (None, "system".to_string(), "system".to_string()),
        };
        let res = self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO audit_log (id, business_id, actor_id, actor_name, role, action, target, detail, ip, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                rusqlite::params![id, business_id, actor_id, actor_name, role, action, target, detail, ip, now],
            )
        });
        if let Err(e) = res {
            tracing::error!(error = %e, "failed to write central audit log");
        }
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// Audit on the active backend. Postgres mode writes to Postgres; a
    /// failure is logged and never fails the request. SQLite mode keeps the
    /// original synchronous path.
    pub async fn audit_pg(
        &self,
        user: Option<&netcore_api::AuthUser>,
        business_id: Option<&str>,
        action: &str,
        target: Option<&str>,
        detail: Option<&str>,
        ip: Option<&str>,
    ) {
        let Some(pg) = &self.pg else {
            self.audit(user, business_id, action, target, detail, ip);
            return;
        };
        let id = uuid::Uuid::new_v4().to_string();
        let (actor_id, actor_name, role) = match user {
            Some(u) => (
                Some(u.user_id.clone()),
                u.username.clone(),
                netcore_api::auth::role_to_str(u.role).to_string(),
            ),
            None => (None, "system".to_string(), "system".to_string()),
        };
        if let Err(e) = pg
            .insert_audit(
                &id,
                business_id,
                actor_id.as_deref(),
                &actor_name,
                &role,
                action,
                target,
                detail,
                ip,
            )
            .await
        {
            tracing::error!(error = %e, "failed to write central audit log");
        }
    }

    pub fn require(
        &self,
        user: &netcore_api::AuthUser,
        permission: Permission,
    ) -> Result<(), CentralError> {
        user.require(permission).map_err(CentralError::Api)
    }

    /// The tenant filter for a request. `None` means the caller may see every
    /// business; `Some(id)` means exactly one. This is the single place the
    /// decision is made, and every query takes its value from here.
    pub fn scope(&self, user: &netcore_api::AuthUser) -> Result<Option<String>, CentralError> {
        use netcore_core::rbac::Scope;
        match user.role.scope() {
            Scope::Platform => {
                if user.tenant_id != "platform" {
                    return Err(CentralError::Api(netcore_api::ApiError::forbidden(
                        "platform session is not scoped to the platform",
                    )));
                }
                Ok(None)
            }
            _ => {
                if user.tenant_id == "platform" {
                    return Err(CentralError::Api(netcore_api::ApiError::forbidden(
                        "business account has no business scope",
                    )));
                }
                Ok(Some(user.tenant_id.clone()))
            }
        }
    }

    /// Platform routes on the PostgreSQL backend are served to platform staff
    /// until the tenant-scoped app pool lands. A business session gets an
    /// explicit 501 instead of rows read through a BYPASSRLS connection.
    pub fn require_platform_scope(&self, user: &netcore_api::AuthUser) -> Result<(), CentralError> {
        if self.scope(user)?.is_none() {
            Ok(())
        } else {
            Err(CentralError::Api(netcore_api::ApiError::new(
                axum::http::StatusCode::NOT_IMPLEMENTED,
                "business_scope_not_ported",
                "business-scoped platform routes are not served on the PostgreSQL backend yet",
            )))
        }
    }

    /// Assert that `business_id` is reachable by this caller.
    pub fn assert_in_scope(
        &self,
        user: &netcore_api::AuthUser,
        business_id: &str,
    ) -> Result<(), CentralError> {
        match self.scope(user)? {
            None => Ok(()),
            Some(id) if id == business_id => Ok(()),
            Some(_) => Err(CentralError::Api(netcore_api::ApiError::not_found(
                "business not found",
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use netcore_core::rbac::Role;

    fn state() -> AppState {
        let db = Db::in_memory().expect("in-memory central db");
        db.migrate_with(crate::CENTRAL_SCHEMA)
            .expect("central schema applies");
        AppState {
            db,
            pg: None,
            issuer: TokenIssuer::new(vec![7u8; 32], 3600),
            cfg: Arc::new(CentralConfig {
                bind: "127.0.0.1:0".into(),
                db_path: std::path::PathBuf::from(":memory:"),
                data_dir: std::path::PathBuf::from("."),
                token_secret: vec![7u8; 32],
                token_ttl_secs: 3600,
                dev_mode: true,
                version: "test".into(),
                database_url: None,
                migrate: false,
            }),
            limiter: Arc::new(LoginLimiter::default_policy()),
            started: Instant::now(),
            signing_key: Arc::new(RwLock::new(None)),
        }
    }

    fn user(role: Role, tenant: &str) -> netcore_api::AuthUser {
        netcore_api::AuthUser {
            user_id: "u-1".into(),
            username: "tester".into(),
            role,
            tenant_id: tenant.into(),
            session_id: "s-1".into(),
        }
    }

    #[test]
    fn platform_staff_see_every_business() {
        let s = state();
        assert_eq!(
            s.scope(&user(Role::PlatformOwner, "platform")).unwrap(),
            None
        );
        assert_eq!(
            s.scope(&user(Role::PlatformSupport, "platform")).unwrap(),
            None
        );
    }

    #[test]
    fn business_staff_are_pinned_to_their_business() {
        let s = state();
        let u = user(Role::BusinessOwner, "biz-1");
        assert_eq!(s.scope(&u).unwrap(), Some("biz-1".into()));
        assert!(s.assert_in_scope(&u, "biz-1").is_ok());
        // Another business is reported as absent, not forbidden: the caller
        // learns nothing about whether it exists.
        let err = s.assert_in_scope(&u, "biz-2").unwrap_err();
        assert!(matches!(err, CentralError::Api(e) if e.status == 404));
    }

    #[test]
    fn mismatched_tenant_claims_are_rejected() {
        let s = state();
        assert!(s.scope(&user(Role::PlatformOwner, "biz-1")).is_err());
        assert!(s.scope(&user(Role::BusinessOwner, "platform")).is_err());
    }

    #[test]
    fn database_roles_cannot_elevate_by_asking() {
        let s = state();
        let tech = user(Role::NetworkTechnician, "biz-1");
        assert!(s.require(&tech, Permission::ManageBusinesses).is_err());
        assert!(s.require(&tech, Permission::ViewNetwork).is_ok());
    }
}
