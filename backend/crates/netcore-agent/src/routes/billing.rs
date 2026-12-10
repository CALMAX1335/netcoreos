use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::json;

use netcore_api::auth::AuthUser;
use netcore_api::ApiError;
use netcore_core::billing::{InternetPackage, PackageKind, Subscription, SubscriptionState};
use netcore_core::invoice::{Invoice as CoreInvoice, InvoiceLine, InvoiceSequence, InvoiceStatus};
use netcore_core::license::Feature;
use netcore_core::money::Money;
use netcore_core::payments::{PaymentIntent, PaymentMethod};

use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/billing/customers", get(customers).post(customer_create))
        .route(
            "/billing/customers/:id",
            get(customer_get)
                .patch(customer_update)
                .delete(customer_delete),
        )
        .route("/billing/packages", get(packages).post(package_create))
        .route("/billing/packages/:id", patch(package_update))
        .route(
            "/billing/subscriptions",
            get(subscriptions).post(subscription_create),
        )
        .route(
            "/billing/subscriptions/:id/cancel",
            post(subscription_cancel),
        )
        .route(
            "/billing/subscriptions/:id/activate",
            post(subscription_activate),
        )
        .route("/billing/invoices", get(invoices).post(invoice_create))
        .route("/billing/invoices/:id", get(invoice_get))
        .route("/billing/invoices/:id/issue", post(invoice_issue))
        .route("/billing/invoices/:id/payments", post(payment_record))
        .route("/billing/payments", get(payments))
        .route("/billing/expenses", get(expenses).post(expense_create))
        .route("/billing/expenses/:id", delete(expense_delete))
        .route("/billing/reports/summary", get(report_summary))
        .route("/billing/reports/collections", get(report_collections))
        .route("/billing/renewals/run", post(run_renewals))
        .route("/billing/sms/wallet", get(sms_wallet))
        .route("/billing/sms/messages", get(sms_messages))
        .route("/billing/sms/send", post(sms_send))
}

fn now_iso() -> String {
    Utc::now().to_rfc3339()
}

fn today() -> NaiveDate {
    Utc::now().date_naive()
}

fn parse_date(s: &str) -> Result<NaiveDate, ApiError> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map_err(|_| ApiError::validation("date must be YYYY-MM-DD"))
}

// ---------------------------------------------------------------------------
// Customers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ListQuery {
    search: Option<String>,
    limit: Option<i64>,
}

async fn customers(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<ListQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewSubscribers)?;
    let limit = q.limit.unwrap_or(200).clamp(1, 500);
    let search = q.search.unwrap_or_default();
    let like = format!("%{}%", search);
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, account_number, full_name, phone, email, address, status, created_at
                 FROM customers
                 WHERE (?1 = '' OR full_name LIKE ?2 OR phone LIKE ?2 OR account_number LIKE ?2)
                 ORDER BY created_at DESC LIMIT ?3",
            )?;
            let rows = stmt
                .query_map(rusqlite::params![search, like, limit], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "account_number": r.get::<_, String>(1)?,
                        "full_name": r.get::<_, String>(2)?,
                        "phone": r.get::<_, String>(3)?,
                        "email": r.get::<_, Option<String>>(4)?,
                        "address": r.get::<_, Option<String>>(5)?,
                        "status": r.get::<_, String>(6)?,
                        "created_at": r.get::<_, String>(7)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"customers": items})))
}

#[derive(Deserialize)]
struct NewCustomer {
    full_name: String,
    phone: String,
    email: Option<String>,
    address: Option<String>,
    gps: Option<String>,
    installation_date: Option<String>,
    notes: Option<String>,
}

async fn customer_create(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<NewCustomer>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageSubscribers)?;
    let name = body.full_name.trim();
    if name.len() < 2 || name.len() > 120 {
        return Err(ApiError::validation("full_name must be 2-120 characters"));
    }
    let phone = body.phone.trim();
    if phone.len() < 7
        || phone.len() > 20
        || !phone
            .chars()
            .all(|c| c.is_ascii_digit() || "+ -()".contains(c))
    {
        return Err(ApiError::validation("phone is not a valid number"));
    }
    if let Some(email) = &body.email {
        if !email.trim().is_empty() && (!email.contains('@') || email.len() > 120) {
            return Err(ApiError::validation("email is not valid"));
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let account = format!("ACC-{:06}", rand::random::<u32>() % 1_000_000);
    let now = now_iso();
    state
        .db
        .with_conn(|c| {
            c.execute(
                "INSERT INTO customers
                 (id, tenant_id, account_number, full_name, phone, email, address, gps, installation_date, status, notes, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'active', ?10, ?11)",
                rusqlite::params![
                    id, state.tenant, account, name, phone, body.email, body.address,
                    body.gps, body.installation_date, body.notes, now
                ],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(
        Some(&user),
        "customer.create",
        Some(&account),
        Some(name),
        None,
    );
    Ok(Json(json!({"id": id, "account_number": account})))
}

async fn customer_get(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewSubscribers)?;
    let customer = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT id, account_number, full_name, phone, email, address, gps, installation_date, status, notes, created_at
                 FROM customers WHERE id = ?1",
                [&id],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "account_number": r.get::<_, String>(1)?,
                        "full_name": r.get::<_, String>(2)?,
                        "phone": r.get::<_, String>(3)?,
                        "email": r.get::<_, Option<String>>(4)?,
                        "address": r.get::<_, Option<String>>(5)?,
                        "gps": r.get::<_, Option<String>>(6)?,
                        "installation_date": r.get::<_, Option<String>>(7)?,
                        "status": r.get::<_, String>(8)?,
                        "notes": r.get::<_, Option<String>>(9)?,
                        "created_at": r.get::<_, String>(10)?,
                    }))
                },
            )
        })
        .map_err(|_| ApiError::not_found("customer not found"))?;

    let subs = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT s.id, p.id, p.name, p.price_cents, s.state, s.current_period_end, s.auto_renew
                 FROM subscriptions s JOIN internet_packages p ON p.id = s.package_id
                 WHERE s.customer_id = ?1 ORDER BY s.created_at DESC",
            )?;
            let rows = stmt
                .query_map([&id], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "package_id": r.get::<_, String>(1)?,
                        "package": r.get::<_, String>(2)?,
                        "price_cents": r.get::<_, i64>(3)?,
                        "state": r.get::<_, String>(4)?,
                        "period_end": r.get::<_, String>(5)?,
                        "auto_renew": r.get::<_, i64>(6)? == 1,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;

    let invoice_list = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT i.id, i.number, i.status, i.due_date, i.amount_paid_cents,
                        COALESCE((SELECT SUM(l.quantity*l.unit_price_cents) FROM invoice_lines l WHERE l.invoice_id = i.id),0)
                 FROM invoices i WHERE i.customer_id = ?1 ORDER BY i.created_at DESC LIMIT 50",
            )?;
            let rows = stmt
                .query_map([&id], |r| {
                    let total: i64 = r.get(5)?;
                    let paid: i64 = r.get(4)?;
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "number": r.get::<_, String>(1)?,
                        "status": r.get::<_, String>(2)?,
                        "due_date": r.get::<_, String>(3)?,
                        "total_cents": total,
                        "paid_cents": paid,
                        "balance_cents": total - paid,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;

    Ok(Json(json!({
        "customer": customer,
        "subscriptions": subs,
        "invoices": invoice_list,
    })))
}

#[derive(Deserialize)]
struct CustomerPatch {
    full_name: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    address: Option<String>,
    status: Option<String>,
    notes: Option<String>,
}

async fn customer_update(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<CustomerPatch>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageSubscribers)?;
    if let Some(s) = &body.status {
        if !["active", "suspended", "closed", "pending"].contains(&s.as_str()) {
            return Err(ApiError::validation("invalid customer status"));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE customers SET status = ?1 WHERE id = ?2",
                    rusqlite::params![s, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(name) = &body.full_name {
        if name.trim().len() < 2 {
            return Err(ApiError::validation("name too short"));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE customers SET full_name = ?1 WHERE id = ?2",
                    rusqlite::params![name.trim(), id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(phone) = &body.phone {
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE customers SET phone = ?1 WHERE id = ?2",
                    rusqlite::params![phone.trim(), id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(email) = &body.email {
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE customers SET email = ?1 WHERE id = ?2",
                    rusqlite::params![email, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(address) = &body.address {
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE customers SET address = ?1 WHERE id = ?2",
                    rusqlite::params![address, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(notes) = &body.notes {
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE customers SET notes = ?1 WHERE id = ?2",
                    rusqlite::params![notes, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    state.audit(Some(&user), "customer.update", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

async fn customer_delete(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageSubscribers)?;
    let invoices: i64 = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM invoices WHERE customer_id = ?1",
                [&id],
                |r| r.get(0),
            )
        })
        .map_err(ApiError::from)?;
    if invoices > 0 {
        return Err(ApiError::conflict(
            "customer has invoices; close the account instead of deleting it",
        ));
    }
    state
        .db
        .with_conn(|c| c.execute("DELETE FROM customers WHERE id = ?1", [&id]))
        .map_err(ApiError::from)?;
    state.audit(Some(&user), "customer.delete", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------
// Packages
// ---------------------------------------------------------------------------

async fn packages(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewBilling)?;
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, name, kind, price_cents, currency, period_days, data_cap_mb,
                        down_kbps, up_kbps, grace_days, active
                 FROM internet_packages ORDER BY price_cents",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "kind": r.get::<_, String>(2)?,
                        "price_cents": r.get::<_, i64>(3)?,
                        "currency": r.get::<_, String>(4)?,
                        "period_days": r.get::<_, i64>(5)?,
                        "data_cap_mb": r.get::<_, Option<i64>>(6)?,
                        "down_kbps": r.get::<_, i64>(7)?,
                        "up_kbps": r.get::<_, i64>(8)?,
                        "grace_days": r.get::<_, i64>(9)?,
                        "active": r.get::<_, i64>(10)? == 1,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"packages": items})))
}

#[derive(Deserialize)]
struct NewPackage {
    name: String,
    kind: String,
    price_cents: i64,
    #[serde(default = "default_currency")]
    currency: String,
    period_days: u32,
    data_cap_mb: Option<u64>,
    down_kbps: u32,
    up_kbps: u32,
    #[serde(default = "default_grace")]
    grace_days: u32,
}

fn default_currency() -> String {
    "KES".into()
}
fn default_grace() -> u32 {
    3
}

async fn package_create(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<NewPackage>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManagePackages)?;
    state.require_feature(Feature::Billing)?;
    let kind = match body.kind.as_str() {
        "hotspot" => PackageKind::Hotspot,
        "pppoe" => PackageKind::Pppoe,
        "static" => PackageKind::Static,
        _ => {
            return Err(ApiError::validation(
                "kind must be hotspot, pppoe or static",
            ))
        }
    };
    let pkg = InternetPackage {
        id: uuid::Uuid::new_v4().to_string(),
        tenant_id: state.tenant.clone(),
        name: body.name.trim().to_string(),
        kind,
        price: Money(body.price_cents),
        currency: body.currency.clone(),
        period_days: body.period_days,
        data_cap_mb: body.data_cap_mb,
        down_kbps: body.down_kbps,
        up_kbps: body.up_kbps,
        grace_days: body.grace_days,
        active: true,
    };
    pkg.validate().map_err(ApiError::from)?;
    let kind_str = match kind {
        PackageKind::Hotspot => "hotspot",
        PackageKind::Pppoe => "pppoe",
        PackageKind::Static => "static",
    };
    let created = now_iso();
    state
        .db
        .with_conn(|c| {
            c.execute(
                "INSERT INTO internet_packages
                 (id, tenant_id, name, kind, price_cents, currency, period_days, data_cap_mb,
                  down_kbps, up_kbps, grace_days, active, created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,1,?12)",
                rusqlite::params![
                    pkg.id,
                    state.tenant,
                    pkg.name,
                    kind_str,
                    pkg.price.cents(),
                    pkg.currency,
                    pkg.period_days,
                    pkg.data_cap_mb,
                    pkg.down_kbps,
                    pkg.up_kbps,
                    pkg.grace_days,
                    created
                ],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(
        Some(&user),
        "package.create",
        Some(&pkg.id),
        Some(&pkg.name),
        None,
    );
    Ok(Json(json!({"id": pkg.id, "name": pkg.name})))
}

#[derive(Deserialize)]
struct PackagePatch {
    name: Option<String>,
    price_cents: Option<i64>,
    down_kbps: Option<u32>,
    up_kbps: Option<u32>,
    grace_days: Option<u32>,
    active: Option<bool>,
}

async fn package_update(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<PackagePatch>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManagePackages)?;
    state.require_feature(Feature::Billing)?;
    if let Some(price) = body.price_cents {
        if price < 0 {
            return Err(ApiError::validation("price cannot be negative"));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE internet_packages SET price_cents = ?1 WHERE id = ?2",
                    rusqlite::params![price, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(name) = &body.name {
        if name.trim().is_empty() {
            return Err(ApiError::validation("name is required"));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE internet_packages SET name = ?1 WHERE id = ?2",
                    rusqlite::params![name.trim(), id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(kbps) = body.down_kbps {
        if kbps == 0 {
            return Err(ApiError::validation("down_kbps must be positive"));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE internet_packages SET down_kbps = ?1 WHERE id = ?2",
                    rusqlite::params![kbps, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(kbps) = body.up_kbps {
        if kbps == 0 {
            return Err(ApiError::validation("up_kbps must be positive"));
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE internet_packages SET up_kbps = ?1 WHERE id = ?2",
                    rusqlite::params![kbps, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(grace) = body.grace_days {
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE internet_packages SET grace_days = ?1 WHERE id = ?2",
                    rusqlite::params![grace, id],
                )
            })
            .map_err(ApiError::from)?;
    }
    if let Some(active) = body.active {
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE internet_packages SET active = ?1 WHERE id = ?2",
                    rusqlite::params![i64::from(active), id],
                )
            })
            .map_err(ApiError::from)?;
    }
    state.audit(Some(&user), "package.update", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------
// Subscriptions
// ---------------------------------------------------------------------------

async fn subscriptions(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewBilling)?;
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT s.id, c.full_name, c.account_number, p.name, s.state,
                        s.current_period_start, s.current_period_end, s.grace_days, s.auto_renew
                 FROM subscriptions s
                 JOIN customers c ON c.id = s.customer_id
                 JOIN internet_packages p ON p.id = s.package_id
                 ORDER BY s.created_at DESC",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "customer": r.get::<_, String>(1)?,
                        "account_number": r.get::<_, String>(2)?,
                        "package": r.get::<_, String>(3)?,
                        "state": r.get::<_, String>(4)?,
                        "period_start": r.get::<_, String>(5)?,
                        "period_end": r.get::<_, String>(6)?,
                        "grace_days": r.get::<_, i64>(7)?,
                        "auto_renew": r.get::<_, i64>(8)? == 1,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"subscriptions": items})))
}

#[derive(Deserialize)]
struct NewSubscription {
    customer_id: String,
    package_id: String,
    start_date: Option<String>,
}

async fn subscription_create(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<NewSubscription>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageSubscribers)?;
    state.require_feature(Feature::Billing)?;
    let start = match &body.start_date {
        Some(s) => parse_date(s)?,
        None => today(),
    };
    let pkg: (i64, i64) = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT period_days, grace_days FROM internet_packages WHERE id = ?1 AND active = 1",
                [&body.package_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .map_err(|_| ApiError::not_found("package not found or inactive"))?;
    let exists: i64 = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM customers WHERE id = ?1",
                [&body.customer_id],
                |r| r.get(0),
            )
        })
        .map_err(ApiError::from)?;
    if exists == 0 {
        return Err(ApiError::not_found("customer not found"));
    }
    let sub = Subscription::new(
        uuid::Uuid::new_v4().to_string(),
        state.tenant.clone(),
        body.customer_id,
        body.package_id,
        start,
        pkg.0 as u32,
        pkg.1 as u32,
    );
    state
        .db
        .with_conn(|c| {
            c.execute(
                "INSERT INTO subscriptions
                 (id, tenant_id, customer_id, package_id, state, current_period_start,
                  current_period_end, grace_days, auto_renew, created_at)
                 VALUES (?1,?2,?3,?4,'pending',?5,?6,?7,1,?8)",
                rusqlite::params![
                    sub.id,
                    state.tenant,
                    sub.customer_id,
                    sub.package_id,
                    sub.current_period_start.to_string(),
                    sub.current_period_end.to_string(),
                    sub.grace_days,
                    now_iso()
                ],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(
        Some(&user),
        "subscription.create",
        Some(&sub.id),
        None,
        None,
    );
    Ok(Json(json!({
        "id": sub.id,
        "state": "pending",
        "period_start": sub.current_period_start.to_string(),
        "period_end": sub.current_period_end.to_string(),
        "next": "create and issue an invoice, then record a verified payment to activate"
    })))
}

async fn subscription_cancel(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageSubscribers)?;
    state.require_feature(Feature::Billing)?;
    let changed = state
        .db
        .with_conn(|c| {
            c.execute(
                "UPDATE subscriptions SET state = 'cancelled', auto_renew = 0
                 WHERE id = ?1 AND state <> 'cancelled'",
                [&id],
            )
        })
        .map_err(ApiError::from)?;
    if changed == 0 {
        return Err(ApiError::not_found(
            "subscription not found or already cancelled",
        ));
    }
    state.audit(Some(&user), "subscription.cancel", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

async fn subscription_activate(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageSubscribers)?;
    state.require_feature(Feature::Billing)?;
    let paid: i64 = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM invoices WHERE subscription_id = ?1 AND status = 'paid'",
                [&id],
                |r| r.get(0),
            )
        })
        .map_err(ApiError::from)?;
    if paid == 0 {
        return Err(ApiError::forbidden(
            "activation requires a paid invoice for this subscription",
        ));
    }
    let changed = state
        .db
        .with_conn(|c| {
            c.execute(
                "UPDATE subscriptions SET state = 'active'
                 WHERE id = ?1 AND state IN ('pending','expired','suspended','grace')",
                [&id],
            )
        })
        .map_err(ApiError::from)?;
    if changed == 0 {
        return Err(ApiError::conflict(
            "subscription is not awaiting activation",
        ));
    }
    state.audit(Some(&user), "subscription.activate", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------
// Invoices
// ---------------------------------------------------------------------------

async fn invoices(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<ListQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewBilling)?;
    let limit = q.limit.unwrap_or(200).clamp(1, 500);
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT i.id, i.number, c.full_name, i.status, i.issue_date, i.due_date,
                        i.amount_paid_cents,
                        COALESCE((SELECT SUM(l.quantity*l.unit_price_cents) FROM invoice_lines l WHERE l.invoice_id = i.id),0)
                 FROM invoices i JOIN customers c ON c.id = i.customer_id
                 ORDER BY i.created_at DESC LIMIT ?1",
            )?;
            let rows = stmt
                .query_map([limit], |r| {
                    let paid: i64 = r.get(6)?;
                    let total: i64 = r.get(7)?;
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "number": r.get::<_, String>(1)?,
                        "customer": r.get::<_, String>(2)?,
                        "status": r.get::<_, String>(3)?,
                        "issue_date": r.get::<_, String>(4)?,
                        "due_date": r.get::<_, String>(5)?,
                        "total_cents": total,
                        "paid_cents": paid,
                        "balance_cents": total - paid,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"invoices": items})))
}

#[derive(Deserialize)]
struct NewInvoiceLine {
    description: String,
    quantity: u32,
    unit_price_cents: i64,
}

#[derive(Deserialize)]
struct NewInvoice {
    customer_id: String,
    subscription_id: Option<String>,
    #[serde(default = "default_due_days")]
    due_days: i64,
    lines: Vec<NewInvoiceLine>,
    notes: Option<String>,
}

fn default_due_days() -> i64 {
    7
}

async fn invoice_create(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<NewInvoice>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageInvoices)?;
    state.require_feature(Feature::Billing)?;
    if body.lines.is_empty() || body.lines.len() > 50 {
        return Err(ApiError::validation("invoice needs 1-50 lines"));
    }
    if body.due_days < 0 || body.due_days > 365 {
        return Err(ApiError::validation("due_days must be 0-365"));
    }
    let exists: i64 = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM customers WHERE id = ?1",
                [&body.customer_id],
                |r| r.get(0),
            )
        })
        .map_err(ApiError::from)?;
    if exists == 0 {
        return Err(ApiError::not_found("customer not found"));
    }
    let date = today();
    let prefix = format!("NC-{:04}{:02}", date.year(), date.month());
    let seq_num: i64 = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM invoices WHERE number LIKE ?1",
                [format!("{}-%", prefix)],
                |r| r.get(0),
            )
        })
        .map_err(ApiError::from)?;
    let mut seq = InvoiceSequence::new("NC", date, (seq_num + 1) as u64);
    let number = seq.next_number();

    let lines: Vec<InvoiceLine> = body
        .lines
        .iter()
        .map(|l| InvoiceLine {
            description: l.description.clone(),
            quantity: l.quantity,
            unit_price: Money(l.unit_price_cents),
        })
        .collect();
    let mut inv = CoreInvoice {
        id: uuid::Uuid::new_v4().to_string(),
        tenant_id: state.tenant.clone(),
        customer_id: body.customer_id.clone(),
        number: number.clone(),
        currency: "KES".into(),
        lines,
        amount_paid: Money::ZERO,
        status: InvoiceStatus::Draft,
        issue_date: date,
        due_date: date + Duration::days(body.due_days.max(0)),
        subscription_id: body.subscription_id.clone(),
        notes: body.notes.clone(),
    };
    inv.issue(date).map_err(ApiError::from)?;
    let total = inv.total().map_err(ApiError::from)?;
    let inv_id = inv.id.clone();
    state
        .db
        .with_conn(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO invoices
                 (id, tenant_id, customer_id, subscription_id, number, currency, status,
                  issue_date, due_date, amount_paid_cents, notes, created_at)
                 VALUES (?1,?2,?3,?4,?5,'KES','issued',?6,?7,0,?8,?9)",
                rusqlite::params![
                    inv_id, state.tenant, body.customer_id, body.subscription_id, number,
                    date.to_string(), inv.due_date.to_string(), body.notes, now_iso()
                ],
            )?;
            for (i, line) in body.lines.iter().enumerate() {
                tx.execute(
                    "INSERT INTO invoice_lines (id, invoice_id, description, quantity, unit_price_cents)
                     VALUES (?1,?2,?3,?4,?5)",
                    rusqlite::params![
                        format!("{}-{}", inv_id, i), inv_id, line.description, line.quantity, line.unit_price_cents
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .map_err(ApiError::from)?;
    state.audit(
        Some(&user),
        "invoice.create",
        Some(&number),
        Some(&format!("{}", total)),
        None,
    );
    Ok(Json(json!({
        "id": inv_id,
        "number": number,
        "status": "issued",
        "total_cents": total.cents(),
        "due_date": inv.due_date.to_string(),
    })))
}

async fn invoice_get(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewBilling)?;
    let inv = state
        .db
        .with_conn(|c| {
            let head = c.query_row(
                "SELECT i.id, i.number, i.customer_id, c.full_name, i.status, i.issue_date,
                        i.due_date, i.amount_paid_cents, i.notes
                 FROM invoices i JOIN customers c ON c.id = i.customer_id WHERE i.id = ?1",
                [&id],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "number": r.get::<_, String>(1)?,
                        "customer_id": r.get::<_, String>(2)?,
                        "customer": r.get::<_, String>(3)?,
                        "status": r.get::<_, String>(4)?,
                        "issue_date": r.get::<_, String>(5)?,
                        "due_date": r.get::<_, String>(6)?,
                        "paid_cents": r.get::<_, i64>(7)?,
                        "notes": r.get::<_, Option<String>>(8)?,
                    }))
                },
            )?;
            let mut stmt = c.prepare(
                "SELECT description, quantity, unit_price_cents FROM invoice_lines WHERE invoice_id = ?1",
            )?;
            let lines = stmt
                .query_map([&id], |r| {
                    Ok(json!({
                        "description": r.get::<_, String>(0)?,
                        "quantity": r.get::<_, i64>(1)?,
                        "unit_price_cents": r.get::<_, i64>(2)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((head, lines))
        })
        .map_err(|_| ApiError::not_found("invoice not found"))?;
    Ok(Json(json!({"invoice": inv.0, "lines": inv.1})))
}

async fn invoice_issue(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageInvoices)?;
    state.require_feature(Feature::Billing)?;
    let changed = state
        .db
        .with_conn(|c| {
            c.execute(
                "UPDATE invoices SET status = 'issued' WHERE id = ?1 AND status = 'draft'",
                [&id],
            )
        })
        .map_err(ApiError::from)?;
    if changed == 0 {
        return Err(ApiError::conflict("invoice is not a draft"));
    }
    state.audit(Some(&user), "invoice.issue", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------
// Payments
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct PaymentRequest {
    amount_cents: i64,
    method: String,
    reference: Option<String>,
    idempotency_key: String,
    note: Option<String>,
}

async fn payment_record(
    State(state): State<AppState>,
    user: AuthUser,
    Path(invoice_id): Path<String>,
    Json(body): Json<PaymentRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::RecordPayments)?;
    state.require_feature(Feature::Billing)?;
    if body.idempotency_key.trim().len() < 8 {
        return Err(ApiError::validation(
            "idempotency_key must be at least 8 characters",
        ));
    }

    // Idempotent replay: return the existing record, never a second credit.
    let existing: Option<(String, String, i64, String)> = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT id, status, amount_cents, receipt_number FROM payments
                 WHERE idempotency_key = ?1",
                [&body.idempotency_key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
        })
        .map_err(ApiError::from)?;
    if let Some((id, status, amount, receipt)) = existing {
        return Ok(Json(json!({
            "id": id, "status": status, "amount_cents": amount, "receipt_number": receipt,
            "idempotent_replay": true
        })));
    }

    let method = match body.method.as_str() {
        "cash" => PaymentMethod::Cash,
        "bank_transfer" => PaymentMethod::BankTransfer,
        "mpesa_manual" => PaymentMethod::MpesaManual,
        "mpesa_stk" | "paywave" => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "gateway_verification_required",
                "electronic payments must be confirmed by server-side gateway verification, not recorded manually",
            ))
        }
        _ => return Err(ApiError::validation("unsupported payment method")),
    };

    // Load the invoice and its lines, rebuild it as a domain object.
    let (status_str, due, issue, paid_cents, lines) = state
        .db
        .with_conn(|c| {
            let head = c.query_row(
                "SELECT status, due_date, issue_date, amount_paid_cents FROM invoices WHERE id = ?1",
                [&invoice_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )?;
            let mut stmt = c.prepare(
                "SELECT description, quantity, unit_price_cents FROM invoice_lines WHERE invoice_id = ?1",
            )?;
            let lines = stmt
                .query_map([&invoice_id], |r| {
                    Ok(InvoiceLine {
                        description: r.get(0)?,
                        quantity: r.get::<_, i64>(1)? as u32,
                        unit_price: Money(r.get(2)?),
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((head.0, head.1, head.2, head.3, lines))
        })
        .map_err(|_| ApiError::not_found("invoice not found"))?;

    let status = match status_str.as_str() {
        "issued" => InvoiceStatus::Issued,
        "partially_paid" => InvoiceStatus::PartiallyPaid,
        "paid" => InvoiceStatus::Paid,
        "overdue" => InvoiceStatus::Overdue,
        "draft" => InvoiceStatus::Draft,
        "void" => InvoiceStatus::Void,
        _ => return Err(ApiError::internal("stored invoice status invalid")),
    };
    let mut inv = CoreInvoice {
        id: invoice_id.clone(),
        tenant_id: state.tenant.clone(),
        customer_id: String::new(),
        number: String::new(),
        currency: "KES".into(),
        lines,
        amount_paid: Money(paid_cents),
        status,
        issue_date: NaiveDate::parse_from_str(&issue, "%Y-%m-%d").unwrap_or(today()),
        due_date: NaiveDate::parse_from_str(&due, "%Y-%m-%d").unwrap_or(today()),
        subscription_id: None,
        notes: None,
    };

    let mut intent = PaymentIntent::new(
        uuid::Uuid::new_v4().to_string(),
        state.tenant.clone(),
        invoice_id.clone(),
        Money(body.amount_cents),
        method,
        body.idempotency_key.clone(),
        Utc::now(),
    )?;
    let verification = netcore_core::payments::GatewayVerification {
        verified: true,
        gateway: "manual".into(),
        external_ref: body
            .reference
            .clone()
            .filter(|r| !r.trim().is_empty())
            .unwrap_or_else(|| format!("MAN-{}", &uuid::Uuid::new_v4().to_string()[..8])),
        amount: Money(body.amount_cents),
        paid_at: Utc::now(),
        result_code: "manual-confirmed".into(),
    };
    let payment = intent
        .confirm(verification, Utc::now())
        .map_err(ApiError::from)?;
    let remaining = inv
        .apply_payment(Money(body.amount_cents))
        .map_err(ApiError::from)?;
    let fully_paid = remaining.is_zero();

    let receipt = format!(
        "RCP-{}-{:06}",
        Utc::now().format("%Y%m"),
        (rand::random::<u32>() % 1_000_000)
    );
    let payment_id = payment.id.clone();
    let paid_at = payment.paid_at.to_rfc3339();
    let reference = payment.external_ref.clone();
    let amount = payment.amount.cents();

    // Persist payment and invoice in one transaction.
    let result = state.db.with_conn(|c| {
        let tx = c.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO payments
             (id, tenant_id, invoice_id, amount_cents, method, status, gateway, external_ref,
              idempotency_key, paid_at, receipt_number, created_by, created_at)
             VALUES (?1,?2,?3,?4,?5,'confirmed','manual',?6,?7,?8,?9,?10,?11)",
            rusqlite::params![
                payment_id, state.tenant, invoice_id, amount, body.method, reference,
                body.idempotency_key, paid_at, receipt, user.user_id, now_iso()
            ],
        )?;
        let new_status = if fully_paid { "paid" } else { "partially_paid" };
        tx.execute(
            "UPDATE invoices SET amount_paid_cents = amount_paid_cents + ?1, status = ?2 WHERE id = ?3",
            rusqlite::params![amount, new_status, invoice_id],
        )?;
        tx.commit()?;
        Ok(())
    });
    match result {
        Ok(()) => {}
        Err(netcore_api::db::DbError::Sqlite(rusqlite::Error::SqliteFailure(e, _)))
            if e.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            return Err(ApiError::conflict("duplicate transaction reference"))
        }
        Err(e) => return Err(ApiError::internal(e.to_string())),
    }

    let mut renewal = json!(null);
    if fully_paid {
        renewal = settle_subscription(&state, &invoice_id).await?;
    }

    state.audit(
        Some(&user),
        "payment.record",
        Some(&receipt),
        Some(&format!("{amount} via {}", body.method)),
        None,
    );

    Ok(Json(json!({
        "id": payment_id,
        "receipt_number": receipt,
        "amount_cents": amount,
        "invoice_status": if fully_paid { "paid" } else { "partially_paid" },
        "balance_cents": remaining.cents(),
        "renewal": renewal,
        "note": body.note,
    })))
}

/// After a fully paid invoice, extend the linked subscription and re-apply
/// access policy. Runs in the request path; idempotent because it only fires
/// when the invoice transitions to paid.
async fn settle_subscription(
    state: &AppState,
    invoice_id: &str,
) -> Result<serde_json::Value, ApiError> {
    let link: Option<(String, String, i64, i64)> = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT i.subscription_id, s.customer_id, p.period_days, p.grace_days
                 FROM invoices i
                 JOIN subscriptions s ON s.id = i.subscription_id
                 JOIN internet_packages p ON p.id = s.package_id
                 WHERE i.id = ?1",
                [invoice_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
        })
        .map_err(ApiError::from)?;

    let Some((sub_id, customer_id, period_days, grace_days)) = link else {
        return Ok(json!(null));
    };

    // Reload the subscription state and apply the renewal using domain rules.
    let (state_str, start, end, pkg_id, down, up): (String, String, String, String, i64, i64) =
        state
            .db
            .with_conn(|c| {
                c.query_row(
                    "SELECT s.state, s.current_period_start, s.current_period_end, s.package_id,
                        p.down_kbps, p.up_kbps
                 FROM subscriptions s JOIN internet_packages p ON p.id = s.package_id
                 WHERE s.id = ?1",
                    [&sub_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
            })
            .map_err(ApiError::from)?;

    let state_enum = match state_str.as_str() {
        "active" => SubscriptionState::Active,
        "grace" => SubscriptionState::Grace,
        "suspended" => SubscriptionState::Suspended,
        "expired" => SubscriptionState::Expired,
        "cancelled" => SubscriptionState::Cancelled,
        _ => SubscriptionState::Pending,
    };
    let mut sub = Subscription {
        id: sub_id.clone(),
        tenant_id: state.tenant.clone(),
        customer_id: customer_id.clone(),
        package_id: pkg_id.clone(),
        state: state_enum,
        current_period_start: NaiveDate::parse_from_str(&start, "%Y-%m-%d").unwrap_or(today()),
        current_period_end: NaiveDate::parse_from_str(&end, "%Y-%m-%d").unwrap_or(today()),
        grace_days: grace_days as u32,
        auto_renew: true,
    };
    let new_end = sub
        .apply_payment(today(), period_days as u32)
        .map_err(ApiError::from)?;
    state
        .db
        .with_conn(|c| {
            c.execute(
                "UPDATE subscriptions SET state = 'active', current_period_start = ?1,
                 current_period_end = ?2 WHERE id = ?3",
                rusqlite::params![
                    sub.current_period_start.to_string(),
                    new_end.to_string(),
                    sub_id
                ],
            )
        })
        .map_err(ApiError::from)?;

    // Reactivate the customer's service records.
    state
        .db
        .with_conn(|c| {
            c.execute(
                "UPDATE customers SET status = 'active' WHERE id = ?1 AND status = 'suspended'",
                [&customer_id],
            )?;
            c.execute(
                "UPDATE pppoe_users SET status = 'active' WHERE customer_id = ?1 AND status = 'suspended'",
                [&customer_id],
            )?;
            c.execute(
                "UPDATE hotspot_users SET status = 'active' WHERE customer_id = ?1 AND status = 'suspended'",
                [&customer_id],
            )?;
            Ok(())
        })
        .map_err(ApiError::from)?;

    let policy = state
        .system
        .apply_subscriber_policy(&customer_id, down as u32, up as u32)
        .await;
    let provisioning = match policy {
        Ok(()) => "applied",
        Err(e) => {
            tracing::warn!(error = %e, "subscriber policy not applied; provisioning pending");
            "pending"
        }
    };

    Ok(json!({
        "subscription_id": sub_id,
        "period_end": new_end.to_string(),
        "state": "active",
        "provisioning": provisioning,
    }))
}

async fn payments(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<ListQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewBilling)?;
    let limit = q.limit.unwrap_or(200).clamp(1, 500);
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT p.id, p.receipt_number, c.full_name, i.number, p.amount_cents,
                        p.method, p.gateway, p.external_ref, p.paid_at, p.status
                 FROM payments p
                 JOIN invoices i ON i.id = p.invoice_id
                 JOIN customers c ON c.id = i.customer_id
                 ORDER BY p.paid_at DESC LIMIT ?1",
            )?;
            let rows = stmt
                .query_map([limit], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "receipt": r.get::<_, String>(1)?,
                        "customer": r.get::<_, String>(2)?,
                        "invoice": r.get::<_, String>(3)?,
                        "amount_cents": r.get::<_, i64>(4)?,
                        "method": r.get::<_, String>(5)?,
                        "gateway": r.get::<_, Option<String>>(6)?,
                        "reference": r.get::<_, Option<String>>(7)?,
                        "paid_at": r.get::<_, String>(8)?,
                        "status": r.get::<_, String>(9)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"payments": items})))
}

// ---------------------------------------------------------------------------
// Expenses
// ---------------------------------------------------------------------------

async fn expenses(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageExpenses)?;
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, category, description, amount_cents, spent_on FROM expenses
                 ORDER BY spent_on DESC LIMIT 500",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "category": r.get::<_, String>(1)?,
                        "description": r.get::<_, String>(2)?,
                        "amount_cents": r.get::<_, i64>(3)?,
                        "spent_on": r.get::<_, String>(4)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"expenses": items})))
}

#[derive(Deserialize)]
struct NewExpense {
    category: String,
    description: String,
    amount_cents: i64,
    spent_on: String,
}

async fn expense_create(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<NewExpense>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageExpenses)?;
    state.require_feature(Feature::Billing)?;
    if body.amount_cents <= 0 {
        return Err(ApiError::validation("amount must be positive"));
    }
    parse_date(&body.spent_on)?;
    let id = uuid::Uuid::new_v4().to_string();
    state
        .db
        .with_conn(|c| {
            c.execute(
                "INSERT INTO expenses (id, tenant_id, category, description, amount_cents, spent_on, created_by, created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                rusqlite::params![
                    id, state.tenant, body.category, body.description, body.amount_cents,
                    body.spent_on, user.user_id, now_iso()
                ],
            )
        })
        .map_err(ApiError::from)?;
    state.audit(
        Some(&user),
        "expense.create",
        Some(&id),
        Some(&body.description),
        None,
    );
    Ok(Json(json!({"id": id})))
}

async fn expense_delete(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageExpenses)?;
    state
        .db
        .with_conn(|c| c.execute("DELETE FROM expenses WHERE id = ?1", [&id]))
        .map_err(ApiError::from)?;
    state.audit(Some(&user), "expense.delete", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------
// Reports
// ---------------------------------------------------------------------------

async fn report_summary(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewReports)?;
    let n = Utc::now();
    let day_start = n
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .to_rfc3339();
    let month_start = NaiveDate::from_ymd_opt(n.year(), n.month(), 1)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .to_rfc3339();
    let year_start = NaiveDate::from_ymd_opt(n.year(), 1, 1)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .to_rfc3339();

    let (today_c, month_c, year_c, month_exp, outstanding, customers, active_subs) = state
        .db
        .with_conn(|c| {
            let sum_payments = |from: &str| -> Result<i64, rusqlite::Error> {
                c.query_row(
                    "SELECT COALESCE(SUM(amount_cents),0) FROM payments
                     WHERE status='confirmed' AND paid_at >= ?1",
                    [from],
                    |r| r.get(0),
                )
            };
            let today_c = sum_payments(&day_start)?;
            let month_c = sum_payments(&month_start)?;
            let year_c = sum_payments(&year_start)?;
            let month_exp: i64 = c.query_row(
                "SELECT COALESCE(SUM(amount_cents),0) FROM expenses WHERE spent_on >= ?1",
                [&month_start[..10]],
                |r| r.get(0),
            )?;
            let outstanding: i64 = c.query_row(
                "SELECT COALESCE((SELECT SUM(l.quantity*l.unit_price_cents) FROM invoice_lines l
                    JOIN invoices i ON i.id=l.invoice_id WHERE i.status IN ('issued','partially_paid','overdue')),0)
                 - COALESCE((SELECT SUM(amount_paid_cents) FROM invoices WHERE status IN ('issued','partially_paid','overdue')),0)",
                [],
                |r| r.get(0),
            )?;
            let customers: i64 = c.query_row("SELECT COUNT(*) FROM customers", [], |r| r.get(0))?;
            let active_subs: i64 = c.query_row(
                "SELECT COUNT(*) FROM subscriptions WHERE state IN ('active','grace')",
                [],
                |r| r.get(0),
            )?;
            Ok((today_c, month_c, year_c, month_exp, outstanding, customers, active_subs))
        })
        .map_err(ApiError::from)?;

    Ok(Json(json!({
        "collections": {
            "today_cents": today_c,
            "month_cents": month_c,
            "year_cents": year_c,
        },
        "expenses": {"month_cents": month_exp},
        "profit_month_cents": month_c - month_exp,
        "outstanding_cents": outstanding,
        "customers": customers,
        "active_subscriptions": active_subs,
        "generated_at": now_iso(),
    })))
}

#[derive(Deserialize)]
struct RangeQuery {
    from: Option<String>,
    to: Option<String>,
}

async fn report_collections(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<RangeQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewReports)?;
    let from = q.from.unwrap_or_else(|| {
        (Utc::now() - Duration::days(30))
            .format("%Y-%m-%d")
            .to_string()
    });
    let to =
        q.to.unwrap_or_else(|| Utc::now().format("%Y-%m-%d").to_string());
    parse_date(&from)?;
    parse_date(&to)?;
    let from_ts = format!("{from}T00:00:00Z");
    let to_ts = format!("{to}T23:59:59Z");
    let rows = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT substr(paid_at,1,10) AS day, method, COUNT(*), SUM(amount_cents)
                 FROM payments WHERE status='confirmed' AND paid_at >= ?1 AND paid_at <= ?2
                 GROUP BY day, method ORDER BY day, method",
            )?;
            let rows = stmt
                .query_map(rusqlite::params![from_ts, to_ts], |r| {
                    Ok(json!({
                        "day": r.get::<_, String>(0)?,
                        "method": r.get::<_, String>(1)?,
                        "count": r.get::<_, i64>(2)?,
                        "total_cents": r.get::<_, i64>(3)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"from": from, "to": to, "rows": rows})))
}

// ---------------------------------------------------------------------------
// Renewals
// ---------------------------------------------------------------------------

async fn run_renewals(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageSubscribers)?;
    state.require_feature(Feature::Billing)?;
    let today = today();
    let rows: Vec<(String, String, String, String, i64, String)> = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, customer_id, state, current_period_end, grace_days, package_id
                 FROM subscriptions WHERE state IN ('active','grace','suspended')",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;

    let mut moved_to_grace = 0;
    let mut suspended = 0;
    for (id, customer_id, state_str, end, grace, _pkg) in rows {
        let end_date = NaiveDate::parse_from_str(&end, "%Y-%m-%d").unwrap_or(today);
        let mut sub = Subscription {
            id: id.clone(),
            tenant_id: state.tenant.clone(),
            customer_id: customer_id.clone(),
            package_id: String::new(),
            state: if state_str == "active" {
                SubscriptionState::Active
            } else if state_str == "grace" {
                SubscriptionState::Grace
            } else {
                SubscriptionState::Suspended
            },
            current_period_start: end_date,
            current_period_end: end_date,
            grace_days: grace as u32,
            auto_renew: true,
        };
        sub.evaluate(today);
        let new_state = match sub.state {
            SubscriptionState::Active => "active",
            SubscriptionState::Grace => "grace",
            SubscriptionState::Suspended => "suspended",
            _ => "expired",
        };
        if new_state == state_str {
            continue;
        }
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE subscriptions SET state = ?1 WHERE id = ?2",
                    rusqlite::params![new_state, id],
                )
            })
            .map_err(ApiError::from)?;
        match new_state {
            "grace" => moved_to_grace += 1,
            "suspended" => {
                suspended += 1;
                // Cut subscriber service records, never local admin access.
                state
                    .db
                    .with_conn(|c| {
                        c.execute(
                            "UPDATE pppoe_users SET status = 'suspended' WHERE customer_id = ?1",
                            [&customer_id],
                        )?;
                        c.execute(
                            "UPDATE hotspot_users SET status = 'suspended' WHERE customer_id = ?1",
                            [&customer_id],
                        )?;
                        c.execute(
                            "UPDATE customers SET status = 'suspended' WHERE id = ?1",
                            [&customer_id],
                        )?;
                        Ok(())
                    })
                    .map_err(ApiError::from)?;
            }
            _ => {}
        }
    }
    state.audit(
        Some(&user),
        "renewals.run",
        None,
        Some(&format!("grace={moved_to_grace} suspended={suspended}")),
        None,
    );
    Ok(Json(json!({
        "ran_at": now_iso(),
        "moved_to_grace": moved_to_grace,
        "suspended": suspended,
        "policy": "service suspended only after the configured grace period; administration is unaffected"
    })))
}

// ---------------------------------------------------------------------------
// SMS (wallet and history are local; delivery requires a configured provider)
// ---------------------------------------------------------------------------

async fn sms_wallet(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewBilling)?;
    state.require_feature(Feature::Sms)?;
    let now = now_iso();
    state
        .db
        .with_conn(|c| {
            c.execute(
                "INSERT OR IGNORE INTO sms_wallets (tenant_id, credits, low_balance_at, updated_at)
                 VALUES (?1, 0, 10, ?2)",
                rusqlite::params![state.tenant, now],
            )
        })
        .map_err(ApiError::from)?;
    let wallet = state
        .db
        .with_conn(|c| {
            c.query_row(
                "SELECT credits, low_balance_at, updated_at FROM sms_wallets WHERE tenant_id = ?1",
                [&state.tenant],
                |r| {
                    Ok(json!({
                        "credits": r.get::<_, i64>(0)?,
                        "low_balance_at": r.get::<_, i64>(1)?,
                        "updated_at": r.get::<_, String>(2)?,
                    }))
                },
            )
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({
        "wallet": wallet,
        "provider_configured": std::env::var("EGO_SMS_API_KEY").is_ok(),
    })))
}

async fn sms_messages(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ViewBilling)?;
    state.require_feature(Feature::Sms)?;
    let items = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, to_number, body, kind, status, cost_credits, created_at
                 FROM sms_messages ORDER BY created_at DESC LIMIT 200",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "to": r.get::<_, String>(1)?,
                        "body": r.get::<_, String>(2)?,
                        "kind": r.get::<_, String>(3)?,
                        "status": r.get::<_, String>(4)?,
                        "cost_credits": r.get::<_, i64>(5)?,
                        "created_at": r.get::<_, String>(6)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"messages": items})))
}

#[derive(Deserialize)]
struct SendSms {
    to: String,
    body: String,
    kind: String,
}

async fn sms_send(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<SendSms>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(netcore_core::rbac::Permission::ManageSmsWallet)?;
    state.require_feature(Feature::Sms)?;
    if body.to.trim().len() < 7 || body.body.trim().is_empty() {
        return Err(ApiError::validation(
            "recipient and message body are required",
        ));
    }
    if body.body.len() > 480 {
        return Err(ApiError::validation("message too long"));
    }
    if std::env::var("EGO_SMS_API_KEY").is_err() {
        return Err(ApiError::service_unavailable(
            "SMS provider is not configured on this router; no message was sent and no credit was deducted",
        ));
    }
    // Deliberately not implemented against an unverified provider contract.
    // When Ego SMS credentials and the documented endpoint set are supplied,
    // the adapter belongs in isp-billing/sms and must pass its own tests.
    state.audit(
        Some(&user),
        "sms.send_blocked",
        Some(&body.to),
        Some(&format!(
            "provider adapter not deployed (requested kind: {})",
            body.kind
        )),
        None,
    );
    Err(ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        "sms_adapter_missing",
        "SMS credentials exist but the Ego SMS adapter is not deployed in this build; nothing was sent",
    ))
}

// Keep DateTime import used by parse helpers in future-proofing.
#[allow(dead_code)]
fn _parse_dt(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

#[allow(unused_imports)]
use delete as _delete;
