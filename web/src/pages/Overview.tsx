import { useEffect, useState } from "react";
import { api, eventsUrl, formatBytes, formatKes } from "../api";
import { Badge, Card, Empty, ErrorBox, PageHeader, Table, Td } from "../components/ui";

interface Status {
  system: {
    hostname: string;
    model: string;
    kernel: string;
    uptime_secs: number;
    load_1m: number;
    load_5m: number;
    load_15m: number;
    mem_total_kb: number;
    mem_available_kb: number;
    storage_total_kb: number;
    storage_free_kb: number;
    wan_ip: string | null;
    system: string;
  };
  adapter: string;
  version: string;
  api_uptime_secs: number;
  edition: string;
  license: {
    valid: boolean;
    in_grace: boolean;
    verified: boolean;
    id: string | null;
    expires_at: string | null;
  };
  counts: {
    customers: number;
    active_subscriptions: number;
    hotspot_sessions: number;
    pppoe_sessions: number;
  };
  revenue_today_cents: number;
  outstanding_cents: number;
}

interface Telemetry {
  type: string;
  at: string;
  adapter: string;
  traffic: Array<{
    interface: string;
    up: boolean;
    rx_bytes: number;
    tx_bytes: number;
  }>;
  sessions: { hotspot: number; pppoe: number };
  alerts: { overdue_invoices: number };
}

function uptime(secs: number): string {
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m`;
}

function Stat({
  label,
  value,
  hint,
}: {
  label: string;
  value: string;
  hint?: string;
}) {
  return (
    <div className="rounded-card border border-line bg-white p-5 shadow-panel">
      <div className="text-xs font-medium uppercase tracking-wide text-muted">{label}</div>
      <div className="mt-2 text-2xl font-semibold text-navy">{value}</div>
      {hint && <div className="mt-1 text-xs text-muted">{hint}</div>}
    </div>
  );
}

export default function Overview() {
  const [status, setStatus] = useState<Status | null>(null);
  const [telemetry, setTelemetry] = useState<Telemetry | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [live, setLive] = useState(false);

  useEffect(() => {
    let cancelled = false;
    const load = async () => {
      try {
        const s = await api.get<Status>("/system/status");
        if (!cancelled) {
          setStatus(s);
          setError(null);
        }
      } catch (err) {
        if (!cancelled) setError(err);
      }
    };
    void load();
    const timer = window.setInterval(load, 15000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    const url = eventsUrl();
    if (!url) return;
    let closed = false;
    let socket: WebSocket | null = null;
    let retry: number | undefined;

    const connect = () => {
      socket = new WebSocket(url);
      socket.onopen = () => setLive(true);
      socket.onmessage = (event) => {
        try {
          const payload = JSON.parse(event.data) as Telemetry;
          setTelemetry(payload);
        } catch {
          // Ignore a frame that is not JSON; the next one may be.
        }
      };
      socket.onclose = () => {
        setLive(false);
        if (!closed) retry = window.setTimeout(connect, 5000);
      };
    };
    connect();

    return () => {
      closed = true;
      if (retry) window.clearTimeout(retry);
      socket?.close();
    };
  }, []);

  if (!status) {
    return (
      <div>
        <PageHeader title="Overview" />
        {error ? <ErrorBox error={error} /> : <Empty>Reading router state…</Empty>}
      </div>
    );
  }

  const s = status.system;
  const memUsed = s.mem_total_kb - s.mem_available_kb;
  const memPct = s.mem_total_kb ? Math.round((memUsed / s.mem_total_kb) * 100) : 0;
  const storageUsed = s.storage_total_kb - s.storage_free_kb;
  const storagePct = s.storage_total_kb
    ? Math.round((storageUsed / s.storage_total_kb) * 100)
    : 0;

  return (
    <div>
      <PageHeader
        title="Overview"
        subtitle={`${s.hostname} · ${s.model} · kernel ${s.kernel}`}
        actions={
          <div className="flex items-center gap-2 text-xs text-muted">
            <span
              className={`h-2 w-2 rounded-full ${live ? "bg-cyan" : "bg-line"}`}
            />
            {live ? "live feed" : "feed offline"}
          </div>
        }
      />

      {error !== null && (
        <div className="mb-4">
          <ErrorBox error={error} />
        </div>
      )}

      <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
        <Stat
          label="WAN address"
          value={s.wan_ip ?? "not connected"}
          hint={s.wan_ip ? "upstream lease" : "no lease reported"}
        />
        <Stat
          label="Uptime"
          value={uptime(s.uptime_secs)}
          hint={`load ${s.load_1m.toFixed(2)} · ${s.load_5m.toFixed(2)} · ${s.load_15m.toFixed(2)}`}
        />
        <Stat label="Customers" value={String(status.counts.customers)} hint={`${status.counts.active_subscriptions} active subscriptions`} />
        <Stat
          label="Collected today"
          value={formatKes(status.revenue_today_cents)}
          hint={`${formatKes(status.outstanding_cents)} outstanding`}
        />
      </div>

      <div className="mt-4 grid gap-4 lg:grid-cols-3">
        <Card title="Resource use" className="lg:col-span-1">
          <div className="space-y-5">
            <div>
              <div className="mb-1 flex justify-between text-sm">
                <span className="text-muted">Memory</span>
                <span className="font-medium">
                  {formatBytes(memUsed * 1024)} / {formatBytes(s.mem_total_kb * 1024)}
                </span>
              </div>
              <div className="h-2 overflow-hidden rounded-full bg-canvas">
                <div
                  className={`h-full rounded-full ${memPct > 85 ? "bg-danger" : "bg-electric"}`}
                  style={{ width: `${memPct}%` }}
                />
              </div>
            </div>
            <div>
              <div className="mb-1 flex justify-between text-sm">
                <span className="text-muted">Storage</span>
                <span className="font-medium">
                  {formatBytes(storageUsed * 1024)} / {formatBytes(s.storage_total_kb * 1024)}
                </span>
              </div>
              <div className="h-2 overflow-hidden rounded-full bg-canvas">
                <div
                  className={`h-full rounded-full ${storagePct > 85 ? "bg-danger" : "bg-cyan"}`}
                  style={{ width: `${storagePct}%` }}
                />
              </div>
            </div>
            <dl className="grid grid-cols-2 gap-3 border-t border-line pt-4 text-sm">
              <div>
                <dt className="text-xs text-muted">Hotspot sessions</dt>
                <dd className="font-medium">{status.counts.hotspot_sessions}</dd>
              </div>
              <div>
                <dt className="text-xs text-muted">PPPoE sessions</dt>
                <dd className="font-medium">{status.counts.pppoe_sessions}</dd>
              </div>
              <div>
                <dt className="text-xs text-muted">Edition</dt>
                <dd className="mt-0.5">
                  <Badge value={status.edition} />
                </dd>
              </div>
              <div>
                <dt className="text-xs text-muted">Licence</dt>
                <dd className="mt-0.5">
                  <Badge
                    value={
                      status.edition === "community"
                        ? "active"
                        : status.license.valid
                          ? "active"
                          : "expired"
                    }
                  />
                </dd>
              </div>
            </dl>
          </div>
        </Card>

        <Card
          title="Interfaces"
          className="lg:col-span-2"
          actions={
            telemetry ? (
              <span className="text-xs text-muted">
                sampled {new Date(telemetry.at).toLocaleTimeString()}
              </span>
            ) : undefined
          }
        >
          {(telemetry?.traffic.length ?? 0) === 0 ? (
            <Empty>Waiting for the first telemetry frame from the agent.</Empty>
          ) : (
            <Table head={["Interface", "State", "Received", "Sent"]}>
              {telemetry!.traffic.map((t) => (
                <tr key={t.interface}>
                  <Td mono>{t.interface}</Td>
                  <Td>
                    <Badge value={t.up ? "up" : "down"} />
                  </Td>
                  <Td mono>{formatBytes(t.rx_bytes)}</Td>
                  <Td mono>{formatBytes(t.tx_bytes)}</Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>
      </div>
    </div>
  );
}
