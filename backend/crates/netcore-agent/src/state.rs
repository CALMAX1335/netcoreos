use std::sync::{Arc, RwLock};
use std::time::Instant;

use axum::extract::FromRef;
use chrono::Utc;
use netcore_api::auth::{AuthStore, LoginLimiter, SessionRecord, TokenIssuer, UserRecord};
use netcore_api::Db;
use netcore_core::license::{Entitlements, Feature};
use netcore_core::rbac::Permission;

use crate::system::SystemAdapter;
use netcore_api::{ApiError, Config};

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub issuer: TokenIssuer,
    pub cfg: Arc<Config>,
    pub system: Arc<dyn SystemAdapter>,
    pub limiter: Arc<LoginLimiter>,
    pub started: Instant,
    pub tenant: String,
    pub license: Arc<RwLock<Entitlements>>,
    pub license_verified: bool,
}

#[async_trait::async_trait]
impl AuthStore for AppState {
    fn issuer(&self) -> &TokenIssuer {
        &self.issuer
    }

    async fn session_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<SessionRecord>, ApiError> {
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
            .map_err(ApiError::from)
    }

    async fn user_by_id(&self, user_id: &str) -> Result<Option<UserRecord>, ApiError> {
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
            .map_err(ApiError::from)
    }
}

impl FromRef<AppState> for Arc<Config> {
    fn from_ref(state: &AppState) -> Self {
        state.cfg.clone()
    }
}

impl AppState {
    pub fn audit(
        &self,
        user: Option<&netcore_api::AuthUser>,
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
        let tenant = self.tenant.clone();
        let res = self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO audit_log (id, tenant_id, actor_id, actor_name, role, action, target, detail, ip, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                rusqlite::params![id, tenant, actor_id, actor_name, role, action, target, detail, ip, now],
            )
        });
        if let Err(e) = res {
            tracing::error!(error = %e, "failed to write audit log");
        }
    }

    pub fn require_permission(
        &self,
        user: &netcore_api::AuthUser,
        permission: Permission,
    ) -> Result<(), ApiError> {
        user.require(permission)
    }

    /// Commercial features are gated; core network features never are.
    pub fn require_feature(&self, feature: Feature) -> Result<(), ApiError> {
        let ent = self
            .license
            .read()
            .map_err(|_| ApiError::internal("license lock"))?;
        if ent.has(feature) {
            Ok(())
        } else {
            Err(ApiError::new(
                axum::http::StatusCode::FORBIDDEN,
                "feature_not_entitled",
                format!(
                    "feature '{}' requires a Professional or Enterprise licence",
                    feature.as_str()
                ),
            ))
        }
    }

    pub fn has_feature(&self, feature: Feature) -> bool {
        self.license.read().map(|l| l.has(feature)).unwrap_or(false)
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }
}
