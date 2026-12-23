#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use netcore_manager_core::{
    AgentClient, Health, License, LoginUser, Manager, ManagerError, Router, Session, Status,
};
use serde::Serialize;
use tauri::{Manager as TauriManager, State};
use tauri_plugin_opener::OpenerExt;

/// The desktop process holds the router list and the live sessions. Tokens are
/// never written to disk; closing the app signs every router out.
struct AppState {
    routers: Mutex<Manager>,
    sessions: Mutex<HashMap<String, StoredSession>>,
}

struct StoredSession {
    token: String,
    expires_at: i64,
}

#[derive(Serialize)]
struct RouterList {
    routers: Vec<Router>,
    warning: Option<String>,
}

#[derive(Serialize)]
struct LoginView {
    user: LoginUser,
    expires_at: i64,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn lock_routers(state: &AppState) -> Result<std::sync::MutexGuard<'_, Manager>, String> {
    state
        .routers
        .lock()
        .map_err(|_| "router list is unavailable (lock poisoned)".to_string())
}

fn lock_sessions(
    state: &AppState,
) -> Result<std::sync::MutexGuard<'_, HashMap<String, StoredSession>>, String> {
    state
        .sessions
        .lock()
        .map_err(|_| "session store is unavailable (lock poisoned)".to_string())
}

fn base_for(state: &AppState, id: &str) -> Result<String, String> {
    lock_routers(state)?
        .router(id)
        .map(|router| router.base_url.clone())
        .ok_or_else(|| "router is not in the list".to_string())
}

fn token_for(state: &AppState, id: &str) -> Result<String, String> {
    let mut sessions = lock_sessions(state)?;
    let now = unix_now();
    match sessions.get(id) {
        Some(session) if session.expires_at > now => Ok(session.token.clone()),
        Some(_) => {
            sessions.remove(id);
            Err("session expired; sign in again".to_string())
        }
        None => Err("not signed in to this router".to_string()),
    }
}

/// Run a blocking HTTP call off the UI thread. `ureq` is synchronous by design;
/// a LAN request must not freeze the window.
async fn blocking<T, F>(work: F) -> Result<T, ManagerError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ManagerError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|err| ManagerError::Transport(format!("background task failed: {err}")))?
}

#[tauri::command]
fn list_routers(state: State<'_, AppState>) -> Result<RouterList, String> {
    let manager = lock_routers(&state)?;
    Ok(RouterList {
        routers: manager.routers().to_vec(),
        warning: manager.warning().map(str::to_string),
    })
}

#[tauri::command]
fn add_router(
    state: State<'_, AppState>,
    name: String,
    base_url: String,
) -> Result<Router, String> {
    lock_routers(&state)?
        .add(&name, &base_url)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn remove_router(state: State<'_, AppState>, id: String) -> Result<(), String> {
    lock_routers(&state)?
        .remove(&id)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn probe_router(state: State<'_, AppState>, id: String) -> Result<Health, String> {
    let base = base_for(&state, &id)?;
    blocking(move || AgentClient::new(&base)?.health())
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn login(
    state: State<'_, AppState>,
    id: String,
    username: String,
    password: String,
) -> Result<LoginView, String> {
    let base = base_for(&state, &id)?;
    let session: Session = blocking(move || AgentClient::new(&base)?.login(&username, &password))
        .await
        .map_err(|err| err.to_string())?;
    let view = LoginView {
        user: session.user.clone(),
        expires_at: session.expires_at,
    };
    lock_sessions(&state)?.insert(
        id,
        StoredSession {
            token: session.token,
            expires_at: session.expires_at,
        },
    );
    Ok(view)
}

#[tauri::command]
async fn router_status(state: State<'_, AppState>, id: String) -> Result<Status, String> {
    let base = base_for(&state, &id)?;
    let token = token_for(&state, &id)?;
    let result = blocking(move || AgentClient::new(&base)?.status(&token)).await;
    if result
        .as_ref()
        .err()
        .map(ManagerError::is_unauthorized)
        .unwrap_or(false)
    {
        if let Ok(mut sessions) = lock_sessions(&state) {
            sessions.remove(&id);
        }
    }
    result.map_err(|err| err.to_string())
}

#[tauri::command]
async fn router_license(state: State<'_, AppState>, id: String) -> Result<License, String> {
    let base = base_for(&state, &id)?;
    let token = token_for(&state, &id)?;
    let result = blocking(move || AgentClient::new(&base)?.license(&token)).await;
    if result
        .as_ref()
        .err()
        .map(ManagerError::is_unauthorized)
        .unwrap_or(false)
    {
        if let Ok(mut sessions) = lock_sessions(&state) {
            sessions.remove(&id);
        }
    }
    result.map_err(|err| err.to_string())
}

#[tauri::command]
async fn logout(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let base = base_for(&state, &id)?;
    let token = lock_sessions(&state)?.remove(&id).map(|s| s.token);
    if let Some(token) = token {
        // A router that is offline must not trap the operator in the app.
        // The local session is gone either way; the router's session expires
        // on its own and the UI has no token to reuse.
        let _ = blocking(move || AgentClient::new(&base)?.logout(&token)).await;
    }
    Ok(())
}

#[tauri::command]
fn open_console(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let url = base_for(&state, &id)?;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|err| err.to_string())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let dir = app.path().app_config_dir()?;
            let manager = Manager::open(dir.join("routers.json"));
            app.manage(AppState {
                routers: Mutex::new(manager),
                sessions: Mutex::new(HashMap::new()),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_routers,
            add_router,
            remove_router,
            probe_router,
            login,
            router_status,
            router_license,
            logout,
            open_console
        ])
        .run(tauri::generate_context!())
        .expect("error while running NetCore OS Manager");
}
