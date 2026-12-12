use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::Argon2;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::Config;

type HmacSha256 = Hmac<Sha256>;

/// Argon2id, default parameters (m=19 MiB, t=2, p=1).
pub fn hash_password(password: &str) -> Result<String, ApiError> {
    if password.len() < 10 {
        return Err(ApiError::validation(
            "password must be at least 10 characters",
        ));
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| ApiError::internal(format!("hash failure: {e}")))
}

pub fn verify_password(password: &str, stored_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenClaims {
    pub sub: String,
    pub username: String,
    pub role: netcore_core::rbac::Role,
    pub tenant: String,
    pub sid: String,
    pub exp: i64,
}

#[derive(Clone)]
pub struct TokenIssuer {
    secret: Vec<u8>,
    ttl_secs: i64,
}

impl TokenIssuer {
    pub fn new(secret: Vec<u8>, ttl_secs: i64) -> Self {
        Self { secret, ttl_secs }
    }

    pub fn from_config(cfg: &Config) -> Self {
        Self::new(cfg.token_secret.clone(), cfg.token_ttl_secs)
    }

    pub fn ttl_secs(&self) -> i64 {
        self.ttl_secs
    }

    pub fn issue(
        &self,
        user_id: &str,
        username: &str,
        role: netcore_core::rbac::Role,
        tenant: &str,
        now: DateTime<Utc>,
    ) -> (String, TokenClaims) {
        let claims = TokenClaims {
            sub: user_id.to_string(),
            username: username.to_string(),
            role,
            tenant: tenant.to_string(),
            sid: uuid::Uuid::new_v4().to_string(),
            exp: now.timestamp() + self.ttl_secs,
        };
        let payload = serde_json::to_vec(&claims).expect("claims serialize");
        let payload_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload);
        let sig = self.sign(payload_b64.as_bytes());
        let token = format!("v1.{payload_b64}.{sig}");
        (token, claims)
    }

    fn sign(&self, data: &[u8]) -> String {
        let mut mac = HmacSha256::new_from_slice(&self.secret).expect("hmac key");
        mac.update(data);
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    }

    pub fn verify(&self, token: &str, now: DateTime<Utc>) -> Result<TokenClaims, ApiError> {
        let mut parts = token.split('.');
        let (Some("v1"), Some(payload_b64), Some(sig_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(ApiError::unauthorized("malformed token"));
        };
        let expected = self.sign(payload_b64.as_bytes());
        // Constant-time comparison.
        if !constant_time_eq(expected.as_bytes(), sig_b64.as_bytes()) {
            return Err(ApiError::unauthorized("invalid token signature"));
        }
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload_b64)
            .map_err(|_| ApiError::unauthorized("invalid token payload"))?;
        let claims: TokenClaims = serde_json::from_slice(&payload)
            .map_err(|_| ApiError::unauthorized("invalid token claims"))?;
        if claims.exp <= now.timestamp() {
            return Err(ApiError::unauthorized("token expired"));
        }
        Ok(claims)
    }
}

pub fn hash_token(token: &str) -> String {
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    hex::encode(h.finalize())
}

/// A session row as authentication needs it. Backend-neutral so the same
/// extractor can serve the SQLite agent and a Postgres-backed Central.
#[derive(Debug, Clone)]
pub struct SessionRecord {
    pub id: String,
    pub user_id: String,
    pub expires_at: i64,
    pub revoked: bool,
}

/// The live account row. Read on every request so a role change or
/// deactivation applies immediately rather than at token expiry.
#[derive(Debug, Clone)]
pub struct UserRecord {
    pub username: String,
    pub role: String,
    pub active: bool,
}

#[async_trait::async_trait]
pub trait AuthStore: Send + Sync {
    fn issuer(&self) -> &TokenIssuer;
    /// Resolve a session by the hash of the bearer token it was issued for.
    async fn session_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<SessionRecord>, ApiError>;
    /// Read the account row for `user_id`, or `None` if it no longer exists.
    async fn user_by_id(&self, user_id: &str) -> Result<Option<UserRecord>, ApiError>;
}

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user_id: String,
    pub username: String,
    pub role: netcore_core::rbac::Role,
    pub tenant_id: String,
    pub session_id: String,
}

impl AuthUser {
    pub fn require(&self, permission: netcore_core::rbac::Permission) -> Result<(), ApiError> {
        self.role.require(permission).map_err(ApiError::from)
    }
}

pub fn bearer_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(|s| s.trim().to_string())
}

/// Authenticate a request against the session table and the live user row.
///
/// The role is re-read from the database on every request so a demotion takes
/// effect immediately rather than at token expiry.
pub async fn authenticate(
    headers: &HeaderMap,
    store: &dyn AuthStore,
    now: DateTime<Utc>,
) -> Result<AuthUser, ApiError> {
    let token =
        bearer_token(headers).ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
    let claims = store.issuer().verify(&token, now)?;
    let token_hash = hash_token(&token);
    let Some(session) = store.session_by_token_hash(&token_hash).await? else {
        return Err(ApiError::unauthorized("session not found"));
    };
    if session.revoked {
        return Err(ApiError::unauthorized("session revoked"));
    }
    if session.expires_at <= now.timestamp() {
        return Err(ApiError::unauthorized("session expired"));
    }
    if session.user_id != claims.sub {
        return Err(ApiError::unauthorized("session/user mismatch"));
    }
    let Some(user) = store.user_by_id(&session.user_id).await? else {
        return Err(ApiError::unauthorized("user not found"));
    };
    if !user.active {
        return Err(ApiError::forbidden("account disabled"));
    }
    let role =
        role_from_str(&user.role).ok_or_else(|| ApiError::internal("invalid stored role"))?;
    Ok(AuthUser {
        user_id: session.user_id,
        username: user.username,
        role,
        tenant_id: claims.tenant,
        session_id: session.id,
    })
}

pub fn role_from_str(s: &str) -> Option<netcore_core::rbac::Role> {
    use netcore_core::rbac::Role;
    Some(match s {
        "platform_owner" => Role::PlatformOwner,
        "platform_support" => Role::PlatformSupport,
        "business_owner" => Role::BusinessOwner,
        "business_admin" => Role::BusinessAdmin,
        "network_technician" => Role::NetworkTechnician,
        "finance_officer" => Role::FinanceOfficer,
        "read_only" => Role::ReadOnly,
        "router_admin" => Role::RouterAdmin,
        _ => return None,
    })
}

pub fn role_to_str(role: netcore_core::rbac::Role) -> &'static str {
    use netcore_core::rbac::Role;
    match role {
        Role::PlatformOwner => "platform_owner",
        Role::PlatformSupport => "platform_support",
        Role::BusinessOwner => "business_owner",
        Role::BusinessAdmin => "business_admin",
        Role::NetworkTechnician => "network_technician",
        Role::FinanceOfficer => "finance_officer",
        Role::ReadOnly => "read_only",
        Role::RouterAdmin => "router_admin",
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Login brute-force guard. Keyed by client address; failures within a
/// rolling window lock the source for a cooldown.
pub struct LoginLimiter {
    inner: Mutex<HashMap<String, Attempt>>,
    max_failures: u32,
    window: Duration,
    lockout: Duration,
}

#[derive(Debug, Clone)]
struct Attempt {
    failures: u32,
    first_failure: Instant,
    locked_until: Option<Instant>,
}

impl LoginLimiter {
    pub fn new(max_failures: u32, window_secs: u64, lockout_secs: u64) -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            max_failures,
            window: Duration::from_secs(window_secs),
            lockout: Duration::from_secs(lockout_secs),
        }
    }

    pub fn default_policy() -> Self {
        Self::new(5, 900, 900)
    }

    /// Returns Err(seconds_remaining) when the source is locked.
    pub fn check(&self, key: &str) -> Result<(), u64> {
        let mut map = self.inner.lock().expect("limiter lock");
        let now = Instant::now();
        if let Some(a) = map.get(key) {
            if let Some(until) = a.locked_until {
                if until > now {
                    return Err((until - now).as_secs().max(1));
                }
            }
        }
        map.retain(|_, a| {
            a.locked_until.map(|u| u > now).unwrap_or(true)
                && now.duration_since(a.first_failure) < self.window
        });
        Ok(())
    }

    pub fn failure(&self, key: &str) {
        let mut map = self.inner.lock().expect("limiter lock");
        let now = Instant::now();
        let entry = map.entry(key.to_string()).or_insert(Attempt {
            failures: 0,
            first_failure: now,
            locked_until: None,
        });
        if now.duration_since(entry.first_failure) > self.window {
            entry.failures = 0;
            entry.first_failure = now;
        }
        entry.failures += 1;
        if entry.failures >= self.max_failures {
            entry.locked_until = Some(now + self.lockout);
        }
    }

    pub fn success(&self, key: &str) {
        self.inner.lock().expect("limiter lock").remove(key);
    }
}

/// Password change validation shared by both services.
pub fn validate_password_strength(pw: &str) -> Result<(), ApiError> {
    if pw.len() < 10 {
        return Err(ApiError::validation(
            "password must be at least 10 characters",
        ));
    }
    let has_upper = pw.chars().any(|c| c.is_uppercase());
    let has_lower = pw.chars().any(|c| c.is_lowercase());
    let has_digit = pw.chars().any(|c| c.is_ascii_digit());
    if !(has_upper && has_lower && has_digit) {
        return Err(ApiError::validation(
            "password needs upper case, lower case and a digit",
        ));
    }
    Ok(())
}

pub fn client_ip(headers: &HeaderMap, fallback: &str) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

pub fn unauthorized_response() -> Response {
    (StatusCode::UNAUTHORIZED, Json(serde_json::json!({"error": {"code": "unauthorized", "message": "authentication required"}}))).into_response()
}

#[async_trait::async_trait]
impl<S> axum::extract::FromRequestParts<S> for AuthUser
where
    S: AuthStore + Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        authenticate(&parts.headers, state, Utc::now()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issuer() -> TokenIssuer {
        TokenIssuer::new(b"01234567890123456789012345678901".to_vec(), 3600)
    }

    fn now() -> DateTime<Utc> {
        Utc::now()
    }

    #[test]
    fn token_round_trip() {
        let i = issuer();
        let (token, claims) = i.issue(
            "u1",
            "admin",
            netcore_core::rbac::Role::BusinessOwner,
            "t1",
            now(),
        );
        let parsed = i.verify(&token, now()).unwrap();
        assert_eq!(parsed.sub, "u1");
        assert_eq!(parsed.sid, claims.sid);
        assert_eq!(parsed.role, netcore_core::rbac::Role::BusinessOwner);
    }

    #[test]
    fn tampered_token_is_rejected() {
        let i = issuer();
        let (token, _) = i.issue(
            "u1",
            "admin",
            netcore_core::rbac::Role::ReadOnly,
            "t1",
            now(),
        );
        let mut parts: Vec<&str> = token.split('.').collect();
        parts[1] = "eyJzdWIiOiJoYWNrZXIifQ";
        let tampered = parts.join(".");
        assert!(i.verify(&tampered, now()).is_err());
    }

    #[test]
    fn expired_token_is_rejected() {
        let i = issuer();
        let past = now() - chrono::Duration::hours(2);
        let (token, _) = i.issue(
            "u1",
            "admin",
            netcore_core::rbac::Role::ReadOnly,
            "t1",
            past,
        );
        assert!(i.verify(&token, now()).is_err());
    }

    #[test]
    fn passwords_are_argon2_and_verify() {
        let h = hash_password("Str0ngPassword!").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password("Str0ngPassword!", &h));
        assert!(!verify_password("wrong", &h));
        assert!(hash_password("short").is_err());
    }

    #[test]
    fn password_strength_policy() {
        assert!(validate_password_strength("Str0ngPassword").is_ok());
        assert!(validate_password_strength("alllowercase1").is_err());
        assert!(validate_password_strength("NoDigitsHere").is_err());
        assert!(validate_password_strength("short1A").is_err());
    }

    #[test]
    fn limiter_locks_after_repeated_failures() {
        let l = LoginLimiter::new(3, 60, 60);
        assert!(l.check("1.2.3.4").is_ok());
        l.failure("1.2.3.4");
        l.failure("1.2.3.4");
        l.failure("1.2.3.4");
        assert!(l.check("1.2.3.4").is_err());
        assert!(l.check("5.6.7.8").is_ok());
        l.success("1.2.3.4");
        assert!(l.check("1.2.3.4").is_ok());
    }

    /// Backend-neutral store: proves the extractor's checks live in
    /// `authenticate`, not in SQL that only one backend runs.
    struct FakeStore {
        issuer: TokenIssuer,
        session: Option<SessionRecord>,
        user: Option<UserRecord>,
    }

    #[async_trait::async_trait]
    impl AuthStore for FakeStore {
        fn issuer(&self) -> &TokenIssuer {
            &self.issuer
        }

        async fn session_by_token_hash(
            &self,
            _hash: &str,
        ) -> Result<Option<SessionRecord>, ApiError> {
            Ok(self.session.clone())
        }

        async fn user_by_id(&self, _id: &str) -> Result<Option<UserRecord>, ApiError> {
            Ok(self.user.clone())
        }
    }

    struct FakeSession {
        store: FakeStore,
        token: String,
        headers: HeaderMap,
    }

    fn fake_session() -> FakeSession {
        let issuer = issuer();
        let now = now();
        let (token, claims) = issuer.issue(
            "u1",
            "admin",
            netcore_core::rbac::Role::BusinessOwner,
            "biz-1",
            now,
        );
        let store = FakeStore {
            issuer,
            session: Some(SessionRecord {
                id: claims.sid.clone(),
                user_id: "u1".into(),
                expires_at: now.timestamp() + 60,
                revoked: false,
            }),
            user: Some(UserRecord {
                username: "admin".into(),
                role: "business_owner".into(),
                active: true,
            }),
        };
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().expect("header value"),
        );
        FakeSession {
            store,
            token,
            headers,
        }
    }

    #[tokio::test]
    async fn authenticate_accepts_a_live_session() {
        let f = fake_session();
        let user = authenticate(&f.headers, &f.store, now())
            .await
            .expect("live session");
        assert_eq!(user.user_id, "u1");
        assert_eq!(user.tenant_id, "biz-1");
        assert_eq!(user.role, netcore_core::rbac::Role::BusinessOwner);
        assert!(!f.token.is_empty());
    }

    #[tokio::test]
    async fn authenticate_rejects_a_revoked_session() {
        let mut f = fake_session();
        f.store.session.as_mut().unwrap().revoked = true;
        let err = authenticate(&f.headers, &f.store, now()).await.unwrap_err();
        assert_eq!(err.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn authenticate_rejects_an_expired_session() {
        let mut f = fake_session();
        f.store.session.as_mut().unwrap().expires_at = now().timestamp() - 1;
        let err = authenticate(&f.headers, &f.store, now()).await.unwrap_err();
        assert_eq!(err.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn authenticate_rejects_a_disabled_account() {
        let mut f = fake_session();
        f.store.user.as_mut().unwrap().active = false;
        let err = authenticate(&f.headers, &f.store, now()).await.unwrap_err();
        assert_eq!(err.status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn authenticate_rereads_the_stored_role() {
        let mut f = fake_session();
        f.store.user.as_mut().unwrap().role = "read_only".into();
        let user = authenticate(&f.headers, &f.store, now())
            .await
            .expect("live session");
        // The token says business_owner; the stored row wins immediately.
        assert_eq!(user.role, netcore_core::rbac::Role::ReadOnly);
    }
}
