//! `netcore` — command line control for a local NetCore OS router.
//!
//! The CLI is a thin client over the same HTTP API the console uses. It holds
//! a session token in a user-private file, never a password.

use std::path::PathBuf;

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use clap::{Parser, Subcommand};
use serde_json::{json, Value};

#[derive(Parser)]
#[command(
    name = "netcore",
    version,
    about = "NetCore OS command line interface",
    long_about = "Talks to the local agent over HTTP. Run `netcore login` once."
)]
struct Cli {
    /// Agent base URL.
    #[arg(
        long,
        global = true,
        env = "NETCORE_URL",
        default_value = "http://127.0.0.1:8080"
    )]
    url: String,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Store a session token for subsequent commands.
    Login {
        #[arg(long, default_value = "admin")]
        username: String,
        /// Read the password from stdin instead of the command line.
        #[arg(long)]
        password_stdin: bool,
        #[arg(long)]
        password: Option<String>,
    },
    /// Forget the stored token.
    Logout,
    /// Router status: uptime, load, sessions, collections.
    Status,
    /// Interfaces with counters.
    Interfaces,
    /// Subscribers.
    Customers {
        #[command(subcommand)]
        action: Option<CustomersCommand>,
    },
    /// Invoices, newest first.
    Invoices,
    /// Record a manual payment against an invoice.
    Pay {
        invoice_id: String,
        /// Amount in minor units (cents).
        #[arg(long)]
        amount_cents: i64,
        #[arg(long, default_value = "cash")]
        method: String,
        #[arg(long)]
        reference: Option<String>,
        /// Idempotency key; generated when omitted.
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// Export an encrypted backup to a file.
    Backup {
        #[arg(long)]
        out: PathBuf,
        /// Passphrase; prompted on stdin when omitted.
        #[arg(long)]
        passphrase: Option<String>,
        /// Include password hashes. Handle the result as a secret.
        #[arg(long)]
        with_secrets: bool,
    },
    /// Licence and enabled modules.
    License,
}

#[derive(Subcommand)]
enum CustomersCommand {
    /// List customers.
    List {
        #[arg(long, default_value = "")]
        search: String,
    },
    /// Create a customer.
    Add {
        #[arg(long)]
        name: String,
        #[arg(long)]
        phone: String,
        #[arg(long)]
        email: Option<String>,
    },
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let base = cli.url.trim_end_matches('/').to_string();

    match cli.command {
        Command::Login {
            username,
            password_stdin,
            password,
        } => {
            let password = match (password, password_stdin) {
                (Some(p), _) => p,
                (None, true) => read_stdin()?,
                (None, false) => rpassword_prompt()?,
            };
            let body = post(
                &base,
                "/api/v1/auth/login",
                None,
                &json!({
                    "username": username,
                    "password": password,
                }),
            )?;
            let token = body
                .get("token")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("agent returned no token"))?;
            save_token(&base, token)?;
            println!("signed in as {username} on {base}");
        }
        Command::Logout => {
            let token = load_token(&base)?;
            let _ = post(&base, "/api/v1/auth/logout", Some(&token), &json!({}));
            clear_token(&base)?;
            println!("signed out");
        }
        Command::Status => {
            let v = get(&base, "/api/v1/system/status")?;
            print_status(&v);
        }
        Command::Interfaces => {
            let v = get(&base, "/api/v1/interfaces")?;
            let rows = v["interfaces"].as_array().cloned().unwrap_or_default();
            if rows.is_empty() {
                println!("no interfaces reported");
            }
            for i in rows {
                println!(
                    "{:<12} {:<5} mtu {:<5} {}",
                    i["name"].as_str().unwrap_or("?"),
                    if i["up"].as_bool().unwrap_or(false) {
                        "up"
                    } else {
                        "down"
                    },
                    i["mtu"].as_u64().unwrap_or(0),
                    i["addresses"]
                        .as_array()
                        .map(|a| a
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(","))
                        .unwrap_or_default()
                );
            }
        }
        Command::Customers { action } => match action.unwrap_or(CustomersCommand::List {
            search: String::new(),
        }) {
            CustomersCommand::List { search } => {
                let v = get(
                    &base,
                    &format!(
                        "/api/v1/billing/customers?limit=100&search={}",
                        urlencode(&search)
                    ),
                )?;
                for c in v["customers"].as_array().cloned().unwrap_or_default() {
                    println!(
                        "{:<12} {:<28} {:<16} {}",
                        c["account_number"].as_str().unwrap_or("?"),
                        c["full_name"].as_str().unwrap_or("?"),
                        c["phone"].as_str().unwrap_or("?"),
                        c["status"].as_str().unwrap_or("?")
                    );
                }
            }
            CustomersCommand::Add { name, phone, email } => {
                let v = post(
                    &base,
                    "/api/v1/billing/customers",
                    Some(&load_token(&base)?),
                    &json!({ "full_name": name, "phone": phone, "email": email }),
                )?;
                println!(
                    "created {} ({})",
                    v["account_number"].as_str().unwrap_or("?"),
                    v["id"].as_str().unwrap_or("?")
                );
            }
        },
        Command::Invoices => {
            let v = get(&base, "/api/v1/billing/invoices?limit=50")?;
            for i in v["invoices"].as_array().cloned().unwrap_or_default() {
                println!(
                    "{:<18} {:<24} {:<14} total {:>10} balance {:>10}",
                    i["number"].as_str().unwrap_or("?"),
                    i["customer"].as_str().unwrap_or("?"),
                    i["status"].as_str().unwrap_or("?"),
                    i["total_cents"].as_i64().unwrap_or(0),
                    i["balance_cents"].as_i64().unwrap_or(0)
                );
            }
        }
        Command::Pay {
            invoice_id,
            amount_cents,
            method,
            reference,
            idempotency_key,
        } => {
            let key = idempotency_key.unwrap_or_else(|| {
                format!(
                    "cli-{}-{}",
                    chrono::Utc::now().timestamp_millis(),
                    std::process::id()
                )
            });
            let v = post(
                &base,
                &format!("/api/v1/billing/invoices/{invoice_id}/payments"),
                Some(&load_token(&base)?),
                &json!({
                    "amount_cents": amount_cents,
                    "method": method,
                    "reference": reference,
                    "idempotency_key": key,
                }),
            )?;
            println!(
                "receipt {} · balance {}",
                v["receipt_number"].as_str().unwrap_or("?"),
                v["balance_cents"].as_i64().unwrap_or(0)
            );
        }
        Command::Backup {
            out,
            passphrase,
            with_secrets,
        } => {
            let passphrase = match passphrase {
                Some(p) => p,
                None => rpassword_prompt()?,
            };
            if passphrase.len() < 12 {
                bail!("passphrase must be at least 12 characters");
            }
            let v = post(
                &base,
                "/api/v1/backup/export",
                Some(&load_token(&base)?),
                &json!({ "passphrase": passphrase, "include_secrets": with_secrets }),
            )?;
            let blob = v["blob"]
                .as_str()
                .ok_or_else(|| anyhow!("agent returned no backup blob"))?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(blob)
                .context("backup blob is not valid base64")?;
            std::fs::write(&out, &bytes)
                .with_context(|| format!("cannot write {}", out.display()))?;
            println!(
                "wrote {} ({} bytes, {})",
                out.display(),
                bytes.len(),
                if with_secrets {
                    "includes secrets"
                } else {
                    "redacted"
                }
            );
        }
        Command::License => {
            let v = get(&base, "/api/v1/system/license")?;
            println!("edition          {}", v["edition"].as_str().unwrap_or("?"));
            println!(
                "licence          {}",
                v["license_id"].as_str().unwrap_or("none")
            );
            println!(
                "expires          {}",
                v["expires_at"].as_str().unwrap_or("never")
            );
            println!(
                "commercial valid {}",
                v["commercial_valid"].as_bool().unwrap_or(false)
            );
            println!(
                "in grace         {}",
                v["in_grace"].as_bool().unwrap_or(false)
            );
            let features = v["features"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            println!("modules          {features}");
            println!(
                "core always on   {}",
                v["core_features_always_on"].as_bool().unwrap_or(true)
            );
        }
    }
    Ok(())
}

fn print_status(v: &Value) {
    let s = &v["system"];
    println!("host      {}", s["hostname"].as_str().unwrap_or("?"));
    println!("model     {}", s["model"].as_str().unwrap_or("?"));
    println!("kernel    {}", s["kernel"].as_str().unwrap_or("?"));
    println!("uptime    {}s", s["uptime_secs"].as_u64().unwrap_or(0));
    println!(
        "load      {} {} {}",
        s["load_1m"].as_f64().unwrap_or(0.0),
        s["load_5m"].as_f64().unwrap_or(0.0),
        s["load_15m"].as_f64().unwrap_or(0.0)
    );
    println!(
        "wan       {}",
        s["wan_ip"].as_str().unwrap_or("not connected")
    );
    println!("adapter   {}", v["adapter"].as_str().unwrap_or("?"));
    println!("edition   {}", v["edition"].as_str().unwrap_or("?"));
    println!(
        "sessions  hotspot {} · pppoe {}",
        v["counts"]["hotspot_sessions"].as_i64().unwrap_or(0),
        v["counts"]["pppoe_sessions"].as_i64().unwrap_or(0)
    );
    println!(
        "today     {} cents collected · {} cents outstanding",
        v["revenue_today_cents"].as_i64().unwrap_or(0),
        v["outstanding_cents"].as_i64().unwrap_or(0)
    );
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn get(base: &str, path: &str) -> Result<Value> {
    let token = load_token(base)?;
    let res = ureq::get(&format!("{base}{path}"))
        .set("Authorization", &format!("Bearer {token}"))
        .call();
    handle(res)
}

fn post(base: &str, path: &str, token: Option<&str>, body: &Value) -> Result<Value> {
    let mut req = ureq::post(&format!("{base}{path}")).set("Content-Type", "application/json");
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    handle(req.send_json(body))
}

fn handle(res: Result<ureq::Response, ureq::Error>) -> Result<Value> {
    match res {
        Ok(r) => {
            let text = r.into_string().context("reading response")?;
            if text.is_empty() {
                return Ok(Value::Null);
            }
            serde_json::from_str(&text).context("agent returned invalid JSON")
        }
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
                .unwrap_or(text);
            Err(anyhow!("agent returned {code}: {message}"))
        }
        Err(e) => Err(anyhow!("cannot reach the agent: {e}")),
    }
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Token storage
// ---------------------------------------------------------------------------

fn state_dir() -> Result<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }
    .ok_or_else(|| anyhow!("cannot determine a config directory"))?;
    let dir = base.join("netcore");
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

fn token_path(base: &str) -> Result<PathBuf> {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(base.as_bytes());
    let short = &hex::encode(digest)[..16];
    Ok(state_dir()?.join(format!("session-{short}.json")))
}

fn save_token(base: &str, token: &str) -> Result<()> {
    let path = token_path(base)?;
    let body = json!({ "url": base, "token": token });
    std::fs::write(&path, serde_json::to_vec_pretty(&body)?)
        .with_context(|| format!("cannot write {}", path.display()))?;
    restrict(&path)?;
    Ok(())
}

fn load_token(base: &str) -> Result<String> {
    let path = token_path(base)?;
    let raw = std::fs::read(&path).with_context(|| {
        format!("not signed in on {base}; run `netcore --url {base} login` first")
    })?;
    let v: Value = serde_json::from_slice(&raw).context("stored session is corrupt")?;
    v["token"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("stored session has no token"))
}

fn clear_token(base: &str) -> Result<()> {
    let path = token_path(base)?;
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}

#[cfg(unix)]
fn restrict(path: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(0o600);
    std::fs::set_permissions(path, perms)?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict(_path: &std::path::Path) -> Result<()> {
    // Windows inherits the ACL of %APPDATA%; no portable chmod equivalent.
    Ok(())
}

fn read_stdin() -> Result<String> {
    use std::io::Read;
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s)?;
    Ok(s.trim_end_matches(['\r', '\n']).to_string())
}

/// Minimal prompt without pulling a terminal crate: echo cannot be disabled
/// portably in std, so the flag exists for scripted use.
fn rpassword_prompt() -> Result<String> {
    use std::io::Write;
    eprint!("password: ");
    std::io::stderr().flush()?;
    read_stdin()
}
