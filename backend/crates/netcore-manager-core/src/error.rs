use thiserror::Error;

/// Every failure the manager can report to the desktop UI.
#[derive(Debug, Error)]
pub enum ManagerError {
    #[error("{0}")]
    Validation(String),

    #[error("{0}")]
    NotFound(String),

    #[error("{0}")]
    Store(String),

    #[error("{0}")]
    Transport(String),

    #[error("router returned HTTP {status}: {message}")]
    Http {
        status: u16,
        code: String,
        message: String,
    },

    #[error("{0}")]
    Json(String),
}

impl ManagerError {
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Self::Http { status: 401, .. })
    }

    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound(_))
    }
}
