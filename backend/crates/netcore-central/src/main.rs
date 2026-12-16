//! NetCore Central — the platform operator's service.
//!
//! This deployment serves the platform owner, not the ISPs. Each ISP keeps its
//! own data on its own router; Central holds only what the platform needs to
//! sell licences, bill ISPs and see router health.
//!
//! Tenant isolation: every business-scoped table carries `business_id`, and
//! every query filters on it. Platform roles are the only ones that may read
//! across businesses. See `AppState::scope`.

use std::sync::{Arc, RwLock};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use netcore_api::auth::{hash_password, role_to_str, LoginLimiter, TokenIssuer};
use netcore_api::{ApiError, Db};
use netcore_core::rbac::Role;
use tokio::net::TcpListener;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

mod pg;
mod routes;
mod state;

use pg::PgDb;
use state::AppState;

const CENTRAL_SCHEMA: &str = include_str!("../../../../database/migrations/central/0001_init.sql");

#[derive(Debug, Clone)]
pub struct CentralConfig {
    pub bind: String,
    pub db_path: std::path::PathBuf,
    pub data_dir: std::path::PathBuf,
    pub token_secret: Vec<u8>,
    pub token_ttl_secs: i64,
    pub dev_mode: bool,
    pub version: String,
    /// `NETCORE_CENTRAL_DATABASE_URL`. Absent means SQLite, the current
    /// development backend. A configured URL never falls back silently.
    pub database_url: Option<String>,
    /// `NETCORE_CENTRAL_APP_DATABASE_URL`. Optional second login for the
    /// tenant connection. Absent means the main URL with `SET ROLE
    /// netcore_app`, which needs a role grant.
    pub app_database_url: Option<String>,
    /// `NETCORE_CENTRAL_MIGRATE=1`. Applies the Postgres schema on boot.
    /// Off by default: a deployment applies migrations deliberately with an
    /// administrator role. SQLite always migrates on boot.
    pub migrate: bool,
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

impl From<rusqlite::Error> for CentralError {
    fn from(e: rusqlite::Error) -> Self {
        CentralError::Api(ApiError::from(e))
    }
}

impl From<netcore_api::db::DbError> for CentralError {
    fn from(e: netcore_api::db::DbError) -> Self {
        CentralError::Api(ApiError::internal(e.to_string()))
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

    // One backend per process. A configured Postgres URL never falls back to
    // SQLite; an unreachable database fails startup.
    let (db, pg) = match cfg.database_url.as_deref() {
        Some(url) => {
            let pg = PgDb::connect(url, cfg.app_database_url.as_deref()).await?;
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
            // Placeholder handle: no route reads it while Postgres mode is
            // active. Routes outside auth and users answer 501.
            (Db::in_memory()?, Some(pg))
        }
        None => {
            let db = Db::open(&cfg.db_path)?;
            db.migrate_with(CENTRAL_SCHEMA)?;
            seed_owner(&db, &cfg)?;
            (db, None)
        }
    };

    if pg.is_some() {
        tracing::info!(
            "PostgreSQL backend: platform connection serves staff; tenant requests run as netcore_app under row-level security"
        );
    }

    let signing_key = load_signing_key();
    if signing_key.is_none() {
        tracing::warn!(
            "NETCORE_LICENSE_SIGNING_KEY is not set: licence issuance is disabled on this deployment"
        );
    }

    let state = AppState {
        db,
        pg,
        issuer: TokenIssuer::new(cfg.token_secret.clone(), cfg.token_ttl_secs),
        cfg: Arc::new(cfg.clone()),
        limiter: Arc::new(LoginLimiter::default_policy()),
        started: std::time::Instant::now(),
        signing_key: Arc::new(RwLock::new(signing_key)),
    };

    // Both backends register the same routes; each handler dispatches on
    // `state.pg` before touching SQLite.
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

async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "product": "NetCore Central",
        "version": env!("CARGO_PKG_VERSION"),
        "database": if state.pg.is_some() { "postgres" } else { "sqlite" },
    }))
}

/// The API has no route for this path on either backend. Kept explicit because
/// Central's clients should see a 404, not a 501, when they call a path this
/// service never served.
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

        let data_dir = std::path::PathBuf::from(
            std::env::var("NETCORE_DATA_DIR").unwrap_or_else(|_| "central-data".into()),
        );
        std::fs::create_dir_all(&data_dir)
            .map_err(|e| CentralError::Config(format!("data directory: {e}")))?;
        let db_path = std::env::var("NETCORE_DB")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| data_dir.join("central.db"));

        let database_url = std::env::var("NETCORE_CENTRAL_DATABASE_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        if let Some(url) = &database_url {
            if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
                return Err(CentralError::Config(
                    "NETCORE_CENTRAL_DATABASE_URL must be a postgres:// or postgresql:// URL"
                        .into(),
                ));
            }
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
            if database_url.is_none() {
                return Err(CentralError::Config(
                    "NETCORE_CENTRAL_APP_DATABASE_URL is set without NETCORE_CENTRAL_DATABASE_URL"
                        .into(),
                ));
            }
        }

        Ok(Self {
            bind: std::env::var("NETCORE_BIND").unwrap_or_else(|_| "127.0.0.1:9090".into()),
            db_path,
            data_dir,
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

fn seed_owner(db: &Db, cfg: &CentralConfig) -> Result<(), Box<dyn std::error::Error>> {
    let count: i64 =
        db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)))?;
    if count > 0 {
        return Ok(());
    }
    let password = match std::env::var("NETCORE_CENTRAL_ADMIN_PASSWORD") {
        Ok(p) => p,
        Err(_) => {
            let pw = generate_owner_password();
            print_owner_credentials(&pw);
            pw
        }
    };
    let hash = hash_password(&password).map_err(|e| e.message)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    db.with_conn(|c| {
        c.execute(
            "INSERT INTO users (id, business_id, username, password_hash, role, active, created_at)
             VALUES (?1, NULL, 'owner', ?2, ?3, 1, ?4)",
            rusqlite::params![id, hash, role_to_str(Role::PlatformOwner), now],
        )
    })?;
    tracing::info!("created platform owner account 'owner'");
    let _ = cfg;
    Ok(())
}
