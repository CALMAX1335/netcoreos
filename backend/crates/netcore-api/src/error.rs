use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use netcore_core::error::CoreError;

use crate::db::DbError;

/// Uniform error envelope: `{"error":{"code":"...","message":"..."}}`.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn validation(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "validation_failed", msg)
    }

    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", msg)
    }

    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", msg)
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", msg)
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", msg)
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "conflict", msg)
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        tracing::error!(error = %msg.into(), "internal error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "internal server error",
        )
    }

    pub fn not_implemented(what: &str) -> Self {
        Self::new(
            StatusCode::NOT_IMPLEMENTED,
            "not_implemented",
            format!("{what} is not implemented by the active system adapter"),
        )
    }

    pub fn service_unavailable(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, "service_unavailable", msg)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({
            "error": {"code": self.code, "message": self.message}
        });
        (self.status, Json(body)).into_response()
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {}: {}",
            self.status.as_u16(),
            self.code,
            self.message
        )
    }
}

impl std::error::Error for ApiError {}

impl From<DbError> for ApiError {
    fn from(e: DbError) -> Self {
        match e {
            DbError::Sqlite(inner) => ApiError::from(inner),
            DbError::Locked => ApiError::service_unavailable("database is busy; retry"),
            DbError::Migration(msg) => ApiError::internal(format!("migration: {msg}")),
            DbError::Other(msg) => ApiError::internal(msg),
        }
    }
}

impl From<CoreError> for ApiError {
    fn from(e: CoreError) -> Self {
        use CoreError::*;
        match e {
            AmountOverflow | NegativeAmount => ApiError::validation(e.to_string()),
            Overpayment(_) | InvoiceNotOpen(_) => ApiError::conflict(e.to_string()),
            DuplicateTransaction => ApiError::conflict(e.to_string()),
            InvalidTransition { .. } => ApiError::conflict(e.to_string()),
            SubscriptionInactive => ApiError::conflict(e.to_string()),
            LicenseExpired | LicenseSignatureInvalid | LicenseMalformed(_) => {
                ApiError::forbidden(e.to_string())
            }
            FeatureNotEntitled(_) => ApiError::forbidden(e.to_string()),
            Forbidden(_) => ApiError::forbidden(e.to_string()),
            Validation(_) => ApiError::validation(e.to_string()),
        }
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        match &e {
            rusqlite::Error::SqliteFailure(err, _)
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                ApiError::conflict("constraint violation")
            }
            _ => ApiError::internal(e.to_string()),
        }
    }
}

/// Consistent pagination for list endpoints.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Page {
    #[serde(default)]
    pub offset: i64,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    50
}

impl Page {
    pub fn bounded(self) -> (i64, i64) {
        (self.offset.max(0), self.limit.clamp(1, 200))
    }
}
