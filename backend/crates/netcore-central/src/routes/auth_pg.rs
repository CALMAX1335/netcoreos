//! Authentication and user management on the PostgreSQL backend.
//!
//! These mirror the SQLite handlers in `auth.rs`. The duplication is the
//! transitional cost of the port: once platform, billing and licensing routes
//! move (phases 3-4), the SQLite branch is deleted and this becomes the only
//! implementation.

use axum::http::HeaderMap;
use axum::Json;
use chrono::Utc;
use netcore_api::auth::{
    authenticate, hash_password, hash_token, role_from_str, role_to_str,
    validate_password_strength, verify_password, AuthUser,
};
use netcore_api::ApiError;
use serde_json::{json, Value};

use super::auth::{client_ip, LoginRequest, NewUserRequest, PasswordRequest, PatchUserRequest};
use crate::state::AppState;
use crate::CentralError;

pub async fn login(
    state: AppState,
    headers: HeaderMap,
    req: LoginRequest,
) -> Result<Json<Value>, CentralError> {
    let pg = state.pg.as_ref().expect("postgres backend").clone();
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

pub async fn logout(state: AppState, user: AuthUser) -> Result<Json<Value>, CentralError> {
    let pg = state.pg.as_ref().expect("postgres backend");
    pg.revoke_session(&user.session_id).await?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn me(state: AppState, user: AuthUser) -> Result<Json<Value>, CentralError> {
    let business = if user.tenant_id == "platform" {
        Value::Null
    } else {
        let pg = state.pg.as_ref().expect("postgres backend");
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
    state: AppState,
    headers: HeaderMap,
    req: PasswordRequest,
) -> Result<Json<Value>, CentralError> {
    let user = authenticate(&headers, &state, Utc::now())
        .await
        .map_err(CentralError::Api)?;
    let Some(current) = state
        .pg
        .as_ref()
        .expect("postgres backend")
        .password_hash(&user.user_id)
        .await?
    else {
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
        .as_ref()
        .expect("postgres backend")
        .change_password(&user.user_id, &new_hash, &user.session_id)
        .await?;
    state
        .audit_pg(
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

pub async fn list_users(state: AppState, user: AuthUser) -> Result<Json<Value>, CentralError> {
    state.require(&user, netcore_core::rbac::Permission::ManageUsers)?;
    let scope = state.scope(&user)?;
    let rows = state
        .pg
        .as_ref()
        .expect("postgres backend")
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
    state: AppState,
    user: AuthUser,
    req: NewUserRequest,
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
        .as_ref()
        .expect("postgres backend")
        .insert_user(
            &id,
            business_id.as_deref(),
            &username,
            &hash,
            role_to_str(role),
        )
        .await?;
    state
        .audit_pg(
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
    state: AppState,
    actor: AuthUser,
    id: String,
    req: PatchUserRequest,
) -> Result<Json<Value>, CentralError> {
    state.require(&actor, netcore_core::rbac::Permission::ManageUsers)?;
    let scope = state.scope(&actor)?;

    let Some((target_business, target_role, target_active)) = state
        .pg
        .as_ref()
        .expect("postgres backend")
        .user_scope(&id, scope.as_deref())
        .await?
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
            let owners = state
                .pg
                .as_ref()
                .expect("postgres backend")
                .count_active_owners()
                .await?;
            if owners <= 1 && target_active {
                return Err(CentralError::Api(ApiError::conflict(
                    "the last active platform owner cannot be deactivated",
                )));
            }
        }
        let pg = state.pg.as_ref().expect("postgres backend");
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
            .as_ref()
            .expect("postgres backend")
            .set_user_role(&id, role_to_str(role), target_business.as_deref())
            .await?;
    }

    if let Some(password) = req.password {
        validate_password_strength(&password).map_err(CentralError::Api)?;
        let hash = hash_password(&password).map_err(CentralError::Api)?;
        state
            .pg
            .as_ref()
            .expect("postgres backend")
            .reset_user_password(&id, &hash, target_business.as_deref())
            .await?;
    }

    state
        .audit_pg(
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
