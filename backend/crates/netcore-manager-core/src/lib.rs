//! Core logic for the NetCore OS Manager for Windows.
//!
//! The manager is a desktop client for operators with a handful of routers on
//! a LAN. It keeps a local list of routers, checks reachability, signs in to
//! one router at a time, and reads the agent's status and licence endpoints.
//!
//! It never writes credentials or session tokens to disk. The router list
//! holds names and base URLs only; a session lives in the desktop process and
//! disappears when the process exits.
//!
//! This crate is part of the Rust workspace so the request/response handling,
//! URL rules and store are unit tested on the same gate as the rest of the
//! backend. The Tauri shell is a separate, detached crate that pulls the
//! Tauri/WebView2 build stack and has its own Cargo.lock.

mod client;
mod error;
mod store;

pub use client::{
    AgentClient, Counts, Health, License, LicenseState, LoginUser, Session, Status, SystemSummary,
};
pub use error::ManagerError;
pub use store::{normalize_base_url, Manager, Router};
