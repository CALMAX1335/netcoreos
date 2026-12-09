//! Shared plumbing for the two NetCore HTTP services.
//!
//! Deliberately small: configuration, SQLite access, password hashing, token
//! issuing, request authentication and a consistent JSON error envelope.

pub mod auth;
pub mod config;
pub mod db;
pub mod error;

pub use auth::{AuthUser, TokenIssuer};
pub use config::Config;
pub use db::Db;
pub use error::{ApiError, ApiResult};
