//! Platform routes on the PostgreSQL backend.
//!
//! Served to platform staff only. Business-scope requests answer an explicit
//! 501 `business_scope_not_ported`: the tenant-scoped `netcore_app` pool and
//! its `set_config('netcore.business_id', ...)` seam land in the next slice,
//! and until then no business-scoped row is read through the BYPASSRLS
//! connection. That is deliberate and fail-closed.

use axum::Json;
use chrono::{DateTime, Utc};
use netcore_api::auth::AuthUser;
use netcore_core::rbac::Permission;
use serde_json::{json, Value};
use tokio_postgres::Row;

use super::platform::{
    AuditQuery, BusinessQuery, NewBusiness, NewTicket, PatchBusiness, RouterQuery, SettingsUpdate,
    StatusRequest, TicketPatch,
};
use crate::state::AppState;
use crate::CentralError;

fn ts(row: &Row, i: usize) -> String {
    row.get::<_, DateTime<Utc>>(i).to_rfc3339()
}

fn opt_ts(row: &Row, i: usize) -> Option<String> {
    row.get::<_, Option<DateTime<Utc>>>(i)
        .map(|t| t.to_rfc3339())
}

pub async fn dashboard(state: AppState, user: AuthUser) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewRevenue)?;
    state.require_platform_scope(&user)?;
    let pg = state.pg.as_ref().expect("postgres backend");

    let businesses: i64 = pg
        .query_one("SELECT COUNT(*) FROM businesses", &[])
        .await?
        .get(0);
    let active_subscriptions: i64 = pg
        .query_one(
            "SELECT COUNT(*) FROM subscriptions WHERE status = 'active'",
            &[],
        )
        .await?
        .get(0);
    let mrr: i64 = pg
        .query_one(
            "SELECT COALESCE(SUM(CASE s.billing_period
                 WHEN 'monthly' THEN p.price_monthly_cents
                 WHEN 'quarterly' THEN p.price_quarterly_cents / 3
                 WHEN 'annual' THEN p.price_annual_cents / 12
                 ELSE 0 END), 0)::bigint
             FROM subscriptions s
             JOIN subscription_plans p ON p.id = s.plan_id
             WHERE s.status = 'active'",
            &[],
        )
        .await?
        .get(0);
    let outstanding: i64 = pg
        .query_one(
            "SELECT COALESCE(SUM(amount_cents - paid_cents), 0)::bigint
             FROM platform_invoices WHERE status IN ('issued','overdue')",
            &[],
        )
        .await?
        .get(0);
    let routers_total: i64 = pg
        .query_one(
            "SELECT COUNT(*) FROM registered_routers WHERE status <> 'removed'",
            &[],
        )
        .await?
        .get(0);
    let routers_online: i64 = pg
        .query_one(
            "SELECT COUNT(*) FROM registered_routers WHERE status = 'active'",
            &[],
        )
        .await?
        .get(0);
    let open_tickets: i64 = pg
        .query_one(
            "SELECT COUNT(*) FROM support_tickets WHERE status IN ('open','pending')",
            &[],
        )
        .await?
        .get(0);

    Ok(Json(json!({
        "scope": "platform",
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

pub async fn list_businesses(
    state: AppState,
    user: AuthUser,
    q: BusinessQuery,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewMonitoring)?;
    state.require_platform_scope(&user)?;
    let pg = state.pg.as_ref().expect("postgres backend");
    let (offset, limit) = q.page.bounded();
    let search = format!("%{}%", q.search.trim());
    let status = q.status.as_deref();

    let rows = pg
        .query(
            "SELECT b.id, b.name, b.business_type, b.country, b.contact_person,
                    b.email, b.phone, b.status, b.created_at,
                    (SELECT COUNT(*) FROM subscriptions s
                       WHERE s.business_id = b.id AND s.status = 'active') AS active_subs,
                    (SELECT COUNT(*) FROM registered_routers r
                       WHERE r.business_id = b.id AND r.status <> 'removed') AS routers
             FROM businesses b
             WHERE ($1::text IS NULL OR b.status = $1)
               AND (b.name ILIKE $2 OR b.email ILIKE $2 OR b.contact_person ILIKE $2)
             ORDER BY b.created_at DESC
             LIMIT $3 OFFSET $4",
            &[&status, &search, &limit, &offset],
        )
        .await?;

    let rows = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<_, String>(0),
                "name": r.get::<_, String>(1),
                "business_type": r.get::<_, String>(2),
                "country": r.get::<_, String>(3),
                "contact_person": r.get::<_, String>(4),
                "email": r.get::<_, String>(5),
                "phone": r.get::<_, String>(6),
                "status": r.get::<_, String>(7),
                "created_at": ts(&r, 8),
                "active_subscriptions": r.get::<_, i64>(9),
                "routers": r.get::<_, i64>(10),
            })
        })
        .collect::<Vec<_>>();

    Ok(Json(
        json!({ "businesses": rows, "offset": offset, "limit": limit }),
    ))
}

pub async fn create_business(
    state: AppState,
    user: AuthUser,
    req: NewBusiness,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageBusinesses)?;
    state.require_platform_scope(&user)?;
    for (field, value) in [
        ("name", req.name.trim()),
        ("business_type", req.business_type.trim()),
        ("country", req.country.trim()),
        ("contact_person", req.contact_person.trim()),
        ("email", req.email.trim()),
        ("phone", req.phone.trim()),
    ] {
        if value.is_empty() {
            return Err(CentralError::Api(netcore_api::ApiError::validation(
                format!("{field} is required"),
            )));
        }
    }
    if !req.email.contains('@') {
        return Err(CentralError::Api(netcore_api::ApiError::validation(
            "email is not valid",
        )));
    }

    let id = format!("biz-{}", uuid::Uuid::new_v4());
    let pg = state.pg.as_ref().expect("postgres backend");
    pg.execute(
        "INSERT INTO businesses
         (id, name, business_type, reg_number, country, contact_person, email, phone, address, status)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'active')",
        &[
            &id,
            &req.name.trim(),
            &req.business_type.trim(),
            &req.reg_number,
            &req.country.trim(),
            &req.contact_person.trim(),
            &req.email.trim(),
            &req.phone.trim(),
            &req.address,
        ],
    )
    .await?;
    state
        .audit_pg(
            Some(&user),
            Some(&id),
            "business.created",
            Some(&id),
            Some(req.name.trim()),
            None,
        )
        .await;
    Ok(Json(json!({ "id": id, "status": "active" })))
}

pub async fn get_business(
    state: AppState,
    user: AuthUser,
    id: String,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewMonitoring)?;
    state.require_platform_scope(&user)?;
    let pg = state.pg.as_ref().expect("postgres backend");

    let Some(row) = pg
        .query_opt(
            "SELECT id, name, business_type, reg_number, country, contact_person,
                    email, phone, address, status, created_at
             FROM businesses WHERE id = $1",
            &[&id],
        )
        .await?
    else {
        return Err(CentralError::Api(netcore_api::ApiError::not_found(
            "business not found",
        )));
    };
    let business = json!({
        "id": row.get::<_, String>(0),
        "name": row.get::<_, String>(1),
        "business_type": row.get::<_, String>(2),
        "reg_number": row.get::<_, Option<String>>(3),
        "country": row.get::<_, String>(4),
        "contact_person": row.get::<_, String>(5),
        "email": row.get::<_, String>(6),
        "phone": row.get::<_, String>(7),
        "address": row.get::<_, Option<String>>(8),
        "status": row.get::<_, String>(9),
        "created_at": ts(&row, 10),
    });

    let rows = pg
        .query(
            "SELECT s.id, s.plan_id, p.name, p.edition, s.status, s.billing_period,
                    s.started_at, s.current_period_end
             FROM subscriptions s JOIN subscription_plans p ON p.id = s.plan_id
             WHERE s.business_id = $1 ORDER BY s.created_at DESC",
            &[&id],
        )
        .await?;
    let subscriptions = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<_, String>(0),
                "plan_id": r.get::<_, String>(1),
                "plan_name": r.get::<_, String>(2),
                "edition": r.get::<_, String>(3),
                "status": r.get::<_, String>(4),
                "billing_period": r.get::<_, String>(5),
                "started_at": ts(&r, 6),
                "current_period_end": ts(&r, 7),
            })
        })
        .collect::<Vec<_>>();

    let license = pg
        .query_opt(
            "SELECT l.id, l.plan_id, p.edition, l.status, l.issued_at, l.expires_at
             FROM licenses l JOIN subscription_plans p ON p.id = l.plan_id
             WHERE l.business_id = $1 AND l.status = 'active'
             ORDER BY l.issued_at DESC LIMIT 1",
            &[&id],
        )
        .await?
        .map(|r| {
            json!({
                "id": r.get::<_, String>(0),
                "plan_id": r.get::<_, String>(1),
                "edition": r.get::<_, String>(2),
                "status": r.get::<_, String>(3),
                "issued_at": ts(&r, 4),
                "expires_at": opt_ts(&r, 5),
            })
        });

    let rows = pg
        .query(
            "SELECT id, installation_id, name, version, status, last_seen_at
             FROM registered_routers WHERE business_id = $1 ORDER BY created_at DESC",
            &[&id],
        )
        .await?;
    let routers = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<_, String>(0),
                "installation_id": r.get::<_, String>(1),
                "name": r.get::<_, String>(2),
                "version": r.get::<_, Option<String>>(3),
                "status": r.get::<_, String>(4),
                "last_seen_at": opt_ts(&r, 5),
            })
        })
        .collect::<Vec<_>>();

    Ok(Json(json!({
        "business": business,
        "subscriptions": subscriptions,
        "license": license,
        "routers": routers,
    })))
}

pub async fn patch_business(
    state: AppState,
    user: AuthUser,
    id: String,
    req: PatchBusiness,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageBusinesses)?;
    state.require_platform_scope(&user)?;

    let mut sets: Vec<String> = Vec::new();
    let mut values: Vec<String> = Vec::new();
    if let Some(v) = req.name.filter(|v| !v.trim().is_empty()) {
        sets.push("name".into());
        values.push(v.trim().to_string());
    }
    if let Some(v) = req.contact_person.filter(|v| !v.trim().is_empty()) {
        sets.push("contact_person".into());
        values.push(v.trim().to_string());
    }
    if let Some(v) = req.email.filter(|v| v.contains('@')) {
        sets.push("email".into());
        values.push(v);
    }
    if let Some(v) = req.phone.filter(|v| !v.trim().is_empty()) {
        sets.push("phone".into());
        values.push(v.trim().to_string());
    }
    if let Some(v) = req.address {
        sets.push("address".into());
        values.push(v);
    }
    if let Some(v) = req.reg_number {
        sets.push("reg_number".into());
        values.push(v);
    }
    if sets.is_empty() {
        return Err(CentralError::Api(netcore_api::ApiError::validation(
            "nothing to update",
        )));
    }

    let assignments = sets
        .iter()
        .enumerate()
        .map(|(i, column)| format!("{column} = ${}", i + 1))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "UPDATE businesses SET {assignments} WHERE id = ${}",
        values.len() + 1
    );
    let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
        Vec::with_capacity(values.len() + 1);
    for v in &values {
        params.push(v);
    }
    params.push(&id);

    let pg = state.pg.as_ref().expect("postgres backend");
    pg.execute(&sql, &params).await?;
    state
        .audit_pg(
            Some(&user),
            Some(&id),
            "business.updated",
            Some(&id),
            None,
            None,
        )
        .await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn set_business_status(
    state: AppState,
    user: AuthUser,
    id: String,
    req: StatusRequest,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageBusinesses)?;
    state.require_platform_scope(&user)?;
    let allowed = ["active", "suspended", "closed", "pending_verification"];
    if !allowed.contains(&req.status.as_str()) {
        return Err(CentralError::Api(netcore_api::ApiError::validation(
            "unknown business status",
        )));
    }
    let pg = state.pg.as_ref().expect("postgres backend");
    let changed = pg
        .execute(
            "UPDATE businesses SET status = $1 WHERE id = $2",
            &[&req.status, &id],
        )
        .await?;
    if changed == 0 {
        return Err(CentralError::Api(netcore_api::ApiError::not_found(
            "business not found",
        )));
    }
    state
        .audit_pg(
            Some(&user),
            Some(&id),
            "business.status",
            Some(&id),
            Some(&format!("{} {}", req.status, req.note.unwrap_or_default())),
            None,
        )
        .await;
    Ok(Json(json!({ "ok": true, "status": req.status })))
}

pub async fn list_routers(
    state: AppState,
    user: AuthUser,
    q: RouterQuery,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewMonitoring)?;
    state.require_platform_scope(&user)?;
    let pg = state.pg.as_ref().expect("postgres backend");
    let (offset, limit) = q.page.bounded();
    let status = q.status.as_deref();

    let rows = pg
        .query(
            "SELECT r.id, r.business_id, b.name, r.installation_id, r.name, r.version,
                    r.status, r.last_seen_at, r.created_at
             FROM registered_routers r JOIN businesses b ON b.id = r.business_id
             WHERE ($1::text IS NULL OR r.status = $1)
             ORDER BY r.created_at DESC LIMIT $2 OFFSET $3",
            &[&status, &limit, &offset],
        )
        .await?;
    let rows = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<_, String>(0),
                "business_id": r.get::<_, String>(1),
                "business_name": r.get::<_, String>(2),
                "installation_id": r.get::<_, String>(3),
                "name": r.get::<_, String>(4),
                "version": r.get::<_, Option<String>>(5),
                "status": r.get::<_, String>(6),
                "last_seen_at": opt_ts(&r, 7),
                "created_at": ts(&r, 8),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(
        json!({ "routers": rows, "offset": offset, "limit": limit }),
    ))
}

pub async fn list_audit(
    state: AppState,
    user: AuthUser,
    q: AuditQuery,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewAudit)?;
    state.require_platform_scope(&user)?;
    let pg = state.pg.as_ref().expect("postgres backend");
    let limit = q.limit.clamp(1, 500);
    let action = q.action.as_deref();

    let rows = pg
        .query(
            "SELECT id, business_id, actor_name, role, action, target, detail, ip, created_at
             FROM audit_log
             WHERE ($1::text IS NULL OR action = $1)
             ORDER BY created_at DESC LIMIT $2",
            &[&action, &limit],
        )
        .await?;
    let rows = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<_, String>(0),
                "business_id": r.get::<_, Option<String>>(1),
                "actor": r.get::<_, String>(2),
                "role": r.get::<_, String>(3),
                "action": r.get::<_, String>(4),
                "target": r.get::<_, Option<String>>(5),
                "detail": r.get::<_, Option<String>>(6),
                "ip": r.get::<_, Option<String>>(7),
                "created_at": ts(&r, 8),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "entries": rows })))
}

pub async fn list_tickets(state: AppState, user: AuthUser) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewMonitoring)?;
    state.require_platform_scope(&user)?;
    let pg = state.pg.as_ref().expect("postgres backend");
    let rows = pg
        .query(
            "SELECT t.id, t.business_id, b.name, t.subject, t.status, t.created_by,
                    t.created_at, t.updated_at
             FROM support_tickets t JOIN businesses b ON b.id = t.business_id
             ORDER BY t.updated_at DESC LIMIT 200",
            &[],
        )
        .await?;
    let rows = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<_, String>(0),
                "business_id": r.get::<_, String>(1),
                "business_name": r.get::<_, String>(2),
                "subject": r.get::<_, String>(3),
                "status": r.get::<_, String>(4),
                "created_by": r.get::<_, String>(5),
                "created_at": ts(&r, 6),
                "updated_at": ts(&r, 7),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "tickets": rows })))
}

pub async fn create_ticket(
    state: AppState,
    user: AuthUser,
    req: NewTicket,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageSupport)?;
    state.require_platform_scope(&user)?;
    let Some(business_id) = req.business_id.clone() else {
        return Err(CentralError::Api(netcore_api::ApiError::validation(
            "business_id is required for platform staff",
        )));
    };
    if req.subject.trim().is_empty() || req.body.trim().is_empty() {
        return Err(CentralError::Api(netcore_api::ApiError::validation(
            "subject and body are required",
        )));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let pg = state.pg.as_ref().expect("postgres backend");
    pg.execute(
        "INSERT INTO support_tickets
         (id, business_id, subject, body, status, created_by)
         VALUES ($1, $2, $3, $4, 'open', $5)",
        &[
            &id,
            &business_id,
            &req.subject.trim(),
            &req.body.trim(),
            &user.user_id,
        ],
    )
    .await?;
    state
        .audit_pg(
            Some(&user),
            Some(&business_id),
            "support.ticket_opened",
            Some(&id),
            Some(req.subject.trim()),
            None,
        )
        .await;
    Ok(Json(json!({ "id": id, "status": "open" })))
}

pub async fn get_ticket(
    state: AppState,
    user: AuthUser,
    id: String,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewMonitoring)?;
    state.require_platform_scope(&user)?;
    let pg = state.pg.as_ref().expect("postgres backend");
    let Some(r) = pg
        .query_opt(
            "SELECT t.id, t.business_id, b.name, t.subject, t.body, t.status,
                    t.created_by, t.created_at, t.updated_at
             FROM support_tickets t JOIN businesses b ON b.id = t.business_id
             WHERE t.id = $1",
            &[&id],
        )
        .await?
    else {
        return Err(CentralError::Api(netcore_api::ApiError::not_found(
            "ticket not found",
        )));
    };
    let ticket = json!({
        "id": r.get::<_, String>(0),
        "business_id": r.get::<_, String>(1),
        "business_name": r.get::<_, String>(2),
        "subject": r.get::<_, String>(3),
        "body": r.get::<_, String>(4),
        "status": r.get::<_, String>(5),
        "created_by": r.get::<_, String>(6),
        "created_at": ts(&r, 7),
        "updated_at": ts(&r, 8),
    });
    Ok(Json(json!({ "ticket": ticket })))
}

pub async fn patch_ticket(
    state: AppState,
    user: AuthUser,
    id: String,
    req: TicketPatch,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageSupport)?;
    state.require_platform_scope(&user)?;
    let allowed = ["open", "pending", "resolved", "closed"];
    if !allowed.contains(&req.status.as_str()) {
        return Err(CentralError::Api(netcore_api::ApiError::validation(
            "unknown ticket status",
        )));
    }
    let pg = state.pg.as_ref().expect("postgres backend");
    let changed = pg
        .execute(
            "UPDATE support_tickets SET status = $1, updated_at = now() WHERE id = $2",
            &[&req.status, &id],
        )
        .await?;
    if changed == 0 {
        return Err(CentralError::Api(netcore_api::ApiError::not_found(
            "ticket not found",
        )));
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn get_settings(state: AppState, user: AuthUser) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewMonitoring)?;
    state.require_platform_scope(&user)?;
    let pg = state.pg.as_ref().expect("postgres backend");
    let rows = pg
        .query(
            "SELECT key, value, updated_at FROM settings ORDER BY key",
            &[],
        )
        .await?;
    let rows = rows
        .into_iter()
        .map(|r| {
            json!({
                "key": r.get::<_, String>(0),
                "value": r.get::<_, String>(1),
                "updated_at": ts(&r, 2),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "settings": rows })))
}

pub async fn put_settings(
    state: AppState,
    user: AuthUser,
    req: SettingsUpdate,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManagePlatformSettings)?;
    state.require_platform_scope(&user)?;
    let mut entries: Vec<(String, String)> = req.settings.into_iter().collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let pg = state.pg.as_ref().expect("postgres backend");
    pg.set_settings(&entries).await?;
    state
        .audit_pg(Some(&user), None, "settings.updated", None, None, None)
        .await;
    Ok(Json(json!({ "ok": true })))
}
