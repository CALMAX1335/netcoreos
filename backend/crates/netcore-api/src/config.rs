use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("environment variable {0} is required")]
    Missing(&'static str),
    #[error("{0} must be at least {1} bytes")]
    TooShort(&'static str, usize),
    #[error("{0} is not a valid value: {1}")]
    Invalid(&'static str, String),
}

/// Runtime configuration. Secrets arrive from the environment or from the
/// router's protected secret file; nothing is compiled in.
#[derive(Debug, Clone)]
pub struct Config {
    pub bind: String,
    pub db_path: PathBuf,
    pub data_dir: PathBuf,
    pub token_secret: Vec<u8>,
    pub token_ttl_secs: i64,
    pub dev_mode: bool,
    /// Ed25519 public key (hex) used to verify commercial licences.
    pub license_pubkey: Option<String>,
    pub license_path: Option<PathBuf>,
    pub tenant_id: String,
    pub version: String,
}

impl Config {
    /// Load from `NETCORE_*` environment variables.
    ///
    /// In production (`NETCORE_DEV` unset) `NETCORE_TOKEN_SECRET` is required.
    /// In dev mode a random per-process secret is generated; that invalidates
    /// sessions on restart and is never acceptable for a router.
    pub fn from_env() -> Result<Self, ConfigError> {
        let dev_mode = std::env::var("NETCORE_DEV").as_deref() == Ok("1");
        let token_secret = match std::env::var("NETCORE_TOKEN_SECRET") {
            Ok(v) if v.len() >= 32 => v.into_bytes(),
            Ok(_) => {
                return Err(ConfigError::TooShort("NETCORE_TOKEN_SECRET", 32));
            }
            Err(_) => {
                // The router keeps the secret in a root-only file and points
                // here. Reading it directly keeps it out of the process list.
                if let Ok(path) = std::env::var("NETCORE_TOKEN_SECRET_FILE") {
                    let raw = std::fs::read_to_string(&path).map_err(|e| {
                        ConfigError::Invalid("NETCORE_TOKEN_SECRET_FILE", e.to_string())
                    })?;
                    let value = raw.trim();
                    if value.len() < 32 {
                        return Err(ConfigError::TooShort("NETCORE_TOKEN_SECRET_FILE", 32));
                    }
                    value.as_bytes().to_vec()
                } else if dev_mode {
                    use rand::RngCore;
                    let mut buf = [0u8; 32];
                    rand::rngs::OsRng.fill_bytes(&mut buf);
                    tracing::warn!("NETCORE_DEV=1: generated an ephemeral token secret");
                    buf.to_vec()
                } else {
                    return Err(ConfigError::Missing("NETCORE_TOKEN_SECRET"));
                }
            }
        };

        let data_dir =
            PathBuf::from(std::env::var("NETCORE_DATA_DIR").unwrap_or_else(|_| "data".into()));
        std::fs::create_dir_all(&data_dir)
            .map_err(|e| ConfigError::Invalid("NETCORE_DATA_DIR", e.to_string()))?;

        let db_path = std::env::var("NETCORE_DB")
            .map(PathBuf::from)
            .unwrap_or_else(|_| data_dir.join("netcore.db"));
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ConfigError::Invalid("NETCORE_DB", e.to_string()))?;
        }

        Ok(Self {
            bind: std::env::var("NETCORE_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into()),
            db_path,
            data_dir,
            token_secret,
            token_ttl_secs: std::env::var("NETCORE_TOKEN_TTL")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(8 * 3600),
            dev_mode,
            license_pubkey: std::env::var("NETCORE_LICENSE_PUBKEY").ok(),
            license_path: std::env::var("NETCORE_LICENSE_FILE")
                .ok()
                .map(PathBuf::from),
            tenant_id: std::env::var("NETCORE_TENANT").unwrap_or_else(|_| "local".into()),
            version: env!("CARGO_PKG_VERSION").to_string(),
        })
    }

    pub fn is_secure(&self) -> bool {
        !self.dev_mode
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_requires_a_real_secret() {
        std::env::remove_var("NETCORE_TOKEN_SECRET");
        std::env::remove_var("NETCORE_DEV");
        assert!(matches!(
            Config::from_env(),
            Err(ConfigError::Missing("NETCORE_TOKEN_SECRET"))
        ));
    }
}
