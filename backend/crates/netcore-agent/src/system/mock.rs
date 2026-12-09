//! Development-only adapter. Deterministic, in-memory and clearly labelled.
//! It exists so the dashboard and API can be exercised without hardware.
//! The system info field reads "mock"; no UI may present these numbers as a
//! production router's own telemetry.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;

use super::*;

#[derive(Debug, Clone)]
struct State {
    interfaces: Vec<Interface>,
    routes: Vec<RouteEntry>,
    rules: Vec<FirewallRule>,
    nat: Vec<NatRule>,
    peers: Vec<VpnPeer>,
    dns: DnsConfig,
    next_id: u64,
}

#[derive(Clone)]
pub struct MockSystem {
    state: Arc<RwLock<State>>,
}

impl MockSystem {
    pub fn new() -> Self {
        let interfaces = vec![
            Interface {
                name: "eth0".into(),
                kind: "ethernet".into(),
                up: true,
                enabled: true,
                mac: Some("02:00:00:00:00:01".into()),
                mtu: 1500,
                speed_mbps: Some(1000),
                duplex: Some("full".into()),
                addresses: vec!["10.0.0.2/24".into()],
                rx_bytes: 0,
                tx_bytes: 0,
                rx_packets: 0,
                tx_packets: 0,
            },
            Interface {
                name: "eth1".into(),
                kind: "ethernet".into(),
                up: true,
                enabled: true,
                mac: Some("02:00:00:00:00:02".into()),
                mtu: 1500,
                speed_mbps: Some(1000),
                duplex: Some("full".into()),
                addresses: vec!["192.168.10.1/24".into()],
                rx_bytes: 0,
                tx_bytes: 0,
                rx_packets: 0,
                tx_packets: 0,
            },
        ];
        let routes = vec![RouteEntry {
            id: "r-default".into(),
            destination: "0.0.0.0/0".into(),
            gateway: Some("10.0.0.1".into()),
            device: Some("eth0".into()),
            metric: Some(0),
            protocol: "static".into(),
        }];
        Self {
            state: Arc::new(RwLock::new(State {
                interfaces,
                routes,
                rules: Vec::new(),
                nat: Vec::new(),
                peers: Vec::new(),
                dns: DnsConfig {
                    servers: vec!["1.1.1.1".into(), "9.9.9.9".into()],
                    domain: Some("netcore.lan".into()),
                    local_ttl: Some(60),
                    cache_size: Some(150),
                },
                next_id: 1,
            })),
        }
    }

    fn bump(state: &mut State) -> String {
        state.next_id += 1;
        format!("mock-{}", state.next_id)
    }
}

impl Default for MockSystem {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SystemAdapter for MockSystem {
    fn kind(&self) -> &'static str {
        "mock"
    }

    async fn info(&self) -> SysResult<SystemInfo> {
        Ok(SystemInfo {
            hostname: "netcore-dev".into(),
            model: "Development host (mock adapter)".into(),
            kernel: "not a Linux kernel — mock".into(),
            uptime_secs: 0,
            load_1m: 0.0,
            load_5m: 0.0,
            load_15m: 0.0,
            mem_total_kb: 0,
            mem_available_kb: 0,
            storage_total_kb: 0,
            storage_free_kb: 0,
            wan_ip: Some("10.0.0.2".into()),
            system: "mock".into(),
        })
    }

    async fn interfaces(&self) -> SysResult<Vec<Interface>> {
        Ok(self.state.read().expect("mock lock").interfaces.clone())
    }

    async fn update_interface(&self, name: &str, patch: InterfacePatch) -> SysResult<()> {
        let mut s = self.state.write().expect("mock lock");
        let iface = s
            .interfaces
            .iter_mut()
            .find(|i| i.name == name)
            .ok_or_else(|| SystemError::NotFound(name.into()))?;
        if let Some(enabled) = patch.enabled {
            iface.enabled = enabled;
            iface.up = enabled;
        }
        if let Some(mtu) = patch.mtu {
            if !(576..=9000).contains(&mtu) {
                return Err(SystemError::Invalid("mtu out of range".into()));
            }
            iface.mtu = mtu;
        }
        if let Some(mac) = patch.mac {
            if !valid_mac(&mac) {
                return Err(SystemError::Invalid("invalid mac address".into()));
            }
            iface.mac = Some(mac);
        }
        Ok(())
    }

    async fn routes(&self) -> SysResult<Vec<RouteEntry>> {
        Ok(self.state.read().expect("mock lock").routes.clone())
    }

    async fn add_route(&self, route: NewRoute) -> SysResult<()> {
        if route.destination.trim().is_empty() {
            return Err(SystemError::Invalid("destination required".into()));
        }
        let mut s = self.state.write().expect("mock lock");
        let id = Self::bump(&mut s);
        s.routes.push(RouteEntry {
            id,
            destination: route.destination,
            gateway: route.gateway,
            device: route.device,
            metric: route.metric,
            protocol: "static".into(),
        });
        Ok(())
    }

    async fn delete_route(&self, id: &str) -> SysResult<()> {
        let mut s = self.state.write().expect("mock lock");
        let before = s.routes.len();
        s.routes.retain(|r| r.id != id);
        if s.routes.len() == before {
            return Err(SystemError::NotFound(id.into()));
        }
        Ok(())
    }

    async fn firewall_rules(&self) -> SysResult<Vec<FirewallRule>> {
        Ok(self.state.read().expect("mock lock").rules.clone())
    }

    async fn add_firewall_rule(&self, rule: NewFirewallRule) -> SysResult<()> {
        if rule.name.trim().is_empty() {
            return Err(SystemError::Invalid("rule name required".into()));
        }
        let mut s = self.state.write().expect("mock lock");
        let id = Self::bump(&mut s);
        s.rules.push(FirewallRule {
            id,
            name: rule.name,
            action: rule.action,
            proto: rule.proto,
            src: rule.src,
            dest: rule.dest,
            dest_port: rule.dest_port,
            enabled: true,
            packets: None,
            bytes: None,
        });
        Ok(())
    }

    async fn delete_firewall_rule(&self, id: &str) -> SysResult<()> {
        let mut s = self.state.write().expect("mock lock");
        let before = s.rules.len();
        s.rules.retain(|r| r.id != id);
        if s.rules.len() == before {
            return Err(SystemError::NotFound(id.into()));
        }
        Ok(())
    }

    async fn dhcp_leases(&self) -> SysResult<Vec<DhcpLease>> {
        Ok(vec![])
    }

    async fn nat_rules(&self) -> SysResult<Vec<NatRule>> {
        Ok(self.state.read().expect("mock lock").nat.clone())
    }

    async fn add_nat_rule(&self, rule: NewNatRule) -> SysResult<()> {
        if rule.dest_ip.parse::<std::net::Ipv4Addr>().is_err() {
            return Err(SystemError::Invalid(
                "dest_ip must be an IPv4 address".into(),
            ));
        }
        let mut s = self.state.write().expect("mock lock");
        let id = Self::bump(&mut s);
        s.nat.push(NatRule {
            id,
            name: rule.name,
            proto: rule.proto,
            src: rule.src,
            src_dport: rule.src_dport,
            dest_ip: Some(rule.dest_ip),
            dest_port: rule.dest_port,
            target: "DNAT".into(),
            enabled: true,
        });
        Ok(())
    }

    async fn delete_nat_rule(&self, id: &str) -> SysResult<()> {
        let mut s = self.state.write().expect("mock lock");
        let before = s.nat.len();
        s.nat.retain(|r| r.id != id);
        if s.nat.len() == before {
            return Err(SystemError::NotFound(id.into()));
        }
        Ok(())
    }

    async fn dns_config(&self) -> SysResult<DnsConfig> {
        Ok(self.state.read().expect("mock lock").dns.clone())
    }

    async fn vpn_peers(&self) -> SysResult<Vec<VpnPeer>> {
        Ok(self.state.read().expect("mock lock").peers.clone())
    }

    async fn add_vpn_peer(&self, peer: NewVpnPeer) -> SysResult<()> {
        let mut s = self.state.write().expect("mock lock");
        s.peers.push(VpnPeer {
            interface: peer.interface,
            public_key: peer.public_key,
            endpoint: peer.endpoint,
            allowed_ips: peer.allowed_ips,
            latest_handshake: None,
            rx_bytes: 0,
            tx_bytes: 0,
        });
        Ok(())
    }

    async fn delete_vpn_peer(&self, interface: &str, public_key: &str) -> SysResult<()> {
        let mut s = self.state.write().expect("mock lock");
        let before = s.peers.len();
        s.peers
            .retain(|p| !(p.interface == interface && p.public_key == public_key));
        if s.peers.len() == before {
            return Err(SystemError::NotFound("peer".into()));
        }
        Ok(())
    }

    async fn disconnect(&self, kind: &str, session_id: &str) -> SysResult<()> {
        if kind != "hotspot" && kind != "pppoe" {
            return Err(SystemError::Invalid("unknown session kind".into()));
        }
        if session_id.trim().is_empty() {
            return Err(SystemError::Invalid("session id required".into()));
        }
        Ok(())
    }

    async fn apply_subscriber_policy(
        &self,
        _subscriber: &str,
        down_kbps: u32,
        up_kbps: u32,
    ) -> SysResult<()> {
        if down_kbps == 0 || up_kbps == 0 {
            return Err(SystemError::Invalid("speed must be positive".into()));
        }
        Ok(())
    }

    async fn set_uci(&self, package: &str, key: &str, _value: &str) -> SysResult<()> {
        if package.is_empty() || key.is_empty() {
            return Err(SystemError::Invalid("package and key required".into()));
        }
        Ok(())
    }

    async fn logs(&self, _lines: usize) -> SysResult<Vec<String>> {
        Ok(vec!["mock adapter: no system log available".into()])
    }

    async fn set_dns_config(&self, servers: &[String], domain: Option<&str>) -> SysResult<()> {
        let mut s = self.state.write().expect("mock lock");
        s.dns.servers = servers.to_vec();
        if let Some(d) = domain {
            s.dns.domain = Some(d.to_string());
        }
        Ok(())
    }
}

pub fn valid_mac(s: &str) -> bool {
    let parts: Vec<&str> = s.split(':').collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
}

#[allow(dead_code)]
fn unused(_: BTreeMap<String, String>) {}
