//! Headless exercise of the manager's agent client.
//!
//! Used by `scripts/smoke-manager-core.ps1` against a real `netcore-agent`:
//!
//!   manager_probe <base_url> <username>   (password on stdin)
//!
//! It runs health -> login -> status -> license -> logout, then checks that
//! the revoked token is refused with 401. Exit code 1 on any deviation.

use std::io::Read;

use netcore_manager_core::{AgentClient, ManagerError};

fn main() {
    if let Err(err) = run() {
        eprintln!("manager probe failed: {err}");
        std::process::exit(1);
    }
}

fn usage(reason: &str) -> ManagerError {
    ManagerError::Validation(format!(
        "{reason}; usage: manager_probe <base_url> <username> (password on stdin)"
    ))
}

fn run() -> Result<(), ManagerError> {
    let mut args = std::env::args().skip(1);
    let base = args.next().ok_or_else(|| usage("missing base URL"))?;
    let username = args.next().ok_or_else(|| usage("missing username"))?;
    if args.next().is_some() {
        return Err(usage("too many arguments"));
    }

    let mut password = String::new();
    std::io::stdin()
        .read_to_string(&mut password)
        .map_err(|e| ManagerError::Transport(format!("cannot read password from stdin: {e}")))?;
    let password = password.trim_end_matches(['\r', '\n']).to_string();
    if password.is_empty() {
        return Err(usage("empty password on stdin"));
    }

    let client = AgentClient::new(&base)?;

    let health = client.health()?;
    println!(
        "health ok product={} version={} status={}",
        health.product, health.version, health.status
    );
    if health.status != "ok" {
        return Err(ManagerError::Validation(format!(
            "health status is {}",
            health.status
        )));
    }

    let session = client.login(&username, &password)?;
    println!(
        "login ok user={} role={}",
        session.user.username, session.user.role
    );

    let status = client.status(&session.token)?;
    println!(
        "status ok edition={} adapter={} customers={} active_subscriptions={} revenue_today_cents={} outstanding_cents={}",
        status.edition,
        status.adapter,
        status.counts.customers,
        status.counts.active_subscriptions,
        status.revenue_today_cents,
        status.outstanding_cents
    );

    let license = client.license(&session.token)?;
    println!(
        "license ok edition={} features={} signature_verified={} commercial_valid={}",
        license.edition,
        license.features.len(),
        license.signature_verified,
        license.commercial_valid
    );

    client.logout(&session.token)?;
    println!("logout ok");

    match client.status(&session.token) {
        Err(err) if err.is_unauthorized() => {
            println!("revoked ok HTTP 401");
            Ok(())
        }
        Err(err) => Err(err),
        Ok(_) => Err(ManagerError::Validation(
            "revoked session still answered /system/status".into(),
        )),
    }
}
