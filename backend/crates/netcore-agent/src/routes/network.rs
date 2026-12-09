use axum::extract::{Path, State};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

use netcore_api::auth::AuthUser;
use netcore_api::ApiError;
use netcore_core::rbac::Permission;

use crate::state::AppState;
use crate::system::{InterfacePatch, NewFirewallRule, NewNatRule, NewRoute, NewVpnPeer};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/interfaces", get(interfaces))
        .route("/interfaces/:name", patch(interface_patch))
        .route("/routes", get(routes_list).post(route_add))
        .route("/routes/:id", delete(route_delete))
        .route("/firewall/rules", get(fw_list).post(fw_add))
        .route("/firewall/rules/:id", delete(fw_delete))
        .route("/nat/rules", get(nat_list).post(nat_add))
        .route("/nat/rules/:id", delete(nat_delete))
        .route("/dhcp/leases", get(leases))
        .route("/dns", get(dns_get).put(dns_put))
        .route("/vpn/peers", get(vpn_list).post(vpn_add))
        .route("/vpn/peers/delete", post(vpn_delete))
        .route("/monitoring/traffic", get(traffic))
        .route("/bandwidth/profiles", get(bandwidth_profiles))
}

async fn interfaces(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewNetwork)?;
    let ifaces = state.system.interfaces().await.map_err(|e| e.to_api())?;
    Ok(Json(json!({"interfaces": ifaces, "adapter": state.system.kind()})))
}

async fn interface_patch(
    State(state): State<AppState>,
    user: AuthUser,
    Path(name): Path<String>,
    Json(patch): Json<InterfacePatch>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageInterfaces)?;
    state
        .system
        .update_interface(&name, patch)
        .await
        .map_err(|e| e.to_api())?;
    state.audit(
        Some(&user),
        "interface.update",
        Some(&name),
        None,
        None,
    );
    Ok(Json(json!({"ok": true, "interface": name})))
}

async fn routes_list(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewNetwork)?;
    let routes = state.system.routes().await.map_err(|e| e.to_api())?;
    Ok(Json(json!({"routes": routes})))
}

async fn route_add(
    State(state): State<AppState>,
    user: AuthUser,
    Json(route): Json<NewRoute>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageRouting)?;
    state
        .system
        .add_route(route.clone())
        .await
        .map_err(|e| e.to_api())?;
    state.audit(
        Some(&user),
        "route.add",
        Some(&route.destination),
        route.gateway.as_deref(),
        None,
    );
    Ok(Json(json!({"ok": true})))
}

async fn route_delete(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageRouting)?;
    state
        .system
        .delete_route(&id)
        .await
        .map_err(|e| e.to_api())?;
    state.audit(Some(&user), "route.delete", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

async fn fw_list(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewNetwork)?;
    let rules = state
        .system
        .firewall_rules()
        .await
        .map_err(|e| e.to_api())?;
    Ok(Json(json!({"rules": rules})))
}

async fn fw_add(
    State(state): State<AppState>,
    user: AuthUser,
    Json(rule): Json<NewFirewallRule>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageFirewall)?;
    state
        .system
        .add_firewall_rule(rule.clone())
        .await
        .map_err(|e| e.to_api())?;
    state.audit(
        Some(&user),
        "firewall.add",
        Some(&rule.name),
        Some(&rule.action),
        None,
    );
    Ok(Json(json!({"ok": true})))
}

async fn fw_delete(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageFirewall)?;
    state
        .system
        .delete_firewall_rule(&id)
        .await
        .map_err(|e| e.to_api())?;
    state.audit(Some(&user), "firewall.delete", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

async fn nat_list(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewNetwork)?;
    let rules = state.system.nat_rules().await.map_err(|e| e.to_api())?;
    Ok(Json(json!({"rules": rules})))
}

async fn nat_add(
    State(state): State<AppState>,
    user: AuthUser,
    Json(rule): Json<NewNatRule>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageFirewall)?;
    state
        .system
        .add_nat_rule(rule.clone())
        .await
        .map_err(|e| e.to_api())?;
    state.audit(
        Some(&user),
        "nat.add",
        Some(&rule.name),
        Some(&rule.dest_ip),
        None,
    );
    Ok(Json(json!({"ok": true})))
}

async fn nat_delete(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageFirewall)?;
    state
        .system
        .delete_nat_rule(&id)
        .await
        .map_err(|e| e.to_api())?;
    state.audit(Some(&user), "nat.delete", Some(&id), None, None);
    Ok(Json(json!({"ok": true})))
}

async fn leases(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewNetwork)?;
    let leases = state.system.dhcp_leases().await.map_err(|e| e.to_api())?;
    Ok(Json(json!({"leases": leases})))
}

async fn dns_get(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewNetwork)?;
    let cfg = state.system.dns_config().await.map_err(|e| e.to_api())?;
    Ok(Json(json!(cfg)))
}

#[derive(Deserialize)]
struct DnsPut {
    servers: Vec<String>,
    domain: Option<String>,
}

async fn dns_put(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<DnsPut>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageDhcpDns)?;
    if body.servers.is_empty() || body.servers.len() > 4 {
        return Err(ApiError::validation("provide 1-4 DNS servers"));
    }
    state
        .system
        .set_dns_config(&body.servers, body.domain.as_deref())
        .await
        .map_err(|e| e.to_api())?;
    state.audit(
        Some(&user),
        "dns.update",
        None,
        Some(&body.servers.join(",")),
        None,
    );
    Ok(Json(json!({"ok": true})))
}

async fn vpn_list(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewNetwork)?;
    let peers = state.system.vpn_peers().await.map_err(|e| e.to_api())?;
    Ok(Json(json!({"peers": peers})))
}

async fn vpn_add(
    State(state): State<AppState>,
    user: AuthUser,
    Json(peer): Json<NewVpnPeer>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageVpn)?;
    state
        .system
        .add_vpn_peer(peer.clone())
        .await
        .map_err(|e| e.to_api())?;
    state.audit(
        Some(&user),
        "vpn.peer_add",
        Some(&peer.interface),
        Some(&peer.allowed_ips),
        None,
    );
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct VpnDelete {
    interface: String,
    public_key: String,
}

async fn vpn_delete(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<VpnDelete>,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ManageVpn)?;
    state
        .system
        .delete_vpn_peer(&body.interface, &body.public_key)
        .await
        .map_err(|e| e.to_api())?;
    state.audit(
        Some(&user),
        "vpn.peer_delete",
        Some(&body.interface),
        None,
        None,
    );
    Ok(Json(json!({"ok": true})))
}

async fn traffic(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewMonitoring)?;
    let ifaces = state.system.interfaces().await.map_err(|e| e.to_api())?;
    let samples: Vec<_> = ifaces
        .iter()
        .map(|i| {
            json!({
                "interface": i.name,
                "rx_bytes": i.rx_bytes,
                "tx_bytes": i.tx_bytes,
                "rx_packets": i.rx_packets,
                "tx_packets": i.tx_packets,
                "up": i.up,
            })
        })
        .collect();
    Ok(Json(json!({
        "sampled_at": Utc::now().to_rfc3339(),
        "samples": samples,
        "adapter": state.system.kind(),
    })))
}

async fn bandwidth_profiles(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    user.require(Permission::ViewNetwork)?;
    let profiles = state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id, name, down_kbps, up_kbps, priority FROM bandwidth_profiles ORDER BY name",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "down_kbps": r.get::<_, i64>(2)?,
                        "up_kbps": r.get::<_, i64>(3)?,
                        "priority": r.get::<_, i64>(4)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .map_err(ApiError::from)?;
    Ok(Json(json!({"profiles": profiles})))
}

#[allow(unused_imports)]
use put as _put;
