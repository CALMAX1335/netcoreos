//! Payments: server-side verification, idempotency, duplicate protection.
//!
//! Non-negotiable rule encoded here: a payment is only confirmed by a
//! `GatewayVerification` produced from an authenticated server-to-server
//! call. A browser redirect, a client-side "success" page, or a callback
//! body that has not been verified against the gateway API can never
//! confirm an invoice.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};
use crate::money::Money;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentMethod {
    MpesaStk,
    MpesaManual,
    PayWave,
    Cash,
    BankTransfer,
    Refund,
}

impl PaymentMethod {
    pub fn requires_gateway_verification(self) -> bool {
        matches!(self, Self::MpesaStk | Self::PayWave)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentStatus {
    Pending,
    Confirmed,
    Failed,
    Refunded,
}

/// A payment attempt. Created before the customer is sent to the gateway or
/// before an STK push is raised.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaymentIntent {
    pub id: String,
    pub tenant_id: String,
    pub invoice_id: String,
    pub amount: Money,
    pub method: PaymentMethod,
    pub status: PaymentStatus,
    /// Idempotency key supplied by the caller (or generated once). Retries
    /// with the same key must never create a second charge or receipt.
    pub idempotency_key: String,
    pub created_at: DateTime<Utc>,
    pub external_ref: Option<String>,
}

/// The result of a server-side verification call to the gateway API.
/// `verified` is set only after the backend itself has authenticated,
/// fetched and matched the transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayVerification {
    pub verified: bool,
    pub gateway: String,
    pub external_ref: String,
    pub amount: Money,
    pub paid_at: DateTime<Utc>,
    /// Gateway-specific result code, retained for audit.
    pub result_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payment {
    pub id: String,
    pub tenant_id: String,
    pub invoice_id: String,
    pub amount: Money,
    pub method: PaymentMethod,
    pub external_ref: Option<String>,
    pub paid_at: DateTime<Utc>,
    pub status: PaymentStatus,
    pub receipt_number: String,
}

impl PaymentIntent {
    pub fn new(
        id: impl Into<String>,
        tenant_id: impl Into<String>,
        invoice_id: impl Into<String>,
        amount: Money,
        method: PaymentMethod,
        idempotency_key: impl Into<String>,
        now: DateTime<Utc>,
    ) -> CoreResult<Self> {
        if amount.cents() <= 0 {
            return Err(CoreError::Validation(
                "payment amount must be positive".into(),
            ));
        }
        let key = idempotency_key.into();
        if key.trim().len() < 8 {
            return Err(CoreError::Validation(
                "idempotency key must be at least 8 characters".into(),
            ));
        }
        Ok(Self {
            id: id.into(),
            tenant_id: tenant_id.into(),
            invoice_id: invoice_id.into(),
            amount,
            method,
            status: PaymentStatus::Pending,
            idempotency_key: key,
            created_at: now,
            external_ref: None,
        })
    }

    /// Confirm an intent using a server-verified gateway response.
    ///
    /// Cash and bank transfers are confirmed by an authorised finance user,
    /// which is modelled as a verification with `gateway = "manual"` and
    /// `verified = true`; the API layer records who did it in the audit log.
    pub fn confirm(
        &mut self,
        verification: GatewayVerification,
        now: DateTime<Utc>,
    ) -> CoreResult<Payment> {
        if self.status != PaymentStatus::Pending {
            return Err(CoreError::InvalidTransition {
                from: format!("{:?}", self.status),
                to: "Confirmed".into(),
            });
        }
        if !verification.verified {
            return Err(CoreError::Validation(
                "gateway did not verify the transaction".into(),
            ));
        }
        if verification.amount != self.amount {
            return Err(CoreError::Validation(format!(
                "verified amount {} does not match requested amount {}",
                verification.amount, self.amount
            )));
        }
        if verification.external_ref.trim().is_empty() {
            return Err(CoreError::Validation(
                "verified transaction has no reference".into(),
            ));
        }
        if self.method.requires_gateway_verification() && verification.gateway == "manual" {
            return Err(CoreError::Validation(
                "electronic payment cannot be confirmed manually".into(),
            ));
        }
        self.status = PaymentStatus::Confirmed;
        self.external_ref = Some(verification.external_ref.clone());
        Ok(Payment {
            id: format!("pay-{}", self.id),
            tenant_id: self.tenant_id.clone(),
            invoice_id: self.invoice_id.clone(),
            amount: verification.amount,
            method: self.method,
            external_ref: Some(verification.external_ref),
            paid_at: verification.paid_at.max(now.min(verification.paid_at)),
            status: PaymentStatus::Confirmed,
            receipt_number: String::new(),
        })
    }
}

/// In-memory ledger used by the domain tests and as the reference model for
/// the SQL implementation. The database additionally enforces a unique index
/// on `(tenant_id, gateway, external_ref)` and on `(tenant_id, idempotency_key)`.
#[derive(Debug, Default)]
pub struct PaymentLedger {
    refs: HashSet<(String, String, String)>,
    idempotency: HashSet<(String, String)>,
}

impl PaymentLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, payment: &Payment, gateway: &str) -> CoreResult<()> {
        let key = (
            payment.tenant_id.clone(),
            gateway.to_string(),
            payment
                .external_ref
                .clone()
                .ok_or_else(|| CoreError::Validation("payment has no reference".into()))?,
        );
        if !self.refs.insert(key) {
            return Err(CoreError::DuplicateTransaction);
        }
        Ok(())
    }

    pub fn register_intent(&mut self, intent: &PaymentIntent) -> CoreResult<()> {
        let key = (intent.tenant_id.clone(), intent.idempotency_key.clone());
        if !self.idempotency.insert(key) {
            return Err(CoreError::DuplicateTransaction);
        }
        Ok(())
    }

    pub fn is_known_reference(&self, tenant: &str, gateway: &str, reference: &str) -> bool {
        self.refs.contains(&(
            tenant.to_string(),
            gateway.to_string(),
            reference.to_string(),
        ))
    }
}

/// Refund record. Refunds are always explicit, verified and auditable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refund {
    pub payment_id: String,
    pub amount: Money,
    pub reason: String,
    pub external_ref: Option<String>,
    pub refunded_at: DateTime<Utc>,
}

pub fn validate_refund(payment: &Payment, amount: Money) -> CoreResult<()> {
    if payment.status != PaymentStatus::Confirmed {
        return Err(CoreError::Validation(
            "only confirmed payments can be refunded".into(),
        ));
    }
    if amount.cents() <= 0 || amount > payment.amount {
        return Err(CoreError::Validation(
            "refund amount must be positive and not exceed the payment".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-09T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn intent() -> PaymentIntent {
        PaymentIntent::new(
            "intent-1",
            "tenant-1",
            "inv-1",
            Money(250_000),
            PaymentMethod::MpesaStk,
            "idem-key-0001",
            now(),
        )
        .unwrap()
    }

    fn verification(amount: Money, verified: bool, gateway: &str) -> GatewayVerification {
        GatewayVerification {
            verified,
            gateway: gateway.into(),
            external_ref: "QK12345678".into(),
            amount,
            paid_at: now(),
            result_code: "0".into(),
        }
    }

    #[test]
    fn browser_only_success_is_rejected() {
        let mut i = intent();
        let err = i
            .confirm(verification(Money(250_000), false, "mpesa"), now())
            .unwrap_err();
        assert!(matches!(err, CoreError::Validation(_)));
        assert_eq!(i.status, PaymentStatus::Pending);
    }

    #[test]
    fn amount_mismatch_is_rejected() {
        let mut i = intent();
        let err = i
            .confirm(verification(Money(1), true, "mpesa"), now())
            .unwrap_err();
        assert!(matches!(err, CoreError::Validation(_)));
    }

    #[test]
    fn electronic_payment_cannot_be_confirmed_manually() {
        let mut i = intent();
        let err = i
            .confirm(verification(Money(250_000), true, "manual"), now())
            .unwrap_err();
        assert!(matches!(err, CoreError::Validation(_)));
    }

    #[test]
    fn verified_payment_confirms_exactly_once() {
        let mut i = intent();
        let p = i
            .confirm(verification(Money(250_000), true, "mpesa"), now())
            .unwrap();
        assert_eq!(p.status, PaymentStatus::Confirmed);
        assert!(i
            .confirm(verification(Money(250_000), true, "mpesa"), now())
            .is_err());
    }

    #[test]
    fn duplicate_gateway_reference_is_blocked_per_tenant() {
        let mut ledger = PaymentLedger::new();
        let mut a = intent();
        let pa = a
            .confirm(verification(Money(250_000), true, "mpesa"), now())
            .unwrap();
        ledger.record(&pa, "mpesa").unwrap();
        assert!(ledger.record(&pa, "mpesa").is_err());
        // Same reference in a different tenant is a different ledger entry.
        assert!(!ledger.is_known_reference("tenant-2", "mpesa", "QK12345678"));
    }

    #[test]
    fn duplicate_idempotency_key_is_blocked() {
        let mut ledger = PaymentLedger::new();
        let i = intent();
        ledger.register_intent(&i).unwrap();
        assert!(ledger.register_intent(&i).is_err());
    }

    #[test]
    fn refund_cannot_exceed_original() {
        let mut i = intent();
        let p = i
            .confirm(verification(Money(250_000), true, "mpesa"), now())
            .unwrap();
        assert!(validate_refund(&p, Money(250_001)).is_err());
        assert!(validate_refund(&p, Money(250_000)).is_ok());
    }

    #[test]
    fn weak_idempotency_keys_are_rejected() {
        assert!(PaymentIntent::new(
            "i",
            "t",
            "inv",
            Money(100),
            PaymentMethod::Cash,
            "short",
            now()
        )
        .is_err());
    }
}
