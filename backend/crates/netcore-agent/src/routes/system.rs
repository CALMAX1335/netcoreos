use axum::extract::{Path as AxumPath, Query, State};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use base64::Engine;
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

use netcore_api::auth::{hash_password, role_from_str, role_to_str, AuthUser};
use netcore_api::ApiError;
use netcore_core::rbac::Permission;

use crate::backup;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/system/info", get(info))
        .route("/system/status", get(status))
        .route("/system/license", get(license))
        .route("/system/logs", get(logs))
        .route("/system/settings", get(settings_list).put(settings_put))
        .route("/system/audit", get(audit_list))
        .route("/users", get(users_list).post(users_create))
        .route("/users/:id", patch(users_update).delete(users_delete))
        .route("/updates", get(update_history))
        .route("/updates/check", post(update_check))
        .route("/backup/export", post(backup_export))
        .route("/backup/restore", post(backup_restore))
}

async fn info(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewMonitoring)?;
    let info = state.system.info().await.map_err(|e| e.to_api())?;
    Ok(Json(json!({
        "system": info,
        "adapter": state.system.kind(),
        "version": state.cfg.version,
        "api_uptime_secs": state.uptime_secs(),
    })))
}

async fn status(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewMonitoring)?;
    let info = state.system.info().await.map_err(|e| e.to_api())?;
    let ent = state
        .license
        .read()
        .map_err(|_| ApiError::internal("license lock"))?
        .clone();

    let counts = state
        .db
        .with_conn(|c| {
            let customers: i64 = c.query_row("SELECT COUNT(*) FROM customers", [], |r| r.get(0))?;
            let active_subs: i64 = c.query_row(
                "SELECT COUNT(*) FROM subscriptions WHERE state IN ('active','grace')",
                [],
                |r| r.get(0),
            )?;
            let hotspot_open: i64 = c.query_row(
                "SELECT COUNT(*) FROM hotspot_sessions WHERE ended_at IS NULL",
                [],
                |r| r.get(0),
            )?;
            let pppoe_open: i64 = c.query_row(
                "SELECT COUNT(*) FROM pppoe_sessions WHERE ended_at IS NULL",
                [],
                |r| r.get(0),
            )?;
            let outstanding: i64 = c.query_row(
                "SELECT COALESCE((
                    SELECT SUM(l.quantity * l.unit_price_cents)
                    FROM invoice_lines l JOIN invoices i ON i.id = l.invoice_id
                    WHERE i.status IN ('issued','partially_paid','overdue')
                 ),0) - COALESCE((
                    SELECT SUM(amount_paid_cents) FROM invoices
                    WHERE status IN ('issued','partially_paid','overdue')
                 ),0)",
                [],
                |r| r.get(0),
            )?;
            Ok((
                customers,
                active_subs,
                hotspot_open,
                pppoe_open,
                outstanding,
            ))
        })
        .map_err(ApiError::from)?;

    let today = Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map(|d| d.and_utc().to_rfc3339())
        .unwrap_or_default();
    let revenue_today: i64 = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT COALESCE(SUM(amount_cents),0) FROM payments
                 WHERE status = 'confirmed' AND paid_at >= ?1",
                [&today],
                |r| r.get(0),
            )
        })
        .map_err(ApiError::from)?;

    Ok(Json(json!({
        "system": info,
        "adapter": state.system.kind(),
        "version": state.cfg.version,
        "api_uptime_secs": state.uptime_secs(),
        "edition": ent.edition,
        "license": {
            "valid": ent.commercial_valid,
            "in_grace": ent.in_grace,
            "verified": state.license_verified,
            "id": ent.license_id,
            "expires_at": ent.expires_at,
        },
        "counts": {
            "customers": counts.0,
            "active_subscriptions": counts.1,
            "hotspot_sessions": counts.2,
            "pppoe_sessions": counts.3,
        },
        "revenue_today_cents": revenue_today,
        "outstanding_cents": counts.4,
    })))
}

async fn license(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewMonitoring)?;
    let ent = state
        .license
        .read()
        .map_err(|_| ApiError::internal("license lock"))?
        .clone();
    Ok(Json(json!({
        "edition": ent.edition,
        "license_id": ent.license_id,
        "business_id": ent.business_id,
        "features": ent.features,
        "routers_max": ent.routers_max,
        "admins_max": ent.admins_max,
        "expires_at": ent.expires_at,
        "commercial_valid": ent.commercial_valid,
        "in_grace": ent.in_grace,
        "signature_verified": state.license_verified,
        "core_features_always_on": true,
    })))
}

#[derive(Deserialize)]
struct LinesQuery {
    lines: Option<usize>,
}

async fn logs(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<LinesQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewAudit)?;
    let lines = state
        .system
        .logs(q.lines.unwrap_or(200).clamp(1, 1000))
        .await
        .map_err(|e| e.to_api())?;
    Ok(Json(
        json!({"lines": lines, "adapter": state.system.kind()}),
    ))
}

async fn settings_list(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewMonitoring)?;
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare("SELECT key, value, updated_at FROM settings ORDER BY key")?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "key": r.get::<_, String>(0)?,
                        "value": r.get::<_, String>(1)?,
                        "updated_at": r.get::<_, String>(2)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"settings": items})))
}

#[derive(Deserialize)]
struct SettingPut {
    key: String,
    value: String,
}

async fn settings_put(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<SettingPut>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageSystemSettings)?;
    if body.key.trim().is_empty() || body.key.len() > 64 {
        return Err(ApiError::validation("invalid setting key"));
    }
    if body.value.len() > 4096 {
        return Err(ApiError::validation("setting value too long"));
    }
    let now = Utc::now().to_rfc3339();
    state
        .db
        .with_conn(|c| {
            c.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                rusqlite::params![body.key, body.value, now],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(
        Some(&user),
        "system.setting_update",
        Some(&body.key),
        None,
        None,
    );
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct AuditQuery {
    limit: Option<i64>,
}

async fn audit_list(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<AuditQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewAudit)?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, actor_name, role, action, target, detail, ip, created_at
                 FROM audit_log ORDER BY created_at DESC LIMIT ?1",
            )?;
            let rows = stmt
                .query_map([limit], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "actor": r.get::<_, String>(1)?,
                        "role": r.get::<_, String>(2)?,
                        "action": r.get::<_, String>(3)?,
                        "target": r.get::<_, Option<String>>(4)?,
                        "detail": r.get::<_, Option<String>>(5)?,
                        "ip": r.get::<_, Option<String>>(6)?,
                        "created_at": r.get::<_, String>(7)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"entries": items})))
}

async fn users_list(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageUsers)?;
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, username, role, active, created_at, last_login_at FROM users ORDER BY username",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "username": r.get::<_, String>(1)?,
                        "role": r.get::<_, String>(2)?,
                        "active": r.get::<_, i64>(3)? == 1,
                        "created_at": r.get::<_, String>(4)?,
                        "last_login_at": r.get::<_, Option<String>>(5)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"users": items})))
}

#[derive(Deserialize)]
struct NewUser {
    username: String,
    password: String,
    role: String,
}

async fn users_create(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<NewUser>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageUsers)?;
    let role = role_from_str(&body.role).ok_or_else(|| ApiError::validation("unknown role"))?;
    if role.scope() == netcore_core::rbac::Scope::Platform {
        return Err(ApiError::forbidden(
            "platform roles cannot be created on a router",
        ));
    }
    let username = body.username.trim().to_string();
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        || username.len() < 3
        || username.len() > 32
    {
        return Err(ApiError::validation(
            "username must be 3-32 safe characters",
        ));
    }
    let hash = hash_password(&body.password)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let res = state.db.with_conn(|c| {
        c.execute(
            "INSERT INTO users (id, username, password_hash, role, active, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)",
            rusqlite::params![id, username, hash, role_to_str(role), now],
        )
    });
    match res {
        Ok(_) => {}
        Err(netcore_api::db::DbError::Sqlite(rusqlite::Error::SqliteFailure(e, _)))
            if e.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            return Err(ApiError::conflict("username already exists"))
        }
        Err(e) => return Err(ApiError::internal(e.to_string())),
    }
    state.audit(
        Some(&user),
        "users.create",
        Some(&username),
        Some(role_to_str(role)),
        None,
    );
    Ok(Json(
        json!({"id": id, "username": username, "role": role_to_str(role)}),
    ))
}

#[derive(Deserialize)]
struct UserPatch {
    role: Option<String>,
    active: Option<bool>,
    password: Option<String>,
}

async fn users_update(
    State(state): State<AppState>,
    user: AuthUser,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<UserPatch>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageUsers)?;
    if id == user.user_id && body.active == Some(false) {
        return Err(ApiError::validation(
            "you cannot deactivate your own account",
        ));
    }
    if let Some(role_str) = &body.role {
        let role = role_from_str(role_str).ok_or_else(|| ApiError::validation("unknown role"))?;
        if role.scope() == netcore_core::rbac::Scope::Platform {
            return Err(ApiError::forbidden("platform roles are not valid here"));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE users SET role = ?1 WHERE id = ?2",
                    rusqlite::params![role_to_str(role), id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(active) = body.active {
        if !active && count_owners(&state)? <= 1 && is_owner(&state, &id)? {
            return Err(ApiError::validation(
                "cannot deactivate the last active business owner",
            ));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE users SET active = ?1 WHERE id = ?2",
                    rusqlite::params![i64::from(active), id],
                )
            })
            .map_err(ApiError::from)?;
        if !active {
            state
                .db
                .with_conn(|c| {
                    c.execute("UPDATE sessions SET revoked = 1 WHERE user_id = ?1", [&id])
                })
                .map_err(ApiError::from)?;
        }
    }
    if let Some(pw) = body.password {
        let hash = hash_password(&pw)?;
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                    rusqlite::params![hash, id],
                )?;
                c.execute("UPDATE sessions SET revoked = 1 WHERE user_id = ?1", [&id])
            })
            .map_err(ApiError::from)?;
    }
    state.audit(Some(&user), "users.update", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

async fn users_delete(
    State(state): State<AppState>,
    user: AuthUser,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageUsers)?;
    if id == user.user_id {
        return Err(ApiError::validation("you cannot delete your own account"));
    }
    if count_owners(&state)? <= 1 && is_owner(&state, &id)? {
        return Err(ApiError::validation(
            "cannot remove the last active business owner",
        ));
    }
    state
        .db
        .with_conn(|c| {
            c.execute("UPDATE users SET active = 0 WHERE id = ?1", [&id])?;
            c.execute("UPDATE sessions SET revoked = 1 WHERE user_id = ?1", [&id])
        })
        .map_err(ApiError::from)?;
    state.audit(Some(&user), "users.deactivate", Some(&id), None, None);
    Ok(Json(json!({"ok": true, "deactivated": true})))
}

fn count_owners(state: &AppState) -> Result<i64, ApiError> {
    state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM users WHERE role IN ('business_owner') AND active = 1",
                [],
                |r| r.get(0),
            )
        })
        .map_err(ApiError::from)
}

fn is_owner(state: &AppState, id: &str) -> Result<bool, ApiError> {
    state
        .db
        .with_conn(|c| {
            c.query_row("SELECT role FROM users WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .map(|r| r == "business_owner")
        })
        .map_err(ApiError::from)
}

async fn update_history(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageUpdates)?;
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, version, channel, status, detail, created_at
                 FROM update_history ORDER BY created_at DESC LIMIT 50",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "version": r.get::<_, String>(1)?,
                        "channel": r.get::<_, String>(2)?,
                        "status": r.get::<_, String>(3)?,
                        "detail": r.get::<_, Option<String>>(4)?,
                        "created_at": r.get::<_, String>(5)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({
        "history": items,
        "current_version": state.cfg.version,
        "channel": "stable",
        "updates_configured": std::env::var("NETCORE_UPDATE_URL").is_ok(),
    })))
}

async fn update_check(user: AuthUser) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageUpdates)?;
    match std::env::var("NETCORE_UPDATE_URL") {
        Ok(url) if !url.trim().is_empty() => {
            // Signed manifest fetch is implemented in router-services/updates.
            // Until that service is deployed, this endpoint must not pretend
            // to have checked. It reports the configured channel honestly.
            Err(ApiError::new(
                axum::http::StatusCode::NOT_IMPLEMENTED,
                "update_client_not_deployed",
                "update channel is configured but the signed manifest client is not installed on this image",
            ))
        }
        _ => Err(ApiError::service_unavailable(
            "no update channel is configured for this router",
        )),
    }
}

use netcore_core::rbac::Permission as Perm;

#[derive(Deserialize)]
struct ExportRequest {
    passphrase: String,
    #[serde(default = "default_true")]
    include_secrets: bool,
}

fn default_true() -> bool {
    true
}

async fn backup_export(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<ExportRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Perm::ManageBackups)?;
    if req.passphrase.len() < 12 || req.passphrase.len() > 256 {
        return Err(ApiError::validation("passphrase must be 12-256 characters"));
    }
    let mut backup = state
        .db
        .with_conn_t(backup::export_json)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    if !req.include_secrets {
        backup::redact(&mut backup);
    }
    let json_bytes = serde_json::to_vec(&backup).map_err(|e| ApiError::internal(e.to_string()))?;
    let blob = backup::encrypt(&json_bytes, &req.passphrase)
        .map_err(|e| ApiError::validation(e.to_string()))?;
    let filename = format!("netcore-backup-{}.ncbk", Utc::now().format("%Y%m%d-%H%M%S"));
    state.audit(
        Some(&user),
        "backup.export",
        Some(&filename),
        if req.include_secrets {
            Some("encrypted, includes secrets")
        } else {
            Some("encrypted, redacted")
        },
        None,
    );
    Ok(Json(json!({
        "filename": filename,
        "format": "NCBK1",
        "encrypted": true,
        "includes_secrets": req.include_secrets,
        "size_bytes": blob.len(),
        "blob": base64::engine::general_purpose::STANDARD.encode(blob),
    })))
}

#[derive(Deserialize)]
struct RestoreRequest {
    passphrase: String,
    blob: String,
    confirm: String,
}

async fn backup_restore(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<RestoreRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Perm::ManageBackups)?;
    if req.confirm != "RESTORE" {
        return Err(ApiError::validation(
            "confirm must be the exact string RESTORE",
        ));
    }
    let blob = base64::engine::general_purpose::STANDARD
        .decode(req.blob.trim())
        .map_err(|_| ApiError::validation("blob is not valid base64"))?;
    let plain =
        backup::decrypt(&blob, &req.passphrase).map_err(|e| ApiError::validation(e.to_string()))?;
    let parsed: backup::Backup = serde_json::from_slice(&plain)
        .map_err(|_| ApiError::validation("backup payload is not valid JSON"))?;
    state
        .db
        .with_conn_t(|c| backup::restore(c, &parsed))
        .map_err(|e| ApiError::validation(e.to_string()))?;
    state.audit(
        Some(&user),
        "backup.restore",
        None,
        Some("database replaced from encrypted backup"),
        None,
    );
    Ok(Json(json!({
        "ok": true,
        "restored_at": Utc::now().to_rfc3339(),
        "warning": "sessions restored from the archive may be invalid; sign in again"
    })))
}
