use std::sync::{Arc, RwLock};
use std::time::Instant;

use axum::extract::FromRef;
use netcore_api::auth::{AuthStore, LoginLimiter, SessionRecord, TokenIssuer, UserRecord};
use netcore_core::rbac::Permission;

use crate::pg::PgDb;
use crate::{CentralConfig, CentralError};

#[derive(Clone)]
pub struct AppState {
    /// Platform connection (`BYPASSRLS`) and tenant connection
    /// (`netcore_app`, under row-level security).
    pub pg: PgDb,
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
        let row = self
            .pg
            .session_by_token_hash(token_hash)
            .await
            .map_err(CentralError::into_api)?;
        Ok(row.map(|(id, user_id, expires_at, revoked)| SessionRecord {
            id,
            user_id,
            expires_at,
            revoked,
        }))
    }

    async fn user_by_id(&self, user_id: &str) -> Result<Option<UserRecord>, netcore_api::ApiError> {
        let row = self
            .pg
            .user_by_id(user_id)
            .await
            .map_err(CentralError::into_api)?;
        Ok(row.map(|(username, role, active)| UserRecord {
            username,
            role,
            active,
        }))
    }
}

impl FromRef<AppState> for Arc<CentralConfig> {
    fn from_ref(state: &AppState) -> Self {
        state.cfg.clone()
    }
}

impl AppState {
    /// Audit write on the control-plane connection. A failure is logged and
    /// never fails the request. `audit_log` has no INSERT policy for the
    /// tenant role, so business actions carry their explicit tenant id here;
    /// reading the trail is tenant-scoped.
    pub async fn audit(
        &self,
        user: Option<&netcore_api::AuthUser>,
        business_id: Option<&str>,
        action: &str,
        target: Option<&str>,
        detail: Option<&str>,
        ip: Option<&str>,
    ) {
        let id = uuid::Uuid::new_v4().to_string();
        let (actor_id, actor_name, role) = match user {
            Some(u) => (
                Some(u.user_id.clone()),
                u.username.clone(),
                netcore_api::auth::role_to_str(u.role).to_string(),
            ),
            None => (None, "system".to_string(), "system".to_string()),
        };
        if let Err(e) = self
            .pg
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

    pub fn uptime_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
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
        tenant_scope(user)
    }

    /// Platform-only route guard. A business session gets 403 instead of ever
    /// running the statement on the BYPASSRLS connection. Routes that serve
    /// business data use the tenant connection instead of this guard.
    pub fn require_platform(&self, user: &netcore_api::AuthUser) -> Result<(), CentralError> {
        if self.scope(user)?.is_none() {
            Ok(())
        } else {
            Err(CentralError::Api(netcore_api::ApiError::forbidden(
                "only platform staff may perform this operation",
            )))
        }
    }

    /// Assert that `business_id` is reachable by this caller.
    pub fn assert_in_scope(
        &self,
        user: &netcore_api::AuthUser,
        business_id: &str,
    ) -> Result<(), CentralError> {
        business_in_scope(user, business_id)
    }
}

/// The scope decision, free of state so the unit tests exercise the same
/// function the handlers call.
pub fn tenant_scope(user: &netcore_api::AuthUser) -> Result<Option<String>, CentralError> {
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

/// Another business is reported as absent, not forbidden: the caller learns
/// nothing about whether it exists.
pub fn business_in_scope(
    user: &netcore_api::AuthUser,
    business_id: &str,
) -> Result<(), CentralError> {
    match tenant_scope(user)? {
        None => Ok(()),
        Some(id) if id == business_id => Ok(()),
        Some(_) => Err(CentralError::Api(netcore_api::ApiError::not_found(
            "business not found",
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use netcore_core::rbac::Role;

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
        assert_eq!(
            tenant_scope(&user(Role::PlatformOwner, "platform")).unwrap(),
            None
        );
        assert_eq!(
            tenant_scope(&user(Role::PlatformSupport, "platform")).unwrap(),
            None
        );
    }

    #[test]
    fn business_staff_are_pinned_to_their_business() {
        let u = user(Role::BusinessOwner, "biz-1");
        assert_eq!(tenant_scope(&u).unwrap(), Some("biz-1".into()));
        assert!(business_in_scope(&u, "biz-1").is_ok());
        // Another business is reported as absent, not forbidden: the caller
        // learns nothing about whether it exists.
        let err = business_in_scope(&u, "biz-2").unwrap_err();
        assert!(matches!(err, CentralError::Api(e) if e.status == 404));
    }

    #[test]
    fn mismatched_tenant_claims_are_rejected() {
        assert!(tenant_scope(&user(Role::PlatformOwner, "biz-1")).is_err());
        assert!(tenant_scope(&user(Role::BusinessOwner, "platform")).is_err());
    }

    #[test]
    fn database_roles_cannot_elevate_by_asking() {
        let tech = user(Role::NetworkTechnician, "biz-1");
        assert!(tech.require(Permission::ManageBusinesses).is_err());
        assert!(tech.require(Permission::ViewNetwork).is_ok());
    }
}
