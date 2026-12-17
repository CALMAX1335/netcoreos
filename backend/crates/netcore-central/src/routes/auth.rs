//! Session handling for NetCore Central.
//!
//! Central holds two kinds of account: platform staff (no `business_id`) and
//! business accounts (scoped to exactly one business). The token carries the
//! tenant, and every business-scoped route re-checks it against the database.
//!
//! Authentication — login, logout, session resolution and password change —
//! runs on the tenant connection as `netcore_app` through narrow
//! `SECURITY DEFINER` functions owned by `netcore_auth`: a session must be
//! resolved before its tenant is known, and an unscoped `netcore_app` sees
//! zero rows in `users` and `sessions`. The platform connection (`BYPASSRLS`)
//! serves platform staff operations only. User management runs on the tenant
//! connection under row-level security; platform staff manage any business
//! explicitly.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use netcore_api::auth::{
    authenticate, hash_password, hash_token, role_from_str, role_to_str,
    validate_password_strength, verify_password, AuthUser,
};
use netcore_api::ApiError;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::state::AppState;
use crate::CentralError;
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/password", post(change_password))
        .route("/users", get(list_users).post(create_user))
        .route("/users/:id", axum::routing::patch(patch_user))
}

#[derive(Deserialize)]
pub(crate) struct LoginRequest {
    pub(crate) username: String,
    pub(crate) password: String,
}

/// Proxy-aware client address for the login limiter. `X-Forwarded-For` is
/// only meaningful behind a proxy that overwrites it; the first hop is used
/// and the value is never trusted for authorisation, only for throttling.
pub(crate) fn client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "direct".to_string())
}

#[derive(Deserialize)]
pub(crate) struct PasswordRequest {
    pub(crate) current_password: String,
    pub(crate) new_password: String,
}

#[derive(Deserialize)]
pub(crate) struct NewUserRequest {
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) role: String,
    pub(crate) business_id: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PatchUserRequest {
    pub(crate) active: Option<bool>,
    pub(crate) role: Option<String>,
    pub(crate) password: Option<String>,
}

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Result<Json<Value>, CentralError> {
    let pg = state.pg.clone();
    let ip = client_ip(&headers);
    if let Err(wait) = state.limiter.check(&ip) {
        return Err(CentralError::Api(ApiError::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            format!("too many failed sign-ins; try again in {wait} seconds"),
        )));
    }

    let username = req.username.trim().to_string();
    let Some(row) = pg.login_user(&username).await? else {
        state.limiter.failure(&ip);
        return Err(CentralError::Api(ApiError::unauthorized(
            "invalid username or password",
        )));
    };
    if !row.active || !verify_password(&req.password, &row.password_hash) {
        state.limiter.failure(&ip);
        return Err(CentralError::Api(ApiError::unauthorized(
            "invalid username or password",
        )));
    }
    let Some(role) = role_from_str(&row.role) else {
        return Err(CentralError::Api(ApiError::internal(
            "stored role is not recognised",
        )));
    };

    let tenant = row
        .business_id
        .clone()
        .unwrap_or_else(|| "platform".to_string());
    let now = Utc::now();
    let (token, claims) = state.issuer.issue(&row.id, &username, role, &tenant, now);
    let token_hash = hash_token(&token);
    pg.insert_session(
        &claims.sid,
        row.business_id.as_deref(),
        &row.id,
        &token_hash,
        claims.exp,
        &ip,
    )
    .await?;
    pg.touch_login(&row.id).await?;
    state.limiter.success(&ip);

    Ok(Json(json!({
        "token": token,
        "expires_at": claims.exp,
        "user": {
            "id": row.id,
            "username": username,
            "role": role_to_str(role),
            "business_id": row.business_id,
        }
    })))
}

pub async fn logout(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    let pg = &state.pg;
    pg.revoke_session(&user.session_id).await?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn me(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    let business = if user.tenant_id == "platform" {
        Value::Null
    } else {
        let pg = &state.pg;
        match pg.business_summary(&user.tenant_id).await? {
            Some((id, name, status)) => json!({
                "id": id,
                "name": name,
                "status": status,
            }),
            None => Value::Null,
        }
    };

    Ok(Json(json!({
        "user": {
            "id": user.user_id,
            "username": user.username,
            "role": role_to_str(user.role),
        },
        "scope": if user.tenant_id == "platform" { "platform" } else { "business" },
        "business": business,
        "version": state.cfg.version,
        "uptime_secs": state.uptime_secs(),
    })))
}

pub async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<PasswordRequest>,
) -> Result<Json<Value>, CentralError> {
    let user = authenticate(&headers, &state, Utc::now())
        .await
        .map_err(CentralError::Api)?;
    let Some(current) = state.pg.password_hash(&user.user_id).await? else {
        return Err(CentralError::Api(ApiError::internal(
            "authenticated user has no row",
        )));
    };
    if !verify_password(&req.current_password, &current) {
        return Err(CentralError::Api(ApiError::unauthorized(
            "current password is incorrect",
        )));
    }
    validate_password_strength(&req.new_password).map_err(CentralError::Api)?;
    let new_hash = hash_password(&req.new_password).map_err(CentralError::Api)?;
    state
        .pg
        .change_password(&user.user_id, &new_hash, &user.session_id)
        .await?;
    state
        .audit(
            Some(&user),
            None,
            "auth.password_changed",
            Some(&user.user_id),
            None,
            None,
        )
        .await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn list_users(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, netcore_core::rbac::Permission::ManageUsers)?;
    let scope = state.scope(&user)?;
    let rows = state
        .pg
        .list_users(scope.as_deref())
        .await?
        .into_iter()
        .filter(|u| match &scope {
            None => true,
            Some(id) => u.business_id.as_deref() == Some(id.as_str()),
        })
        .map(|u| {
            json!({
                "id": u.id,
                "username": u.username,
                "role": u.role,
                "active": u.active,
                "business_id": u.business_id,
                "created_at": u.created_at,
                "last_login_at": u.last_login_at,
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "users": rows })))
}

pub async fn create_user(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<NewUserRequest>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, netcore_core::rbac::Permission::ManageUsers)?;
    let role = role_from_str(req.role.trim())
        .ok_or_else(|| CentralError::Api(ApiError::validation("unknown role")))?;

    let scope = state.scope(&user)?;
    let business_id = match (&scope, &user.role) {
        (_, netcore_core::rbac::Role::PlatformOwner)
        | (_, netcore_core::rbac::Role::PlatformSupport) => {
            if role.scope() == netcore_core::rbac::Scope::Platform
                && user.role != netcore_core::rbac::Role::PlatformOwner
            {
                return Err(CentralError::Api(ApiError::forbidden(
                    "only the platform owner may create platform staff",
                )));
            }
            req.business_id.clone()
        }
        (Some(id), _) => {
            if role.scope() == netcore_core::rbac::Scope::Platform {
                return Err(CentralError::Api(ApiError::forbidden(
                    "platform roles cannot be created from a business account",
                )));
            }
            Some(id.clone())
        }
        (None, _) => req.business_id.clone(),
    };

    if role.scope() != netcore_core::rbac::Scope::Platform && business_id.is_none() {
        return Err(CentralError::Api(ApiError::validation(
            "a business role needs a business_id",
        )));
    }

    validate_password_strength(&req.password).map_err(CentralError::Api)?;
    let hash = hash_password(&req.password).map_err(CentralError::Api)?;
    let id = uuid::Uuid::new_v4().to_string();
    let username = req.username.trim().to_string();
    if username.len() < 3 {
        return Err(CentralError::Api(ApiError::validation(
            "username must be at least 3 characters",
        )));
    }

    state
        .pg
        .insert_user(
            &id,
            business_id.as_deref(),
            &username,
            &hash,
            role_to_str(role),
        )
        .await?;
    state
        .audit(
            Some(&user),
            business_id.as_deref(),
            "user.created",
            Some(&id),
            Some(&format!("role={}", role_to_str(role))),
            None,
        )
        .await;
    Ok(Json(json!({
        "id": id,
        "username": username,
        "role": role_to_str(role),
        "business_id": business_id,
    })))
}

pub async fn patch_user(
    State(state): State<AppState>,
    actor: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<PatchUserRequest>,
) -> Result<Json<Value>, CentralError> {
    state.require(&actor, netcore_core::rbac::Permission::ManageUsers)?;
    let scope = state.scope(&actor)?;

    let Some((target_business, target_role, target_active)) =
        state.pg.user_scope(&id, scope.as_deref()).await?
    else {
        return Err(CentralError::Api(ApiError::not_found("user not found")));
    };
    if let Some(biz) = &target_business {
        state.assert_in_scope(&actor, biz)?;
    } else if actor.role != netcore_core::rbac::Role::PlatformOwner {
        return Err(CentralError::Api(ApiError::forbidden(
            "only the platform owner may modify platform staff",
        )));
    }
    if id == actor.user_id && req.active == Some(false) {
        return Err(CentralError::Api(ApiError::conflict(
            "you cannot deactivate your own account",
        )));
    }

    if let Some(active) = req.active {
        if !active && role_from_str(&target_role) == Some(netcore_core::rbac::Role::PlatformOwner) {
            let owners = state.pg.count_active_owners().await?;
            if owners <= 1 && target_active {
                return Err(CentralError::Api(ApiError::conflict(
                    "the last active platform owner cannot be deactivated",
                )));
            }
        }
        let pg = &state.pg;
        pg.set_user_active(&id, active, target_business.as_deref())
            .await?;
        if !active {
            pg.revoke_user_sessions(&id, target_business.as_deref())
                .await?;
        }
    }

    if let Some(role_str) = req.role {
        let role = role_from_str(role_str.trim())
            .ok_or_else(|| CentralError::Api(ApiError::validation("unknown role")))?;
        if actor.role != netcore_core::rbac::Role::PlatformOwner
            && role == netcore_core::rbac::Role::PlatformOwner
        {
            return Err(CentralError::Api(ApiError::forbidden(
                "only the platform owner may grant the owner role",
            )));
        }
        state
            .pg
            .set_user_role(&id, role_to_str(role), target_business.as_deref())
            .await?;
    }

    if let Some(password) = req.password {
        validate_password_strength(&password).map_err(CentralError::Api)?;
        let hash = hash_password(&password).map_err(CentralError::Api)?;
        state
            .pg
            .reset_user_password(&id, &hash, target_business.as_deref())
            .await?;
    }

    state
        .audit(
            Some(&actor),
            target_business.as_deref(),
            "user.updated",
            Some(&id),
            None,
            None,
        )
        .await;
    Ok(Json(json!({ "ok": true })))
}
