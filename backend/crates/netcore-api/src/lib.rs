//! Shared plumbing for the two NetCore HTTP services.
//!
//! Deliberately small: configuration, password hashing, token issuing, request
//! authentication and a consistent JSON error envelope. The SQLite wrapper is
//! behind the `sqlite` feature and is compiled only for the router agent.

pub mod auth;
pub mod config;
#[cfg(feature = "sqlite")]
pub mod db;
pub mod error;

pub use auth::{AuthUser, TokenIssuer};
pub use config::Config;
#[cfg(feature = "sqlite")]
pub use db::Db;
pub use error::{ApiError, ApiResult};
