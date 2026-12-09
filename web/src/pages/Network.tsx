import { useCallback, useEffect, useState } from "react";
import { api, formatBytes } from "../api";
import {
  Badge,
  Button,
  Card,
  Empty,
  ErrorBox,
  Field,
  Input,
  PageHeader,
  Table,
  Td,
} from "../components/ui";

interface Iface {
  name: string;
  kind: string;
  up: boolean;
  enabled: boolean;
  mac: string | null;
  mtu: number;
  speed_mbps: number | null;
  duplex: string | null;
  addresses: string[];
  rx_bytes: number;
  tx_bytes: number;
  rx_packets: number;
  tx_packets: number;
}

interface RouteRow {
  id: string;
  destination: string;
  gateway: string | null;
  device: string | null;
  metric: number | null;
  protocol: string;
}

interface Dns {
  servers: string[];
  domain: string | null;
  local_ttl: number | null;
  cache_size: number | null;
}

interface Peer {
  interface: string;
  public_key: string;
  endpoint: string | null;
  allowed_ips: string;
  latest_handshake: number | null;
  rx_bytes: number;
  tx_bytes: number;
}

export default function Network() {
  const [ifaces, setIfaces] = useState<Iface[]>([]);
  const [routes, setRoutes] = useState<RouteRow[]>([]);
  const [dns, setDns] = useState<Dns | null>(null);
  const [peers, setPeers] = useState<Peer[]>([]);
  const [adapter, setAdapter] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const [i, r, d, p] = await Promise.all([
        api.get<{ interfaces: Iface[]; adapter: string }>("/interfaces"),
        api.get<{ routes: RouteRow[] }>("/routes"),
        api.get<Dns>("/dns"),
        api.get<{ peers: Peer[] }>("/vpn/peers"),
      ]);
      setIfaces(i.interfaces);
      setAdapter(i.adapter);
      setRoutes(r.routes);
      setDns(d);
      setPeers(p.peers);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function toggle(iface: Iface) {
    setNotice(null);
    try {
      await api.patch(`/interfaces/${encodeURIComponent(iface.name)}`, {
        enabled: !iface.enabled,
      });
      setNotice(`${iface.name} ${iface.enabled ? "disabled" : "enabled"}`);
      await load();
    } catch (err) {
      setError(err);
    }
  }

  return (
    <div>
      <PageHeader
        title="Network"
        subtitle={
          adapter === "mock"
            ? "Mock adapter: reads and writes are simulated. No kernel state is changed on this host."
            : "Live kernel state through UCI and iproute2."
        }
        actions={
          <Button variant="ghost" onClick={() => void load()}>
            Refresh
          </Button>
        }
      />

      {error !== null && (
        <div className="mb-4">
          <ErrorBox error={error} />
        </div>
      )}
      {notice && (
        <div className="mb-4 rounded-md border border-success/30 bg-success/5 px-3 py-2 text-sm text-success">
          {notice}
        </div>
      )}

      <div className="space-y-4">
        <Card title="Interfaces">
          {ifaces.length === 0 ? (
            <Empty>No interfaces reported by the adapter.</Empty>
          ) : (
            <Table head={["Interface", "Kind", "State", "Addresses", "MTU", "Speed", "Traffic", ""]}>
              {ifaces.map((i) => (
                <tr key={i.name}>
                  <Td mono>{i.name}</Td>
                  <Td>{i.kind}</Td>
                  <Td>
                    <div className="flex items-center gap-1.5">
                      <Badge value={i.up ? "up" : "down"} />
                      {!i.enabled && <span className="text-xs text-muted">disabled</span>}
                    </div>
                  </Td>
                  <Td mono>{i.addresses.join(", ") || "—"}</Td>
                  <Td mono>{i.mtu}</Td>
                  <Td mono>{i.speed_mbps ? `${i.speed_mbps} Mb/s` : "—"}</Td>
                  <Td mono className="whitespace-nowrap">
                    ↓ {formatBytes(i.rx_bytes)} · ↑ {formatBytes(i.tx_bytes)}
                  </Td>
                  <Td>
                    <Button
                      variant={i.enabled ? "ghost" : "primary"}
                      onClick={() => void toggle(i)}
                    >
                      {i.enabled ? "Disable" : "Enable"}
                    </Button>
                  </Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>

        <div className="grid gap-4 lg:grid-cols-2">
          <Card title="Static routes">
            <RouteForm onDone={load} onError={setError} />
            <div className="mt-4">
              {routes.length === 0 ? (
                <Empty>No routes beyond the connected subnets.</Empty>
              ) : (
                <Table head={["Destination", "Gateway", "Device", "Metric", "Proto", ""]}>
                  {routes.map((r) => (
                    <tr key={r.id}>
                      <Td mono>{r.destination}</Td>
                      <Td mono>{r.gateway ?? "—"}</Td>
                      <Td mono>{r.device ?? "—"}</Td>
                      <Td mono>{r.metric ?? "—"}</Td>
                      <Td>{r.protocol}</Td>
                      <Td>
                        <button
                          className="text-xs text-danger hover:underline"
                          onClick={async () => {
                            try {
                              await api.del(`/routes/${encodeURIComponent(r.id)}`);
                              await load();
                            } catch (err) {
                              setError(err);
                            }
                          }}
                        >
                          remove
                        </button>
                      </Td>
                    </tr>
                  ))}
                </Table>
              )}
            </div>
          </Card>

          <Card title="DNS">
            {dns ? (
              <DnsForm dns={dns} onDone={load} onError={setError} />
            ) : (
              <Empty>DNS configuration not available.</Empty>
            )}
          </Card>
        </div>

        <Card title="WireGuard peers">
          {peers.length === 0 ? (
            <Empty>No peers configured.</Empty>
          ) : (
            <Table head={["Interface", "Public key", "Endpoint", "Allowed IPs", "Handshake", "Traffic"]}>
              {peers.map((p) => (
                <tr key={`${p.interface}:${p.public_key}`}>
                  <Td mono>{p.interface}</Td>
                  <Td mono className="max-w-[16rem] truncate" >
                    {p.public_key}
                  </Td>
                  <Td mono>{p.endpoint ?? "—"}</Td>
                  <Td mono>{p.allowed_ips}</Td>
                  <Td>
                    {p.latest_handshake
                      ? new Date(p.latest_handshake * 1000).toLocaleString()
                      : "never"}
                  </Td>
                  <Td mono>
                    ↓ {formatBytes(p.rx_bytes)} · ↑ {formatBytes(p.tx_bytes)}
                  </Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>
      </div>
    </div>
  );
}

function RouteForm({
  onDone,
  onError,
}: {
  onDone: () => Promise<void>;
  onError: (e: unknown) => void;
}) {
  const [destination, setDestination] = useState("");
  const [gateway, setGateway] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit() {
    setBusy(true);
    onError(null);
    try {
      await api.post("/routes", {
        destination,
        gateway: gateway || null,
      });
      setDestination("");
      setGateway("");
      await onDone();
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="grid gap-3 sm:grid-cols-[1fr_1fr_auto] sm:items-end">
      <Field label="Destination">
        <Input
          placeholder="10.20.0.0/24"
          value={destination}
          onChange={(e) => setDestination(e.target.value)}
        />
      </Field>
      <Field label="Gateway">
        <Input
          placeholder="10.0.0.1"
          value={gateway}
          onChange={(e) => setGateway(e.target.value)}
        />
      </Field>
      <Button
        onClick={() => void submit()}
        disabled={busy || destination.trim() === ""}
      >
        Add route
      </Button>
    </div>
  );
}

function DnsForm({
  dns,
  onDone,
  onError,
}: {
  dns: Dns;
  onDone: () => Promise<void>;
  onError: (e: unknown) => void;
}) {
  const [servers, setServers] = useState(dns.servers.join(", "));
  const [domain, setDomain] = useState(dns.domain ?? "");
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);

  async function submit() {
    setBusy(true);
    onError(null);
    try {
      await api.put("/dns", {
        servers: servers
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean),
        domain: domain.trim() || null,
      });
      setSaved(true);
      window.setTimeout(() => setSaved(false), 2500);
      await onDone();
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="space-y-3">
      <Field label="Upstream servers" hint="Comma separated, up to four.">
        <Input value={servers} onChange={(e) => setServers(e.target.value)} />
      </Field>
      <Field label="Local domain">
        <Input value={domain} onChange={(e) => setDomain(e.target.value)} placeholder="netcore.lan" />
      </Field>
      <div className="flex items-center gap-3">
        <Button onClick={() => void submit()} disabled={busy}>
          Apply DNS
        </Button>
        {saved && <span className="text-xs text-success">saved</span>}
      </div>
    </div>
  );
}
