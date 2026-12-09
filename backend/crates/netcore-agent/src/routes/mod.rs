use axum::routing::get;
use axum::{Json, Router};
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;

use crate::state::AppState;

mod auth;
mod billing;
mod events;
mod network;
mod subscribers;
mod system;

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .merge(auth::routes())
        .merge(system::routes())
        .merge(network::routes())
        .merge(subscribers::routes())
        .merge(billing::routes())
        .merge(events::routes());

    Router::new()
        .route("/healthz", get(health))
        .nest("/api/v1", api)
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "product": "NetCore OS",
        "version": env!("CARGO_PKG_VERSION")
    }))
}
