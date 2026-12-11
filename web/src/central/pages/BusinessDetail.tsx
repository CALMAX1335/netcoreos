import { useCallback, useEffect, useState } from "react";
import { Link, useParams } from "react-router-dom";
import { centralApi, kesToCents } from "../api";
import type { BusinessDetail as Detail, Plan } from "../types";
import { formatDate } from "../../api";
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
} from "../../components/ui";

const statuses = ["active", "pending_verification", "suspended", "closed"];

export default function BusinessDetail() {
  const { id } = useParams<{ id: string }>();
  const [data, setData] = useState<Detail | null>(null);
  const [plans, setPlans] = useState<Plan[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const [status, setStatus] = useState("");
  const [planId, setPlanId] = useState("");
  const [period, setPeriod] = useState("monthly");
  const [amount, setAmount] = useState("");
  const [dueDays, setDueDays] = useState("14");
  const [description, setDescription] = useState("");

  const load = useCallback(async () => {
    if (!id) return;
    try {
      const res = await centralApi.get<Detail>(`/businesses/${id}`);
      setData(res);
      setStatus(res.business.status);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, [id]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    centralApi
      .get<{ plans: Plan[] }>("/plans")
      .then((r) => setPlans(r.plans.filter((p) => p.active)))
      .catch((err) => setError(err));
  }, []);

  async function applyStatus() {
    if (!id || !status) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await centralApi.post(`/businesses/${id}/status`, { status });
      setNotice(`Status changed to ${status}.`);
      await load();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  async function issueLicence() {
    if (!id || !planId) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await centralApi.post<{ license: { id: string } }>("/licenses", {
        business_id: id,
        plan_id: planId,
        billing_period: period,
      });
      setNotice(`Licence ${res.license.id} issued.`);
      setPlanId("");
      await load();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  async function createInvoice() {
    if (!id) return;
    const cents = kesToCents(amount);
    if (cents === null || cents <= 0) {
      setError(new Error("Enter a positive amount in KES."));
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await centralApi.post<{ number: string }>("/invoices", {
        business_id: id,
        amount_cents: cents,
        due_days: Number(dueDays) || 14,
        description: description || null,
      });
      setNotice(`Invoice ${res.number} issued.`);
      setAmount("");
      setDescription("");
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  if (!data) {
    return (
      <div>
        <PageHeader title="Business" subtitle={id} />
        <ErrorBox error={error} />
        {!error && <Empty>Loading business…</Empty>}
      </div>
    );
  }

  const b = data.business;
  return (
    <div>
      <PageHeader
        title={b.name}
        subtitle={`${b.business_type} · ${b.country} · registered ${formatDate(b.created_at)}`}
        actions={
          <Link to="/businesses" className="text-sm text-electric hover:underline">
            All businesses
          </Link>
        }
      />
      <ErrorBox error={error} />
      {notice && (
        <div className="mt-3 rounded-md border border-success/30 bg-success/5 px-3 py-2 text-sm text-success">
          {notice}
        </div>
      )}

      <div className="mt-4 grid gap-4 xl:grid-cols-3">
        <Card title="Business">
          <dl className="grid grid-cols-2 gap-3 text-sm">
            <div>
              <dt className="text-xs text-muted">Status</dt>
              <dd className="mt-0.5">
                <Badge value={b.status} />
              </dd>
            </div>
            <div>
              <dt className="text-xs text-muted">Reg. number</dt>
              <dd className="font-mono text-xs">{b.reg_number ?? "—"}</dd>
            </div>
            <div>
              <dt className="text-xs text-muted">Contact</dt>
              <dd>{b.contact_person}</dd>
            </div>
            <div>
              <dt className="text-xs text-muted">Phone</dt>
              <dd className="font-mono text-xs">{b.phone}</dd>
            </div>
            <div className="col-span-2">
              <dt className="text-xs text-muted">Email</dt>
              <dd>{b.email}</dd>
            </div>
            <div className="col-span-2">
              <dt className="text-xs text-muted">Address</dt>
              <dd>{b.address ?? "—"}</dd>
            </div>
          </dl>
          <div className="mt-5 border-t border-line pt-4">
            <Field label="Change status">
              <Select value={status} onChange={setStatus}>
                {statuses.map((s) => (
                  <option key={s} value={s}>
                    {s.replace(/_/g, " ")}
                  </option>
                ))}
              </Select>
            </Field>
            <Button
              variant="ghost"
              className="mt-3"
              disabled={busy || status === b.status}
              onClick={() => void applyStatus()}
            >
              Apply status
            </Button>
          </div>
        </Card>

        <Card title="Licence">
          {data.license ? (
            <dl className="space-y-2 text-sm">
              <div className="flex items-center justify-between">
                <dt className="text-muted">Edition</dt>
                <dd>
                  <Badge value={data.license.edition} />
                </dd>
              </div>
              <div className="flex items-center justify-between">
                <dt className="text-muted">Status</dt>
                <dd>
                  <Badge value={data.license.status} />
                </dd>
              </div>
              <div className="flex items-center justify-between">
                <dt className="text-muted">Licence</dt>
                <dd className="font-mono text-xs">{data.license.id}</dd>
              </div>
              <div className="flex items-center justify-between">
                <dt className="text-muted">Expires</dt>
                <dd>{formatDate(data.license.expires_at)}</dd>
              </div>
            </dl>
          ) : (
            <Empty>No active licence. Issue one below.</Empty>
          )}

          <div className="mt-4 space-y-3 border-t border-line pt-4">
            {plans.length === 0 ? (
              <p className="text-sm text-muted">
                No active plans. Create one in{" "}
                <Link to="/plans" className="text-electric hover:underline">
                  Plans
                </Link>
                .
              </p>
            ) : (
              <>
                <Field label="Plan">
                  <Select value={planId} onChange={setPlanId}>
                    <option value="">Select a plan</option>
                    {plans.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.name} · {p.edition}
                      </option>
                    ))}
                  </Select>
                </Field>
                <Field label="Billing period">
                  <Select value={period} onChange={setPeriod}>
                    <option value="monthly">monthly</option>
                    <option value="quarterly">quarterly</option>
                    <option value="annual">annual</option>
                    <option value="lifetime">lifetime</option>
                  </Select>
                </Field>
                <Button disabled={busy || !planId} onClick={() => void issueLicence()}>
                  {busy ? "Working…" : "Issue licence"}
                </Button>
              </>
            )}
          </div>
        </Card>

        <Card title="Invoice this business">
          <div className="space-y-3">
            <Field label="Amount (Ksh)">
              <Input
                inputMode="decimal"
                value={amount}
                onChange={(e) => setAmount(e.target.value)}
                placeholder="5000"
              />
            </Field>
            <Field label="Due in (days)">
              <Input
                type="number"
                min={0}
                max={365}
                value={dueDays}
                onChange={(e) => setDueDays(e.target.value)}
              />
            </Field>
            <Field label="Description" hint="Optional; stored on the audit entry.">
              <Input
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                placeholder="Annual platform licence"
              />
            </Field>
            <Button disabled={busy || !amount.trim()} onClick={() => void createInvoice()}>
              Issue invoice
            </Button>
          </div>
        </Card>
      </div>

      <div className="mt-4 grid gap-4 xl:grid-cols-2">
        <Card title="Subscriptions">
          {data.subscriptions.length === 0 ? (
            <Empty>No subscription. Issuing a licence creates one.</Empty>
          ) : (
            <Table head={["Plan", "Edition", "Period", "Status", "Period ends"]}>
              {data.subscriptions.map((s) => (
                <tr key={s.id}>
                  <Td>{s.plan_name}</Td>
                  <Td>
                    <Badge value={s.edition} />
                  </Td>
                  <Td>{s.billing_period}</Td>
                  <Td>
                    <Badge value={s.status} />
                  </Td>
                  <Td>{formatDate(s.current_period_end)}</Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>

        <Card title="Registered routers">
          {data.routers.length === 0 ? (
            <Empty>No router has registered yet.</Empty>
          ) : (
            <Table head={["Name", "Installation", "Version", "Status", "Last seen"]}>
              {data.routers.map((r) => (
                <tr key={r.id}>
                  <Td>{r.name}</Td>
                  <Td mono>{r.installation_id}</Td>
                  <Td mono>{r.version ?? "—"}</Td>
                  <Td>
                    <Badge value={r.status} />
                  </Td>
                  <Td>{formatDate(r.last_seen_at)}</Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>
      </div>
    </div>
  );
}
