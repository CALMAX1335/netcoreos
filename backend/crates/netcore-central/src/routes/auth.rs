//! Session handling for NetCore Central.
//!
//! Central holds two kinds of account: platform staff (no `business_id`) and
//! business accounts (scoped to exactly one business). The token carries the
//! tenant, and every business-scoped route re-checks it against the database.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use netcore_api::auth::{
    authenticate, bearer_token, hash_password, hash_token, role_from_str, role_to_str,
    validate_password_strength, verify_password, AuthUser,
};
use netcore_api::ApiError;
use serde::Deserialize;
use serde_json::{json, Value};

use super::auth_pg;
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

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return auth_pg::login(state, headers, req).await;
    }
    let ip = client_ip(&headers);
    if let Err(wait) = state.limiter.check(&ip) {
        return Err(CentralError::Api(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            format!("too many failed sign-ins; try again in {wait} seconds"),
        )));
    }

    let username = req.username.trim().to_string();
    let row: Option<(String, Option<String>, String, String, i64)> = state.db.with_conn(|c| {
        c.query_row(
            "SELECT id, business_id, password_hash, role, active FROM users WHERE username = ?1",
            [&username],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
    })?;

    let Some((user_id, business_id, password_hash, role_str, active)) = row else {
        state.limiter.failure(&ip);
        return Err(CentralError::Api(ApiError::unauthorized(
            "invalid username or password",
        )));
    };
    if active != 1 || !verify_password(&req.password, &password_hash) {
        state.limiter.failure(&ip);
        return Err(CentralError::Api(ApiError::unauthorized(
            "invalid username or password",
        )));
    }
    let Some(role) = role_from_str(&role_str) else {
        return Err(CentralError::Api(ApiError::internal(
            "stored role is not recognised",
        )));
    };

    let tenant = business_id
        .clone()
        .unwrap_or_else(|| "platform".to_string());
    let now = Utc::now();
    let (token, claims) = state.issuer.issue(&user_id, &username, role, &tenant, now);

    let token_hash = hash_token(&token);
    let session_id = claims.sid.clone();
    let created = now.to_rfc3339();
    let expires_at = claims.exp;
    state.db.with_conn(|c| {
        c.execute(
            "INSERT INTO sessions (id, user_id, token_hash, expires_at, revoked, created_at, ip)
             VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)",
            rusqlite::params![session_id, user_id, token_hash, expires_at, created, ip],
        )
    })?;
    state.db.with_conn(|c| {
        c.execute(
            "UPDATE users SET last_login_at = ?1 WHERE id = ?2",
            rusqlite::params![created, user_id],
        )
    })?;
    state.limiter.success(&ip);

    Ok(Json(json!({
        "token": token,
        "expires_at": expires_at,
        "user": {
            "id": user_id,
            "username": username,
            "role": role_to_str(role),
            "business_id": business_id,
        }
    })))
}

pub async fn logout(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return auth_pg::logout(state, user).await;
    }
    state.db.with_conn(|c| {
        c.execute(
            "UPDATE sessions SET revoked = 1 WHERE id = ?1",
            [&user.session_id],
        )
    })?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn me(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return auth_pg::me(state, user).await;
    }
    let business = if user.tenant_id == "platform" {
        Value::Null
    } else {
        state
            .db
            .with_conn(|c| {
                c.query_row(
                    "SELECT id, name, status FROM businesses WHERE id = ?1",
                    [&user.tenant_id],
                    |r| {
                        Ok(json!({
                            "id": r.get::<_, String>(0)?,
                            "name": r.get::<_, String>(1)?,
                            "status": r.get::<_, String>(2)?,
                        }))
                    },
                )
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    other => Err(other),
                })
            })?
            .unwrap_or(Value::Null)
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

#[derive(Deserialize)]
pub(crate) struct PasswordRequest {
    pub(crate) current_password: String,
    pub(crate) new_password: String,
}

pub async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<PasswordRequest>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return auth_pg::change_password(state, headers, req).await;
    }
    let user = authenticate(&headers, &state, Utc::now())
        .await
        .map_err(CentralError::Api)?;
    let current: String = state.db.with_conn(|c| {
        c.query_row(
            "SELECT password_hash FROM users WHERE id = ?1",
            [&user.user_id],
            |r| r.get(0),
        )
    })?;
    if !verify_password(&req.current_password, &current) {
        return Err(CentralError::Api(ApiError::unauthorized(
            "current password is incorrect",
        )));
    }
    validate_password_strength(&req.new_password).map_err(CentralError::Api)?;
    let new_hash = hash_password(&req.new_password).map_err(CentralError::Api)?;
    state.db.with_conn(|c| {
        c.execute(
            "UPDATE users SET password_hash = ?1 WHERE id = ?2",
            rusqlite::params![new_hash, user.user_id],
        )?;
        c.execute(
            "UPDATE sessions SET revoked = 1 WHERE user_id = ?1 AND id <> ?2",
            rusqlite::params![user.user_id, user.session_id],
        )
    })?;
    state.audit(
        Some(&user),
        None,
        "auth.password_changed",
        Some(&user.user_id),
        None,
        None,
    );
    Ok(Json(json!({ "ok": true })))
}

pub async fn list_users(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return auth_pg::list_users(state, user).await;
    }
    state.require(&user, netcore_core::rbac::Permission::ManageUsers)?;
    let scope = state.scope(&user)?;
    let rows = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT id, username, role, active, business_id, created_at, last_login_at
             FROM users ORDER BY created_at",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "username": r.get::<_, String>(1)?,
                    "role": r.get::<_, String>(2)?,
                    "active": r.get::<_, i64>(3)? != 0,
                    "business_id": r.get::<_, Option<String>>(4)?,
                    "created_at": r.get::<_, String>(5)?,
                    "last_login_at": r.get::<_, Option<String>>(6)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;
    let rows: Vec<Value> = rows
        .into_iter()
        .filter(|u| match &scope {
            None => true,
            Some(id) => u["business_id"].as_str() == Some(id.as_str()),
        })
        .collect();
    Ok(Json(json!({ "users": rows })))
}

#[derive(Deserialize)]
pub(crate) struct NewUserRequest {
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) role: String,
    pub(crate) business_id: Option<String>,
}

pub async fn create_user(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<NewUserRequest>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return auth_pg::create_user(state, user, req).await;
    }
    state.require(&user, netcore_core::rbac::Permission::ManageUsers)?;
    let role = role_from_str(req.role.trim())
        .ok_or_else(|| CentralError::Api(ApiError::validation("unknown role")))?;

    // A business account can only create users for itself, and can never
    // create platform staff.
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
    let now = Utc::now().to_rfc3339();
    let username = req.username.trim().to_string();
    if username.len() < 3 {
        return Err(CentralError::Api(ApiError::validation(
            "username must be at least 3 characters",
        )));
    }

    state.db.with_conn(|c| {
        c.execute(
            "INSERT INTO users (id, business_id, username, password_hash, role, active, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)",
            rusqlite::params![id, business_id, username, hash, role_to_str(role), now],
        )
    })?;
    state.audit(
        Some(&user),
        business_id.as_deref(),
        "user.created",
        Some(&id),
        Some(&format!("role={}", role_to_str(role))),
        None,
    );
    Ok(Json(json!({
        "id": id,
        "username": username,
        "role": role_to_str(role),
        "business_id": business_id,
    })))
}

#[derive(Deserialize)]
pub(crate) struct PatchUserRequest {
    pub(crate) active: Option<bool>,
    pub(crate) role: Option<String>,
    pub(crate) password: Option<String>,
}

pub async fn patch_user(
    State(state): State<AppState>,
    actor: AuthUser,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(req): Json<PatchUserRequest>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return auth_pg::patch_user(state, actor, id, req).await;
    }
    state.require(&actor, netcore_core::rbac::Permission::ManageUsers)?;

    let target: Option<(Option<String>, String, i64)> = state.db.with_conn(|c| {
        c.query_row(
            "SELECT business_id, role, active FROM users WHERE id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
    })?;
    let Some((target_business, target_role, target_active)) = target else {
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
        // Never leave the platform without an active owner.
        if !active && role_from_str(&target_role) == Some(netcore_core::rbac::Role::PlatformOwner) {
            let owners: i64 = state.db.with_conn(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM users WHERE role = 'platform_owner' AND active = 1",
                    [],
                    |r| r.get(0),
                )
            })?;
            if owners <= 1 && target_active == 1 {
                return Err(CentralError::Api(ApiError::conflict(
                    "the last active platform owner cannot be deactivated",
                )));
            }
        }
        state.db.with_conn(|c| {
            c.execute(
                "UPDATE users SET active = ?1 WHERE id = ?2",
                rusqlite::params![i64::from(active), id],
            )
        })?;
        if !active {
            state.db.with_conn(|c| {
                c.execute("UPDATE sessions SET revoked = 1 WHERE user_id = ?1", [&id])
            })?;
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
        state.db.with_conn(|c| {
            c.execute(
                "UPDATE users SET role = ?1 WHERE id = ?2",
                rusqlite::params![role_to_str(role), id],
            )
        })?;
    }

    if let Some(password) = req.password {
        validate_password_strength(&password).map_err(CentralError::Api)?;
        let hash = hash_password(&password).map_err(CentralError::Api)?;
        state.db.with_conn(|c| {
            c.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                rusqlite::params![hash, id],
            )?;
            c.execute("UPDATE sessions SET revoked = 1 WHERE user_id = ?1", [&id])
        })?;
    }

    state.audit(
        Some(&actor),
        target_business.as_deref(),
        "user.updated",
        Some(&id),
        None,
        None,
    );
    Ok(Json(json!({ "ok": true })))
}

/// Re-exported so route modules share one header parser.
pub fn _bearer(headers: &HeaderMap) -> Option<String> {
    bearer_token(headers)
}
