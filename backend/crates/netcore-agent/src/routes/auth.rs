use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

use netcore_api::auth::{
    client_ip, hash_password, hash_token, role_from_str, role_to_str, verify_password, AuthUser,
};
use netcore_api::ApiError;

use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/password", post(change_password))
}

#[derive(Deserialize)]
pub struct LoginRequest {
    username: String,
    password: String,
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ip = client_ip(&headers, "local");
    if let Err(remaining) = state.limiter.check(&ip) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            format!("too many failed attempts; retry in {remaining}s"),
        ));
    }
    if req.username.trim().is_empty() || req.password.is_empty() {
        return Err(ApiError::validation("username and password are required"));
    }

    let row: Option<(String, String, String, i64)> = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT id, password_hash, role, active FROM users WHERE username = ?1",
                [req.username.trim()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
        })
        .map_err(ApiError::from)?;

    let Some((id, stored_hash, role_str, active)) = row else {
        state.limiter.failure(&ip);
        state.audit(
            None,
            "auth.login_failed",
            Some(&req.username),
            Some(&ip),
            Some(&ip),
        );
        return Err(ApiError::unauthorized("invalid credentials"));
    };
    if active != 1 || !verify_password(&req.password, &stored_hash) {
        state.limiter.failure(&ip);
        state.audit(
            None,
            "auth.login_failed",
            Some(&req.username),
            Some(&ip),
            Some(&ip),
        );
        return Err(ApiError::unauthorized("invalid credentials"));
    }
    let role = role_from_str(&role_str).ok_or_else(|| ApiError::internal("stored role invalid"))?;

    state.limiter.success(&ip);
    let now = Utc::now();
    let (token, claims) = state
        .issuer
        .issue(&id, &req.username, role, &state.tenant, now);

    let token_hash = hash_token(&token);
    let session_id = claims.sid.clone();
    let expires = claims.exp;
    let created = now.to_rfc3339();
    let ip_for_row = ip.clone();
    state
        .db
        .with_conn(|c| {
            c.execute(
                "INSERT INTO sessions (id, user_id, token_hash, expires_at, revoked, created_at, ip)
                 VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)",
                rusqlite::params![session_id, id, token_hash, expires, created, ip_for_row],
            )
        })
        .map_err(ApiError::from)?;
    state
        .db
        .with_conn(|c| {
            c.execute(
                "UPDATE users SET last_login_at = ?1 WHERE id = ?2",
                rusqlite::params![created, id],
            )
        })
        .map_err(ApiError::from)?;

    let user = AuthUser {
        user_id: id,
        username: req.username,
        role,
        tenant_id: state.tenant.clone(),
        session_id: claims.sid,
    };
    state.audit(Some(&user), "auth.login", None, None, Some(&ip));

    Ok(Json(json!({
        "token": token,
        "expires_at": expires,
        "user": {
            "id": user.user_id,
            "username": user.username,
            "role": role_to_str(role),
        }
    })))
}

async fn logout(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .db
        .with_conn(|c| {
            c.execute(
                "UPDATE sessions SET revoked = 1 WHERE id = ?1",
                [&user.session_id],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(Some(&user), "auth.logout", None, None, None);
    Ok(Json(json!({"ok": true})))
}

async fn me(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ent = state
        .license
        .read()
        .map_err(|_| ApiError::internal("license lock"))?
        .clone();
    Ok(Json(json!({
        "user": {
            "id": user.user_id,
            "username": user.username,
            "role": role_to_str(user.role),
        },
        "tenant": state.tenant,
        "edition": ent.edition,
        "features": ent.features,
        "commercial_valid": ent.commercial_valid,
        "in_grace": ent.in_grace,
        "license_id": ent.license_id,
        "expires_at": ent.expires_at,
        "system": state.system.kind(),
        "version": state.cfg.version,
    })))
}

#[derive(Deserialize)]
pub struct ChangePassword {
    current_password: String,
    new_password: String,
}

async fn change_password(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<ChangePassword>,
) -> Result<Json<serde_json::Value>, ApiError> {
    netcore_api::auth::validate_password_strength(&req.new_password)?;
    let stored: String = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT password_hash FROM users WHERE id = ?1",
                [&user.user_id],
                |r| r.get(0),
            )
        })
        .map_err(|_| ApiError::unauthorized("user not found"))?;
    if !verify_password(&req.current_password, &stored) {
        state.audit(Some(&user), "auth.password_change_failed", None, None, None);
        return Err(ApiError::unauthorized("current password is incorrect"));
    }
    if req.current_password == req.new_password {
        return Err(ApiError::validation("new password must differ"));
    }
    let hash = hash_password(&req.new_password)?;
    state
        .db
        .with_conn(|c| {
            c.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                rusqlite::params![hash, user.user_id],
            )?;
            c.execute(
                "UPDATE sessions SET revoked = 1 WHERE user_id = ?1 AND id <> ?2",
                rusqlite::params![user.user_id, user.session_id],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(Some(&user), "auth.password_change", None, None, None);
    Ok(Json(json!({"ok": true, "other_sessions_revoked": true})))
}
