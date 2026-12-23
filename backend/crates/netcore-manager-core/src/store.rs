use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::error::ManagerError;

const STORE_VERSION: u32 = 1;
const MAX_NAME_CHARS: usize = 64;
const MAX_URL_CHARS: usize = 255;

/// A router the operator has added to the manager. It carries no credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Router {
    pub id: String,
    pub name: String,
    pub base_url: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    routers: Vec<Router>,
}

/// The router list on disk: `%APPDATA%\os.netcore.manager\routers.json` in the
/// packaged app (the Tauri config directory), or a path chosen by a caller.
///
/// A corrupt file is never silently discarded. It is moved aside to
/// `routers.corrupt-<unix>` and a warning is kept for the UI to show.
pub struct Manager {
    path: PathBuf,
    routers: Vec<Router>,
    warning: Option<String>,
}

impl Manager {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<StoreFile>(&bytes) {
                Ok(file) if file.version == STORE_VERSION => Self {
                    path,
                    routers: file.routers,
                    warning: None,
                },
                Ok(file) => Self::quarantine(
                    path,
                    format!(
                        "router list has unsupported version {}; it was not loaded",
                        file.version
                    ),
                ),
                Err(err) => Self::quarantine(
                    path,
                    format!("router list is not valid JSON ({err}); it was not loaded"),
                ),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self {
                path,
                routers: Vec::new(),
                warning: None,
            },
            Err(err) => {
                let warning = format!("cannot read router list {}: {err}", path.display());
                Self {
                    path,
                    routers: Vec::new(),
                    warning: Some(warning),
                }
            }
        }
    }

    fn quarantine(path: PathBuf, warning: String) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let backup = path.with_extension(format!("corrupt-{stamp}"));
        let warning = match std::fs::rename(&path, &backup) {
            Ok(()) => format!("{warning}; moved aside to {}", backup.display()),
            Err(err) => format!("{warning}; could not move it aside: {err}"),
        };
        Self {
            path,
            routers: Vec::new(),
            warning: Some(warning),
        }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub fn routers(&self) -> &[Router] {
        &self.routers
    }

    pub fn router(&self, id: &str) -> Option<&Router> {
        self.routers.iter().find(|r| r.id == id)
    }

    pub fn add(&mut self, name: &str, base_url: &str) -> Result<Router, ManagerError> {
        let name = validate_name(name)?;
        let base_url = normalize_base_url(base_url)?;
        if self.routers.iter().any(|r| r.base_url == base_url) {
            return Err(ManagerError::Validation(
                "that router address is already in the list".into(),
            ));
        }
        let router = Router {
            id: Uuid::new_v4().to_string(),
            name,
            base_url,
        };
        let mut next = self.routers.clone();
        next.push(router.clone());
        self.persist(&next)?;
        self.routers = next;
        Ok(router)
    }

    pub fn remove(&mut self, id: &str) -> Result<Router, ManagerError> {
        let index = self
            .routers
            .iter()
            .position(|r| r.id == id)
            .ok_or_else(|| ManagerError::NotFound("router is not in the list".into()))?;
        let mut next = self.routers.clone();
        let removed = next.remove(index);
        self.persist(&next)?;
        self.routers = next;
        Ok(removed)
    }

    fn persist(&self, routers: &[Router]) -> Result<(), ManagerError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                ManagerError::Store(format!("cannot create {}: {e}", parent.display()))
            })?;
        }
        let file = StoreFile {
            version: STORE_VERSION,
            routers: routers.to_vec(),
        };
        let bytes = serde_json::to_vec_pretty(&file)
            .map_err(|e| ManagerError::Store(format!("cannot encode router list: {e}")))?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, &bytes)
            .map_err(|e| ManagerError::Store(format!("cannot write {}: {e}", tmp.display())))?;
        // Windows rename does not replace an existing file. Removing first
        // leaves a short window where neither file is in place; a crash then
        // quarantines the missing file on the next open rather than losing
        // the fact that it was damaged.
        if self.path.exists() {
            std::fs::remove_file(&self.path).map_err(|e| {
                ManagerError::Store(format!("cannot replace {}: {e}", self.path.display()))
            })?;
        }
        std::fs::rename(&tmp, &self.path).map_err(|e| {
            ManagerError::Store(format!("cannot move {} into place: {e}", tmp.display()))
        })
    }
}

fn validate_name(raw: &str) -> Result<String, ManagerError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(ManagerError::Validation("router name is required".into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(ManagerError::Validation(format!(
            "router name must be at most {MAX_NAME_CHARS} characters"
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(ManagerError::Validation(
            "router name must not contain control characters".into(),
        ));
    }
    Ok(name.to_string())
}

/// Normalise the scheme and host of a router address.
///
/// Accepted: `http://host`, `http://host:port`, `https://host[:port]`, with an
/// optional trailing slash. Refused: other schemes, credentials in the URL,
/// query strings, fragments, and paths (the agent API is rooted at `/api/v1`
/// on the origin, so a base path would be misleading).
pub fn normalize_base_url(raw: &str) -> Result<String, ManagerError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(ManagerError::Validation(
            "router address is required".into(),
        ));
    }
    if raw.len() > MAX_URL_CHARS {
        return Err(ManagerError::Validation(format!(
            "router address must be at most {MAX_URL_CHARS} characters"
        )));
    }
    let mut parsed = Url::parse(raw).map_err(|_| {
        ManagerError::Validation("router address must be a full http:// or https:// URL".into())
    })?;
    match parsed.scheme() {
        "http" | "https" => {}
        _ => {
            return Err(ManagerError::Validation(
                "router address must use http:// or https://".into(),
            ))
        }
    }
    if parsed.host_str().map(str::is_empty).unwrap_or(true) {
        return Err(ManagerError::Validation(
            "router address must include a host".into(),
        ));
    }
    if parsed.port() == Some(0) {
        return Err(ManagerError::Validation(
            "router address port must be 1-65535".into(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ManagerError::Validation(
            "credentials in the router address are not accepted; sign in from the manager".into(),
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ManagerError::Validation(
            "router address must not include a query or fragment".into(),
        ));
    }
    let path = parsed.path();
    if !(path.is_empty() || path == "/") {
        return Err(ManagerError::Validation(
            "router address must not include a path".into(),
        ));
    }
    parsed.set_path("");
    parsed.set_query(None);
    parsed.set_fragment(None);
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path() -> PathBuf {
        std::env::temp_dir()
            .join(format!("netcore-manager-core-{}", Uuid::new_v4()))
            .join("routers.json")
    }

    #[test]
    fn missing_file_starts_empty() {
        let path = temp_path();
        let manager = Manager::open(&path);
        assert!(manager.routers().is_empty());
        assert!(manager.warning().is_none());
    }

    #[test]
    fn add_persists_and_reloads() {
        let path = temp_path();
        let mut manager = Manager::open(&path);
        let router = manager
            .add("Head office", "http://192.168.10.1/")
            .expect("add");
        assert_eq!(router.name, "Head office");
        assert_eq!(router.base_url, "http://192.168.10.1");

        let reopened = Manager::open(&path);
        assert_eq!(reopened.routers(), &[router]);
        assert!(reopened.warning().is_none());

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn duplicate_address_is_refused() {
        let path = temp_path();
        let mut manager = Manager::open(&path);
        manager.add("A", "http://192.168.10.1").expect("first add");
        let err = manager
            .add("B", "http://192.168.10.1/")
            .expect_err("duplicate");
        assert!(matches!(err, ManagerError::Validation(_)));
        assert_eq!(manager.routers().len(), 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn remove_persists() {
        let path = temp_path();
        let mut manager = Manager::open(&path);
        let a = manager.add("A", "http://192.168.10.1").expect("a");
        let b = manager.add("B", "http://192.168.10.2").expect("b");
        let removed = manager.remove(&a.id).expect("remove");
        assert_eq!(removed, a);

        let reopened = Manager::open(&path);
        assert_eq!(reopened.routers(), &[b]);

        let err = manager.remove("no-such-id").expect_err("unknown id");
        assert!(err.is_not_found());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_file_is_quarantined() {
        let path = temp_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"not json").unwrap();

        let manager = Manager::open(&path);
        assert!(manager.routers().is_empty());
        let warning = manager.warning().expect("warning");
        assert!(warning.contains("moved aside"), "{warning}");
        assert!(!path.exists());

        let moved: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            moved.iter().any(|n| n.starts_with("routers.corrupt-")),
            "expected a quarantined file, found {moved:?}"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn url_normalisation() {
        assert_eq!(
            normalize_base_url(" http://192.168.10.1/ ").unwrap(),
            "http://192.168.10.1"
        );
        assert_eq!(
            normalize_base_url("https://router.example.com:8443").unwrap(),
            "https://router.example.com:8443"
        );
        assert!(normalize_base_url("").is_err());
        assert!(normalize_base_url("192.168.10.1").is_err());
        assert!(normalize_base_url("ftp://192.168.10.1").is_err());
        assert!(normalize_base_url("http://admin:pw@192.168.10.1").is_err());
        assert!(normalize_base_url("http://192.168.10.1/api").is_err());
        assert!(normalize_base_url("http://192.168.10.1?x=1").is_err());
        assert!(normalize_base_url("http://192.168.10.1#frag").is_err());
    }

    #[test]
    fn name_validation() {
        let path = temp_path();
        let mut manager = Manager::open(&path);
        assert!(matches!(
            manager.add("   ", "http://192.168.10.1"),
            Err(ManagerError::Validation(_))
        ));
        let long = "x".repeat(MAX_NAME_CHARS + 1);
        assert!(matches!(
            manager.add(&long, "http://192.168.10.1"),
            Err(ManagerError::Validation(_))
        ));
    }
}
