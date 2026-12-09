//! The boundary between the API and the kernel.
//!
//! Every operation that touches Linux goes through this trait. The router
//! uses `LinuxSystem`; developer machines and tests use `MockSystem`, which
//! is explicitly labelled as mock and never presents invented data as real.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub mod linux;
pub mod mock;

#[derive(Debug, Clone, Serialize)]
pub struct SystemInfo {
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
    /// "linux" on a router, "mock" on a development machine.
    pub system: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Interface {
    pub name: String,
    pub kind: String,
    pub up: bool,
    pub enabled: bool,
    pub mac: Option<String>,
    pub mtu: u32,
    pub speed_mbps: Option<u32>,
    pub duplex: Option<String>,
    pub addresses: Vec<String>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InterfacePatch {
    pub enabled: Option<bool>,
    pub mtu: Option<u32>,
    pub mac: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteEntry {
    pub id: String,
    pub destination: String,
    pub gateway: Option<String>,
    pub device: Option<String>,
    pub metric: Option<u32>,
    pub protocol: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewRoute {
    pub destination: String,
    pub gateway: Option<String>,
    pub device: Option<String>,
    pub metric: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FirewallRule {
    pub id: String,
    pub name: String,
    pub action: String,
    pub proto: String,
    pub src: Option<String>,
    pub dest: Option<String>,
    pub dest_port: Option<String>,
    pub enabled: bool,
    pub packets: Option<u64>,
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewFirewallRule {
    pub name: String,
    pub action: String,
    pub proto: String,
    pub src: Option<String>,
    pub dest: Option<String>,
    pub dest_port: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NatRule {
    pub id: String,
    pub name: String,
    pub proto: String,
    pub src: Option<String>,
    pub src_dport: Option<String>,
    pub dest_ip: Option<String>,
    pub dest_port: Option<String>,
    pub target: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewNatRule {
    pub name: String,
    pub proto: String,
    pub src: Option<String>,
    pub src_dport: Option<String>,
    pub dest_ip: String,
    pub dest_port: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DhcpLease {
    pub expires_at: i64,
    pub mac: String,
    pub ip: String,
    pub hostname: String,
    pub client_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VpnPeer {
    pub interface: String,
    pub public_key: String,
    pub endpoint: Option<String>,
    pub allowed_ips: String,
    pub latest_handshake: Option<i64>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewVpnPeer {
    pub interface: String,
    pub public_key: String,
    pub allowed_ips: String,
    pub endpoint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrafficSample {
    pub interface: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_bps: u64,
    pub tx_bps: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsConfig {
    pub servers: Vec<String>,
    pub domain: Option<String>,
    pub local_ttl: Option<u32>,
    pub cache_size: Option<u32>,
}

#[derive(Debug, thiserror::Error)]
pub enum SystemError {
    #[error("{0} is not implemented by this adapter")]
    NotImplemented(String),
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("command failed: {0}")]
    Failed(String),
    #[error("not found: {0}")]
    NotFound(String),
}

pub type SysResult<T> = Result<T, SystemError>;

#[async_trait]
pub trait SystemAdapter: Send + Sync {
    fn kind(&self) -> &'static str;

    async fn info(&self) -> SysResult<SystemInfo>;
    async fn interfaces(&self) -> SysResult<Vec<Interface>>;
    async fn update_interface(&self, name: &str, patch: InterfacePatch) -> SysResult<()>;
    async fn routes(&self) -> SysResult<Vec<RouteEntry>>;
    async fn add_route(&self, route: NewRoute) -> SysResult<()>;
    async fn delete_route(&self, id: &str) -> SysResult<()>;
    async fn firewall_rules(&self) -> SysResult<Vec<FirewallRule>>;
    async fn add_firewall_rule(&self, rule: NewFirewallRule) -> SysResult<()>;
    async fn delete_firewall_rule(&self, id: &str) -> SysResult<()>;
    async fn nat_rules(&self) -> SysResult<Vec<NatRule>>;
    async fn add_nat_rule(&self, rule: NewNatRule) -> SysResult<()>;
    async fn delete_nat_rule(&self, id: &str) -> SysResult<()>;
    async fn dhcp_leases(&self) -> SysResult<Vec<DhcpLease>>;
    async fn dns_config(&self) -> SysResult<DnsConfig>;
    async fn vpn_peers(&self) -> SysResult<Vec<VpnPeer>>;
    async fn add_vpn_peer(&self, peer: NewVpnPeer) -> SysResult<()>;
    async fn delete_vpn_peer(&self, interface: &str, public_key: &str) -> SysResult<()>;

    /// Disconnect an active hotspot or PPPoE session. On a real router this
    /// calls the session manager; RADIUS CoA is used when configured.
    async fn disconnect(&self, _kind: &str, _session_id: &str) -> SysResult<()> {
        Err(SystemError::NotImplemented("session disconnect".into()))
    }

    /// Apply a subscriber's speed/access policy after a billing event.
    async fn apply_subscriber_policy(
        &self,
        _subscriber: &str,
        _down_kbps: u32,
        _up_kbps: u32,
    ) -> SysResult<()> {
        Err(SystemError::NotImplemented(
            "subscriber policy application".into(),
        ))
    }

    /// Push a UCI value and commit/reload the package. Used for settings that
    /// do not warrant a dedicated method.
    async fn set_uci(&self, _package: &str, _key: &str, _value: &str) -> SysResult<()> {
        Err(SystemError::NotImplemented("generic uci write".into()))
    }

    /// Recent system log lines. Never invented; an adapter that cannot read
    /// logs returns NotImplemented.
    async fn logs(&self, _lines: usize) -> SysResult<Vec<String>> {
        Err(SystemError::NotImplemented("system logs".into()))
    }

    async fn set_dns_config(&self, _servers: &[String], _domain: Option<&str>) -> SysResult<()> {
        Err(SystemError::NotImplemented("dns configuration".into()))
    }
}

impl SystemError {
    pub fn to_api(&self) -> netcore_api::ApiError {
        use netcore_api::ApiError;
        match self {
            SystemError::NotImplemented(what) => ApiError::not_implemented(what),
            SystemError::Invalid(m) => ApiError::validation(m.clone()),
            SystemError::Failed(m) => {
                tracing::error!(error = %m, "system command failed");
                ApiError::service_unavailable("system command failed")
            }
            SystemError::NotFound(m) => ApiError::not_found(m.clone()),
        }
    }
}
