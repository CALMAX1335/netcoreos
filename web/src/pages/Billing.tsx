import { useCallback, useEffect, useState } from "react";
import { api, formatDate, formatKes } from "../api";
import {
  Badge,
  Button,
  Card,
  Empty,
  ErrorBox,
  Field,
  Input,
  PageHeader,
  Select,
  Table,
  Td,
} from "../components/ui";

interface Summary {
  collections: { today_cents: number; month_cents: number; year_cents: number };
  expenses: { month_cents: number };
  profit_month_cents: number;
  outstanding_cents: number;
  customers: number;
  active_subscriptions: number;
  generated_at: string;
}

interface Invoice {
  id: string;
  number: string;
  customer: string;
  status: string;
  issue_date: string;
  due_date: string;
  total_cents: number;
  paid_cents: number;
  balance_cents: number;
}

interface Payment {
  id: string;
  receipt: string;
  customer: string;
  invoice: string;
  amount_cents: number;
  method: string;
  gateway: string | null;
  reference: string | null;
  paid_at: string;
  status: string;
}

interface Package {
  id: string;
  name: string;
  kind: string;
  price_cents: number;
  currency: string;
  period_days: number;
  data_cap_mb: number | null;
  down_kbps: number;
  up_kbps: number;
  grace_days: number;
  active: boolean;
}

interface CustomerLite {
  id: string;
  account_number: string;
  full_name: string;
}

export default function Billing() {
  const [summary, setSummary] = useState<Summary | null>(null);
  const [invoices, setInvoices] = useState<Invoice[]>([]);
  const [payments, setPayments] = useState<Payment[]>([]);
  const [packages, setPackages] = useState<Package[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [paying, setPaying] = useState<Invoice | null>(null);
  const [invoicing, setInvoicing] = useState(false);
  const [packaging, setPackaging] = useState(false);

  const load = useCallback(async () => {
    try {
      const [s, i, p, k] = await Promise.all([
        api.get<Summary>("/billing/reports/summary"),
        api.get<{ invoices: Invoice[] }>("/billing/invoices?limit=100"),
        api.get<{ payments: Payment[] }>("/billing/payments?limit=50"),
        api.get<{ packages: Package[] }>("/billing/packages"),
      ]);
      setSummary(s);
      setInvoices(i.invoices);
      setPayments(p.payments);
      setPackages(k.packages);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function runRenewals() {
    setNotice(null);
    try {
      const res = await api.post<{
        moved_to_grace: number;
        suspended: number;
        policy: string;
      }>("/billing/renewals/run");
      setNotice(
        `Renewal pass: ${res.moved_to_grace} moved to grace, ${res.suspended} suspended. ${res.policy}`,
      );
      await load();
    } catch (err) {
      setError(err);
    }
  }

  return (
    <div>
      <PageHeader
        title="Billing"
        subtitle="Invoices, verified payments and collections for this router."
        actions={
          <div className="flex gap-2">
            <Button variant="ghost" onClick={() => void runRenewals()}>
              Run renewals
            </Button>
            <Button
              variant="ghost"
              onClick={() => {
                setPackaging((v) => !v);
                setInvoicing(false);
              }}
            >
              {packaging ? "Close package form" : "Add package"}
            </Button>
            <Button
              onClick={() => {
                setInvoicing((v) => !v);
                setPackaging(false);
              }}
            >
              {invoicing ? "Close" : "New invoice"}
            </Button>
          </div>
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

      <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
        <Metric label="Today" value={formatKes(summary?.collections.today_cents ?? 0)} />
        <Metric label="This month" value={formatKes(summary?.collections.month_cents ?? 0)} />
        <Metric label="Outstanding" value={formatKes(summary?.outstanding_cents ?? 0)} />
        <Metric
          label="Profit this month"
          value={formatKes(summary?.profit_month_cents ?? 0)}
          hint={`expenses ${formatKes(summary?.expenses.month_cents ?? 0)}`}
        />
      </div>

      {invoicing && (
        <div className="mt-4">
          <Card title="Issue an invoice">
            <NewInvoice
              onDone={async (number) => {
                setInvoicing(false);
                setNotice(`Invoice ${number} issued`);
                await load();
              }}
              onError={setError}
            />
          </Card>
        </div>
      )}

      {packaging && (
        <div className="mt-4">
          <Card title="Add a package">
            <NewPackage
              onDone={async (name) => {
                setPackaging(false);
                setNotice(`Package ${name} created`);
                await load();
              }}
              onError={setError}
            />
          </Card>
        </div>
      )}

      {paying && (
        <div className="mt-4">
          <Card title={`Record payment · ${paying.number}`}>
            <RecordPayment
              invoice={paying}
              onDone={async (receipt, balance) => {
                setPaying(null);
                setNotice(
                  `Payment ${receipt} recorded. Remaining balance ${formatKes(balance)}.`,
                );
                await load();
              }}
              onError={setError}
            />
          </Card>
        </div>
      )}

      <div className="mt-4 space-y-4">
        <Card title="Invoices">
          {invoices.length === 0 ? (
            <Empty>No invoices yet.</Empty>
          ) : (
            <Table head={["Number", "Customer", "Status", "Due", "Total", "Balance", ""]}>
              {invoices.map((i) => (
                <tr key={i.id}>
                  <Td mono>{i.number}</Td>
                  <Td>{i.customer}</Td>
                  <Td>
                    <Badge value={i.status} />
                  </Td>
                  <Td>{i.due_date}</Td>
                  <Td mono>{formatKes(i.total_cents)}</Td>
                  <Td mono>{formatKes(i.balance_cents)}</Td>
                  <Td>
                    {i.balance_cents > 0 &&
                      ["issued", "partially_paid", "overdue"].includes(i.status) && (
                        <button
                          className="text-xs text-electric hover:underline"
                          onClick={() => setPaying(i)}
                        >
                          record payment
                        </button>
                      )}
                  </Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>

        <div className="grid gap-4 lg:grid-cols-2">
          <Card title="Recent payments">
            {payments.length === 0 ? (
              <Empty>No payments recorded.</Empty>
            ) : (
              <Table head={["Receipt", "Customer", "Method", "Amount", "When"]}>
                {payments.map((p) => (
                  <tr key={p.id}>
                    <Td mono>{p.receipt}</Td>
                    <Td>{p.customer}</Td>
                    <Td>{p.method.replace(/_/g, " ")}</Td>
                    <Td mono>{formatKes(p.amount_cents)}</Td>
                    <Td>{formatDate(p.paid_at)}</Td>
                  </tr>
                ))}
              </Table>
            )}
          </Card>

          <Card title="Packages">
            {packages.length === 0 ? (
              <Empty>No packages configured. Create one to sell service.</Empty>
            ) : (
              <Table head={["Name", "Kind", "Price", "Period", "Speed"]}>
                {packages.map((p) => (
                  <tr key={p.id}>
                    <Td>
                      {p.name} {!p.active && <span className="text-xs text-muted">(inactive)</span>}
                    </Td>
                    <Td>{p.kind}</Td>
                    <Td mono>{formatKes(p.price_cents)}</Td>
                    <Td>{p.period_days} days</Td>
                    <Td mono>
                      {p.down_kbps / 1000} / {p.up_kbps / 1000}
                    </Td>
                  </tr>
                ))}
              </Table>
            )}
          </Card>
        </div>
      </div>
    </div>
  );
}

function Metric({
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

function NewInvoice({
  onDone,
  onError,
}: {
  onDone: (number: string) => Promise<void>;
  onError: (e: unknown) => void;
}) {
  const [customers, setCustomers] = useState<CustomerLite[]>([]);
  const [customerId, setCustomerId] = useState("");
  const [description, setDescription] = useState("");
  const [quantity, setQuantity] = useState("1");
  const [unitCents, setUnitCents] = useState("");
  const [dueDays, setDueDays] = useState("7");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    api
      .get<{ customers: CustomerLite[] }>("/billing/customers?limit=200")
      .then((r) => setCustomers(r.customers))
      .catch(onError);
  }, [onError]);

  async function submit() {
    setBusy(true);
    try {
      const res = await api.post<{ number: string }>("/billing/invoices", {
        customer_id: customerId,
        due_days: Number(dueDays),
        lines: [
          {
            description,
            quantity: Number(quantity),
            unit_price_cents: Math.round(Number(unitCents)),
          },
        ],
      });
      await onDone(res.number);
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-6">
      <div className="lg:col-span-2">
        <Field label="Customer">
          <Select value={customerId} onChange={setCustomerId}>
            <option value="">Select a customer</option>
            {customers.map((c) => (
              <option key={c.id} value={c.id}>
                {c.account_number} · {c.full_name}
              </option>
            ))}
          </Select>
        </Field>
      </div>
      <div className="lg:col-span-2">
        <Field label="Description">
          <Input
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            placeholder="Home 10M — January 2027"
          />
        </Field>
      </div>
      <Field label="Quantity">
        <Input
          type="number"
          min={1}
          value={quantity}
          onChange={(e) => setQuantity(e.target.value)}
        />
      </Field>
      <Field label="Unit price (cents)">
        <Input
          type="number"
          min={1}
          value={unitCents}
          onChange={(e) => setUnitCents(e.target.value)}
          placeholder="250000"
        />
      </Field>
      <Field label="Due in days">
        <Input
          type="number"
          min={0}
          value={dueDays}
          onChange={(e) => setDueDays(e.target.value)}
        />
      </Field>
      <div className="flex items-end lg:col-span-2">
        <Button
          onClick={() => void submit()}
          disabled={
            busy ||
            !customerId ||
            description.trim() === "" ||
            Number(quantity) < 1 ||
            Number(unitCents) <= 0
          }
        >
          Issue invoice
        </Button>
      </div>
    </div>
  );
}

function NewPackage({
  onDone,
  onError,
}: {
  onDone: (name: string) => Promise<void>;
  onError: (e: unknown) => void;
}) {
  const [name, setName] = useState("");
  const [kind, setKind] = useState("pppoe");
  const [priceCents, setPriceCents] = useState("");
  const [periodDays, setPeriodDays] = useState("30");
  const [dataCap, setDataCap] = useState("");
  const [downKbps, setDownKbps] = useState("10000");
  const [upKbps, setUpKbps] = useState("5000");
  const [graceDays, setGraceDays] = useState("3");
  const [busy, setBusy] = useState(false);

  async function submit() {
    setBusy(true);
    try {
      const res = await api.post<{ id: string; name: string }>("/billing/packages", {
        name: name.trim(),
        kind,
        price_cents: Math.round(Number(priceCents)),
        period_days: Number(periodDays),
        data_cap_mb: dataCap.trim() === "" ? null : Number(dataCap),
        down_kbps: Number(downKbps),
        up_kbps: Number(upKbps),
        grace_days: Number(graceDays),
      });
      await onDone(res.name);
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-6">
      <div className="lg:col-span-2">
        <Field label="Name">
          <Input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="Home 10M"
          />
        </Field>
      </div>
      <Field label="Kind">
        <Select value={kind} onChange={setKind}>
          <option value="pppoe">PPPoE</option>
          <option value="hotspot">Hotspot</option>
          <option value="static">Static</option>
        </Select>
      </Field>
      <Field label="Price (cents)">
        <Input
          type="number"
          min={1}
          value={priceCents}
          onChange={(e) => setPriceCents(e.target.value)}
          placeholder="250000"
        />
      </Field>
      <Field label="Period (days)">
        <Input
          type="number"
          min={1}
          value={periodDays}
          onChange={(e) => setPeriodDays(e.target.value)}
        />
      </Field>
      <Field label="Data cap (MB)">
        <Input
          type="number"
          min={1}
          value={dataCap}
          onChange={(e) => setDataCap(e.target.value)}
          placeholder="Unlimited"
        />
      </Field>
      <Field label="Down (kbps)">
        <Input
          type="number"
          min={1}
          value={downKbps}
          onChange={(e) => setDownKbps(e.target.value)}
        />
      </Field>
      <Field label="Up (kbps)">
        <Input
          type="number"
          min={1}
          value={upKbps}
          onChange={(e) => setUpKbps(e.target.value)}
        />
      </Field>
      <Field label="Grace (days)">
        <Input
          type="number"
          min={0}
          value={graceDays}
          onChange={(e) => setGraceDays(e.target.value)}
        />
      </Field>
      <div className="flex items-end lg:col-span-2">
        <Button
          onClick={() => void submit()}
          disabled={
            busy ||
            name.trim() === "" ||
            Number(priceCents) <= 0 ||
            Number(periodDays) < 1 ||
            Number(downKbps) < 1 ||
            Number(upKbps) < 1 ||
            Number(graceDays) < 0
          }
        >
          Create package
        </Button>
      </div>
    </div>
  );
}

function RecordPayment({
  invoice,
  onDone,
  onError,
}: {
  invoice: Invoice;
  onDone: (receipt: string, balance: number) => Promise<void>;
  onError: (e: unknown) => void;
}) {
  const [amount, setAmount] = useState(String(invoice.balance_cents));
  const [method, setMethod] = useState("cash");
  const [reference, setReference] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [idempotency] = useState(() =>
    typeof crypto.randomUUID === "function"
      ? crypto.randomUUID()
      : `web-${Date.now()}-${Math.random().toString(16).slice(2)}`,
  );

  async function submit() {
    setBusy(true);
    try {
      const res = await api.post<{
        receipt_number: string;
        balance_cents: number;
      }>(`/billing/invoices/${invoice.id}/payments`, {
        amount_cents: Math.round(Number(amount)),
        method,
        reference: reference.trim() || null,
        idempotency_key: idempotency,
        note: note.trim() || null,
      });
      await onDone(res.receipt_number, res.balance_cents);
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="space-y-4">
      <p className="text-sm text-muted">
        Invoice {invoice.number} · {invoice.customer} · balance{" "}
        <span className="font-medium text-ink">{formatKes(invoice.balance_cents)}</span>
      </p>
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <Field label="Amount (cents)">
          <Input
            type="number"
            min={1}
            max={invoice.balance_cents}
            value={amount}
            onChange={(e) => setAmount(e.target.value)}
          />
        </Field>
        <Field label="Method" hint="Electronic payments must be verified by the gateway.">
          <Select value={method} onChange={setMethod}>
            <option value="cash">Cash</option>
            <option value="bank_transfer">Bank transfer</option>
            <option value="mpesa_manual">M-Pesa (manual confirmation)</option>
          </Select>
        </Field>
        <Field label="Reference">
          <Input
            value={reference}
            onChange={(e) => setReference(e.target.value)}
            placeholder="Txn code or slip number"
          />
        </Field>
        <Field label="Note">
          <Input value={note} onChange={(e) => setNote(e.target.value)} />
        </Field>
      </div>
      <div className="flex gap-2">
        <Button onClick={() => void submit()} disabled={busy || Number(amount) <= 0}>
          Record payment
        </Button>
        <p className="self-center text-xs text-muted">
          Idempotency key {idempotency.slice(0, 8)}… prevents a double credit on retry.
        </p>
      </div>
    </div>
  );
}
