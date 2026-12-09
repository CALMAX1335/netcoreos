//! Encrypted configuration and data backup.
//!
//! Format (`NCBK1`):
//!   magic(5) || salt(16) || nonce(24) || XChaCha20-Poly1305 ciphertext
//!
//! The key is derived with Argon2id from the operator passphrase. Backups
//! include password hashes, so they are never written unencrypted by the API.
//! A separate redacted JSON export exists for data-portability requests.

use std::collections::BTreeMap;

use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const MAGIC: &[u8; 5] = b"NCBK1";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("passphrase must be at least 12 characters")]
    WeakPassphrase,
    #[error("backup is malformed or truncated")]
    Malformed,
    #[error("backup could not be decrypted (wrong passphrase or corruption)")]
    Decrypt,
    #[error("database error: {0}")]
    Db(String),
    #[error("unsupported backup format {0}")]
    Format(u32),
}

pub fn encrypt(payload: &[u8], passphrase: &str) -> Result<Vec<u8>, BackupError> {
    if passphrase.len() < 12 {
        return Err(BackupError::WeakPassphrase);
    }
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    rand::thread_rng().fill_bytes(&mut nonce);

    let mut key = [0u8; 32];
    argon2::Argon2::default()
        .hash_password_into(passphrase.as_bytes(), &salt, &mut key)
        .map_err(|_| BackupError::Decrypt)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let ciphertext = cipher
        .encrypt(XNonce::from_slice(&nonce), payload)
        .map_err(|_| BackupError::Decrypt)?;

    let mut out = Vec::with_capacity(MAGIC.len() + SALT_LEN + NONCE_LEN + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn decrypt(blob: &[u8], passphrase: &str) -> Result<Vec<u8>, BackupError> {
    let header = MAGIC.len() + SALT_LEN + NONCE_LEN;
    if blob.len() <= header || &blob[..MAGIC.len()] != MAGIC {
        return Err(BackupError::Malformed);
    }
    if passphrase.len() < 12 {
        return Err(BackupError::WeakPassphrase);
    }
    let salt = &blob[MAGIC.len()..MAGIC.len() + SALT_LEN];
    let nonce = &blob[MAGIC.len() + SALT_LEN..header];
    let ciphertext = &blob[header..];

    let mut key = [0u8; 32];
    argon2::Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|_| BackupError::Decrypt)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    cipher
        .decrypt(XNonce::from_slice(nonce), ciphertext)
        .map_err(|_| BackupError::Decrypt)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableDump {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Backup {
    pub format: u32,
    pub created_at: String,
    pub product: String,
    pub version: String,
    pub tables: BTreeMap<String, TableDump>,
}

pub const FORMAT: u32 = 1;

/// Insertion order respects foreign keys; deletion runs in reverse.
pub const TABLES: &[&str] = &[
    "schema_migrations",
    "users",
    "settings",
    "customers",
    "internet_packages",
    "subscriptions",
    "invoices",
    "invoice_lines",
    "payments",
    "expenses",
    "hotspot_users",
    "hotspot_vouchers",
    "hotspot_sessions",
    "pppoe_users",
    "pppoe_sessions",
    "bandwidth_profiles",
    "sms_wallets",
    "sms_messages",
    "update_history",
    "recovery_points",
    "audit_log",
    "sessions",
];

pub fn export_json(conn: &Connection) -> Result<Backup, BackupError> {
    let mut tables = BTreeMap::new();
    for table in TABLES {
        let mut stmt = conn
            .prepare(&format!("SELECT * FROM {table}"))
            .map_err(|e| BackupError::Db(e.to_string()))?;
        let columns: Vec<String> = stmt
            .column_names()
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut rows = Vec::new();
        let mut query = stmt
            .query([])
            .map_err(|e| BackupError::Db(e.to_string()))?;
        while let Some(row) = query
            .next()
            .map_err(|e| BackupError::Db(e.to_string()))?
        {
            let mut cells = Vec::with_capacity(columns.len());
            for i in 0..columns.len() {
                let v = row
                    .get_ref(i)
                    .map_err(|e| BackupError::Db(e.to_string()))?;
                cells.push(sql_to_json(v));
            }
            rows.push(cells);
        }
        tables.insert(
            table.to_string(),
            TableDump {
                columns,
                rows,
            },
        );
    }
    Ok(Backup {
        format: FORMAT,
        created_at: chrono::Utc::now().to_rfc3339(),
        product: "NetCore OS".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        tables,
    })
}

fn sql_to_json(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => json!({
            "$b64": base64::engine::general_purpose::STANDARD.encode(b)
        }),
    }
}

fn json_to_sql(v: &Value) -> Result<SqlValue, BackupError> {
    Ok(match v {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(i64::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SqlValue::Integer(i)
            } else {
                SqlValue::Real(n.as_f64().ok_or(BackupError::Malformed)?)
            }
        }
        Value::String(s) => SqlValue::Text(s.clone()),
        Value::Object(o) => {
            let b64 = o.get("$b64").and_then(|v| v.as_str()).ok_or(BackupError::Malformed)?;
            SqlValue::Blob(
                base64::engine::general_purpose::STANDARD
                    .decode(b64)
                    .map_err(|_| BackupError::Malformed)?,
            )
        }
        _ => return Err(BackupError::Malformed),
    })
}

pub fn restore(conn: &Connection, backup: &Backup) -> Result<(), BackupError> {
    if backup.format != FORMAT {
        return Err(BackupError::Format(backup.format));
    }
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| BackupError::Db(e.to_string()))?;
    // Delete in reverse dependency order.
    for table in TABLES.iter().rev() {
        if backup.tables.contains_key(*table) {
            tx.execute(&format!("DELETE FROM {table}"), [])
                .map_err(|e| BackupError::Db(e.to_string()))?;
        }
    }
    for table in TABLES {
        let Some(dump) = backup.tables.get(*table) else {
            continue;
        };
        if dump.columns.is_empty() {
            continue;
        }
        let placeholders = (1..=dump.columns.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({placeholders})",
            dump.columns.join(", ")
        );
        for row in &dump.rows {
            if row.len() != dump.columns.len() {
                return Err(BackupError::Malformed);
            }
            let values = row
                .iter()
                .map(json_to_sql)
                .collect::<Result<Vec<_>, _>>()?;
            tx.execute(&sql, rusqlite::params_from_iter(values))
                .map_err(|e| BackupError::Db(e.to_string()))?;
        }
    }
    tx.commit().map_err(|e| BackupError::Db(e.to_string()))?;
    Ok(())
}

/// Remove secrets and session material for a portable data export.
pub fn redact(backup: &mut Backup) {
    backup.tables.remove("sessions");
    if let Some(users) = backup.tables.get_mut("users") {
        let secret_cols: Vec<usize> = users
            .columns
            .iter()
            .enumerate()
            .filter(|(_, c)| c.as_str() == "password_hash" || c.as_str() == "mfa_secret")
            .map(|(i, _)| i)
            .collect();
        for row in &mut users.rows {
            for i in &secret_cols {
                if let Some(cell) = row.get_mut(*i) {
                    *cell = Value::String("[redacted]".into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use netcore_api::db::test_db;

    #[test]
    fn encryption_round_trip_and_tamper_rejection() {
        let payload = b"{\"hello\":\"netcore\"}";
        let blob = encrypt(payload, "correct horse battery").unwrap();
        assert_eq!(decrypt(&blob, "correct horse battery").unwrap(), payload);
        assert!(decrypt(&blob, "wrong horse battery!").is_err());
        let mut corrupted = blob.clone();
        let last = corrupted.len() - 1;
        corrupted[last] ^= 0xFF;
        assert!(decrypt(&corrupted, "correct horse battery").is_err());
    }

    #[test]
    fn weak_passphrase_rejected() {
        assert!(matches!(
            encrypt(b"x", "short"),
            Err(BackupError::WeakPassphrase)
        ));
    }

    #[test]
    fn database_dump_and_restore_round_trip() {
        let db = test_db();
        db.with_conn(|c| {
            c.execute(
                "INSERT INTO customers (id, tenant_id, account_number, full_name, phone, status, created_at)
                 VALUES ('c1','local','ACC-1','Test Customer','254700000000','active','2026-12-09T00:00:00Z')",
                [],
            )
        })
        .unwrap();
        let backup = db.with_conn_t(|c| export_json(c)).unwrap();
        assert!(backup.tables["customers"].rows.len() == 1);

        db.with_conn(|c| c.execute("DELETE FROM customers", [])).unwrap();
        db.with_conn_t(|c| restore(c, &backup)).unwrap();
        let name: String = db
            .with_conn(|c| c.query_row("SELECT full_name FROM customers", [], |r| r.get(0)))
            .unwrap();
        assert_eq!(name, "Test Customer");
    }

    #[test]
    fn redaction_strips_secrets_and_sessions() {
        let db = test_db();
        db.with_conn(|c| {
            c.execute(
                "INSERT INTO users (id, username, password_hash, role, active, created_at, mfa_secret)
                 VALUES ('u1','admin','$argon2id$secret','business_owner',1,'2026-12-09T00:00:00Z','TOTPSECRET')",
                [],
            )
        })
        .unwrap();
        let mut backup = db.with_conn_t(|c| export_json(c)).unwrap();
        redact(&mut backup);
        assert!(!backup.tables.contains_key("sessions"));
        let users = &backup.tables["users"];
        let hash_idx = users.columns.iter().position(|c| c == "password_hash").unwrap();
        let mfa_idx = users.columns.iter().position(|c| c == "mfa_secret").unwrap();
        assert_eq!(users.rows[0][hash_idx], Value::String("[redacted]".into()));
        assert_eq!(users.rows[0][mfa_idx], Value::String("[redacted]".into()));
    }

    #[test]
    fn restore_rejects_unknown_format() {
        let db = test_db();
        let mut backup = db.with_conn_t(|c| export_json(c)).unwrap();
        backup.format = 99;
        let err = db.with_conn_t(|c| restore(c, &backup)).unwrap_err();
        assert!(err.to_string().contains("unsupported backup format 99"));
    }
}
