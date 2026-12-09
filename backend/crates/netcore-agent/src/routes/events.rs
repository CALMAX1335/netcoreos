//! Real-time console feed over WebSocket.
//!
//! Authentication uses a short-lived bearer token in the query string because
//! browsers cannot set headers on a WebSocket handshake. The token is checked
//! against the same session table as REST requests, so a revoked session
//! cannot keep a socket alive past its next reconnect.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;

use netcore_api::auth::authenticate;
use netcore_api::ApiError;
use netcore_core::rbac::Permission;

use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route("/events", get(ws_handler))
}

#[derive(Deserialize)]
struct TokenQuery {
    token: String,
}

async fn ws_handler(
    State(state): State<AppState>,
    Query(q): Query<TokenQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        format!("Bearer {}", q.token)
            .parse()
            .map_err(|_| ApiError::unauthorized("invalid token"))?,
    );
    let user = authenticate(&headers, &state, Utc::now())?;
    user.require(Permission::ViewMonitoring)?;
    Ok(ws.on_upgrade(move |socket| feed(state, socket)))
}

async fn feed(state: AppState, mut socket: WebSocket) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let snapshot = snapshot(&state).await;
                let Ok(text) = serde_json::to_string(&snapshot) else { break };
                if socket.send(Message::Text(text)).await.is_err() {
                    break;
                }
            }
            incoming = socket.next() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(Message::Ping(p))) => {
                        if socket.send(Message::Pong(p)).await.is_err() { break }
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn snapshot(state: &AppState) -> serde_json::Value {
    let ifaces = match state.system.interfaces().await {
        Ok(v) => v,
        Err(e) => {
            return json!({
                "type": "error",
                "at": Utc::now().to_rfc3339(),
                "message": e.to_string(),
                "adapter": state.system.kind(),
            })
        }
    };
    let traffic: Vec<_> = ifaces
        .iter()
        .map(|i| {
            json!({
                "interface": i.name,
                "up": i.up,
                "rx_bytes": i.rx_bytes,
                "tx_bytes": i.tx_bytes,
            })
        })
        .collect();

    let counts = state.db.with_conn(|c| {
        let hotspot: i64 = c.query_row(
            "SELECT COUNT(*) FROM hotspot_sessions WHERE ended_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        let pppoe: i64 = c.query_row(
            "SELECT COUNT(*) FROM pppoe_sessions WHERE ended_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        let alerts: i64 = c.query_row(
            "SELECT COUNT(*) FROM invoices WHERE status = 'overdue'",
            [],
            |r| r.get(0),
        )?;
        Ok((hotspot, pppoe, alerts))
    });

    let (hotspot, pppoe, overdue) = counts.unwrap_or((0, 0, 0));
    json!({
        "type": "telemetry",
        "at": Utc::now().to_rfc3339(),
        "adapter": state.system.kind(),
        "traffic": traffic,
        "sessions": {"hotspot": hotspot, "pppoe": pppoe},
        "alerts": {"overdue_invoices": overdue},
    })
}
