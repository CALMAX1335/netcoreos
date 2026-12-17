use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use netcore_core::error::CoreError;

#[cfg(feature = "sqlite")]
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

#[cfg(feature = "sqlite")]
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

#[cfg(feature = "sqlite")]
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
///
/// The fields accept both JSON numbers and query-string values. Query strings
/// arrive as text, and `#[serde(flatten)]` routes them through a content
/// buffer that cannot coerce `"200"` into an integer on its own. Without
/// these deserializers every `?limit=` request failed with HTTP 400.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Page {
    #[serde(default, deserialize_with = "int_or_string")]
    pub offset: i64,
    #[serde(default = "default_limit", deserialize_with = "int_or_string")]
    pub limit: i64,
}

fn int_or_string<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};

    struct IntVisitor;

    impl<'de> Visitor<'de> for IntVisitor {
        type Value = i64;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an integer or a string containing one")
        }

        fn visit_i64<E: de::Error>(self, value: i64) -> Result<i64, E> {
            Ok(value)
        }

        fn visit_u64<E: de::Error>(self, value: u64) -> Result<i64, E> {
            i64::try_from(value).map_err(|_| E::custom("integer out of range"))
        }

        fn visit_str<E: de::Error>(self, value: &str) -> Result<i64, E> {
            value.trim().parse::<i64>().map_err(E::custom)
        }
    }

    deserializer.deserialize_any(IntVisitor)
}

fn default_limit() -> i64 {
    50
}

impl Page {
    pub fn bounded(self) -> (i64, i64) {
        (self.offset.max(0), self.limit.clamp(1, 200))
    }
}

#[cfg(test)]
mod tests {
    use super::Page;

    /// Mirrors how the Central list routes receive pagination: a flattened
    /// `Page` beside another filter. This failed with HTTP 400 before the
    /// integer visitor was added.
    #[derive(serde::Deserialize)]
    struct Flattened {
        status: Option<String>,
        #[serde(flatten)]
        page: Page,
    }

    #[test]
    fn page_accepts_query_string_integers() {
        let q: Flattened = serde_urlencoded::from_str("limit=200&offset=20&status=active").unwrap();
        assert_eq!(q.page.limit, 200);
        assert_eq!(q.page.offset, 20);
        assert_eq!(q.status.as_deref(), Some("active"));
    }

    #[test]
    fn page_keeps_defaults_when_omitted() {
        let q: Flattened = serde_urlencoded::from_str("status=active").unwrap();
        assert_eq!(q.page.limit, 50);
        assert_eq!(q.page.offset, 0);
    }

    #[test]
    fn bounded_clamps_to_the_public_range() {
        let page: Flattened = serde_urlencoded::from_str("limit=9999&offset=-5").unwrap();
        assert_eq!(page.page.bounded(), (0, 200));
        let page: Flattened = serde_urlencoded::from_str("limit=0").unwrap();
        assert_eq!(page.page.bounded(), (0, 1));
    }
}
