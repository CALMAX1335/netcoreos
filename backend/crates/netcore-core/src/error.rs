use thiserror::Error;

use crate::money::Money;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("amount arithmetic overflowed")]
    AmountOverflow,

    #[error("amount must not be negative")]
    NegativeAmount,

    #[error("payment exceeds outstanding balance by {0}")]
    Overpayment(Money),

    #[error("invoice is not open for payment (state: {0})")]
    InvoiceNotOpen(String),

    #[error("duplicate payment: transaction reference already recorded")]
    DuplicateTransaction,

    #[error("invalid state transition from {from} to {to}")]
    InvalidTransition { from: String, to: String },

    #[error("subscription is not active")]
    SubscriptionInactive,

    #[error("license has expired")]
    LicenseExpired,

    #[error("license signature is invalid")]
    LicenseSignatureInvalid,

    #[error("licence is malformed: {0}")]
    LicenseMalformed(String),

    #[error("feature '{0}' is not entitled by the current licence")]
    FeatureNotEntitled(String),

    #[error("operation not permitted for role '{0}'")]
    Forbidden(String),

    #[error("validation failed: {0}")]
    Validation(String),
}

pub type CoreResult<T> = Result<T, CoreError>;
