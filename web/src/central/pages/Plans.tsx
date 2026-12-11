import { useCallback, useEffect, useState } from "react";
import { centralApi, formatMoney, kesToCents } from "../api";
import type { Plan } from "../types";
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

interface PlanForm {
  name: string;
  edition: string;
  monthly: string;
  quarterly: string;
  annual: string;
  routers: string;
  admins: string;
  sms: string;
  support: string;
}

const blank: PlanForm = {
  name: "",
  edition: "professional",
  monthly: "",
  quarterly: "",
  annual: "",
  routers: "1",
  admins: "1",
  sms: "0",
  support: "standard",
};

export default function Plans() {
  const [rows, setRows] = useState<Plan[]>([]);
  const [form, setForm] = useState<PlanForm>(blank);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await centralApi.get<{ plans: Plan[] }>("/plans");
      setRows(res.plans);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  function set<K extends keyof PlanForm>(key: K, value: PlanForm[K]) {
    setForm((f) => ({ ...f, [key]: value }));
  }

  async function create() {
    const monthly = kesToCents(form.monthly || "0");
    const quarterly = kesToCents(form.quarterly || "0");
    const annual = kesToCents(form.annual || "0");
    if (monthly === null || quarterly === null || annual === null) {
      setError(new Error("Prices must be non-negative amounts in KES."));
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await centralApi.post<{ id: string }>("/plans", {
        name: form.name,
        edition: form.edition,
        price_monthly_cents: monthly,
        price_quarterly_cents: quarterly,
        price_annual_cents: annual,
        routers_max: Number(form.routers) || 1,
        admins_max: Number(form.admins) || 1,
        sms_included: Number(form.sms) || 0,
        support_level: form.support,
      });
      setNotice(`Plan created: ${form.name} (${res.id}).`);
      setForm(blank);
      setCreating(false);
      await load();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  async function toggle(plan: Plan) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await centralApi.patch(`/plans/${plan.id}`, { active: !plan.active });
      setNotice(`${plan.name} ${plan.active ? "deactivated" : "activated"}.`);
      await load();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div>
      <PageHeader
        title="Plans"
        subtitle="What each ISP can buy. A licence copies the plan's edition and limits."
        actions={
          <Button variant="ghost" onClick={() => setCreating((v) => !v)}>
            {creating ? "Close" : "New plan"}
          </Button>
        }
      />
      <ErrorBox error={error} />
      {notice && (
        <div className="mt-3 rounded-md border border-success/30 bg-success/5 px-3 py-2 text-sm text-success">
          {notice}
        </div>
      )}

      {creating && (
        <Card title="Create a plan" className="mt-4">
          <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
            <Field label="Name">
              <Input value={form.name} onChange={(e) => set("name", e.target.value)} />
            </Field>
            <Field label="Edition" hint="Determines the modules a licence may grant.">
              <Select value={form.edition} onChange={(v) => set("edition", v)}>
                <option value="community">community</option>
                <option value="professional">professional</option>
                <option value="enterprise">enterprise</option>
              </Select>
            </Field>
            <Field label="Support level">
              <Input value={form.support} onChange={(e) => set("support", e.target.value)} />
            </Field>
            <Field label="Monthly price (Ksh)">
              <Input
                inputMode="decimal"
                value={form.monthly}
                onChange={(e) => set("monthly", e.target.value)}
                placeholder="2500"
              />
            </Field>
            <Field label="Quarterly price (Ksh)">
              <Input
                inputMode="decimal"
                value={form.quarterly}
                onChange={(e) => set("quarterly", e.target.value)}
                placeholder="7000"
              />
            </Field>
            <Field label="Annual price (Ksh)">
              <Input
                inputMode="decimal"
                value={form.annual}
                onChange={(e) => set("annual", e.target.value)}
                placeholder="25000"
              />
            </Field>
            <Field label="Routers allowed">
              <Input
                type="number"
                min={1}
                value={form.routers}
                onChange={(e) => set("routers", e.target.value)}
              />
            </Field>
            <Field label="Admins allowed">
              <Input
                type="number"
                min={1}
                value={form.admins}
                onChange={(e) => set("admins", e.target.value)}
              />
            </Field>
            <Field label="SMS included">
              <Input
                type="number"
                min={0}
                value={form.sms}
                onChange={(e) => set("sms", e.target.value)}
              />
            </Field>
          </div>
          <div className="mt-4">
            <Button
              onClick={() => void create()}
              disabled={busy || !form.name.trim() || !form.monthly.trim()}
            >
              {busy ? "Creating…" : "Create plan"}
            </Button>
          </div>
        </Card>
      )}

      <Card title="Defined plans" className="mt-4">
        {rows.length === 0 ? (
          <Empty>No plans defined.</Empty>
        ) : (
          <Table
            head={[
              "Name",
              "Edition",
              "Monthly",
              "Quarterly",
              "Annual",
              "Routers",
              "Admins",
              "SMS",
              "Active",
              "",
            ]}
          >
            {rows.map((p) => (
              <tr key={p.id}>
                <Td>{p.name}</Td>
                <Td>
                  <Badge value={p.edition} />
                </Td>
                <Td mono>{formatMoney(p.price_monthly_cents, p.currency)}</Td>
                <Td mono>{formatMoney(p.price_quarterly_cents, p.currency)}</Td>
                <Td mono>{formatMoney(p.price_annual_cents, p.currency)}</Td>
                <Td mono>{p.routers_max}</Td>
                <Td mono>{p.admins_max}</Td>
                <Td mono>{p.sms_included}</Td>
                <Td>
                  <Badge value={p.active ? "active" : "cancelled"} />
                </Td>
                <Td>
                  <button
                    className="text-xs text-electric hover:underline disabled:opacity-50"
                    disabled={busy}
                    onClick={() => void toggle(p)}
                  >
                    {p.active ? "deactivate" : "activate"}
                  </button>
                </Td>
              </tr>
            ))}
          </Table>
        )}
        <p className="mt-4 text-xs text-muted">
          A licence can only grant features that belong to its plan's edition. Changing a plan
          does not rewrite licences already issued.
        </p>
      </Card>
    </div>
  );
}
