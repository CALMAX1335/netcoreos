//! NetCore OS router service.
//!
//! Binds to loopback by default; the OpenWrt web server proxies to it. It
//! never requires an internet connection, and never contacts Central unless
//! the operator has enabled remote monitoring.

use std::sync::{Arc, RwLock};

use netcore_api::auth::{hash_password, role_to_str, LoginLimiter, TokenIssuer};
use netcore_api::{Config, Db};
use netcore_core::license::{Entitlements, SignedLicense};
use netcore_core::rbac::Role;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

mod backup;
mod routes;
mod state;
mod system;

use state::AppState;
use system::mock::MockSystem;
use system::SystemAdapter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    if let Err(e) = run().await {
        tracing::error!(error = %e, "netcore-agent failed to start");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = Config::from_env()?;
    let db = Db::open(&cfg.db_path)?;
    db.migrate()?;

    seed_admin(&db, &cfg)?;

    let issuer = TokenIssuer::from_config(&cfg);
    let (license, verified) = load_license(&cfg);
    for f in netcore_core::license::Feature::CORE {
        debug_assert!(license.has(f));
    }

    let adapter: Arc<dyn SystemAdapter> = if cfg!(target_os = "linux") && !cfg.dev_mode {
        Arc::new(system::linux::LinuxSystem::new(cfg.tenant_id.clone()))
    } else {
        tracing::warn!("using the mock system adapter — no kernel changes will be made");
        Arc::new(MockSystem::new())
    };

    let state = AppState {
        db,
        issuer,
        cfg: Arc::new(cfg.clone()),
        system: adapter,
        limiter: Arc::new(LoginLimiter::default_policy()),
        started: std::time::Instant::now(),
        tenant: cfg.tenant_id.clone(),
        license: Arc::new(RwLock::new(license)),
        license_verified: verified,
    };

    let app = routes::router(state);
    let listener = TcpListener::bind(&cfg.bind).await?;
    tracing::info!(bind = %cfg.bind, version = %cfg.version, "netcore-agent listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

fn load_license(cfg: &Config) -> (Entitlements, bool) {
    let (Some(path), Some(pubkey)) = (&cfg.license_path, &cfg.license_pubkey) else {
        return (Entitlements::community(), false);
    };
    let Ok(bytes) = std::fs::read(path) else {
        tracing::warn!(path = %path.display(), "licence file missing; running Community");
        return (Entitlements::community(), false);
    };
    let Ok(signed) = serde_json::from_slice::<SignedLicense>(&bytes) else {
        tracing::error!(path = %path.display(), "licence file is not valid JSON");
        return (Entitlements::community(), false);
    };
    match Entitlements::verify(&signed, pubkey, chrono::Utc::now()) {
        Ok(e) => {
            tracing::info!(
                edition = ?e.edition,
                license = ?e.license_id,
                valid = e.commercial_valid,
                "licence loaded"
            );
            (e, true)
        }
        Err(err) => {
            // A bad licence never stops the router. It lowers the edition.
            tracing::error!(error = %err, "licence verification failed; running Community");
            (Entitlements::community(), false)
        }
    }
}

fn seed_admin(db: &Db, cfg: &Config) -> Result<(), Box<dyn std::error::Error>> {
    let count: i64 =
        db.with_conn(|c| c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)))?;
    if count > 0 {
        return Ok(());
    }
    let password = match std::env::var("NETCORE_ADMIN_PASSWORD") {
        Ok(p) => p,
        Err(_) => {
            use rand::Rng;
            let mut rng = rand::thread_rng();
            let pw: String = (0..20)
                .map(|_| {
                    const CHARS: &[u8] =
                        b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
                    CHARS[rng.gen_range(0..CHARS.len())] as char
                })
                .collect();
            eprintln!("==============================================================");
            eprintln!(" NETCORE OS first boot");
            eprintln!(" No administrator existed. Generated credentials:");
            eprintln!("   username: admin");
            eprintln!("   password: {pw}");
            eprintln!(" Change this password at first login.");
            eprintln!("==============================================================");
            pw
        }
    };
    let hash = hash_password(&password).map_err(|e| e.message)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    db.with_conn(|c| {
        c.execute(
            "INSERT INTO users (id, username, password_hash, role, active, created_at)
             VALUES (?1, 'admin', ?2, ?3, 1, ?4)",
            rusqlite::params![id, hash, role_to_str(Role::BusinessOwner), now],
        )
    })?;
    tracing::info!("created first administrator account 'admin'");
    let _ = cfg;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("install ctrl-c handler");
    };
    #[cfg(unix)]
    let term = async {
        use tokio::signal::unix::{signal, SignalKind};
        let mut s = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        s.recv().await;
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
    tracing::info!("shutting down");
}
