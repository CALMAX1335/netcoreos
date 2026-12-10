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

interface Customer {
  id: string;
  account_number: string;
  full_name: string;
  phone: string;
  email: string | null;
  address: string | null;
  status: string;
  created_at: string;
}

interface SubRow {
  id: string;
  package_id: string;
  package: string;
  price_cents: number;
  state: string;
  period_end: string;
  auto_renew: boolean;
}

interface PackageLite {
  id: string;
  name: string;
  price_cents: number;
  active: boolean;
}

interface InvRow {
  id: string;
  number: string;
  status: string;
  due_date: string;
  total_cents: number;
  paid_cents: number;
  balance_cents: number;
}

interface HotspotUser {
  id: string;
  username: string;
  status: string;
  data_used_mb: number;
  expires_at: string | null;
  package: string;
  down_kbps: number;
  up_kbps: number;
}

interface PppoeUser {
  id: string;
  username: string;
  status: string;
  static_ip: string | null;
  package: string;
  down_kbps: number;
  up_kbps: number;
}

type Tab = "customers" | "hotspot" | "pppoe";

export default function Subscribers() {
  const [tab, setTab] = useState<Tab>("customers");
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);

  return (
    <div>
      <PageHeader
        title="Subscribers"
        subtitle="Customers, hotspot accounts and PPPoE lines on this router."
      />

      <div className="mb-4 flex gap-1 rounded-lg border border-line bg-white p-1">
        {(
          [
            ["customers", "Customers"],
            ["hotspot", "Hotspot"],
            ["pppoe", "PPPoE"],
          ] as const
        ).map(([key, label]) => (
          <button
            key={key}
            onClick={() => setTab(key)}
            className={`flex-1 rounded-md px-3 py-1.5 text-sm transition ${
              tab === key ? "bg-navy text-white" : "text-muted hover:text-ink"
            }`}
          >
            {label}
          </button>
        ))}
      </div>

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

      {tab === "customers" && (
        <Customers error={setError} notice={setNotice} />
      )}
      {tab === "hotspot" && <Hotspot error={setError} />}
      {tab === "pppoe" && <Pppoe error={setError} />}
    </div>
  );
}

function Customers({
  error,
  notice,
}: {
  error: (e: unknown) => void;
  notice: (s: string | null) => void;
}) {
  const [rows, setRows] = useState<Customer[]>([]);
  const [search, setSearch] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await api.get<{ customers: Customer[] }>(
        `/billing/customers?limit=200&search=${encodeURIComponent(search)}`,
      );
      setRows(res.customers);
      error(null);
    } catch (err) {
      error(err);
    }
  }, [search, error]);

  useEffect(() => {
    const t = window.setTimeout(() => void load(), 250);
    return () => window.clearTimeout(t);
  }, [load]);

  return (
    <div className="space-y-4">
      <Card
        title="Customers"
        actions={
          <div className="flex gap-2">
            <Input
              placeholder="Search name, phone, account"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              className="w-64"
            />
            <Button onClick={() => setCreating((v) => !v)}>
              {creating ? "Close" : "New customer"}
            </Button>
          </div>
        }
      >
        {creating && (
          <div className="mb-5 rounded-lg border border-line bg-canvas p-4">
            <NewCustomer
              onCreated={async (account) => {
                setCreating(false);
                notice(`Created ${account}`);
                await load();
              }}
              onError={error}
            />
          </div>
        )}

        {rows.length === 0 ? (
          <Empty>No customers yet. Create one to start billing.</Empty>
        ) : (
          <Table head={["Account", "Name", "Phone", "Status", "Joined", ""]}>
            {rows.map((c) => (
              <tr key={c.id} className="hover:bg-canvas/60">
                <Td mono>{c.account_number}</Td>
                <Td>{c.full_name}</Td>
                <Td mono>{c.phone}</Td>
                <Td>
                  <Badge value={c.status} />
                </Td>
                <Td>{formatDate(c.created_at)}</Td>
                <Td>
                  <button
                    className="text-xs text-electric hover:underline"
                    onClick={() => setSelected(c.id === selected ? null : c.id)}
                  >
                    {c.id === selected ? "hide" : "open"}
                  </button>
                </Td>
              </tr>
            ))}
          </Table>
        )}
      </Card>

      {selected && <CustomerDetail id={selected} error={error} />}
    </div>
  );
}

function NewCustomer({
  onCreated,
  onError,
}: {
  onCreated: (account: string) => Promise<void>;
  onError: (e: unknown) => void;
}) {
  const [form, setForm] = useState({
    full_name: "",
    phone: "",
    email: "",
    address: "",
  });
  const [busy, setBusy] = useState(false);

  async function submit() {
    setBusy(true);
    try {
      const res = await api.post<{ id: string; account_number: string }>(
        "/billing/customers",
        {
          full_name: form.full_name,
          phone: form.phone,
          email: form.email || null,
          address: form.address || null,
        },
      );
      await onCreated(res.account_number);
      setForm({ full_name: "", phone: "", email: "", address: "" });
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
      <Field label="Full name">
        <Input
          value={form.full_name}
          onChange={(e) => setForm({ ...form, full_name: e.target.value })}
        />
      </Field>
      <Field label="Phone">
        <Input
          value={form.phone}
          onChange={(e) => setForm({ ...form, phone: e.target.value })}
          placeholder="+254700000000"
        />
      </Field>
      <Field label="Email (optional)">
        <Input
          value={form.email}
          onChange={(e) => setForm({ ...form, email: e.target.value })}
        />
      </Field>
      <Field label="Address (optional)">
        <Input
          value={form.address}
          onChange={(e) => setForm({ ...form, address: e.target.value })}
        />
      </Field>
      <div className="sm:col-span-2 lg:col-span-4">
        <Button
          onClick={() => void submit()}
          disabled={busy || form.full_name.trim().length < 2 || form.phone.trim().length < 7}
        >
          Create customer
        </Button>
      </div>
    </div>
  );
}

function CustomerDetail({ id, error }: { id: string; error: (e: unknown) => void }) {
  const [data, setData] = useState<{
    customer: Customer & { gps: string | null; installation_date: string | null; notes: string | null };
    subscriptions: SubRow[];
    invoices: InvRow[];
  } | null>(null);
  const [packages, setPackages] = useState<PackageLite[]>([]);
  const [adding, setAdding] = useState(false);
  const [packageId, setPackageId] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const res = await api.get<typeof data>(`/billing/customers/${id}`);
      setData(res);
    } catch (err) {
      error(err);
    }
  }, [id, error]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    api
      .get<{ packages: PackageLite[] }>("/billing/packages")
      .then((r) => setPackages(r.packages.filter((p) => p.active)))
      .catch((err) => error(err));
  }, [error]);

  async function createSubscription() {
    setBusy(true);
    setNotice(null);
    try {
      await api.post("/billing/subscriptions", { customer_id: id, package_id: packageId });
      setAdding(false);
      setPackageId("");
      setNotice("Subscription created. Issue its invoice, record the payment, then activate it.");
      await load();
    } catch (err) {
      error(err);
    } finally {
      setBusy(false);
    }
  }

  async function invoiceSubscription(sub: SubRow) {
    setBusy(true);
    setNotice(null);
    try {
      const res = await api.post<{ number: string }>("/billing/invoices", {
        customer_id: id,
        subscription_id: sub.id,
        due_days: 7,
        lines: [
          {
            description: `${sub.package} subscription`,
            quantity: 1,
            unit_price_cents: sub.price_cents,
          },
        ],
      });
      setNotice(`Invoice ${res.number} issued. Record the payment in Billing, then activate.`);
      await load();
    } catch (err) {
      error(err);
    } finally {
      setBusy(false);
    }
  }

  async function activateSubscription(sub: SubRow) {
    setBusy(true);
    setNotice(null);
    try {
      await api.post(`/billing/subscriptions/${sub.id}/activate`);
      setNotice(`Subscription activated on ${sub.package}.`);
      await load();
    } catch (err) {
      error(err);
    } finally {
      setBusy(false);
    }
  }

  if (!data) return <Card title="Customer">{<Empty>Loading…</Empty>}</Card>;

  const c = data.customer;
  return (
    <div className="space-y-4">
      {notice && (
        <div className="rounded-md border border-success/30 bg-success/5 px-3 py-2 text-sm text-success">
          {notice}
        </div>
      )}

      <div className="grid gap-4 lg:grid-cols-2">
        <Card title={`${c.full_name} · ${c.account_number}`}>
          <dl className="grid grid-cols-2 gap-3 text-sm">
            <div>
              <dt className="text-xs text-muted">Phone</dt>
              <dd className="font-mono">{c.phone}</dd>
            </div>
            <div>
              <dt className="text-xs text-muted">Email</dt>
              <dd>{c.email ?? "—"}</dd>
            </div>
            <div>
              <dt className="text-xs text-muted">Address</dt>
              <dd>{c.address ?? "—"}</dd>
            </div>
            <div>
              <dt className="text-xs text-muted">Status</dt>
              <dd className="mt-0.5">
                <Badge value={c.status} />
              </dd>
            </div>
            <div>
              <dt className="text-xs text-muted">Installed</dt>
              <dd>{c.installation_date ?? "—"}</dd>
            </div>
            <div>
              <dt className="text-xs text-muted">GPS</dt>
              <dd className="font-mono text-xs">{c.gps ?? "—"}</dd>
            </div>
          </dl>
          {c.notes && (
            <p className="mt-4 border-t border-line pt-3 text-sm text-muted">{c.notes}</p>
          )}
        </Card>

        <Card
          title="Subscriptions"
          actions={
            <Button variant="ghost" onClick={() => setAdding((v) => !v)}>
              {adding ? "Close" : "Add subscription"}
            </Button>
          }
        >
          {adding && (
            <div className="mb-4 rounded-lg border border-line bg-canvas p-4">
              {packages.length === 0 ? (
                <p className="text-sm text-muted">
                  No active packages. Create one in Billing first.
                </p>
              ) : (
                <div className="flex flex-wrap items-end gap-3">
                  <div className="min-w-48 flex-1">
                    <Field label="Package">
                      <Select value={packageId} onChange={setPackageId}>
                        <option value="">Select a package</option>
                        {packages.map((p) => (
                          <option key={p.id} value={p.id}>
                            {p.name} · {formatKes(p.price_cents)}
                          </option>
                        ))}
                      </Select>
                    </Field>
                  </div>
                  <Button
                    onClick={() => void createSubscription()}
                    disabled={busy || packageId === ""}
                  >
                    Create subscription
                  </Button>
                </div>
              )}
            </div>
          )}

          {data.subscriptions.length === 0 ? (
            <Empty>No subscription on this account.</Empty>
          ) : (
            <Table head={["Package", "State", "Period ends", "Renews", ""]}>
              {data.subscriptions.map((s) => (
                <tr key={s.id}>
                  <Td>{s.package}</Td>
                  <Td>
                    <Badge value={s.state} />
                  </Td>
                  <Td>{s.period_end}</Td>
                  <Td>{s.auto_renew ? "yes" : "no"}</Td>
                  <Td>
                    {["pending", "expired", "suspended", "grace"].includes(s.state) && (
                      <div className="flex gap-3">
                        <button
                          className="text-xs text-electric hover:underline disabled:opacity-50"
                          disabled={busy}
                          onClick={() => void invoiceSubscription(s)}
                        >
                          Create invoice
                        </button>
                        <button
                          className="text-xs text-electric hover:underline disabled:opacity-50"
                          disabled={busy}
                          onClick={() => void activateSubscription(s)}
                        >
                          Activate
                        </button>
                      </div>
                    )}
                  </Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>

        <Card title="Invoices" className="lg:col-span-2">
          {data.invoices.length === 0 ? (
            <Empty>No invoices issued.</Empty>
          ) : (
            <Table head={["Number", "Status", "Due", "Total", "Paid", "Balance"]}>
              {data.invoices.map((i) => (
                <tr key={i.id}>
                  <Td mono>{i.number}</Td>
                  <Td>
                    <Badge value={i.status} />
                  </Td>
                  <Td>{i.due_date}</Td>
                  <Td mono>{formatKes(i.total_cents)}</Td>
                  <Td mono>{formatKes(i.paid_cents)}</Td>
                  <Td mono>{formatKes(i.balance_cents)}</Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>
      </div>
    </div>
  );
}

function Hotspot({ error }: { error: (e: unknown) => void }) {
  const [rows, setRows] = useState<HotspotUser[]>([]);

  useEffect(() => {
    api
      .get<{ users: HotspotUser[] }>("/hotspot/users")
      .then((r) => setRows(r.users))
      .catch(error);
  }, [error]);

  return (
    <Card title="Hotspot accounts">
      {rows.length === 0 ? (
        <Empty>
          No hotspot accounts. Hotspot and voucher management require a Professional
          licence.
        </Empty>
      ) : (
        <Table head={["Username", "Package", "Status", "Data used", "Expires", "Speed"]}>
          {rows.map((u) => (
            <tr key={u.id}>
              <Td mono>{u.username}</Td>
              <Td>{u.package}</Td>
              <Td>
                <Badge value={u.status} />
              </Td>
              <Td mono>{u.data_used_mb} MB</Td>
              <Td>{formatDate(u.expires_at)}</Td>
              <Td mono>
                {u.down_kbps / 1000} / {u.up_kbps / 1000} Mb/s
              </Td>
            </tr>
          ))}
        </Table>
      )}
    </Card>
  );
}

function Pppoe({ error }: { error: (e: unknown) => void }) {
  const [rows, setRows] = useState<PppoeUser[]>([]);

  useEffect(() => {
    api
      .get<{ users: PppoeUser[] }>("/pppoe/users")
      .then((r) => setRows(r.users))
      .catch(error);
  }, [error]);

  return (
    <Card title="PPPoE lines">
      {rows.length === 0 ? (
        <Empty>
          No PPPoE accounts. PPPoE management requires a Professional licence.
        </Empty>
      ) : (
        <Table head={["Username", "Package", "Status", "Static IP", "Speed"]}>
          {rows.map((u) => (
            <tr key={u.id}>
              <Td mono>{u.username}</Td>
              <Td>{u.package}</Td>
              <Td>
                <Badge value={u.status} />
              </Td>
              <Td mono>{u.static_ip ?? "dynamic"}</Td>
              <Td mono>
                {u.down_kbps / 1000} / {u.up_kbps / 1000} Mb/s
              </Td>
            </tr>
          ))}
        </Table>
      )}
    </Card>
  );
}
