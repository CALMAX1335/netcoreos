//! Platform invoicing on the PostgreSQL backend.
//!
//! Platform staff issue and void invoices on the platform connection;
//! business sessions read their own invoices and pay their own through the
//! tenant connection under row-level security. The manual-payment rules are
//! unchanged: electronic methods are refused with 422, overpayment with 409,
//! and an idempotency key replays its original receipt.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use netcore_api::auth::AuthUser;
use netcore_api::error::Page;
use netcore_api::ApiError;
use netcore_core::rbac::Permission;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_postgres::Row;

use crate::pg::{InvoiceWrite, PaymentOutcome, PaymentWrite, VoidOutcome};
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

#[derive(Deserialize)]
pub(crate) struct NewInvoice {
    pub(crate) business_id: String,
    pub(crate) amount_cents: i64,
    pub(crate) currency: Option<String>,
    pub(crate) due_days: Option<i64>,
    pub(crate) description: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct NewPayment {
    pub(crate) amount_cents: i64,
    pub(crate) method: String,
    pub(crate) reference: Option<String>,
    pub(crate) idempotency_key: String,
    pub(crate) note: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PaymentQuery {
    pub(crate) business_id: Option<String>,
    #[serde(flatten)]
    pub(crate) page: Page,
}

fn ts(row: &Row, i: usize) -> String {
    row.get::<_, DateTime<Utc>>(i).to_rfc3339()
}

fn date(row: &Row, i: usize) -> String {
    row.get::<_, NaiveDate>(i).to_string()
}

fn pg_of(state: &AppState) -> &crate::pg::PgDb {
    &state.pg
}

pub async fn list_invoices(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<InvoiceQuery>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewBilling)?;
    let scope = state.scope(&user)?;
    let (offset, limit) = q.page.bounded();
    let status = q.status.as_deref();
    let business = match &scope {
        Some(id) => Some(id.as_str()),
        None => q.business_id.as_deref(),
    };

    let sql = "SELECT i.id, i.number, i.business_id, b.name, i.amount_cents, i.currency,
                      i.status, i.issue_date, i.due_date, i.paid_cents, i.created_at
               FROM platform_invoices i JOIN businesses b ON b.id = i.business_id
               WHERE ($1::text IS NULL OR i.status = $1)
                 AND ($2::text IS NULL OR i.business_id = $2)
               ORDER BY i.created_at DESC LIMIT $3 OFFSET $4";
    let params: [&(dyn tokio_postgres::types::ToSql + Sync); 4] =
        [&status, &business, &limit, &offset];
    let rows = match &scope {
        None => pg_of(&state).query(sql, &params).await?,
        Some(id) => pg_of(&state).tenant_query(id, sql, &params).await?,
    };
    let rows = rows
        .into_iter()
        .map(|r| {
            let amount: i64 = r.get(4);
            let paid: i64 = r.get(9);
            json!({
                "id": r.get::<_, String>(0),
                "number": r.get::<_, String>(1),
                "business_id": r.get::<_, String>(2),
                "business_name": r.get::<_, String>(3),
                "amount_cents": amount,
                "balance_cents": amount - paid,
                "currency": r.get::<_, String>(5),
                "status": r.get::<_, String>(6),
                "issue_date": date(&r, 7),
                "due_date": date(&r, 8),
                "paid_cents": paid,
                "created_at": ts(&r, 10),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(
        json!({ "invoices": rows, "offset": offset, "limit": limit }),
    ))
}

pub async fn get_invoice(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewBilling)?;
    let scope = state.scope(&user)?;
    let business = scope.as_deref();

    let sql = "SELECT i.id, i.number, i.business_id, b.name, i.amount_cents, i.currency,
                      i.status, i.issue_date, i.due_date, i.paid_cents, i.created_at
               FROM platform_invoices i JOIN businesses b ON b.id = i.business_id
               WHERE i.id = $1 AND ($2::text IS NULL OR i.business_id = $2)";
    let params: [&(dyn tokio_postgres::types::ToSql + Sync); 2] = [&id, &business];
    let fetched = match &scope {
        None => pg_of(&state).query_opt(sql, &params).await?,
        Some(biz) => pg_of(&state).tenant_query_opt(biz, sql, &params).await?,
    };
    let Some(r) = fetched else {
        return Err(CentralError::Api(ApiError::not_found("invoice not found")));
    };
    let amount: i64 = r.get(4);
    let paid: i64 = r.get(9);
    let invoice = json!({
        "id": r.get::<_, String>(0),
        "number": r.get::<_, String>(1),
        "business_id": r.get::<_, String>(2),
        "business_name": r.get::<_, String>(3),
        "amount_cents": amount,
        "balance_cents": amount - paid,
        "currency": r.get::<_, String>(5),
        "status": r.get::<_, String>(6),
        "issue_date": date(&r, 7),
        "due_date": date(&r, 8),
        "paid_cents": paid,
        "created_at": ts(&r, 10),
    });

    let payments_sql =
        "SELECT id, amount_cents, method, status, gateway, reference, paid_at, receipt_number
         FROM platform_payments
         WHERE invoice_id = $1 AND ($2::text IS NULL OR business_id = $2)
         ORDER BY paid_at";
    let payment_params: [&(dyn tokio_postgres::types::ToSql + Sync); 2] = [&id, &business];
    let payments = match &scope {
        None => pg_of(&state).query(payments_sql, &payment_params).await?,
        Some(biz) => {
            pg_of(&state)
                .tenant_query(biz, payments_sql, &payment_params)
                .await?
        }
    }
    .into_iter()
    .map(|p| {
        json!({
            "id": p.get::<_, String>(0),
            "amount_cents": p.get::<_, i64>(1),
            "method": p.get::<_, String>(2),
            "status": p.get::<_, String>(3),
            "gateway": p.get::<_, Option<String>>(4),
            "reference": p.get::<_, Option<String>>(5),
            "paid_at": ts(&p, 6),
            "receipt_number": p.get::<_, String>(7),
        })
    })
    .collect::<Vec<_>>();

    Ok(Json(json!({ "invoice": invoice, "payments": payments })))
}

pub async fn create_invoice(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<NewInvoice>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageLicenses)?;
    state.require_platform(&user)?;
    if req.amount_cents <= 0 {
        return Err(CentralError::Api(ApiError::validation(
            "amount must be positive",
        )));
    }
    let Some(business_status) = pg_of(&state)
        .query_opt(
            "SELECT status FROM businesses WHERE id = $1",
            &[&req.business_id],
        )
        .await?
        .map(|r| r.get::<_, String>(0))
    else {
        return Err(CentralError::Api(ApiError::not_found("business not found")));
    };
    if business_status == "closed" {
        return Err(CentralError::Api(ApiError::conflict(
            "cannot invoice a closed business",
        )));
    }

    let now = Utc::now();
    let issue_date = now.date_naive();
    let due_date = issue_date + Duration::days(req.due_days.unwrap_or(14).clamp(0, 365));
    let currency = req.currency.clone().unwrap_or_else(|| "KES".to_string());
    let id = uuid::Uuid::new_v4().to_string();
    let prefix = format!("PCI-{}-", now.year());

    let number = pg_of(&state)
        .write_invoice(
            &InvoiceWrite {
                id: &id,
                business_id: &req.business_id,
                amount_cents: req.amount_cents,
                currency: &currency,
                issue_date,
                due_date,
            },
            &prefix,
        )
        .await?;

    state
        .audit(
            Some(&user),
            Some(&req.business_id),
            "invoice.issued",
            Some(&id),
            Some(&format!("{number} {} cents {}", req.amount_cents, currency)),
            None,
        )
        .await;
    Ok(Json(json!({
        "id": id,
        "number": number,
        "status": "issued",
        "amount_cents": req.amount_cents,
        "balance_cents": req.amount_cents,
        "due_date": due_date.to_string(),
        "description": req.description,
    })))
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

    let scope = state.scope(&user)?;
    let receipt = format!(
        "PCR-{}-{}",
        Utc::now().format("%Y%m%d"),
        &uuid::Uuid::new_v4().to_string()[..8]
    );
    let write = PaymentWrite {
        invoice_id: &id,
        amount_cents: req.amount_cents,
        method: &method,
        reference: req.reference.as_deref(),
        idempotency_key: &key,
        receipt: &receipt,
        now: Utc::now(),
    };
    let (outcome, audit_business) = match &scope {
        None => {
            let Some(owner) = pg_of(&state)
                .query_opt(
                    "SELECT business_id FROM platform_invoices WHERE id = $1",
                    &[&id],
                )
                .await?
                .map(|r| r.get::<_, String>(0))
            else {
                return Err(CentralError::Api(ApiError::not_found("invoice not found")));
            };
            state.assert_in_scope(&user, &owner)?;
            (pg_of(&state).write_payment(&write).await?, owner)
        }
        Some(biz) => (
            pg_of(&state).tenant_write_payment(biz, &write).await?,
            biz.clone(),
        ),
    };

    match outcome {
        PaymentOutcome::Recorded { receipt, balance } => {
            state
                .audit(
                    Some(&user),
                    Some(&audit_business),
                    "invoice.payment_recorded",
                    Some(&id),
                    Some(&format!("{receipt} {} cents", req.amount_cents)),
                    None,
                )
                .await;
            Ok(Json(json!({
                "receipt_number": receipt,
                "balance_cents": balance,
                "replayed": false,
                "note": req.note,
            })))
        }
        PaymentOutcome::Replayed { receipt, balance } => Ok(Json(json!({
            "receipt_number": receipt,
            "balance_cents": balance,
            "replayed": true,
            "note": req.note,
        }))),
        PaymentOutcome::NotFound => Err(CentralError::Api(ApiError::not_found(
            "invoice not found",
        ))),
        PaymentOutcome::Rejected => Err(CentralError::Api(ApiError::conflict(
            "payment rejected: invoice not open, amount exceeds the balance, or the idempotency key belongs to another invoice",
        ))),
    }
}

pub async fn void_invoice(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageLicenses)?;
    state.require_platform(&user)?;
    match pg_of(&state).void_invoice(&id).await? {
        VoidOutcome::Voided => {
            state
                .audit(Some(&user), None, "invoice.voided", Some(&id), None, None)
                .await;
            Ok(Json(json!({ "ok": true, "status": "void" })))
        }
        VoidOutcome::Paid => Err(CentralError::Api(ApiError::conflict(
            "an invoice with payments cannot be voided",
        ))),
        VoidOutcome::NotFound => Err(CentralError::Api(ApiError::not_found("invoice not found"))),
    }
}

pub async fn list_payments(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<PaymentQuery>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewBilling)?;
    let scope = state.scope(&user)?;
    let (offset, limit) = q.page.bounded();
    let business = match &scope {
        Some(id) => Some(id.as_str()),
        None => q.business_id.as_deref(),
    };

    let sql = "SELECT p.id, p.business_id, b.name, p.invoice_id, i.number, p.amount_cents,
                      p.method, p.reference, p.paid_at, p.receipt_number
               FROM platform_payments p
               JOIN businesses b ON b.id = p.business_id
               JOIN platform_invoices i ON i.id = p.invoice_id
               WHERE ($1::text IS NULL OR p.business_id = $1)
               ORDER BY p.paid_at DESC LIMIT $2 OFFSET $3";
    let params: [&(dyn tokio_postgres::types::ToSql + Sync); 3] = [&business, &limit, &offset];
    let rows = match &scope {
        None => pg_of(&state).query(sql, &params).await?,
        Some(id) => pg_of(&state).tenant_query(id, sql, &params).await?,
    };
    let rows = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<_, String>(0),
                "business_id": r.get::<_, String>(1),
                "business_name": r.get::<_, String>(2),
                "invoice_id": r.get::<_, String>(3),
                "invoice_number": r.get::<_, String>(4),
                "amount_cents": r.get::<_, i64>(5),
                "method": r.get::<_, String>(6),
                "reference": r.get::<_, Option<String>>(7),
                "paid_at": ts(&r, 8),
                "receipt_number": r.get::<_, String>(9),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(
        json!({ "payments": rows, "offset": offset, "limit": limit }),
    ))
}
