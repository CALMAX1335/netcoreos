//! NetCore Core — domain logic for the NetCore OS ecosystem.
//!
//! This crate is pure: no database, no network, no filesystem. Everything
//! here is deterministic and unit-testable. The router agent and the Central
//! platform both depend on it, which keeps billing and licensing semantics
//! identical on both sides of the wire.

pub mod billing;
pub mod error;
pub mod invoice;
pub mod license;
pub mod money;
pub mod payments;
pub mod rbac;

pub use error::{CoreError, CoreResult};
pub use money::Money;
