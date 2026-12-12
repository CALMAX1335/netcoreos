//! Platform invoicing on the PostgreSQL backend.
//!
//! Platform staff only for now; business-scope requests answer 501 until the
//! tenant pool lands. The manual-payment rules are unchanged: electronic
//! methods are refused with 422, overpayment with 409, and an idempotency key
//! replays its original receipt.

use axum::Json;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use netcore_api::auth::AuthUser;
use netcore_api::ApiError;
use netcore_core::rbac::Permission;
use serde_json::{json, Value};
use tokio_postgres::Row;

use super::billing::{InvoiceQuery, NewInvoice, NewPayment, PaymentQuery};
use crate::pg::{InvoiceWrite, PaymentOutcome, PaymentWrite, VoidOutcome};
use crate::state::AppState;
use crate::CentralError;

fn ts(row: &Row, i: usize) -> String {
    row.get::<_, DateTime<Utc>>(i).to_rfc3339()
}

fn date(row: &Row, i: usize) -> String {
    row.get::<_, NaiveDate>(i).to_string()
}

fn pg_of(state: &AppState) -> &crate::pg::PgDb {
    state.pg.as_ref().expect("postgres backend")
}

pub async fn list_invoices(
    state: AppState,
    user: AuthUser,
    q: InvoiceQuery,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewBilling)?;
    state.require_platform_scope(&user)?;
    let (offset, limit) = q.page.bounded();
    let status = q.status.as_deref();
    let business = q.business_id.as_deref();

    let rows = pg_of(&state)
        .query(
            "SELECT i.id, i.number, i.business_id, b.name, i.amount_cents, i.currency,
                    i.status, i.issue_date, i.due_date, i.paid_cents, i.created_at
             FROM platform_invoices i JOIN businesses b ON b.id = i.business_id
             WHERE ($1::text IS NULL OR i.status = $1)
               AND ($2::text IS NULL OR i.business_id = $2)
             ORDER BY i.created_at DESC LIMIT $3 OFFSET $4",
            &[&status, &business, &limit, &offset],
        )
        .await?;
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
    state: AppState,
    user: AuthUser,
    id: String,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewBilling)?;
    state.require_platform_scope(&user)?;

    let Some(r) = pg_of(&state)
        .query_opt(
            "SELECT i.id, i.number, i.business_id, b.name, i.amount_cents, i.currency,
                    i.status, i.issue_date, i.due_date, i.paid_cents, i.created_at
             FROM platform_invoices i JOIN businesses b ON b.id = i.business_id
             WHERE i.id = $1",
            &[&id],
        )
        .await?
    else {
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

    let payments = pg_of(&state)
        .query(
            "SELECT id, amount_cents, method, status, gateway, reference, paid_at, receipt_number
             FROM platform_payments WHERE invoice_id = $1 ORDER BY paid_at",
            &[&id],
        )
        .await?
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
    state: AppState,
    user: AuthUser,
    req: NewInvoice,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageLicenses)?;
    state.require_platform_scope(&user)?;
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
        .audit_pg(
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

pub async fn record_payment(
    state: AppState,
    user: AuthUser,
    id: String,
    req: NewPayment,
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

    let receipt = format!(
        "PCR-{}-{}",
        Utc::now().format("%Y%m%d"),
        &uuid::Uuid::new_v4().to_string()[..8]
    );
    let outcome = pg_of(&state)
        .write_payment(&PaymentWrite {
            invoice_id: &id,
            amount_cents: req.amount_cents,
            method: &method,
            reference: req.reference.as_deref(),
            idempotency_key: &key,
            receipt: &receipt,
            now: Utc::now(),
        })
        .await?;

    match outcome {
        PaymentOutcome::Recorded { receipt, balance } => {
            state
                .audit_pg(
                    Some(&user),
                    None,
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
    state: AppState,
    user: AuthUser,
    id: String,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageLicenses)?;
    state.require_platform_scope(&user)?;
    match pg_of(&state).void_invoice(&id).await? {
        VoidOutcome::Voided => {
            state
                .audit_pg(Some(&user), None, "invoice.voided", Some(&id), None, None)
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
    state: AppState,
    user: AuthUser,
    q: PaymentQuery,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewBilling)?;
    state.require_platform_scope(&user)?;
    let (offset, limit) = q.page.bounded();
    let business = q.business_id.as_deref();

    let rows = pg_of(&state)
        .query(
            "SELECT p.id, p.business_id, b.name, p.invoice_id, i.number, p.amount_cents,
                    p.method, p.reference, p.paid_at, p.receipt_number
             FROM platform_payments p
             JOIN businesses b ON b.id = p.business_id
             JOIN platform_invoices i ON i.id = p.invoice_id
             WHERE ($1::text IS NULL OR p.business_id = $1)
             ORDER BY p.paid_at DESC LIMIT $2 OFFSET $3",
            &[&business, &limit, &offset],
        )
        .await?;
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
