use std::sync::{Arc, RwLock};
use std::time::Instant;

use axum::extract::FromRef;
use chrono::Utc;
use netcore_api::auth::{AuthStore, LoginLimiter, TokenIssuer};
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

impl AuthStore for AppState {
    fn db(&self) -> &Db {
        &self.db
    }
    fn issuer(&self) -> &TokenIssuer {
        &self.issuer
    }
    fn tenant(&self) -> &str {
        &self.tenant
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
        let ent = self.license.read().map_err(|_| ApiError::internal("license lock"))?;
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
        self.license
            .read()
            .map(|l| l.has(feature))
            .unwrap_or(false)
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }
}
