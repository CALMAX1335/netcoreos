//! Platform operations: businesses, registered routers, support and audit.
//!
//! Every list endpoint applies `AppState::scope` before touching rows, and
//! every detail endpoint calls `assert_in_scope`. A business session can never
//! read another business, whatever the query string says.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use netcore_api::auth::AuthUser;
use netcore_api::error::Page;
use netcore_api::ApiError;
use netcore_core::rbac::Permission;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::state::AppState;
use crate::CentralError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/dashboard", get(dashboard))
        .route("/businesses", get(list_businesses).post(create_business))
        .route("/businesses/:id", get(get_business).patch(patch_business))
        .route("/businesses/:id/status", post(set_business_status))
        .route("/routers", get(list_routers))
        .route("/audit", get(list_audit))
        .route("/support/tickets", get(list_tickets).post(create_ticket))
        .route("/support/tickets/:id", get(get_ticket).patch(patch_ticket))
        .route("/settings", get(get_settings).put(put_settings))
}

/// Platform-wide headline numbers. In a business scope the same query is
/// filtered down to that business, so the endpoint is safe for both callers.
pub async fn dashboard(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::dashboard(state, user).await;
    }
    state.require(&user, Permission::ViewRevenue)?;
    let scope = state.scope(&user)?;

    let (biz_filter, params): (&str, Vec<String>) = match &scope {
        None => ("1=1", vec![]),
        Some(id) => ("b.id = ?1", vec![id.clone()]),
    };

    let businesses: i64 = state.db.with_conn(|c| {
        c.query_row(
            &format!("SELECT COUNT(*) FROM businesses b WHERE {biz_filter}"),
            rusqlite::params_from_iter(params.iter()),
            |r| r.get(0),
        )
    })?;

    let sub_filter = match &scope {
        None => "s.status = 'active'".to_string(),
        Some(_) => "s.status = 'active' AND s.business_id = ?1".to_string(),
    };
    let active_subscriptions: i64 = state.db.with_conn(|c| {
        c.query_row(
            &format!("SELECT COUNT(*) FROM subscriptions s WHERE {sub_filter}"),
            rusqlite::params_from_iter(params.iter()),
            |r| r.get(0),
        )
    })?;

    // Monthly recurring revenue in minor units. Quarterly divides by three,
    // annual by twelve; integer arithmetic, no floats on money.
    let mrr: i64 = state.db.with_conn(|c| {
        c.query_row(
            &format!(
                "SELECT COALESCE(SUM(CASE s.billing_period
                    WHEN 'monthly' THEN p.price_monthly_cents
                    WHEN 'quarterly' THEN p.price_quarterly_cents / 3
                    WHEN 'annual' THEN p.price_annual_cents / 12
                    ELSE 0 END), 0)
                 FROM subscriptions s
                 JOIN subscription_plans p ON p.id = s.plan_id
                 WHERE s.status = 'active' AND {biz_filter}"
            ),
            rusqlite::params_from_iter(params.iter()),
            |r| r.get(0),
        )
    })?;

    let outstanding: i64 = state.db.with_conn(|c| {
        c.query_row(
            &format!(
                "SELECT COALESCE(SUM(i.amount_cents - i.paid_cents), 0)
                 FROM platform_invoices i JOIN businesses b ON b.id = i.business_id
                 WHERE i.status IN ('issued','overdue') AND {biz_filter}"
            ),
            rusqlite::params_from_iter(params.iter()),
            |r| r.get(0),
        )
    })?;

    let routers_total: i64 = state.db.with_conn(|c| {
        c.query_row(
            &format!(
                "SELECT COUNT(*) FROM registered_routers r
                 JOIN businesses b ON b.id = r.business_id
                 WHERE r.status <> 'removed' AND {biz_filter}"
            ),
            rusqlite::params_from_iter(params.iter()),
            |r| r.get(0),
        )
    })?;
    let routers_online: i64 = state.db.with_conn(|c| {
        c.query_row(
            &format!(
                "SELECT COUNT(*) FROM registered_routers r
                 JOIN businesses b ON b.id = r.business_id
                 WHERE r.status = 'active' AND {biz_filter}"
            ),
            rusqlite::params_from_iter(params.iter()),
            |r| r.get(0),
        )
    })?;

    let open_tickets: i64 = state.db.with_conn(|c| {
        c.query_row(
            &format!(
                "SELECT COUNT(*) FROM support_tickets t
                 JOIN businesses b ON b.id = t.business_id
                 WHERE t.status IN ('open','pending') AND {biz_filter}"
            ),
            rusqlite::params_from_iter(params.iter()),
            |r| r.get(0),
        )
    })?;

    Ok(Json(json!({
        "scope": if scope.is_none() { "platform" } else { "business" },
        "businesses": businesses,
        "active_subscriptions": active_subscriptions,
        "mrr_cents": mrr,
        "outstanding_cents": outstanding,
        "routers_total": routers_total,
        "routers_online": routers_online,
        "open_tickets": open_tickets,
        "generated_at": Utc::now().to_rfc3339(),
    })))
}

#[derive(Deserialize)]
pub(crate) struct BusinessQuery {
    #[serde(default)]
    pub(crate) search: String,
    pub(crate) status: Option<String>,
    #[serde(flatten)]
    pub(crate) page: Page,
}

pub async fn list_businesses(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<BusinessQuery>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::list_businesses(state, user, q).await;
    }
    state.require(&user, Permission::ViewMonitoring)?;
    let scope = state.scope(&user)?;
    let (offset, limit) = q.page.bounded();
    let search = format!("%{}%", q.search.trim());

    let rows = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT b.id, b.name, b.business_type, b.country, b.contact_person,
                    b.email, b.phone, b.status, b.created_at,
                    (SELECT COUNT(*) FROM subscriptions s
                       WHERE s.business_id = b.id AND s.status = 'active') AS active_subs,
                    (SELECT COUNT(*) FROM registered_routers r
                       WHERE r.business_id = b.id AND r.status <> 'removed') AS routers
             FROM businesses b
             WHERE (?1 IS NULL OR b.status = ?1)
               AND (b.name LIKE ?2 OR b.email LIKE ?2 OR b.contact_person LIKE ?2)
               AND (?3 IS NULL OR b.id = ?3)
             ORDER BY b.created_at DESC
             LIMIT ?4 OFFSET ?5",
        )?;
        let rows = stmt
            .query_map(
                rusqlite::params![q.status, search, scope, limit, offset],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "business_type": r.get::<_, String>(2)?,
                        "country": r.get::<_, String>(3)?,
                        "contact_person": r.get::<_, String>(4)?,
                        "email": r.get::<_, String>(5)?,
                        "phone": r.get::<_, String>(6)?,
                        "status": r.get::<_, String>(7)?,
                        "created_at": r.get::<_, String>(8)?,
                        "active_subscriptions": r.get::<_, i64>(9)?,
                        "routers": r.get::<_, i64>(10)?,
                    }))
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;

    Ok(Json(
        json!({ "businesses": rows, "offset": offset, "limit": limit }),
    ))
}

#[derive(Deserialize)]
pub(crate) struct NewBusiness {
    pub(crate) name: String,
    pub(crate) business_type: String,
    pub(crate) reg_number: Option<String>,
    pub(crate) country: String,
    pub(crate) contact_person: String,
    pub(crate) email: String,
    pub(crate) phone: String,
    pub(crate) address: Option<String>,
}

pub async fn create_business(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<NewBusiness>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::create_business(state, user, req).await;
    }
    state.require(&user, Permission::ManageBusinesses)?;
    if state.scope(&user)?.is_some() {
        return Err(CentralError::Api(ApiError::forbidden(
            "a business account cannot create another business",
        )));
    }
    for (field, value) in [
        ("name", req.name.trim()),
        ("business_type", req.business_type.trim()),
        ("country", req.country.trim()),
        ("contact_person", req.contact_person.trim()),
        ("email", req.email.trim()),
        ("phone", req.phone.trim()),
    ] {
        if value.is_empty() {
            return Err(CentralError::Api(ApiError::validation(format!(
                "{field} is required"
            ))));
        }
    }
    if !req.email.contains('@') {
        return Err(CentralError::Api(ApiError::validation(
            "email is not valid",
        )));
    }

    let id = format!("biz-{}", uuid::Uuid::new_v4());
    let now = Utc::now().to_rfc3339();
    state.db.with_conn(|c| {
        c.execute(
            "INSERT INTO businesses
             (id, name, business_type, reg_number, country, contact_person, email, phone, address, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'active', ?10)",
            rusqlite::params![
                id,
                req.name.trim(),
                req.business_type.trim(),
                req.reg_number,
                req.country.trim(),
                req.contact_person.trim(),
                req.email.trim(),
                req.phone.trim(),
                req.address,
                now
            ],
        )
    })?;
    state.audit(
        Some(&user),
        Some(&id),
        "business.created",
        Some(&id),
        Some(req.name.trim()),
        None,
    );
    Ok(Json(json!({ "id": id, "status": "active" })))
}

pub async fn get_business(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::get_business(state, user, id).await;
    }
    state.require(&user, Permission::ViewMonitoring)?;
    state.assert_in_scope(&user, &id)?;

    let business = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT id, name, business_type, reg_number, country, contact_person,
                        email, phone, address, status, created_at
                 FROM businesses WHERE id = ?1",
                [&id],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "business_type": r.get::<_, String>(2)?,
                        "reg_number": r.get::<_, Option<String>>(3)?,
                        "country": r.get::<_, String>(4)?,
                        "contact_person": r.get::<_, String>(5)?,
                        "email": r.get::<_, String>(6)?,
                        "phone": r.get::<_, String>(7)?,
                        "address": r.get::<_, Option<String>>(8)?,
                        "status": r.get::<_, String>(9)?,
                        "created_at": r.get::<_, String>(10)?,
                    }))
                },
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
        })?
        .ok_or_else(|| CentralError::Api(ApiError::not_found("business not found")))?;

    let subscriptions = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT s.id, s.plan_id, p.name, p.edition, s.status, s.billing_period,
                    s.started_at, s.current_period_end
             FROM subscriptions s JOIN subscription_plans p ON p.id = s.plan_id
             WHERE s.business_id = ?1 ORDER BY s.created_at DESC",
        )?;
        let rows = stmt
            .query_map([&id], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "plan_id": r.get::<_, String>(1)?,
                    "plan_name": r.get::<_, String>(2)?,
                    "edition": r.get::<_, String>(3)?,
                    "status": r.get::<_, String>(4)?,
                    "billing_period": r.get::<_, String>(5)?,
                    "started_at": r.get::<_, String>(6)?,
                    "current_period_end": r.get::<_, String>(7)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;

    let license = state.db.with_conn(|c| {
        c.query_row(
            "SELECT l.id, l.plan_id, p.edition, l.status, l.issued_at, l.expires_at
                 FROM licenses l JOIN subscription_plans p ON p.id = l.plan_id
                 WHERE l.business_id = ?1 AND l.status = 'active'
                 ORDER BY l.issued_at DESC LIMIT 1",
            [&id],
            |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "plan_id": r.get::<_, String>(1)?,
                    "edition": r.get::<_, String>(2)?,
                    "status": r.get::<_, String>(3)?,
                    "issued_at": r.get::<_, String>(4)?,
                    "expires_at": r.get::<_, Option<String>>(5)?,
                }))
            },
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
    })?;

    let routers = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT id, installation_id, name, version, status, last_seen_at
             FROM registered_routers WHERE business_id = ?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([&id], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "installation_id": r.get::<_, String>(1)?,
                    "name": r.get::<_, String>(2)?,
                    "version": r.get::<_, Option<String>>(3)?,
                    "status": r.get::<_, String>(4)?,
                    "last_seen_at": r.get::<_, Option<String>>(5)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;

    Ok(Json(json!({
        "business": business,
        "subscriptions": subscriptions,
        "license": license,
        "routers": routers,
    })))
}

#[derive(Deserialize)]
pub(crate) struct PatchBusiness {
    pub(crate) name: Option<String>,
    pub(crate) contact_person: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) phone: Option<String>,
    pub(crate) address: Option<String>,
    pub(crate) reg_number: Option<String>,
}

pub async fn patch_business(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<PatchBusiness>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::patch_business(state, user, id, req).await;
    }
    state.require(&user, Permission::ManageBusinesses)?;
    state.assert_in_scope(&user, &id)?;

    let mut sets: Vec<&str> = Vec::new();
    let mut params: Vec<String> = Vec::new();
    if let Some(v) = req.name.filter(|v| !v.trim().is_empty()) {
        sets.push("name = ?");
        params.push(v.trim().to_string());
    }
    if let Some(v) = req.contact_person.filter(|v| !v.trim().is_empty()) {
        sets.push("contact_person = ?");
        params.push(v.trim().to_string());
    }
    if let Some(v) = req.email.filter(|v| v.contains('@')) {
        sets.push("email = ?");
        params.push(v);
    }
    if let Some(v) = req.phone.filter(|v| !v.trim().is_empty()) {
        sets.push("phone = ?");
        params.push(v.trim().to_string());
    }
    if let Some(v) = req.address {
        sets.push("address = ?");
        params.push(v);
    }
    if let Some(v) = req.reg_number {
        sets.push("reg_number = ?");
        params.push(v);
    }
    if sets.is_empty() {
        return Err(CentralError::Api(ApiError::validation("nothing to update")));
    }

    // Values are positional; the id is appended last. Re-number the markers.
    let assignments = sets
        .iter()
        .enumerate()
        .map(|(i, s)| s.replace('?', &format!("?{}", i + 1)))
        .collect::<Vec<_>>()
        .join(", ");
    let id_marker = format!("?{}", params.len() + 1);
    let sql = format!("UPDATE businesses SET {assignments} WHERE id = {id_marker}");
    let mut values = params;
    values.push(id.clone());

    state
        .db
        .with_conn(|c| c.execute(&sql, rusqlite::params_from_iter(values.iter())))?;
    state.audit(
        Some(&user),
        Some(&id),
        "business.updated",
        Some(&id),
        None,
        None,
    );
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(crate) struct StatusRequest {
    pub(crate) status: String,
    pub(crate) note: Option<String>,
}

pub async fn set_business_status(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<StatusRequest>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::set_business_status(state, user, id, req).await;
    }
    state.require(&user, Permission::ManageBusinesses)?;
    if state.scope(&user)?.is_some() {
        return Err(CentralError::Api(ApiError::forbidden(
            "a business cannot change its own status",
        )));
    }
    let allowed = ["active", "suspended", "closed", "pending_verification"];
    if !allowed.contains(&req.status.as_str()) {
        return Err(CentralError::Api(ApiError::validation(
            "unknown business status",
        )));
    }
    let changed = state.db.with_conn(|c| {
        c.execute(
            "UPDATE businesses SET status = ?1 WHERE id = ?2",
            rusqlite::params![req.status, id],
        )
    })?;
    if changed == 0 {
        return Err(CentralError::Api(ApiError::not_found("business not found")));
    }
    state.audit(
        Some(&user),
        Some(&id),
        "business.status",
        Some(&id),
        Some(&format!("{} {}", req.status, req.note.unwrap_or_default())),
        None,
    );
    Ok(Json(json!({ "ok": true, "status": req.status })))
}

#[derive(Deserialize)]
pub(crate) struct RouterQuery {
    pub(crate) status: Option<String>,
    #[serde(flatten)]
    pub(crate) page: Page,
}

pub async fn list_routers(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<RouterQuery>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::list_routers(state, user, q).await;
    }
    state.require(&user, Permission::ViewMonitoring)?;
    let scope = state.scope(&user)?;
    let (offset, limit) = q.page.bounded();

    let rows = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT r.id, r.business_id, b.name, r.installation_id, r.name, r.version,
                    r.status, r.last_seen_at, r.created_at
             FROM registered_routers r JOIN businesses b ON b.id = r.business_id
             WHERE (?1 IS NULL OR r.status = ?1) AND (?2 IS NULL OR r.business_id = ?2)
             ORDER BY r.created_at DESC LIMIT ?3 OFFSET ?4",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![q.status, scope, limit, offset], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "business_id": r.get::<_, String>(1)?,
                    "business_name": r.get::<_, String>(2)?,
                    "installation_id": r.get::<_, String>(3)?,
                    "name": r.get::<_, String>(4)?,
                    "version": r.get::<_, Option<String>>(5)?,
                    "status": r.get::<_, String>(6)?,
                    "last_seen_at": r.get::<_, Option<String>>(7)?,
                    "created_at": r.get::<_, String>(8)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;
    Ok(Json(
        json!({ "routers": rows, "offset": offset, "limit": limit }),
    ))
}

#[derive(Deserialize)]
pub(crate) struct AuditQuery {
    #[serde(default = "default_limit")]
    pub(crate) limit: i64,
    pub(crate) action: Option<String>,
}

fn default_limit() -> i64 {
    100
}

pub async fn list_audit(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<AuditQuery>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::list_audit(state, user, q).await;
    }
    state.require(&user, Permission::ViewAudit)?;
    let scope = state.scope(&user)?;
    let limit = q.limit.clamp(1, 500);

    let rows = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT id, business_id, actor_name, role, action, target, detail, ip, created_at
             FROM audit_log
             WHERE (?1 IS NULL OR business_id = ?1)
               AND (?2 IS NULL OR action = ?2)
             ORDER BY created_at DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![scope, q.action, limit], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "business_id": r.get::<_, Option<String>>(1)?,
                    "actor": r.get::<_, String>(2)?,
                    "role": r.get::<_, String>(3)?,
                    "action": r.get::<_, String>(4)?,
                    "target": r.get::<_, Option<String>>(5)?,
                    "detail": r.get::<_, Option<String>>(6)?,
                    "ip": r.get::<_, Option<String>>(7)?,
                    "created_at": r.get::<_, String>(8)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!({ "entries": rows })))
}

pub async fn list_tickets(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::list_tickets(state, user).await;
    }
    state.require(&user, Permission::ViewMonitoring)?;
    let scope = state.scope(&user)?;
    let rows = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT t.id, t.business_id, b.name, t.subject, t.status, t.created_by,
                    t.created_at, t.updated_at
             FROM support_tickets t JOIN businesses b ON b.id = t.business_id
             WHERE (?1 IS NULL OR t.business_id = ?1)
             ORDER BY t.updated_at DESC LIMIT 200",
        )?;
        let rows = stmt
            .query_map([scope], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "business_id": r.get::<_, String>(1)?,
                    "business_name": r.get::<_, String>(2)?,
                    "subject": r.get::<_, String>(3)?,
                    "status": r.get::<_, String>(4)?,
                    "created_by": r.get::<_, String>(5)?,
                    "created_at": r.get::<_, String>(6)?,
                    "updated_at": r.get::<_, String>(7)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!({ "tickets": rows })))
}

#[derive(Deserialize)]
pub(crate) struct NewTicket {
    pub(crate) business_id: Option<String>,
    pub(crate) subject: String,
    pub(crate) body: String,
}

pub async fn create_ticket(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<NewTicket>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::create_ticket(state, user, req).await;
    }
    state.require(&user, Permission::ManageSupport)?;
    let scope = state.scope(&user)?;
    let business_id = match (scope, req.business_id) {
        (Some(id), _) => id,
        (None, Some(id)) => id,
        (None, None) => {
            return Err(CentralError::Api(ApiError::validation(
                "business_id is required for platform staff",
            )))
        }
    };
    if req.subject.trim().is_empty() || req.body.trim().is_empty() {
        return Err(CentralError::Api(ApiError::validation(
            "subject and body are required",
        )));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    state.db.with_conn(|c| {
        c.execute(
            "INSERT INTO support_tickets
             (id, business_id, subject, body, status, created_by, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?6)",
            rusqlite::params![
                id,
                business_id,
                req.subject.trim(),
                req.body.trim(),
                user.user_id,
                now
            ],
        )
    })?;
    state.audit(
        Some(&user),
        Some(&business_id),
        "support.ticket_opened",
        Some(&id),
        Some(req.subject.trim()),
        None,
    );
    Ok(Json(json!({ "id": id, "status": "open" })))
}

#[derive(Deserialize)]
pub(crate) struct TicketPatch {
    pub(crate) status: String,
}

/// One ticket with its body. The list stays compact; the body is only read
/// when an operator opens the ticket.
pub async fn get_ticket(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::get_ticket(state, user, id).await;
    }
    state.require(&user, Permission::ViewMonitoring)?;
    let row = state.db.with_conn(|c| {
        c.query_row(
            "SELECT t.id, t.business_id, b.name, t.subject, t.body, t.status,
                    t.created_by, t.created_at, t.updated_at
             FROM support_tickets t JOIN businesses b ON b.id = t.business_id
             WHERE t.id = ?1",
            [&id],
            |r| {
                Ok((
                    r.get::<_, String>(1)?,
                    json!({
                        "id": r.get::<_, String>(0)?,
                        "business_id": r.get::<_, String>(1)?,
                        "business_name": r.get::<_, String>(2)?,
                        "subject": r.get::<_, String>(3)?,
                        "body": r.get::<_, String>(4)?,
                        "status": r.get::<_, String>(5)?,
                        "created_by": r.get::<_, String>(6)?,
                        "created_at": r.get::<_, String>(7)?,
                        "updated_at": r.get::<_, String>(8)?,
                    }),
                ))
            },
        )
    });
    let (business_id, ticket) = match row {
        Ok(v) => v,
        Err(netcore_api::db::DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
            return Err(CentralError::Api(ApiError::not_found("ticket not found")))
        }
        Err(e) => return Err(CentralError::from(e)),
    };
    state.assert_in_scope(&user, &business_id)?;
    Ok(Json(json!({ "ticket": ticket })))
}

pub async fn patch_ticket(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<TicketPatch>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::patch_ticket(state, user, id, req).await;
    }
    state.require(&user, Permission::ManageSupport)?;
    let allowed = ["open", "pending", "resolved", "closed"];
    if !allowed.contains(&req.status.as_str()) {
        return Err(CentralError::Api(ApiError::validation(
            "unknown ticket status",
        )));
    }
    let business: Option<String> = state.db.with_conn(|c| {
        c.query_row(
            "SELECT business_id FROM support_tickets WHERE id = ?1",
            [&id],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
    })?;
    let Some(business) = business else {
        return Err(CentralError::Api(ApiError::not_found("ticket not found")));
    };
    state.assert_in_scope(&user, &business)?;
    let now = Utc::now().to_rfc3339();
    state.db.with_conn(|c| {
        c.execute(
            "UPDATE support_tickets SET status = ?1, updated_at = ?2 WHERE id = ?3",
            rusqlite::params![req.status, now, id],
        )
    })?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn get_settings(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::get_settings(state, user).await;
    }
    state.require(&user, Permission::ViewMonitoring)?;
    let rows = state.db.with_conn(|c| {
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
    })?;
    Ok(Json(json!({ "settings": rows })))
}

#[derive(Deserialize)]
pub(crate) struct SettingsUpdate {
    pub(crate) settings: std::collections::HashMap<String, String>,
}

pub async fn put_settings(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<SettingsUpdate>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::platform_pg::put_settings(state, user, req).await;
    }
    state.require(&user, Permission::ManagePlatformSettings)?;
    let now = Utc::now().to_rfc3339();
    state.db.with_conn(|c| {
        let tx = c.unchecked_transaction()?;
        for (key, value) in &req.settings {
            tx.execute(
                "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                rusqlite::params![key, value, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    })?;
    state.audit(
        Some(&user),
        None,
        "settings.updated",
        None,
        Some(&req.settings.keys().cloned().collect::<Vec<_>>().join(",")),
        None,
    );
    Ok(Json(json!({ "ok": true, "changed": req.settings.len() })))
}
