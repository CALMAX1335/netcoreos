import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { centralApi, formatMoney } from "../api";
import type { AuditEntry, Dashboard, Invoice } from "../types";
import { formatDate } from "../../api";
import { Badge, Card, Empty, ErrorBox, PageHeader, Table, Td } from "../../components/ui";

function Metric({
  label,
  value,
  hint,
}: {
  label: string;
  value: string | number;
  hint?: string;
}) {
  return (
    <div className="rounded-card border border-line bg-white p-5 shadow-panel">
      <div className="text-xs font-medium uppercase tracking-wide text-muted">{label}</div>
      <div className="mt-1 text-2xl font-semibold tracking-tight text-navy">{value}</div>
      {hint && <div className="mt-1 text-xs text-muted">{hint}</div>}
    </div>
  );
}

export default function Overview() {
  const [dash, setDash] = useState<Dashboard | null>(null);
  const [invoices, setInvoices] = useState<Invoice[]>([]);
  const [entries, setEntries] = useState<AuditEntry[]>([]);
  const [error, setError] = useState<unknown>(null);

  useEffect(() => {
    let live = true;
    Promise.all([
      centralApi.get<Dashboard>("/dashboard"),
      centralApi.get<{ invoices: Invoice[] }>("/invoices?limit=5"),
      centralApi.get<{ entries: AuditEntry[] }>("/audit?limit=6"),
    ])
      .then(([d, i, a]) => {
        if (!live) return;
        setDash(d);
        setInvoices(i.invoices);
        setEntries(a.entries);
        setError(null);
      })
      .catch((err) => {
        if (live) setError(err);
      });
    return () => {
      live = false;
    };
  }, []);

  return (
    <div>
      <PageHeader
        title="Overview"
        subtitle={
          dash
            ? `Platform position at ${formatDate(dash.generated_at)}`
            : "Loading the platform position"
        }
      />
      <ErrorBox error={error} />

      {dash && (
        <div className="mt-4 grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
          <Metric label="Businesses" value={dash.businesses} />
          <Metric
            label="Active subscriptions"
            value={dash.active_subscriptions}
            hint="Licensed ISPs on this platform"
          />
          <Metric
            label="Monthly recurring revenue"
            value={formatMoney(dash.mrr_cents)}
            hint="Normalised from each plan's billing period"
          />
          <Metric
            label="Outstanding invoices"
            value={formatMoney(dash.outstanding_cents)}
            hint="Issued and overdue balances"
          />
          <Metric
            label="Routers online"
            value={`${dash.routers_online} / ${dash.routers_total}`}
            hint="Registered against this platform"
          />
          <Metric label="Open tickets" value={dash.open_tickets} />
        </div>
      )}

      <div className="mt-6 grid gap-6 xl:grid-cols-2">
        <Card
          title="Recent platform invoices"
          actions={
            <Link to="/billing" className="text-sm text-electric hover:underline">
              Billing
            </Link>
          }
        >
          {invoices.length === 0 ? (
            <Empty>No platform invoices issued.</Empty>
          ) : (
            <Table head={["Number", "Business", "Amount", "Status"]}>
              {invoices.map((i) => (
                <tr key={i.id}>
                  <Td mono>{i.number}</Td>
                  <Td>{i.business_name}</Td>
                  <Td mono>{formatMoney(i.amount_cents, i.currency)}</Td>
                  <Td>
                    <Badge value={i.status} />
                  </Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>

        <Card
          title="Recent platform activity"
          actions={
            <Link to="/audit" className="text-sm text-electric hover:underline">
              Audit
            </Link>
          }
        >
          {entries.length === 0 ? (
            <Empty>No audit entries recorded.</Empty>
          ) : (
            <ul className="divide-y divide-line">
              {entries.map((e) => (
                <li key={e.id} className="flex items-start justify-between gap-3 py-2 text-sm">
                  <div className="min-w-0">
                    <div className="font-mono text-xs text-electric">{e.action}</div>
                    <div className="truncate text-muted">
                      {e.actor}
                      {e.detail ? ` · ${e.detail}` : ""}
                    </div>
                  </div>
                  <div className="shrink-0 text-xs text-muted">{formatDate(e.created_at)}</div>
                </li>
              ))}
            </ul>
          )}
        </Card>
      </div>
    </div>
  );
}
