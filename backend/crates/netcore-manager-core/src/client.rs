use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::ManagerError;
use crate::store::normalize_base_url;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Synchronous HTTP client for one router's agent API.
///
/// The manager runs on a LAN. Calls block the calling thread; the Tauri shell
/// runs each one on `spawn_blocking` so the window stays responsive. TLS is
/// verified by ureq's rustls backend; there is no unverified mode.
pub struct AgentClient {
    base: String,
    agent: ureq::Agent,
}

impl AgentClient {
    pub fn new(base_url: &str) -> Result<Self, ManagerError> {
        let base = normalize_base_url(base_url)?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("NetCore-OS-Manager/", env!("CARGO_PKG_VERSION")))
            .build();
        Ok(Self { base, agent })
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    /// `GET /healthz` — unauthenticated liveness and version.
    pub fn health(&self) -> Result<Health, ManagerError> {
        let value = self.get("/healthz", None)?;
        from_value(value)
    }

    /// `POST /api/v1/auth/login` — returns a session token and its expiry.
    pub fn login(&self, username: &str, password: &str) -> Result<Session, ManagerError> {
        if username.trim().is_empty() {
            return Err(ManagerError::Validation("username is required".into()));
        }
        if password.is_empty() {
            return Err(ManagerError::Validation("password is required".into()));
        }
        let body = serde_json::json!({ "username": username, "password": password });
        let value = self.post("/api/v1/auth/login", None, &body)?;
        from_value(value)
    }

    /// `GET /api/v1/system/status` — edition, licence state and live counts.
    pub fn status(&self, token: &str) -> Result<Status, ManagerError> {
        let value = self.get("/api/v1/system/status", Some(token))?;
        from_value(value)
    }

    /// `GET /api/v1/system/license` — licence claims as the agent verified them.
    pub fn license(&self, token: &str) -> Result<License, ManagerError> {
        let value = self.get("/api/v1/system/license", Some(token))?;
        from_value(value)
    }

    /// `POST /api/v1/auth/logout` — revokes the session on the router.
    pub fn logout(&self, token: &str) -> Result<(), ManagerError> {
        self.post("/api/v1/auth/logout", Some(token), &serde_json::json!({}))?;
        Ok(())
    }

    fn get(&self, path: &str, token: Option<&str>) -> Result<serde_json::Value, ManagerError> {
        let mut req = self.agent.get(&format!("{}{}", self.base, path));
        if let Some(token) = token {
            req = req.set("Authorization", &format!("Bearer {token}"));
        }
        handle(req.call())
    }

    fn post(
        &self,
        path: &str,
        token: Option<&str>,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, ManagerError> {
        let mut req = self
            .agent
            .post(&format!("{}{}", self.base, path))
            .set("Content-Type", "application/json");
        if let Some(token) = token {
            req = req.set("Authorization", &format!("Bearer {token}"));
        }
        handle(req.send_json(body))
    }
}

fn handle(result: Result<ureq::Response, ureq::Error>) -> Result<serde_json::Value, ManagerError> {
    match result {
        Ok(response) => {
            let text = response
                .into_string()
                .map_err(|e| ManagerError::Transport(format!("cannot read the response: {e}")))?;
            if text.trim().is_empty() {
                return Ok(serde_json::Value::Null);
            }
            serde_json::from_str(&text)
                .map_err(|e| ManagerError::Json(format!("router returned invalid JSON: {e}")))
        }
        Err(ureq::Error::Status(status, response)) => {
            let text = response.into_string().unwrap_or_default();
            let parsed: Option<serde_json::Value> = serde_json::from_str(&text).ok();
            let code = parsed
                .as_ref()
                .and_then(|v| v["error"]["code"].as_str())
                .unwrap_or("")
                .to_string();
            let message = parsed
                .as_ref()
                .and_then(|v| v["error"]["message"].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        format!("HTTP {status}")
                    } else {
                        trimmed.to_string()
                    }
                });
            Err(ManagerError::Http {
                status,
                code,
                message,
            })
        }
        Err(ureq::Error::Transport(t)) => Err(ManagerError::Transport(format!(
            "cannot reach the router: {t}"
        ))),
    }
}

fn from_value<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, ManagerError> {
    serde_json::from_value(value)
        .map_err(|e| ManagerError::Json(format!("router response has an unexpected shape: {e}")))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub status: String,
    pub product: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginUser {
    pub id: String,
    pub username: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub token: String,
    pub expires_at: i64,
    pub user: LoginUser,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseState {
    pub valid: bool,
    pub in_grace: bool,
    pub verified: bool,
    pub id: Option<String>,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub customers: i64,
    pub active_subscriptions: i64,
    pub hotspot_sessions: i64,
    pub pppoe_sessions: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemSummary {
    pub hostname: String,
    pub model: String,
    pub kernel: String,
    pub uptime_secs: u64,
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub mem_total_kb: u64,
    pub mem_available_kb: u64,
    pub storage_total_kb: u64,
    pub storage_free_kb: u64,
    pub wan_ip: Option<String>,
    /// `linux` on a router, `mock` on a development machine.
    pub system: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub system: SystemSummary,
    pub adapter: String,
    pub version: String,
    pub api_uptime_secs: u64,
    pub edition: String,
    pub license: LicenseState,
    pub counts: Counts,
    pub revenue_today_cents: i64,
    pub outstanding_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct License {
    pub edition: String,
    pub license_id: Option<String>,
    pub business_id: Option<String>,
    pub features: Vec<String>,
    pub routers_max: u32,
    pub admins_max: u32,
    pub expires_at: Option<String>,
    pub commercial_valid: bool,
    pub in_grace: bool,
    pub signature_verified: bool,
    pub core_features_always_on: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc::{self, Receiver};
    use std::thread::JoinHandle;

    struct TestServer {
        base_url: String,
        request: Receiver<String>,
        handle: Option<JoinHandle<()>>,
    }

    impl TestServer {
        fn start(status_line: &'static str, body: &'static str) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let addr = listener.local_addr().expect("addr");
            let (tx, rx) = mpsc::channel();
            let handle = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("accept");
                let request = read_request(&mut stream);
                let response = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).expect("write");
                let _ = stream.flush();
                let _ = tx.send(request);
            });
            Self {
                base_url: format!("http://{addr}"),
                request: rx,
                handle: Some(handle),
            }
        }

        fn request(&self) -> String {
            self.request
                .recv_timeout(Duration::from_secs(5))
                .expect("request captured")
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn read_request(stream: &mut TcpStream) -> String {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let n = match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            buf.extend_from_slice(&chunk[..n]);
            if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&buf[..end]).to_string();
                let length = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        if key.eq_ignore_ascii_case("content-length") {
                            value.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                if buf.len() >= end + 4 + length {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&buf).to_string()
    }

    #[test]
    fn health_parses() {
        let server = TestServer::start(
            "200 OK",
            r#"{"status":"ok","product":"NetCore OS","version":"1.0.0"}"#,
        );
        let client = AgentClient::new(&server.base_url).expect("client");
        let health = client.health().expect("health");
        assert_eq!(health.status, "ok");
        assert_eq!(health.product, "NetCore OS");
        let request = server.request();
        assert!(request.starts_with("GET /healthz HTTP/1.1"), "{request}");
        assert!(!request.to_lowercase().contains("authorization:"));
    }

    #[test]
    fn login_posts_credentials_and_parses_token() {
        let server = TestServer::start(
            "200 OK",
            r#"{"token":"v1.abc.def","expires_at":1765310400,"user":{"id":"u1","username":"admin","role":"business_owner"}}"#,
        );
        let client = AgentClient::new(&server.base_url).expect("client");
        let session = client.login("admin", "Str0ngPassword!").expect("login");
        assert_eq!(session.token, "v1.abc.def");
        assert_eq!(session.expires_at, 1765310400);
        assert_eq!(session.user.role, "business_owner");
        let request = server.request();
        assert!(
            request.starts_with("POST /api/v1/auth/login HTTP/1.1"),
            "{request}"
        );
        assert!(request.contains("\"username\":\"admin\""), "{request}");
        assert!(
            request.contains("\"password\":\"Str0ngPassword!\""),
            "{request}"
        );
    }

    #[test]
    fn status_sends_bearer_and_parses() {
        let server = TestServer::start(
            "200 OK",
            r#"{"system":{"hostname":"nc-router","model":"x86-64","kernel":"6.6.0","uptime_secs":3600,"load_1m":0.1,"load_5m":0.2,"load_15m":0.3,"mem_total_kb":1048576,"mem_available_kb":524288,"storage_total_kb":2097152,"storage_free_kb":1048576,"wan_ip":"203.0.113.10","system":"mock"},"adapter":"mock","version":"1.0.0","api_uptime_secs":120,"edition":"professional","license":{"valid":true,"in_grace":false,"verified":true,"id":"lic-1","expires_at":"2027-12-17T00:00:00Z"},"counts":{"customers":12,"active_subscriptions":9,"hotspot_sessions":3,"pppoe_sessions":4},"revenue_today_cents":150000,"outstanding_cents":42000}"#,
        );
        let client = AgentClient::new(&server.base_url).expect("client");
        let status = client.status("v1.abc.def").expect("status");
        assert_eq!(status.edition, "professional");
        assert_eq!(status.adapter, "mock");
        assert_eq!(status.system.hostname, "nc-router");
        assert_eq!(status.counts.customers, 12);
        assert_eq!(status.revenue_today_cents, 150000);
        assert_eq!(status.outstanding_cents, 42000);
        assert!(status.license.valid);
        let request = server.request();
        assert!(
            request.starts_with("GET /api/v1/system/status HTTP/1.1"),
            "{request}"
        );
        assert!(
            request.contains("Authorization: Bearer v1.abc.def"),
            "{request}"
        );
    }

    #[test]
    fn license_parses_nullable_fields() {
        let server = TestServer::start(
            "200 OK",
            r#"{"edition":"community","license_id":null,"business_id":null,"features":[],"routers_max":1,"admins_max":1,"expires_at":null,"commercial_valid":false,"in_grace":false,"signature_verified":false,"core_features_always_on":true}"#,
        );
        let client = AgentClient::new(&server.base_url).expect("client");
        let license = client.license("v1.abc.def").expect("license");
        assert_eq!(license.edition, "community");
        assert!(license.license_id.is_none());
        assert!(license.expires_at.is_none());
        assert!(license.core_features_always_on);
        assert!(!license.commercial_valid);
    }

    #[test]
    fn http_error_uses_the_error_envelope() {
        let server = TestServer::start(
            "401 Unauthorized",
            r#"{"error":{"code":"unauthorized","message":"bad credentials"}}"#,
        );
        let client = AgentClient::new(&server.base_url).expect("client");
        let err = client.login("admin", "wrong").expect_err("401");
        match err {
            ManagerError::Http {
                status,
                code,
                message,
            } => {
                assert_eq!(status, 401);
                assert_eq!(code, "unauthorized");
                assert_eq!(message, "bad credentials");
            }
            other => panic!("expected HTTP error, got {other:?}"),
        }
    }

    #[test]
    fn invalid_json_is_reported() {
        let server = TestServer::start("200 OK", "not json");
        let client = AgentClient::new(&server.base_url).expect("client");
        let err = client.health().expect_err("invalid JSON");
        assert!(matches!(err, ManagerError::Json(_)), "{err:?}");
    }

    #[test]
    fn unreachable_router_is_a_transport_error() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        drop(listener);
        let client = AgentClient::new(&format!("http://{addr}")).expect("client");
        let err = client.health().expect_err("unreachable");
        assert!(matches!(err, ManagerError::Transport(_)), "{err:?}");
    }

    #[test]
    fn login_validates_inputs_before_calling() {
        let client = AgentClient::new("http://127.0.0.1:1").expect("client");
        assert!(matches!(
            client.login(" ", "pw"),
            Err(ManagerError::Validation(_))
        ));
        assert!(matches!(
            client.login("admin", ""),
            Err(ManagerError::Validation(_))
        ));
    }
}
