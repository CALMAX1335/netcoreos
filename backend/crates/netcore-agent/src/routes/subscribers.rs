use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use rand::Rng;
use serde::Deserialize;
use serde_json::json;

use netcore_api::auth::{client_ip, hash_password, verify_password, AuthUser};
use netcore_api::ApiError;
use netcore_core::license::Feature;
use netcore_core::rbac::Permission;

use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        // Hotspot management
        .route("/hotspot/users", get(hs_users).post(hs_user_create))
        .route(
            "/hotspot/users/:id",
            patch(hs_user_update).delete(hs_user_delete),
        )
        .route(
            "/hotspot/vouchers",
            get(vouchers_list).post(vouchers_generate),
        )
        .route("/hotspot/vouchers/print", get(vouchers_print))
        .route("/hotspot/sessions", get(hs_sessions))
        .route("/hotspot/sessions/:id", delete(hs_disconnect))
        // Public captive portal
        .route("/portal/branding", get(portal_branding))
        .route("/portal/login", post(portal_login))
        .route("/portal/voucher", post(portal_voucher))
        // PPPoE
        .route("/pppoe/users", get(pppoe_users).post(pppoe_create))
        .route("/pppoe/users/:id", patch(pppoe_update).delete(pppoe_delete))
        .route("/pppoe/sessions", get(pppoe_sessions))
        .route("/pppoe/sessions/:id", delete(pppoe_disconnect))
}

// ---------------------------------------------------------------------------
// Hotspot
// ---------------------------------------------------------------------------

async fn hs_users(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewSubscribers)?;
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT h.id, h.username, h.status, h.data_used_mb, h.expires_at,
                        p.name, p.down_kbps, p.up_kbps
                 FROM hotspot_users h JOIN internet_packages p ON p.id = h.package_id
                 ORDER BY h.created_at DESC",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "username": r.get::<_, String>(1)?,
                        "status": r.get::<_, String>(2)?,
                        "data_used_mb": r.get::<_, i64>(3)?,
                        "expires_at": r.get::<_, Option<String>>(4)?,
                        "package": r.get::<_, String>(5)?,
                        "down_kbps": r.get::<_, i64>(6)?,
                        "up_kbps": r.get::<_, i64>(7)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"users": items})))
}

#[derive(Deserialize)]
struct NewHotspotUser {
    username: String,
    password: String,
    package_id: String,
    customer_id: Option<String>,
}

async fn hs_user_create(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<NewHotspotUser>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageHotspot)?;
    state.require_feature(Feature::Hotspot)?;
    validate_username(&body.username)?;
    let package = load_package(&state, &body.package_id)?;
    let hash = hash_password(&body.password)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let expires = now_expiry(&package.period_days);
    state
        .db
        .with_conn(|c| {
            c.execute(
                "INSERT INTO hotspot_users
                 (id, tenant_id, customer_id, username, password_hash, package_id, status, data_used_mb, expires_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', 0, ?7, ?8)",
                rusqlite::params![
                    id, state.tenant, body.customer_id, body.username, hash, body.package_id, expires, now
                ],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(
        Some(&user),
        "hotspot.user_create",
        Some(&body.username),
        None,
        None,
    );
    Ok(Json(
        json!({"id": id, "username": body.username, "expires_at": expires}),
    ))
}

#[derive(Deserialize)]
struct HotspotUserPatch {
    status: Option<String>,
    package_id: Option<String>,
    password: Option<String>,
    expires_at: Option<String>,
}

async fn hs_user_update(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<HotspotUserPatch>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageHotspot)?;
    state.require_feature(Feature::Hotspot)?;
    if let Some(status) = &body.status {
        if !["active", "suspended", "expired"].contains(&status.as_str()) {
            return Err(ApiError::validation("invalid status"));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE hotspot_users SET status = ?1 WHERE id = ?2",
                    rusqlite::params![status, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(pkg) = &body.package_id {
        let _ = load_package(&state, pkg)?;
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE hotspot_users SET package_id = ?1 WHERE id = ?2",
                    rusqlite::params![pkg, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(pw) = &body.password {
        let hash = hash_password(pw)?;
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE hotspot_users SET password_hash = ?1 WHERE id = ?2",
                    rusqlite::params![hash, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(exp) = &body.expires_at {
        let _ = DateTime::parse_from_rfc3339(exp)
            .map_err(|_| ApiError::validation("expires_at must be RFC 3339"))?;
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE hotspot_users SET expires_at = ?1 WHERE id = ?2",
                    rusqlite::params![exp, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    state.audit(Some(&user), "hotspot.user_update", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

async fn hs_user_delete(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageHotspot)?;
    state.require_feature(Feature::Hotspot)?;
    let open: i64 = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM hotspot_sessions WHERE hotspot_user_id = ?1 AND ended_at IS NULL",
                [&id],
                |r| r.get(0),
            )
        })
        .map_err(ApiError::from)?;
    if open > 0 {
        return Err(ApiError::conflict(
            "disconnect active sessions before deleting this user",
        ));
    }
    state
        .db
        .with_conn(|c| c.execute("DELETE FROM hotspot_users WHERE id = ?1", [&id]))
        .map_err(ApiError::from)?;
    state.audit(Some(&user), "hotspot.user_delete", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------
// Vouchers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct VoucherQuery {
    batch: Option<String>,
    state: Option<String>,
}

async fn vouchers_list(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<VoucherQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewSubscribers)?;
    let items = state
        .db
        .with_conn(|c| {
            let mut sql = String::from(
                "SELECT v.id, v.code, v.batch_id, v.state, v.valid_from, v.valid_until, p.name, p.price_cents
                 FROM hotspot_vouchers v JOIN internet_packages p ON p.id = v.package_id WHERE 1=1",
            );
            let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
            if let Some(b) = &q.batch {
                sql.push_str(" AND v.batch_id = ?");
                params.push(Box::new(b.clone()));
            }
            if let Some(s) = &q.state {
                sql.push_str(" AND v.state = ?");
                params.push(Box::new(s.clone()));
            }
            sql.push_str(" ORDER BY v.created_at DESC LIMIT 500");
            let mut stmt = c.prepare(&sql)?;
            let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|b| b.as_ref()).collect();
            let rows = stmt
                .query_map(refs.as_slice(), |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "code": r.get::<_, String>(1)?,
                        "batch": r.get::<_, String>(2)?,
                        "state": r.get::<_, String>(3)?,
                        "valid_from": r.get::<_, String>(4)?,
                        "valid_until": r.get::<_, Option<String>>(5)?,
                        "package": r.get::<_, String>(6)?,
                        "price_cents": r.get::<_, i64>(7)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"vouchers": items})))
}

#[derive(Deserialize)]
struct VoucherGenerate {
    package_id: String,
    count: u32,
    #[serde(default = "default_valid_days")]
    valid_days: u32,
}

fn default_valid_days() -> u32 {
    30
}

async fn vouchers_generate(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<VoucherGenerate>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageHotspot)?;
    state.require_feature(Feature::Hotspot)?;
    if body.count == 0 || body.count > 500 {
        return Err(ApiError::validation("count must be 1-500"));
    }
    if body.valid_days == 0 || body.valid_days > 365 {
        return Err(ApiError::validation("valid_days must be 1-365"));
    }
    let _ = load_package(&state, &body.package_id)?;
    let batch = format!(
        "B{}-{}",
        Utc::now().format("%Y%m%d%H%M"),
        rand::thread_rng().gen_range(1000..9999)
    );
    let now = Utc::now();
    let now_s = now.to_rfc3339();
    let until = (now + chrono::Duration::days(i64::from(body.valid_days))).to_rfc3339();
    let mut codes = Vec::with_capacity(body.count as usize);
    let mut rng = rand::thread_rng();

    state
        .db
        .with_conn(|c| {
            let tx = c.unchecked_transaction()?;
            for _ in 0..body.count {
                // Avoid ambiguous characters (0/O, 1/I/L).
                const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
                let code: String = (0..10)
                    .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
                    .collect();
                tx.execute(
                    "INSERT INTO hotspot_vouchers
                     (id, tenant_id, code, package_id, batch_id, state, valid_from, valid_until, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'unused', ?6, ?7, ?8)",
                    rusqlite::params![
                        uuid::Uuid::new_v4().to_string(),
                        state.tenant,
                        code,
                        body.package_id,
                        batch,
                        now_s,
                        until,
                        now_s
                    ],
                )?;
                codes.push(code);
            }
            tx.commit()?;
            Ok(())
        })
        .map_err(ApiError::from)?;

    state.audit(
        Some(&user),
        "hotspot.vouchers_generate",
        Some(&batch),
        Some(&format!("{} vouchers", body.count)),
        None,
    );
    Ok(Json(json!({
        "batch": batch,
        "count": codes.len(),
        "codes": codes,
        "valid_until": until,
    })))
}

#[derive(Deserialize)]
struct PrintQuery {
    batch: String,
}

async fn vouchers_print(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<PrintQuery>,
) -> Result<String, ApiError> {
    user.require(Permission::ViewSubscribers)?;
    let rows = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT v.code, v.valid_until, p.name, p.price_cents, p.period_days
                 FROM hotspot_vouchers v JOIN internet_packages p ON p.id = v.package_id
                 WHERE v.batch_id = ?1 ORDER BY v.code",
            )?;
            let rows = stmt
                .query_map([&q.batch], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    if rows.is_empty() {
        return Err(ApiError::not_found("no vouchers in that batch"));
    }
    let mut out = String::new();
    for (code, until, name, price, days) in rows {
        out.push_str("--------------------------------\n");
        out.push_str("        NETCORE OS HOTSPOT\n");
        out.push_str(&format!("Package : {name} ({days} days)\n"));
        out.push_str(&format!(
            "Price   : KES {}.{:02}\n",
            price / 100,
            price % 100
        ));
        out.push_str(&format!("Code    : {code}\n"));
        if let Some(u) = until {
            out.push_str(&format!("Valid   : {u}\n"));
        }
        out.push_str("Connect to the NetCore hotspot and enter this code.\n\n");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct SessionQuery {
    active: Option<bool>,
}

async fn hs_sessions(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<SessionQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewSubscribers)?;
    let active_only = q.active.unwrap_or(true);
    let items = state
        .db
        .with_conn(|c| {
            let sql = if active_only {
                "SELECT s.id, h.username, s.ip_address, s.mac, s.started_at, s.bytes_in, s.bytes_out
                 FROM hotspot_sessions s JOIN hotspot_users h ON h.id = s.hotspot_user_id
                 WHERE s.ended_at IS NULL ORDER BY s.started_at DESC"
            } else {
                "SELECT s.id, h.username, s.ip_address, s.mac, s.started_at, s.bytes_in, s.bytes_out
                 FROM hotspot_sessions s JOIN hotspot_users h ON h.id = s.hotspot_user_id
                 ORDER BY s.started_at DESC LIMIT 500"
            };
            let mut stmt = c.prepare(sql)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "username": r.get::<_, String>(1)?,
                        "ip": r.get::<_, Option<String>>(2)?,
                        "mac": r.get::<_, Option<String>>(3)?,
                        "started_at": r.get::<_, String>(4)?,
                        "bytes_in": r.get::<_, i64>(5)?,
                        "bytes_out": r.get::<_, i64>(6)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"sessions": items})))
}

async fn hs_disconnect(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageHotspot)?;
    state.require_feature(Feature::Hotspot)?;
    state
        .system
        .disconnect("hotspot", &id)
        .await
        .map_err(|e| e.to_api())?;
    let now = Utc::now().to_rfc3339();
    state
        .db
        .with_conn(|c| {
            c.execute(
                "UPDATE hotspot_sessions SET ended_at = ?1, terminate_cause = 'admin-disconnect'
                 WHERE id = ?2 AND ended_at IS NULL",
                rusqlite::params![now, id],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(Some(&user), "hotspot.disconnect", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------
// Public portal
// ---------------------------------------------------------------------------

async fn portal_branding(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let settings = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT key, value FROM settings WHERE key LIKE 'portal_%' ORDER BY key",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    let mut map = serde_json::Map::new();
    for (k, v) in settings {
        map.insert(k, json!(v));
    }
    Ok(Json(json!({
        "branding": map,
        "product": "NetCore OS",
        "slogan": "YOUR NETWORK. OUR FOCUS."
    })))
}

#[derive(Deserialize)]
struct PortalLogin {
    username: String,
    password: String,
    #[serde(default)]
    mac: Option<String>,
}

async fn portal_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PortalLogin>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ip = client_ip(&headers, "portal");
    if let Err(remaining) = state.limiter.check(&format!("portal:{ip}")) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            format!("retry in {remaining}s"),
        ));
    }
    /// Columns read for a portal sign-in: hotspot user plus its package cap.
    type PortalUserRow = (String, String, String, Option<String>, i64, Option<i64>);

    let row: Option<PortalUserRow> = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT h.id, h.password_hash, h.status, h.expires_at, h.data_used_mb, p.data_cap_mb
                 FROM hotspot_users h JOIN internet_packages p ON p.id = h.package_id
                 WHERE h.username = ?1",
                [&body.username],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
        })
        .map_err(ApiError::from)?;

    let Some((user_id, hash, status, expires_at, used, cap)) = row else {
        state.limiter.failure(&format!("portal:{ip}"));
        return Err(ApiError::unauthorized("invalid hotspot credentials"));
    };
    if status != "active" || !verify_password(&body.password, &hash) {
        state.limiter.failure(&format!("portal:{ip}"));
        return Err(ApiError::unauthorized("invalid hotspot credentials"));
    }
    if let Some(exp) = &expires_at {
        if let Ok(dt) = DateTime::parse_from_rfc3339(exp) {
            if dt.with_timezone(&Utc) < Utc::now() {
                return Err(ApiError::forbidden(
                    "package has expired; renew to continue",
                ));
            }
        }
    }
    if let Some(cap) = cap {
        if used >= cap {
            return Err(ApiError::forbidden("data allowance exhausted"));
        }
    }
    state.limiter.success(&format!("portal:{ip}"));
    start_session(&state, &user_id, body.mac.as_deref(), &ip).await
}

#[derive(Deserialize)]
struct PortalVoucher {
    code: String,
    #[serde(default)]
    mac: Option<String>,
}

async fn portal_voucher(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PortalVoucher>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ip = client_ip(&headers, "portal");
    if let Err(remaining) = state.limiter.check(&format!("portal:{ip}")) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            format!("retry in {remaining}s"),
        ));
    }
    let code = body.code.trim().to_uppercase();
    let row: Option<(String, String, String, Option<String>)> = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT id, package_id, state, valid_until FROM hotspot_vouchers WHERE code = ?1",
                [&code],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
        })
        .map_err(ApiError::from)?;
    let Some((voucher_id, package_id, vstate, valid_until)) = row else {
        state.limiter.failure(&format!("portal:{ip}"));
        return Err(ApiError::not_found("voucher not recognised"));
    };
    if vstate != "unused" {
        return Err(ApiError::conflict("voucher has already been used"));
    }
    if let Some(until) = &valid_until {
        if let Ok(dt) = DateTime::parse_from_rfc3339(until) {
            if dt.with_timezone(&Utc) < Utc::now() {
                return Err(ApiError::forbidden("voucher has expired"));
            }
        }
    }
    let username = format!("v{}", code.to_lowercase());
    let password = uuid::Uuid::new_v4().to_string();
    let hash = hash_password(&password)?;
    let user_id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let expires = now_expiry(&load_package(&state, &package_id)?.period_days);
    state
        .db
        .with_conn(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO hotspot_users
                 (id, tenant_id, username, password_hash, package_id, status, data_used_mb, expires_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'active', 0, ?6, ?7)",
                rusqlite::params![user_id, state.tenant, username, hash, package_id, expires, now],
            )?;
            tx.execute(
                "UPDATE hotspot_vouchers SET state = 'active', used_by = ?1 WHERE id = ?2 AND state = 'unused'",
                rusqlite::params![user_id, voucher_id],
            )?;
            tx.commit()?;
            Ok(())
        })
        .map_err(ApiError::from)?;
    state.limiter.success(&format!("portal:{ip}"));
    start_session(&state, &user_id, body.mac.as_deref(), &ip).await
}

async fn start_session(
    state: &AppState,
    user_id: &str,
    mac: Option<&str>,
    ip: &str,
) -> Result<Json<serde_json::Value>, ApiError> {
    let pkg: (String, i64, i64, Option<i64>, Option<String>) = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT p.name, p.down_kbps, p.up_kbps, p.data_cap_mb, h.expires_at
                 FROM hotspot_users h JOIN internet_packages p ON p.id = h.package_id
                 WHERE h.id = ?1",
                [user_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
        })
        .map_err(ApiError::from)?;

    state
        .system
        .apply_subscriber_policy(user_id, pkg.1 as u32, pkg.2 as u32)
        .await
        .map_err(|e| e.to_api())?;

    let session_id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    state
        .db
        .with_conn(|c| {
            c.execute(
                "INSERT INTO hotspot_sessions
                 (id, tenant_id, hotspot_user_id, acct_session_id, ip_address, mac, started_at, bytes_in, bytes_out)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 0)",
                rusqlite::params![session_id, state.tenant, user_id, session_id, ip, mac, now],
            )
        })
        .map_err(ApiError::from)?;

    Ok(Json(json!({
        "session_id": session_id,
        "package": pkg.0,
        "down_kbps": pkg.1,
        "up_kbps": pkg.2,
        "data_cap_mb": pkg.3,
        "expires_at": pkg.4,
        "started_at": now,
    })))
}

// ---------------------------------------------------------------------------
// PPPoE
// ---------------------------------------------------------------------------

async fn pppoe_users(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewSubscribers)?;
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT u.id, u.username, u.status, u.static_ip, p.name, p.down_kbps, p.up_kbps
                 FROM pppoe_users u JOIN internet_packages p ON p.id = u.package_id
                 ORDER BY u.created_at DESC",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "username": r.get::<_, String>(1)?,
                        "status": r.get::<_, String>(2)?,
                        "static_ip": r.get::<_, Option<String>>(3)?,
                        "package": r.get::<_, String>(4)?,
                        "down_kbps": r.get::<_, i64>(5)?,
                        "up_kbps": r.get::<_, i64>(6)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"users": items})))
}

#[derive(Deserialize)]
struct NewPppoeUser {
    username: String,
    password: String,
    package_id: String,
    customer_id: Option<String>,
    static_ip: Option<String>,
}

async fn pppoe_create(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<NewPppoeUser>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManagePppoe)?;
    state.require_feature(Feature::Pppoe)?;
    validate_username(&body.username)?;
    let _ = load_package(&state, &body.package_id)?;
    if let Some(ip) = &body.static_ip {
        if ip.parse::<std::net::Ipv4Addr>().is_err() {
            return Err(ApiError::validation("static_ip must be IPv4"));
        }
    }
    let hash = hash_password(&body.password)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    state
        .db
        .with_conn(|c| {
            c.execute(
                "INSERT INTO pppoe_users
                 (id, tenant_id, customer_id, username, password_hash, package_id, static_ip, status, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'active', ?8)",
                rusqlite::params![id, state.tenant, body.customer_id, body.username, hash, body.package_id, body.static_ip, now],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(
        Some(&user),
        "pppoe.user_create",
        Some(&body.username),
        None,
        None,
    );
    Ok(Json(json!({"id": id, "username": body.username})))
}

#[derive(Deserialize)]
struct PppoePatch {
    status: Option<String>,
    package_id: Option<String>,
    password: Option<String>,
    static_ip: Option<String>,
}

async fn pppoe_update(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<PppoePatch>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManagePppoe)?;
    state.require_feature(Feature::Pppoe)?;
    if let Some(status) = &body.status {
        if !["active", "suspended", "expired"].contains(&status.as_str()) {
            return Err(ApiError::validation("invalid status"));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE pppoe_users SET status = ?1 WHERE id = ?2",
                    rusqlite::params![status, id],
                )
            })
            .map_err(ApiError::from)?;
        if status == "suspended" {
            // Terminate any open session for this subscriber.
            let sessions = state
                .db
                .with_conn(|c| {
                    let mut stmt = c.prepare(
                        "SELECT id FROM pppoe_sessions WHERE pppoe_user_id = ?1 AND ended_at IS NULL",
                    )?;
                    let rows = stmt
                        .query_map([&id], |r| r.get::<_, String>(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows)
                })
                .map_err(ApiError::from)?;
            for s in sessions {
                let _ = state.system.disconnect("pppoe", &s).await;
                let now = Utc::now().to_rfc3339();
                let _ = state.db.with_conn(|c| {
                    c.execute(
                        "UPDATE pppoe_sessions SET ended_at = ?1, terminate_cause = 'suspended'
                         WHERE id = ?2",
                        rusqlite::params![now, s],
                    )
                });
            }
        }
    }
    if let Some(pkg) = &body.package_id {
        let _ = load_package(&state, pkg)?;
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE pppoe_users SET package_id = ?1 WHERE id = ?2",
                    rusqlite::params![pkg, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(pw) = &body.password {
        let hash = hash_password(pw)?;
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE pppoe_users SET password_hash = ?1 WHERE id = ?2",
                    rusqlite::params![hash, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(ip) = &body.static_ip {
        if ip.parse::<std::net::Ipv4Addr>().is_err() {
            return Err(ApiError::validation("static_ip must be IPv4"));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE pppoe_users SET static_ip = ?1 WHERE id = ?2",
                    rusqlite::params![ip, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    state.audit(Some(&user), "pppoe.user_update", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

async fn pppoe_delete(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManagePppoe)?;
    state.require_feature(Feature::Pppoe)?;
    let open: i64 = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM pppoe_sessions WHERE pppoe_user_id = ?1 AND ended_at IS NULL",
                [&id],
                |r| r.get(0),
            )
        })
        .map_err(ApiError::from)?;
    if open > 0 {
        return Err(ApiError::conflict("disconnect the subscriber first"));
    }
    state
        .db
        .with_conn(|c| c.execute("DELETE FROM pppoe_users WHERE id = ?1", [&id]))
        .map_err(ApiError::from)?;
    state.audit(Some(&user), "pppoe.user_delete", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

async fn pppoe_sessions(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<SessionQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewSubscribers)?;
    let active_only = q.active.unwrap_or(true);
    let items = state
        .db
        .with_conn(|c| {
            let sql = if active_only {
                "SELECT s.id, u.username, s.ip_address, s.started_at, s.bytes_in, s.bytes_out
                 FROM pppoe_sessions s JOIN pppoe_users u ON u.id = s.pppoe_user_id
                 WHERE s.ended_at IS NULL ORDER BY s.started_at DESC"
            } else {
                "SELECT s.id, u.username, s.ip_address, s.started_at, s.bytes_in, s.bytes_out
                 FROM pppoe_sessions s JOIN pppoe_users u ON u.id = s.pppoe_user_id
                 ORDER BY s.started_at DESC LIMIT 500"
            };
            let mut stmt = c.prepare(sql)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "username": r.get::<_, String>(1)?,
                        "ip": r.get::<_, Option<String>>(2)?,
                        "started_at": r.get::<_, String>(3)?,
                        "bytes_in": r.get::<_, i64>(4)?,
                        "bytes_out": r.get::<_, i64>(5)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"sessions": items})))
}

async fn pppoe_disconnect(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManagePppoe)?;
    state.require_feature(Feature::Pppoe)?;
    state
        .system
        .disconnect("pppoe", &id)
        .await
        .map_err(|e| e.to_api())?;
    let now = Utc::now().to_rfc3339();
    state
        .db
        .with_conn(|c| {
            c.execute(
                "UPDATE pppoe_sessions SET ended_at = ?1, terminate_cause = 'admin-disconnect'
                 WHERE id = ?2 AND ended_at IS NULL",
                rusqlite::params![now, id],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(Some(&user), "pppoe.disconnect", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn validate_username(username: &str) -> Result<(), ApiError> {
    let u = username.trim();
    if u.len() < 3 || u.len() > 64 {
        return Err(ApiError::validation("username must be 3-64 characters"));
    }
    if !u
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c))
    {
        return Err(ApiError::validation(
            "username may only contain letters, digits, . _ - @",
        ));
    }
    Ok(())
}

struct PackageInfo {
    period_days: u32,
}

fn load_package(state: &AppState, id: &str) -> Result<PackageInfo, ApiError> {
    let row: Option<i64> = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT period_days FROM internet_packages WHERE id = ?1 AND active = 1",
                [id],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
        })
        .map_err(ApiError::from)?;
    match row {
        Some(days) => Ok(PackageInfo {
            period_days: days as u32,
        }),
        None => Err(ApiError::not_found("package not found or inactive")),
    }
}

fn now_expiry(days: &u32) -> String {
    (Utc::now() + chrono::Duration::days(i64::from(*days))).to_rfc3339()
}
