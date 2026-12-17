//! NetCore Central — the platform operator's service.
//!
//! This deployment serves the platform owner, not the ISPs. Each ISP keeps its
//! own data on its own router; Central holds only what the platform needs to
//! sell licences, bill ISPs and see router health.
//!
//! Central runs on PostgreSQL. Tenant isolation: every business-scoped table
//! carries `business_id`, row-level security narrows `netcore_app` to
//! `netcore.business_id`, and every query filters on the scope as well. See
//! `AppState::scope`.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use netcore_api::auth::{LoginLimiter, TokenIssuer};
use netcore_api::ApiError;
use tokio::net::TcpListener;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

mod pg;
mod routes;
mod state;

use pg::{PgDb, PgSettings};
use state::AppState;

#[derive(Debug, Clone)]
pub struct CentralConfig {
    pub bind: String,
    pub token_secret: Vec<u8>,
    pub token_ttl_secs: i64,
    pub dev_mode: bool,
    pub version: String,
    /// `NETCORE_CENTRAL_DATABASE_URL`. Required: PostgreSQL is Central's only
    /// datastore. A configured URL never falls back to anything else.
    pub database_url: String,
    /// `NETCORE_CENTRAL_APP_DATABASE_URL`. Optional second login for the
    /// tenant connection. Absent means the main URL with `SET ROLE
    /// netcore_app`, which needs a role grant.
    pub app_database_url: Option<String>,
    /// `NETCORE_CENTRAL_MIGRATE=1`. Applies the Postgres schema on boot.
    /// Off by default: a deployment applies migrations deliberately with an
    /// administrator role.
    pub migrate: bool,
    /// `NETCORE_CENTRAL_DB_POOL_SIZE`. Connections per pool (platform and
    /// tenant each). Default 8, allowed 1..=64.
    pub db_pool_size: usize,
    /// `NETCORE_CENTRAL_DB_POOL_TIMEOUT`. Seconds a request waits for a free
    /// pooled connection before failing. Default 30.
    pub db_pool_timeout_secs: u64,
    /// `NETCORE_CENTRAL_DATABASE_CA`. Optional PEM file with additional
    /// trusted PostgreSQL server roots (private CA). Public Mozilla roots are
    /// always loaded; there is no option to skip verification.
    pub database_ca: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
pub enum CentralError {
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error("{0}")]
    Config(String),
}

impl IntoResponse for CentralError {
    fn into_response(self) -> Response {
        match self {
            CentralError::Api(e) => e.into_response(),
            CentralError::Config(message) => {
                tracing::error!(error = %message, "central configuration error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "error": {"code": "configuration_error", "message": message}
                    })),
                )
                    .into_response()
            }
        }
    }
}

impl From<tokio_postgres::Error> for CentralError {
    fn from(e: tokio_postgres::Error) -> Self {
        if let Some(db) = e.as_db_error() {
            if db.code() == &tokio_postgres::error::SqlState::UNIQUE_VIOLATION {
                return CentralError::Api(ApiError::conflict("constraint violation"));
            }
        }
        CentralError::Api(ApiError::internal(e.to_string()))
    }
}

impl CentralError {
    /// Collapse to the API error the extractor needs. Configuration failures
    /// during a request become a generic internal error; they were already
    /// logged at startup.
    pub fn into_api(self) -> ApiError {
        match self {
            CentralError::Api(e) => e,
            CentralError::Config(message) => ApiError::internal(message),
        }
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    if let Err(e) = run().await {
        tracing::error!(error = %e, "netcore-central failed to start");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = CentralConfig::from_env()?;

    // An unreachable database fails startup; there is no fallback.
    let pg = PgDb::connect(
        &cfg.database_url,
        cfg.app_database_url.as_deref(),
        &PgSettings {
            pool_size: cfg.db_pool_size,
            acquire_timeout: std::time::Duration::from_secs(cfg.db_pool_timeout_secs),
            ca_file: cfg.database_ca.clone(),
            require_tls: !cfg.dev_mode,
        },
    )
    .await?;
    if cfg.migrate {
        pg.apply_schema().await?;
    }
    let generated = std::env::var("NETCORE_CENTRAL_ADMIN_PASSWORD").is_err();
    let password = match std::env::var("NETCORE_CENTRAL_ADMIN_PASSWORD") {
        Ok(p) => p,
        Err(_) => generate_owner_password(),
    };
    if pg.seed_owner(&password).await? && generated {
        print_owner_credentials(&password);
    }
    tracing::info!(
        pool_size = cfg.db_pool_size,
        tls_required = !cfg.dev_mode,
        "PostgreSQL backend: pooled connections; platform pool serves staff, tenant pool runs as netcore_app under row-level security"
    );

    let signing_key = load_signing_key();
    if signing_key.is_none() {
        tracing::warn!(
            "NETCORE_LICENSE_SIGNING_KEY is not set: licence issuance is disabled on this deployment"
        );
    }

    let state = AppState {
        pg,
        issuer: TokenIssuer::new(cfg.token_secret.clone(), cfg.token_ttl_secs),
        cfg: Arc::new(cfg.clone()),
        limiter: Arc::new(LoginLimiter::default_policy()),
        started: std::time::Instant::now(),
        signing_key: Arc::new(RwLock::new(signing_key)),
    };

    let api = Router::new()
        .merge(routes::auth::routes())
        .merge(routes::platform::routes())
        .merge(routes::billing::routes())
        .merge(routes::licensing::routes())
        .fallback(not_found);

    let app = Router::new()
        .route("/healthz", get(health))
        .nest("/api/v1", api)
        .fallback(not_found)
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let listener = TcpListener::bind(&cfg.bind).await?;
    tracing::info!(bind = %cfg.bind, version = %cfg.version, "netcore-central listening");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn health(State(_state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "product": "NetCore Central",
        "version": env!("CARGO_PKG_VERSION"),
        "database": "postgres",
    }))
}

/// The API has no route for this path. Kept explicit because Central's
/// clients should see a 404, not a 501, when they call a path this service
/// never served.
async fn not_found() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({
            "error": {
                "code": "not_found",
                "message": "no such route"
            }
        })),
    )
}

impl CentralConfig {
    fn from_env() -> Result<Self, CentralError> {
        let dev_mode = std::env::var("NETCORE_DEV").as_deref() == Ok("1");
        let token_secret = match std::env::var("NETCORE_TOKEN_SECRET") {
            Ok(v) if v.len() >= 32 => v.into_bytes(),
            Ok(_) => {
                return Err(CentralError::Config(
                    "NETCORE_TOKEN_SECRET must be at least 32 bytes".into(),
                ))
            }
            Err(_) if dev_mode => {
                use rand::RngCore;
                let mut buf = [0u8; 32];
                rand::rngs::OsRng.fill_bytes(&mut buf);
                tracing::warn!("NETCORE_DEV=1: generated an ephemeral token secret");
                buf.to_vec()
            }
            Err(_) => {
                return Err(CentralError::Config(
                    "NETCORE_TOKEN_SECRET is required in production".into(),
                ))
            }
        };

        let database_url = std::env::var("NETCORE_CENTRAL_DATABASE_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                CentralError::Config(
                    "NETCORE_CENTRAL_DATABASE_URL is required: Central runs only on PostgreSQL"
                        .into(),
                )
            })?;
        if !database_url.starts_with("postgres://") && !database_url.starts_with("postgresql://") {
            return Err(CentralError::Config(
                "NETCORE_CENTRAL_DATABASE_URL must be a postgres:// or postgresql:// URL".into(),
            ));
        }
        let app_database_url = std::env::var("NETCORE_CENTRAL_APP_DATABASE_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        if let Some(url) = &app_database_url {
            if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
                return Err(CentralError::Config(
                    "NETCORE_CENTRAL_APP_DATABASE_URL must be a postgres:// or postgresql:// URL"
                        .into(),
                ));
            }
        }

        let database_ca = std::env::var("NETCORE_CENTRAL_DATABASE_CA")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let db_pool_size = match std::env::var("NETCORE_CENTRAL_DB_POOL_SIZE") {
            Ok(raw) => {
                let n: usize = raw.trim().parse().map_err(|_| {
                    CentralError::Config(
                        "NETCORE_CENTRAL_DB_POOL_SIZE must be an integer between 1 and 64".into(),
                    )
                })?;
                if !(1..=64).contains(&n) {
                    return Err(CentralError::Config(
                        "NETCORE_CENTRAL_DB_POOL_SIZE must be between 1 and 64".into(),
                    ));
                }
                n
            }
            Err(_) => 8,
        };
        let db_pool_timeout_secs = match std::env::var("NETCORE_CENTRAL_DB_POOL_TIMEOUT") {
            Ok(raw) => {
                let n: u64 = raw.trim().parse().map_err(|_| {
                    CentralError::Config(
                        "NETCORE_CENTRAL_DB_POOL_TIMEOUT must be a positive number of seconds"
                            .into(),
                    )
                })?;
                if n == 0 {
                    return Err(CentralError::Config(
                        "NETCORE_CENTRAL_DB_POOL_TIMEOUT must be at least 1 second".into(),
                    ));
                }
                n
            }
            Err(_) => 30,
        };

        Ok(Self {
            bind: std::env::var("NETCORE_BIND").unwrap_or_else(|_| "127.0.0.1:9090".into()),
            token_secret,
            token_ttl_secs: std::env::var("NETCORE_TOKEN_TTL")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(8 * 3600),
            dev_mode,
            version: env!("CARGO_PKG_VERSION").to_string(),
            database_url,
            app_database_url,
            migrate: std::env::var("NETCORE_CENTRAL_MIGRATE")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
            db_pool_size,
            db_pool_timeout_secs,
            database_ca,
        })
    }
}

fn load_signing_key() -> Option<ed25519_dalek::SigningKey> {
    let hex_seed = std::env::var("NETCORE_LICENSE_SIGNING_KEY").ok()?;
    let bytes = match hex::decode(hex_seed.trim()) {
        Ok(b) => b,
        Err(e) => {
            tracing::error!(error = %e, "licence signing key is not valid hex");
            return None;
        }
    };
    let seed: [u8; 32] = match bytes.try_into() {
        Ok(s) => s,
        Err(_) => {
            tracing::error!("licence signing key must be exactly 32 bytes");
            return None;
        }
    };
    Some(ed25519_dalek::SigningKey::from_bytes(&seed))
}

fn generate_owner_password() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..24)
        .map(|_| {
            const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
            CHARS[rng.gen_range(0..CHARS.len())] as char
        })
        .collect()
}

fn print_owner_credentials(pw: &str) {
    eprintln!("==============================================================");
    eprintln!(" NETCORE CENTRAL first boot");
    eprintln!(" Generated platform owner credentials:");
    eprintln!("   username: owner");
    eprintln!("   password: {pw}");
    eprintln!(" Change this password immediately after signing in.");
    eprintln!("==============================================================");
}
