//! Linux/OpenWrt adapter. Commands are the documented OpenWrt ones: `uci`,
//! `ubus`, `ip`, `wg` and the init scripts. No shell interpolation is used;
//! every command is spawned with an explicit argument vector.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde_json::Value;
use tokio::process::Command;

use super::*;

pub struct LinuxSystem {
    // Not read by the adapter today; kept so construction is uniform across
    // adapters added later.
    #[allow(dead_code)]
    tenant: String,
}

impl LinuxSystem {
    pub fn new(tenant: impl Into<String>) -> Self {
        Self {
            tenant: tenant.into(),
        }
    }
}

async fn run(cmd: &str, args: &[&str]) -> SysResult<String> {
    let output = Command::new(cmd)
        .args(args)
        .output()
        .await
        .map_err(|e| SystemError::Failed(format!("{cmd}: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(SystemError::Failed(format!(
            "{cmd} {}: {}",
            args.join(" "),
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn uci_show(package: &str) -> SysResult<BTreeMap<String, String>> {
    let out = run("uci", &["show", package]).await?;
    let mut map = BTreeMap::new();
    for line in out.lines() {
        if let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim().to_string(), unquote(v.trim()));
        }
    }
    Ok(map)
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        s[1..s.len() - 1].replace("'\\''", "'")
    } else {
        s.to_string()
    }
}

/// Split a `uci show` map into sections of the requested type.
/// Keys are full (`firewall.@rule[0]`); properties are the trailing name.
fn sections(
    map: &BTreeMap<String, String>,
    package: &str,
    ty: &str,
) -> Vec<(String, BTreeMap<String, String>)> {
    let prefix = format!("{package}.");
    let mut result: Vec<(String, BTreeMap<String, String>)> = Vec::new();
    for (k, v) in map {
        let Some(rest) = k.strip_prefix(&prefix) else {
            continue;
        };
        if let Some((sid, prop)) = rest.split_once('.') {
            if let Some((_, props)) = result.iter_mut().find(|(s, _)| s == sid) {
                props.insert(prop.to_string(), v.clone());
            }
        } else if v == ty {
            result.push((rest.to_string(), BTreeMap::new()));
        }
    }
    result
}

async fn uci_commit(package: &str) -> SysResult<()> {
    run("uci", &["commit", package]).await.map(|_| ())
}

async fn reload_service(name: &str) -> SysResult<()> {
    let path = format!("/etc/init.d/{name}");
    run(&path, &["reload"]).await.map(|_| ())
}

async fn file(path: &str) -> Option<String> {
    tokio::fs::read_to_string(path).await.ok()
}

fn parse_u64(s: &str) -> u64 {
    s.trim().parse().unwrap_or(0)
}

fn parse_f64(s: &str) -> f64 {
    s.trim().parse().unwrap_or(0.0)
}

#[async_trait]
impl SystemAdapter for LinuxSystem {
    fn kind(&self) -> &'static str {
        "linux"
    }

    async fn info(&self) -> SysResult<SystemInfo> {
        let hostname = file("/proc/sys/kernel/hostname")
            .await
            .unwrap_or_default()
            .trim()
            .to_string();
        let model = file("/sys/devices/virtual/dmi/id/product_name")
            .await
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "NetCore OS x86-64".into());
        let kernel = file("/proc/version")
            .await
            .unwrap_or_default()
            .trim()
            .to_string();
        let uptime = file("/proc/uptime")
            .await
            .and_then(|s| s.split_whitespace().next().map(parse_f64))
            .unwrap_or(0.0) as u64;
        let load = file("/proc/loadavg").await.unwrap_or_default();
        let mut loads = load.split_whitespace().map(parse_f64);
        let (l1, l5, l15) = (
            loads.next().unwrap_or(0.0),
            loads.next().unwrap_or(0.0),
            loads.next().unwrap_or(0.0),
        );
        let mem = file("/proc/meminfo").await.unwrap_or_default();
        let mem_total = mem
            .lines()
            .find(|l| l.starts_with("MemTotal:"))
            .and_then(|l| l.split_whitespace().nth(1))
            .map(parse_u64)
            .unwrap_or(0);
        let mem_avail = mem
            .lines()
            .find(|l| l.starts_with("MemAvailable:"))
            .and_then(|l| l.split_whitespace().nth(1))
            .map(parse_u64)
            .unwrap_or(0);
        let df = run("df", &["-k", "/"]).await.unwrap_or_default();
        let mut storage = (0u64, 0u64);
        if let Some(line) = df.lines().nth(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() >= 4 {
                storage = (parse_u64(f[1]), parse_u64(f[3]));
            }
        }
        let wan_ip = default_wan_ip().await.ok().flatten();

        Ok(SystemInfo {
            hostname,
            model,
            kernel,
            uptime_secs: uptime,
            load_1m: l1,
            load_5m: l5,
            load_15m: l15,
            mem_total_kb: mem_total,
            mem_available_kb: mem_avail,
            storage_total_kb: storage.0,
            storage_free_kb: storage.1,
            wan_ip,
            system: "linux".into(),
        })
    }

    async fn interfaces(&self) -> SysResult<Vec<Interface>> {
        let uci = uci_show("network").await.unwrap_or_default();
        let mut ifaces = Vec::new();
        let mut entries = tokio::fs::read_dir("/sys/class/net")
            .await
            .map_err(|e| SystemError::Failed(e.to_string()))?;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| SystemError::Failed(e.to_string()))?
        {
            let name = entry.file_name().to_string_lossy().to_string();
            let base = format!("/sys/class/net/{name}");
            let up = file(&format!("{base}/operstate"))
                .await
                .map(|s| s.trim() == "up")
                .unwrap_or(false);
            let mtu = file(&format!("{base}/mtu"))
                .await
                .map(|s| parse_u64(&s) as u32)
                .unwrap_or(1500);
            let mac = file(&format!("{base}/address"))
                .await
                .map(|s| s.trim().to_string());
            let speed = file(&format!("{base}/speed"))
                .await
                .and_then(|s| s.trim().parse::<u32>().ok())
                .filter(|v| *v > 0);
            let duplex = file(&format!("{base}/duplex"))
                .await
                .map(|s| s.trim().to_string());
            let kind = interface_kind(&name);
            let addresses = interface_addresses(&name).await.unwrap_or_default();
            let disabled = uci_disabled(&uci, &name);
            let rx_bytes = file(&format!("{base}/statistics/rx_bytes"))
                .await
                .map(|s| parse_u64(&s))
                .unwrap_or(0);
            let tx_bytes = file(&format!("{base}/statistics/tx_bytes"))
                .await
                .map(|s| parse_u64(&s))
                .unwrap_or(0);
            let rx_packets = file(&format!("{base}/statistics/rx_packets"))
                .await
                .map(|s| parse_u64(&s))
                .unwrap_or(0);
            let tx_packets = file(&format!("{base}/statistics/tx_packets"))
                .await
                .map(|s| parse_u64(&s))
                .unwrap_or(0);
            ifaces.push(Interface {
                name: name.clone(),
                kind,
                up,
                enabled: !disabled,
                mac,
                mtu,
                speed_mbps: speed,
                duplex,
                addresses,
                rx_bytes,
                tx_bytes,
                rx_packets,
                tx_packets,
            });
        }
        ifaces.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(ifaces)
    }

    async fn update_interface(&self, name: &str, patch: InterfacePatch) -> SysResult<()> {
        if !safe_ifname(name) {
            return Err(SystemError::Invalid("invalid interface name".into()));
        }
        let section = uci_section_for_device("network", name)
            .await?
            .unwrap_or_else(|| name.to_string());
        let mut touched = false;
        if let Some(enabled) = patch.enabled {
            let key = format!("network.{section}.disabled");
            if enabled {
                let _ = run("uci", &["-q", "delete", &key]).await;
            } else {
                run("uci", &["set", &format!("{key}=1")]).await?;
            }
            touched = true;
        }
        if let Some(mtu) = patch.mtu {
            if !(576..=9000).contains(&mtu) {
                return Err(SystemError::Invalid("mtu out of range".into()));
            }
            run("uci", &["set", &format!("network.{section}.mtu={mtu}")]).await?;
            touched = true;
        }
        if let Some(mac) = patch.mac {
            if !crate::system::mock::valid_mac(&mac) {
                return Err(SystemError::Invalid("invalid mac".into()));
            }
            run("uci", &["set", &format!("network.{section}.macaddr={mac}")]).await?;
            touched = true;
        }
        if touched {
            uci_commit("network").await?;
            let _ = run("/etc/init.d/network", &["reload"]).await;
        }
        Ok(())
    }

    async fn routes(&self) -> SysResult<Vec<RouteEntry>> {
        let out = run("ip", &["-j", "route", "show", "table", "all"]).await?;
        let json: Value = serde_json::from_str(&out).unwrap_or(Value::Array(vec![]));
        let mut routes = Vec::new();
        if let Some(items) = json.as_array() {
            for (idx, r) in items.iter().enumerate() {
                let dest = r
                    .get("dst")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")
                    .to_string();
                let dest = if dest == "default" {
                    "0.0.0.0/0".into()
                } else {
                    dest
                };
                routes.push(RouteEntry {
                    id: format!("rt-{idx}-{dest}"),
                    destination: dest,
                    gateway: r.get("gateway").and_then(|v| v.as_str()).map(String::from),
                    device: r.get("dev").and_then(|v| v.as_str()).map(String::from),
                    metric: r.get("metric").and_then(|v| v.as_u64()).map(|v| v as u32),
                    protocol: r
                        .get("protocol")
                        .and_then(|v| v.as_str())
                        .unwrap_or("boot")
                        .to_string(),
                });
            }
        }
        Ok(routes)
    }

    async fn add_route(&self, route: NewRoute) -> SysResult<()> {
        if route.destination.trim().is_empty() {
            return Err(SystemError::Invalid("destination required".into()));
        }
        let mut args: Vec<String> = vec!["route".into(), "add".into(), route.destination.clone()];
        if let Some(gw) = &route.gateway {
            args.push("via".into());
            args.push(gw.clone());
        }
        if let Some(dev) = &route.device {
            args.push("dev".into());
            args.push(dev.clone());
        }
        if let Some(metric) = route.metric {
            args.push("metric".into());
            args.push(metric.to_string());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run("ip", &refs).await?;

        // Persist through UCI where a logical interface can be resolved.
        if let Some(dev) = &route.device {
            if let Some(logical) = uci_section_for_device("network", dev).await? {
                let sid = run("uci", &["add", "network", "route"]).await?;
                let sid = sid.trim();
                let target: &str = if route.destination == "0.0.0.0/0" {
                    "0.0.0.0/0"
                } else {
                    route.destination.as_str()
                };
                run(
                    "uci",
                    &["set", &format!("network.{sid}.interface={logical}")],
                )
                .await?;
                run("uci", &["set", &format!("network.{sid}.target={target}")]).await?;
                if let Some(gw) = &route.gateway {
                    run("uci", &["set", &format!("network.{sid}.gateway={gw}")]).await?;
                }
                if let Some(metric) = route.metric {
                    run("uci", &["set", &format!("network.{sid}.metric={metric}")]).await?;
                }
                uci_commit("network").await?;
            }
        }
        Ok(())
    }

    async fn delete_route(&self, id: &str) -> SysResult<()> {
        let routes = self.routes().await?;
        let route = routes
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| SystemError::NotFound(id.into()))?;
        let mut args: Vec<String> = vec!["route".into(), "del".into(), route.destination.clone()];
        if let Some(gw) = &route.gateway {
            args.push("via".into());
            args.push(gw.clone());
        }
        if let Some(dev) = &route.device {
            args.push("dev".into());
            args.push(dev.clone());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run("ip", &refs).await?;

        let uci = uci_show("network").await?;
        for (sid, props) in sections(&uci, "network", "route") {
            if props
                .get("target")
                .map(|t| t == &route.destination)
                .unwrap_or(false)
                && (route.gateway.is_none() || props.get("gateway") == route.gateway.as_ref())
            {
                let _ = run("uci", &["delete", &format!("network.{sid}")]).await;
            }
        }
        uci_commit("network").await?;
        Ok(())
    }

    async fn firewall_rules(&self) -> SysResult<Vec<FirewallRule>> {
        let uci = uci_show("firewall").await?;
        let mut rules = Vec::new();
        for (sid, props) in sections(&uci, "firewall", "rule") {
            rules.push(FirewallRule {
                id: sid,
                name: props.get("name").cloned().unwrap_or_default(),
                action: props
                    .get("target")
                    .cloned()
                    .unwrap_or_else(|| "drop".into()),
                proto: props.get("proto").cloned().unwrap_or_else(|| "all".into()),
                src: props.get("src").cloned(),
                dest: props.get("dest").cloned(),
                dest_port: props.get("dest_port").cloned(),
                enabled: props.get("enabled").map(|v| v != "0").unwrap_or(true),
                // firmware counters live in nftables; not read here to avoid
                // claiming numbers this adapter has not collected.
                packets: None,
                bytes: None,
            });
        }
        Ok(rules)
    }

    async fn add_firewall_rule(&self, rule: NewFirewallRule) -> SysResult<()> {
        let action = match rule.action.as_str() {
            "accept" | "drop" | "reject" => rule.action.as_str(),
            _ => {
                return Err(SystemError::Invalid(
                    "action must be accept/drop/reject".into(),
                ))
            }
        };
        let sid = run("uci", &["add", "firewall", "rule"]).await?;
        let sid = sid.trim();
        let key = |p: &str| format!("firewall.{sid}.{p}");
        run(
            "uci",
            &["set", &format!("{}={}", key("name"), sanitize(&rule.name))],
        )
        .await?;
        run("uci", &["set", &format!("{}={}", key("target"), action)]).await?;
        run(
            "uci",
            &[
                "set",
                &format!("{}={}", key("proto"), sanitize(&rule.proto)),
            ],
        )
        .await?;
        if let Some(src) = &rule.src {
            run("uci", &["set", &format!("{}=src", key("src"))]).await?;
            run(
                "uci",
                &["set", &format!("{}={}", key("src"), sanitize(src))],
            )
            .await?;
        }
        if let Some(dest) = &rule.dest {
            run("uci", &["set", &format!("{}=dest", key("dest"))]).await?;
            run(
                "uci",
                &["set", &format!("{}={}", key("dest"), sanitize(dest))],
            )
            .await?;
        }
        if let Some(port) = &rule.dest_port {
            run(
                "uci",
                &["set", &format!("{}={}", key("dest_port"), sanitize(port))],
            )
            .await?;
        }
        uci_commit("firewall").await?;
        let _ = run("/etc/init.d/firewall", &["reload"]).await;
        Ok(())
    }

    async fn delete_firewall_rule(&self, id: &str) -> SysResult<()> {
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "@[]_.-".contains(c))
        {
            return Err(SystemError::Invalid("invalid rule id".into()));
        }
        run("uci", &["delete", &format!("firewall.{id}")]).await?;
        uci_commit("firewall").await?;
        let _ = run("/etc/init.d/firewall", &["reload"]).await;
        Ok(())
    }

    async fn nat_rules(&self) -> SysResult<Vec<NatRule>> {
        let uci = uci_show("firewall").await?;
        let mut rules = Vec::new();
        for (sid, props) in sections(&uci, "firewall", "redirect") {
            rules.push(NatRule {
                id: sid,
                name: props.get("name").cloned().unwrap_or_default(),
                proto: props.get("proto").cloned().unwrap_or_else(|| "tcp".into()),
                src: props.get("src").cloned(),
                src_dport: props.get("src_dport").cloned(),
                dest_ip: props.get("dest_ip").cloned(),
                dest_port: props.get("dest_port").cloned(),
                target: props
                    .get("target")
                    .cloned()
                    .unwrap_or_else(|| "DNAT".into()),
                enabled: props.get("enabled").map(|v| v != "0").unwrap_or(true),
            });
        }
        Ok(rules)
    }

    async fn add_nat_rule(&self, rule: NewNatRule) -> SysResult<()> {
        if rule.dest_ip.parse::<std::net::Ipv4Addr>().is_err() {
            return Err(SystemError::Invalid(
                "dest_ip must be an IPv4 address".into(),
            ));
        }
        let sid = run("uci", &["add", "firewall", "redirect"]).await?;
        let sid = sid.trim();
        let key = |p: &str| format!("firewall.{sid}.{p}");
        run(
            "uci",
            &["set", &format!("{}={}", key("name"), sanitize(&rule.name))],
        )
        .await?;
        run("uci", &["set", &format!("{}=DNAT", key("target"))]).await?;
        run(
            "uci",
            &[
                "set",
                &format!("{}={}", key("proto"), sanitize(&rule.proto)),
            ],
        )
        .await?;
        run(
            "uci",
            &[
                "set",
                &format!(
                    "{}={}",
                    key("src"),
                    sanitize(rule.src.as_deref().unwrap_or("wan"))
                ),
            ],
        )
        .await?;
        if let Some(p) = &rule.src_dport {
            run(
                "uci",
                &["set", &format!("{}={}", key("src_dport"), sanitize(p))],
            )
            .await?;
        }
        run("uci", &["set", &format!("{}=lan", key("dest"))]).await?;
        run(
            "uci",
            &["set", &format!("{}={}", key("dest_ip"), rule.dest_ip)],
        )
        .await?;
        if let Some(p) = &rule.dest_port {
            run(
                "uci",
                &["set", &format!("{}={}", key("dest_port"), sanitize(p))],
            )
            .await?;
        }
        uci_commit("firewall").await?;
        let _ = run("/etc/init.d/firewall", &["reload"]).await;
        Ok(())
    }

    async fn delete_nat_rule(&self, id: &str) -> SysResult<()> {
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "@[]_.-".contains(c))
        {
            return Err(SystemError::Invalid("invalid rule id".into()));
        }
        run("uci", &["delete", &format!("firewall.{id}")]).await?;
        uci_commit("firewall").await?;
        let _ = run("/etc/init.d/firewall", &["reload"]).await;
        Ok(())
    }

    async fn dhcp_leases(&self) -> SysResult<Vec<DhcpLease>> {
        let Some(text) = file("/tmp/dhcp.leases").await else {
            return Ok(vec![]);
        };
        let mut leases = Vec::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() >= 4 {
                leases.push(DhcpLease {
                    expires_at: f[0].parse().unwrap_or(0),
                    mac: f[1].to_string(),
                    ip: f[2].to_string(),
                    hostname: if f[3] == "*" {
                        String::new()
                    } else {
                        f[3].to_string()
                    },
                    client_id: f.get(4).map(|s| s.to_string()),
                });
            }
        }
        Ok(leases)
    }

    async fn dns_config(&self) -> SysResult<DnsConfig> {
        let servers = run("uci", &["-q", "get", "dhcp.@dnsmasq[0].server"])
            .await
            .map(|s| s.split_whitespace().map(String::from).collect())
            .unwrap_or_default();
        let domain = run("uci", &["-q", "get", "dhcp.@dnsmasq[0].domain"])
            .await
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let local_ttl = run("uci", &["-q", "get", "dhcp.@dnsmasq[0].local_ttl"])
            .await
            .ok()
            .and_then(|s| s.trim().parse().ok());
        let cache_size = run("uci", &["-q", "get", "dhcp.@dnsmasq[0].cachesize"])
            .await
            .ok()
            .and_then(|s| s.trim().parse().ok());
        Ok(DnsConfig {
            servers,
            domain,
            local_ttl,
            cache_size,
        })
    }

    async fn vpn_peers(&self) -> SysResult<Vec<VpnPeer>> {
        let out = run("wg", &["show", "all", "dump"]).await?;
        let mut peers = Vec::new();
        let mut current = String::new();
        for line in out.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() == 5 {
                current = f[0].to_string();
            } else if f.len() >= 8 {
                peers.push(VpnPeer {
                    interface: if current.is_empty() {
                        f[0].to_string()
                    } else {
                        current.clone()
                    },
                    public_key: f.get(1).unwrap_or(&"").to_string(),
                    endpoint: f.get(3).map(|s| s.to_string()).filter(|s| s != "(none)"),
                    allowed_ips: f.get(4).unwrap_or(&"").to_string(),
                    latest_handshake: f
                        .get(5)
                        .and_then(|s| s.parse::<i64>().ok())
                        .filter(|v| *v > 0),
                    rx_bytes: f.get(6).and_then(|s| s.parse().ok()).unwrap_or(0),
                    tx_bytes: f.get(7).and_then(|s| s.parse().ok()).unwrap_or(0),
                });
            }
        }
        Ok(peers)
    }

    async fn add_vpn_peer(&self, peer: NewVpnPeer) -> SysResult<()> {
        if !safe_ifname(&peer.interface) {
            return Err(SystemError::Invalid("invalid interface".into()));
        }
        if peer.public_key.len() < 40 {
            return Err(SystemError::Invalid("invalid wireguard public key".into()));
        }
        let section_ty = format!("wireguard_{}", peer.interface);
        let sid = run("uci", &["add", "network", &section_ty]).await?;
        let sid = sid.trim();
        let key = |p: &str| format!("network.{sid}.{p}");
        run(
            "uci",
            &[
                "set",
                &format!("{}={}", key("public_key"), sanitize(&peer.public_key)),
            ],
        )
        .await?;
        run(
            "uci",
            &[
                "set",
                &format!("{}={}", key("allowed_ips"), sanitize(&peer.allowed_ips)),
            ],
        )
        .await?;
        if let Some(ep) = &peer.endpoint {
            run(
                "uci",
                &["set", &format!("{}={}", key("endpoint"), sanitize(ep))],
            )
            .await?;
        }
        uci_commit("network").await?;
        Ok(())
    }

    async fn delete_vpn_peer(&self, interface: &str, public_key: &str) -> SysResult<()> {
        let uci = uci_show("network").await?;
        let ty = format!("wireguard_{interface}");
        let mut found = false;
        for (sid, props) in sections(&uci, "network", &ty) {
            if props
                .get("public_key")
                .map(|k| k == public_key)
                .unwrap_or(false)
            {
                run("uci", &["delete", &format!("network.{sid}")]).await?;
                found = true;
            }
        }
        if !found {
            return Err(SystemError::NotFound("peer".into()));
        }
        uci_commit("network").await?;
        Ok(())
    }

    async fn disconnect(&self, kind: &str, session_id: &str) -> SysResult<()> {
        let object = match kind {
            "hotspot" => "netcore.hotspot",
            "pppoe" => "netcore.pppoe",
            _ => return Err(SystemError::Invalid("unknown session kind".into())),
        };
        let payload = serde_json::json!({"session": session_id}).to_string();
        run("ubus", &["call", object, "disconnect", &payload]).await?;
        Ok(())
    }

    async fn apply_subscriber_policy(
        &self,
        subscriber: &str,
        down_kbps: u32,
        up_kbps: u32,
    ) -> SysResult<()> {
        let payload = serde_json::json!({
            "subscriber": subscriber,
            "down_kbps": down_kbps,
            "up_kbps": up_kbps
        })
        .to_string();
        run("ubus", &["call", "netcore.shaping", "apply", &payload]).await?;
        Ok(())
    }

    async fn set_uci(&self, package: &str, key: &str, value: &str) -> SysResult<()> {
        if !package
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(SystemError::Invalid("invalid package".into()));
        }
        if key.is_empty() || key.contains('=') {
            return Err(SystemError::Invalid("invalid key".into()));
        }
        run(
            "uci",
            &["set", &format!("{package}.{key}={}", sanitize(value))],
        )
        .await?;
        uci_commit(package).await?;
        Ok(())
    }

    async fn logs(&self, lines: usize) -> SysResult<Vec<String>> {
        let out = run("logread", &[]).await?;
        let all: Vec<&str> = out.lines().collect();
        let take = lines.clamp(1, 1000);
        let start = all.len().saturating_sub(take);
        Ok(all[start..].iter().map(|s| s.to_string()).collect())
    }

    async fn set_dns_config(&self, servers: &[String], domain: Option<&str>) -> SysResult<()> {
        // Validate before touching anything.
        for s in servers {
            if s.parse::<std::net::IpAddr>().is_err() {
                return Err(SystemError::Invalid(format!("'{s}' is not an IP address")));
            }
        }
        let _ = run("uci", &["-q", "delete", "dhcp.@dnsmasq[0].server"]).await;
        for s in servers {
            run(
                "uci",
                &["add_list", &format!("dhcp.@dnsmasq[0].server={s}")],
            )
            .await?;
        }
        match domain {
            Some(d) if !d.trim().is_empty() => {
                run(
                    "uci",
                    &["set", &format!("dhcp.@dnsmasq[0].domain={}", sanitize(d))],
                )
                .await?;
            }
            _ => {
                let _ = run("uci", &["-q", "delete", "dhcp.@dnsmasq[0].domain"]).await;
            }
        }
        uci_commit("dhcp").await?;
        let _ = run("/etc/init.d/dnsmasq", &["restart"]).await;
        Ok(())
    }
}

fn sanitize(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && *c != '\n' && *c != '\r')
        .collect()
}

fn safe_ifname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 15
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

fn interface_kind(name: &str) -> String {
    if name == "lo" {
        "loopback".into()
    } else if name.starts_with("br-") || name.starts_with("br") {
        "bridge".into()
    } else if name.starts_with("wlan") || name.starts_with("ra") || name.starts_with("phy") {
        "wireless".into()
    } else if name.starts_with("wg") {
        "wireguard".into()
    } else if name.starts_with("pppoe") || name.starts_with("ppp") {
        "pppoe".into()
    } else if name.starts_with("veth") || name.starts_with("tap") || name.starts_with("tun") {
        "virtual".into()
    } else if name.starts_with("usb") || name.starts_with("enx") {
        "usb-ethernet".into()
    } else {
        "ethernet".into()
    }
}

fn uci_disabled(uci: &BTreeMap<String, String>, device: &str) -> bool {
    for (k, v) in uci {
        if k.ends_with(".device") && v == device {
            if let Some(section) = k.strip_suffix(".device") {
                if uci
                    .get(&format!("{section}.disabled"))
                    .map(|d| d == "1")
                    .unwrap_or(false)
                {
                    return true;
                }
            }
        }
        if k.starts_with("network.") && !k.contains('.') && v == device {
            let section = k;
            if uci
                .get(&format!("{section}.disabled"))
                .map(|d| d == "1")
                .unwrap_or(false)
            {
                return true;
            }
        }
    }
    false
}

async fn uci_section_for_device(package: &str, device: &str) -> SysResult<Option<String>> {
    let uci = uci_show(package).await?;
    for (k, v) in &uci {
        if let Some(section) = k.strip_suffix(".device") {
            if v == device {
                return Ok(Some(
                    section
                        .trim_start_matches(&format!("{package}."))
                        .to_string(),
                ));
            }
        }
        if k.starts_with(&format!("{package}."))
            && !k[package.len() + 1..].contains('.')
            && v == device
        {
            return Ok(Some(
                k.trim_start_matches(&format!("{package}.")).to_string(),
            ));
        }
    }
    Ok(None)
}

async fn interface_addresses(name: &str) -> SysResult<Vec<String>> {
    let out = run("ip", &["-j", "addr", "show", "dev", name]).await?;
    let json: Value = serde_json::from_str(&out).unwrap_or(Value::Array(vec![]));
    let mut result = Vec::new();
    if let Some(items) = json.as_array() {
        for iface in items {
            if let Some(addrs) = iface.get("addr_info").and_then(|v| v.as_array()) {
                for a in addrs {
                    let local = a.get("local").and_then(|v| v.as_str()).unwrap_or("");
                    let prefix = a.get("prefixlen").and_then(|v| v.as_u64()).unwrap_or(32);
                    if !local.is_empty() {
                        result.push(format!("{local}/{prefix}"));
                    }
                }
            }
        }
    }
    Ok(result)
}

async fn default_wan_ip() -> SysResult<Option<String>> {
    let out = run("ip", &["-j", "route", "show", "default"]).await?;
    let json: Value = serde_json::from_str(&out).unwrap_or(Value::Array(vec![]));
    let dev = json
        .as_array()
        .and_then(|a| a.first())
        .and_then(|r| r.get("dev"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let Some(dev) = dev else { return Ok(None) };
    let addrs = interface_addresses(&dev).await?;
    Ok(addrs
        .into_iter()
        .find(|a| !a.starts_with("fe80") && !a.starts_with("inet6") && !a.contains(':')))
}

// Keep the compiler honest about the intended reload helper.
#[allow(dead_code)]
async fn reload_named(service: &str) -> SysResult<()> {
    reload_service(service).await
}

// `tenant` is not used by the Linux adapter today; kept so the adapter's
// construction stays uniform with other adapters added later.
#[allow(dead_code)]
impl LinuxSystem {
    pub fn tenant(&self) -> &str {
        &self.tenant
    }
}
