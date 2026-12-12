//! Platform invoicing: what each ISP owes the platform operator.
//!
//! This is separate from the router's own billing. The router bills the ISP's
//! subscribers; Central bills the ISP for its licence. The two payment
//! configurations never share credentials.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Datelike, Duration, Utc};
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
        .route("/invoices", get(list_invoices).post(create_invoice))
        .route("/invoices/:id", get(get_invoice))
        .route("/invoices/:id/payments", post(record_payment))
        .route("/invoices/:id/void", post(void_invoice))
        .route("/payments", get(list_payments))
}

#[derive(Deserialize)]
pub(crate) struct InvoiceQuery {
    pub(crate) status: Option<String>,
    pub(crate) business_id: Option<String>,
    #[serde(flatten)]
    pub(crate) page: Page,
}

pub async fn list_invoices(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<InvoiceQuery>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::billing_pg::list_invoices(state, user, q).await;
    }
    state.require(&user, Permission::ViewBilling)?;
    let scope = state.scope(&user)?;
    let (offset, limit) = q.page.bounded();
    let business = match (&scope, q.business_id) {
        (Some(id), _) => Some(id.clone()),
        (None, b) => b,
    };

    let rows = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT i.id, i.number, i.business_id, b.name, i.amount_cents, i.currency,
                    i.status, i.issue_date, i.due_date, i.paid_cents, i.created_at
             FROM platform_invoices i JOIN businesses b ON b.id = i.business_id
             WHERE (?1 IS NULL OR i.status = ?1)
               AND (?2 IS NULL OR i.business_id = ?2)
             ORDER BY i.created_at DESC LIMIT ?3 OFFSET ?4",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![q.status, business, limit, offset], |r| {
                let amount: i64 = r.get(4)?;
                let paid: i64 = r.get(9)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "number": r.get::<_, String>(1)?,
                    "business_id": r.get::<_, String>(2)?,
                    "business_name": r.get::<_, String>(3)?,
                    "amount_cents": amount,
                    "balance_cents": amount - paid,
                    "currency": r.get::<_, String>(5)?,
                    "status": r.get::<_, String>(6)?,
                    "issue_date": r.get::<_, String>(7)?,
                    "due_date": r.get::<_, String>(8)?,
                    "paid_cents": paid,
                    "created_at": r.get::<_, String>(10)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;
    Ok(Json(
        json!({ "invoices": rows, "offset": offset, "limit": limit }),
    ))
}

pub async fn get_invoice(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::billing_pg::get_invoice(state, user, id).await;
    }
    state.require(&user, Permission::ViewBilling)?;
    let scope = state.scope(&user)?;

    let invoice = state.db.with_conn(|c| {
        c.query_row(
            "SELECT i.id, i.number, i.business_id, b.name, i.amount_cents, i.currency,
                    i.status, i.issue_date, i.due_date, i.paid_cents, i.created_at
             FROM platform_invoices i JOIN businesses b ON b.id = i.business_id
             WHERE i.id = ?1",
            [&id],
            |r| {
                let amount: i64 = r.get(4)?;
                let paid: i64 = r.get(9)?;
                Ok((
                    r.get::<_, String>(2)?,
                    json!({
                        "id": r.get::<_, String>(0)?,
                        "number": r.get::<_, String>(1)?,
                        "business_id": r.get::<_, String>(2)?,
                        "business_name": r.get::<_, String>(3)?,
                        "amount_cents": amount,
                        "balance_cents": amount - paid,
                        "currency": r.get::<_, String>(5)?,
                        "status": r.get::<_, String>(6)?,
                        "issue_date": r.get::<_, String>(7)?,
                        "due_date": r.get::<_, String>(8)?,
                        "paid_cents": paid,
                        "created_at": r.get::<_, String>(10)?,
                    }),
                ))
            },
        )
    });
    let (business_id, invoice) = match invoice {
        Ok(v) => v,
        Err(netcore_api::db::DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
            return Err(CentralError::Api(ApiError::not_found("invoice not found")))
        }
        Err(e) => return Err(CentralError::from(e)),
    };
    if let Some(scope) = scope {
        if scope != business_id {
            return Err(CentralError::Api(ApiError::not_found("invoice not found")));
        }
    }

    let payments = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT id, amount_cents, method, status, gateway, reference, paid_at, receipt_number
             FROM platform_payments WHERE invoice_id = ?1 ORDER BY paid_at",
        )?;
        let rows = stmt
            .query_map([&id], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "amount_cents": r.get::<_, i64>(1)?,
                    "method": r.get::<_, String>(2)?,
                    "status": r.get::<_, String>(3)?,
                    "gateway": r.get::<_, Option<String>>(4)?,
                    "reference": r.get::<_, Option<String>>(5)?,
                    "paid_at": r.get::<_, String>(6)?,
                    "receipt_number": r.get::<_, String>(7)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;

    Ok(Json(json!({ "invoice": invoice, "payments": payments })))
}

#[derive(Deserialize)]
pub(crate) struct NewInvoice {
    pub(crate) business_id: String,
    pub(crate) amount_cents: i64,
    pub(crate) currency: Option<String>,
    pub(crate) due_days: Option<i64>,
    pub(crate) description: Option<String>,
}

pub async fn create_invoice(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<NewInvoice>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::billing_pg::create_invoice(state, user, req).await;
    }
    state.require(&user, Permission::ManageLicenses)?;
    if state.scope(&user)?.is_some() {
        return Err(CentralError::Api(ApiError::forbidden(
            "only platform staff may invoice a business",
        )));
    }
    if req.amount_cents <= 0 {
        return Err(CentralError::Api(ApiError::validation(
            "amount must be positive",
        )));
    }
    let business_status: Option<String> = state.db.with_conn(|c| {
        c.query_row(
            "SELECT status FROM businesses WHERE id = ?1",
            [&req.business_id],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
    })?;
    let Some(business_status) = business_status else {
        return Err(CentralError::Api(ApiError::not_found("business not found")));
    };
    if business_status == "closed" {
        return Err(CentralError::Api(ApiError::conflict(
            "cannot invoice a closed business",
        )));
    }

    let now = Utc::now();
    let issue_date = now.date_naive().to_string();
    let due_date =
        (now.date_naive() + Duration::days(req.due_days.unwrap_or(14).clamp(0, 365))).to_string();
    let currency = req.currency.unwrap_or_else(|| "KES".to_string());
    let id = uuid::Uuid::new_v4().to_string();
    let created = now.to_rfc3339();
    let year = now.year();

    let number = state.db.with_conn(|c| {
        let tx = c.unchecked_transaction()?;
        let prefix = format!("PCI-{year}-");
        let last: Option<String> = tx
            .query_row(
                "SELECT number FROM platform_invoices WHERE number LIKE ?1
                 ORDER BY number DESC LIMIT 1",
                [format!("{prefix}%")],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        let seq = last
            .as_deref()
            .and_then(|n| n.rsplit('-').next())
            .and_then(|n| n.parse::<i64>().ok())
            .unwrap_or(0)
            + 1;
        let number = format!("{prefix}{seq:05}");
        tx.execute(
            "INSERT INTO platform_invoices
             (id, business_id, number, amount_cents, currency, status, issue_date, due_date, paid_cents, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'issued', ?6, ?7, 0, ?8)",
            rusqlite::params![
                id,
                req.business_id,
                number,
                req.amount_cents,
                currency,
                issue_date,
                due_date,
                created
            ],
        )?;
        tx.commit()?;
        Ok(number)
    })?;

    state.audit(
        Some(&user),
        Some(&req.business_id),
        "invoice.issued",
        Some(&id),
        Some(&format!("{number} {} cents {}", req.amount_cents, currency)),
        None,
    );
    Ok(Json(json!({
        "id": id,
        "number": number,
        "status": "issued",
        "amount_cents": req.amount_cents,
        "balance_cents": req.amount_cents,
        "due_date": due_date,
        "description": req.description,
    })))
}

#[derive(Deserialize)]
pub(crate) struct NewPayment {
    pub(crate) amount_cents: i64,
    pub(crate) method: String,
    pub(crate) reference: Option<String>,
    pub(crate) idempotency_key: String,
    pub(crate) note: Option<String>,
}

/// Record a manually verified payment from an ISP.
///
/// Electronic methods (`mpesa_stk`, `paywave`) are refused here: a manual
/// endpoint cannot prove a gateway confirmation, and inventing one would be
/// worse than refusing. Those are only accepted by a real gateway callback
/// implementation, which is not shipped.
pub async fn record_payment(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<NewPayment>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::billing_pg::record_payment(state, user, id, req).await;
    }
    state.require(&user, Permission::RecordPayments)?;
    if req.amount_cents <= 0 {
        return Err(CentralError::Api(ApiError::validation(
            "amount must be positive",
        )));
    }
    let key = req.idempotency_key.trim().to_string();
    if key.len() < 8 {
        return Err(CentralError::Api(ApiError::validation(
            "idempotency_key must be at least 8 characters",
        )));
    }
    let method = req.method.trim().to_lowercase();
    if !["cash", "bank_transfer", "mpesa_manual"].contains(&method.as_str()) {
        return Err(CentralError::Api(ApiError::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "gateway_verification_required",
            "electronic payments must be confirmed by the gateway; this endpoint records manual payments only",
        )));
    }

    let now = Utc::now().to_rfc3339();
    // The invoice's owner decides whether this caller may touch it. Checked
    // before the transaction so a cross-business write cannot slip in.
    let owner: String = match state.db.with_conn(|c| {
        c.query_row(
            "SELECT business_id FROM platform_invoices WHERE id = ?1",
            [&id],
            |r| r.get(0),
        )
    }) {
        Ok(v) => v,
        Err(netcore_api::db::DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
            return Err(CentralError::Api(ApiError::not_found("invoice not found")))
        }
        Err(e) => return Err(CentralError::from(e)),
    };
    state.assert_in_scope(&user, &owner)?;

    let receipt = format!(
        "PCR-{}-{}",
        Utc::now().format("%Y%m%d"),
        &uuid::Uuid::new_v4().to_string()[..8]
    );

    let result = state.db.with_conn(|c| {
        let tx = c.unchecked_transaction()?;

        // Idempotent replay: the same key returns the original receipt.
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT receipt_number, invoice_id FROM platform_payments WHERE idempotency_key = ?1",
                [&key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        if let Some((receipt_number, invoice_id)) = existing {
            if invoice_id != id {
                return Err(rusqlite::Error::InvalidQuery);
            }
            let (amount, paid): (i64, i64) = tx.query_row(
                "SELECT amount_cents, paid_cents FROM platform_invoices WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            tx.commit()?;
            return Ok((receipt_number, amount - paid, true));
        }

        let row: Option<(i64, i64, String, String)> = tx
            .query_row(
                "SELECT amount_cents, paid_cents, status, business_id FROM platform_invoices WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        let Some((amount, paid, status, business_id)) = row else {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        };
        if !["issued", "overdue"].contains(&status.as_str()) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let balance = amount - paid;
        if req.amount_cents > balance {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let new_paid = paid + req.amount_cents;
        let new_status = if new_paid == amount { "paid" } else { status.as_str() };

        tx.execute(
            "INSERT INTO platform_payments
             (id, business_id, invoice_id, amount_cents, method, status, gateway, reference,
              idempotency_key, paid_at, receipt_number, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'confirmed', 'manual', ?6, ?7, ?8, ?9, ?8)",
            rusqlite::params![
                uuid::Uuid::new_v4().to_string(),
                business_id,
                id,
                req.amount_cents,
                method,
                req.reference,
                key,
                now,
                receipt
            ],
        )?;
        tx.execute(
            "UPDATE platform_invoices SET paid_cents = ?1, status = ?2 WHERE id = ?3",
            rusqlite::params![new_paid, new_status, id],
        )?;
        tx.commit()?;
        Ok::<_, rusqlite::Error>((receipt.clone(), amount - new_paid, false))
    });

    match result {
        Ok((receipt_number, balance, replayed)) => {
            if !replayed {
                state.audit(
                    Some(&user),
                    None,
                    "invoice.payment_recorded",
                    Some(&id),
                    Some(&format!("{receipt_number} {} cents", req.amount_cents)),
                    None,
                );
            }
            Ok(Json(json!({
                "receipt_number": receipt_number,
                "balance_cents": balance,
                "replayed": replayed,
                "note": req.note,
            })))
        }
        Err(netcore_api::db::DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => Err(
            CentralError::Api(ApiError::not_found("invoice not found")),
        ),
        Err(netcore_api::db::DbError::Sqlite(rusqlite::Error::InvalidQuery)) => Err(
            CentralError::Api(ApiError::conflict(
                "payment rejected: invoice not open, amount exceeds the balance, or the idempotency key belongs to another invoice",
            )),
        ),
        Err(e) => Err(CentralError::from(e)),
    }
}

pub async fn void_invoice(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::billing_pg::void_invoice(state, user, id).await;
    }
    state.require(&user, Permission::ManageLicenses)?;
    if state.scope(&user)?.is_some() {
        return Err(CentralError::Api(ApiError::forbidden(
            "only platform staff may void a platform invoice",
        )));
    }
    let paid: Option<i64> = state.db.with_conn(|c| {
        c.query_row(
            "SELECT paid_cents FROM platform_invoices WHERE id = ?1",
            [&id],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
    })?;
    let Some(paid) = paid else {
        return Err(CentralError::Api(ApiError::not_found("invoice not found")));
    };
    if paid > 0 {
        return Err(CentralError::Api(ApiError::conflict(
            "an invoice with payments cannot be voided",
        )));
    }
    state.db.with_conn(|c| {
        c.execute(
            "UPDATE platform_invoices SET status = 'void' WHERE id = ?1",
            [&id],
        )
    })?;
    state.audit(Some(&user), None, "invoice.voided", Some(&id), None, None);
    Ok(Json(json!({ "ok": true, "status": "void" })))
}

#[derive(Deserialize)]
pub(crate) struct PaymentQuery {
    pub(crate) business_id: Option<String>,
    #[serde(flatten)]
    pub(crate) page: Page,
}

pub async fn list_payments(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<PaymentQuery>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::billing_pg::list_payments(state, user, q).await;
    }
    state.require(&user, Permission::ViewBilling)?;
    let scope = state.scope(&user)?;
    let (offset, limit) = q.page.bounded();
    let business = match (&scope, q.business_id) {
        (Some(id), _) => Some(id.clone()),
        (None, b) => b,
    };

    let rows = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT p.id, p.business_id, b.name, p.invoice_id, i.number, p.amount_cents,
                    p.method, p.reference, p.paid_at, p.receipt_number
             FROM platform_payments p
             JOIN businesses b ON b.id = p.business_id
             JOIN platform_invoices i ON i.id = p.invoice_id
             WHERE (?1 IS NULL OR p.business_id = ?1)
             ORDER BY p.paid_at DESC LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![business, limit, offset], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "business_id": r.get::<_, String>(1)?,
                    "business_name": r.get::<_, String>(2)?,
                    "invoice_id": r.get::<_, String>(3)?,
                    "invoice_number": r.get::<_, String>(4)?,
                    "amount_cents": r.get::<_, i64>(5)?,
                    "method": r.get::<_, String>(6)?,
                    "reference": r.get::<_, Option<String>>(7)?,
                    "paid_at": r.get::<_, String>(8)?,
                    "receipt_number": r.get::<_, String>(9)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;
    Ok(Json(
        json!({ "payments": rows, "offset": offset, "limit": limit }),
    ))
}
