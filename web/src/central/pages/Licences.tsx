import { useCallback, useEffect, useState } from "react";
import { centralApi, downloadJson } from "../api";
import type { BusinessRow, LicenseRow, Plan, SignedLicense } from "../types";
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

export default function Licences() {
  const [rows, setRows] = useState<LicenseRow[]>([]);
  const [businesses, setBusinesses] = useState<BusinessRow[]>([]);
  const [plans, setPlans] = useState<Plan[]>([]);
  const [status, setStatus] = useState("");
  const [businessId, setBusinessId] = useState("");
  const [planId, setPlanId] = useState("");
  const [period, setPeriod] = useState("monthly");
  const [expiresInDays, setExpiresInDays] = useState("");
  const [selected, setSelected] = useState<SignedLicense["license"] | null>(null);
  const [publicKey, setPublicKey] = useState<string | null>(null);
  const [keyError, setKeyError] = useState<unknown>(null);
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const query = status ? `?status=${status}` : "";
      const res = await centralApi.get<{ licenses: LicenseRow[] }>(`/licenses${query}`);
      setRows(res.licenses);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, [status]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    Promise.all([
      centralApi.get<{ businesses: BusinessRow[] }>("/businesses?limit=200"),
      centralApi.get<{ plans: Plan[] }>("/plans"),
    ])
      .then(([b, p]) => {
        setBusinesses(b.businesses);
        setPlans(p.plans.filter((plan) => plan.active));
      })
      .catch((err) => setError(err));
    centralApi
      .get<{ algorithm: string; public_key: string }>("/license-public-key")
      .then((k) => setPublicKey(k.public_key))
      .catch((err) => setKeyError(err));
  }, []);

  async function issue() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const body: Record<string, unknown> = {
        business_id: businessId,
        plan_id: planId,
        billing_period: period,
      };
      if (expiresInDays.trim()) body.expires_in_days = Number(expiresInDays);
      const res = await centralApi.post<{ license: SignedLicense["license"] }>(
        "/licenses",
        body,
      );
      setNotice(
        `Licence ${res.license.id} issued for ${res.license.claims.edition}. Download it and set NETCORE_LICENSE_FILE on the router.`,
      );
      setSelected(res.license);
      await load();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  async function open(id: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await centralApi.get<SignedLicense>(`/licenses/${id}`);
      setSelected(res.license);
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  async function revoke(row: LicenseRow) {
    if (
      !window.confirm(
        `Revoke ${row.id}? This marks it revoked on Central. A router that already holds the signed file keeps working until it is replaced, because verification is offline.`,
      )
    ) {
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await centralApi.post(`/licenses/${row.id}/revoke`);
      setNotice(`Licence ${row.id} revoked.`);
      if (selected?.id === row.id) setSelected(null);
      await load();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  async function copyKey() {
    if (!publicKey) return;
    try {
      await navigator.clipboard.writeText(publicKey);
      setNotice("Public key copied. Set NETCORE_LICENSE_PUBKEY on each router.");
    } catch {
      setNotice("Clipboard unavailable. Select the key text and copy it manually.");
    }
  }

  return (
    <div>
      <PageHeader
        title="Licences"
        subtitle="Signed offline grants for paid modules. Community needs no licence."
      />
      <ErrorBox error={error} />
      {notice && (
        <div className="mt-3 rounded-md border border-success/30 bg-success/5 px-3 py-2 text-sm text-success">
          {notice}
        </div>
      )}

      <div className="mt-4 grid gap-4 xl:grid-cols-3">
        <Card title="Issue a licence" className="xl:col-span-2">
          <div className="grid gap-4 sm:grid-cols-2">
            <Field label="Business">
              <Select value={businessId} onChange={setBusinessId}>
                <option value="">Select a business</option>
                {businesses.map((b) => (
                  <option key={b.id} value={b.id}>
                    {b.name} · {b.status}
                  </option>
                ))}
              </Select>
            </Field>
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
                <option value="monthly">monthly · 31 days</option>
                <option value="quarterly">quarterly · 92 days</option>
                <option value="annual">annual · 366 days</option>
                <option value="lifetime">lifetime · no expiry</option>
              </Select>
            </Field>
            <Field label="Expires in days" hint="Optional. Overrides the period-derived expiry.">
              <Input
                type="number"
                min={1}
                max={3650}
                value={expiresInDays}
                onChange={(e) => setExpiresInDays(e.target.value)}
                placeholder="Auto"
              />
            </Field>
          </div>
          <Button
            className="mt-4"
            disabled={busy || !businessId || !planId}
            onClick={() => void issue()}
          >
            {busy ? "Working…" : "Issue licence"}
          </Button>
          <p className="mt-3 text-xs text-muted">
            Issuing expires the business's previous active licence. The router verifies the
            signed file locally; Central does not need to be reachable.
          </p>
        </Card>

        <Card title="Router verification key">
          <ErrorBox error={keyError} />
          {publicKey ? (
            <>
              <code className="block break-all rounded-md bg-canvas p-3 font-mono text-xs text-ink">
                {publicKey}
              </code>
              <Button variant="ghost" className="mt-3" onClick={() => void copyKey()}>
                Copy public key
              </Button>
              <p className="mt-3 text-xs text-muted">
                Set this on each router as <code>NETCORE_LICENSE_PUBKEY</code>. It is public;
                the private half never leaves Central.
              </p>
            </>
          ) : (
            !keyError && <Empty>Loading key…</Empty>
          )}
        </Card>
      </div>

      <Card title="Issued licences" className="mt-4">
        <div className="mb-4 w-48">
          <Select value={status} onChange={setStatus}>
            <option value="">Any status</option>
            <option value="active">active</option>
            <option value="expired">expired</option>
            <option value="revoked">revoked</option>
          </Select>
        </div>
        {rows.length === 0 ? (
          <Empty>No licences issued.</Empty>
        ) : (
          <Table
            head={["Licence", "Business", "Plan", "Edition", "Issued", "Expires", "Status", ""]}
          >
            {rows.map((l) => (
              <tr key={l.id}>
                <Td mono>{l.id}</Td>
                <Td>{l.business_name}</Td>
                <Td>
                  <div>{l.plan_name}</div>
                  <div className="text-xs text-muted">
                    {l.routers_max ? `${l.routers_max} router(s)` : ""}
                  </div>
                </Td>
                <Td>{l.edition ? <Badge value={l.edition} /> : "—"}</Td>
                <Td>{formatDate(l.issued_at)}</Td>
                <Td>{formatDate(l.expires_at)}</Td>
                <Td>
                  <Badge value={l.status} />
                </Td>
                <Td>
                  <div className="flex gap-3">
                    <button
                      className="text-xs text-electric hover:underline disabled:opacity-50"
                      disabled={busy}
                      onClick={() => void open(l.id)}
                    >
                      open
                    </button>
                    {l.status !== "revoked" && (
                      <button
                        className="text-xs text-danger hover:underline disabled:opacity-50"
                        disabled={busy}
                        onClick={() => void revoke(l)}
                      >
                        revoke
                      </button>
                    )}
                  </div>
                </Td>
              </tr>
            ))}
          </Table>
        )}
      </Card>

      {selected && (
        <Card
          title={`Signed licence · ${selected.id}`}
          className="mt-4"
          actions={
            <div className="flex gap-2">
              <Button
                variant="ghost"
                onClick={() =>
                  downloadJson(`${selected.id}.json`, {
                    claims: selected.claims,
                    signature: selected.signature,
                  })
                }
              >
                Download
              </Button>
              <Button variant="ghost" onClick={() => setSelected(null)}>
                Close
              </Button>
            </div>
          }
        >
          <div className="grid gap-4 lg:grid-cols-2">
            <dl className="space-y-2 text-sm">
              <div className="flex justify-between">
                <dt className="text-muted">Business</dt>
                <dd className="font-mono text-xs">{selected.business_id}</dd>
              </div>
              <div className="flex justify-between">
                <dt className="text-muted">Plan</dt>
                <dd className="font-mono text-xs">{selected.plan_id}</dd>
              </div>
              <div className="flex justify-between">
                <dt className="text-muted">Edition</dt>
                <dd>
                  <Badge value={String(selected.claims.edition ?? "unknown")} />
                </dd>
              </div>
              <div className="flex justify-between">
                <dt className="text-muted">Routers / admins</dt>
                <dd>
                  {String(selected.claims.routers_max ?? "—")} /{" "}
                  {String(selected.claims.admins_max ?? "—")}
                </dd>
              </div>
              <div className="flex justify-between">
                <dt className="text-muted">Expires</dt>
                <dd>{formatDate(selected.expires_at)}</dd>
              </div>
              <div className="flex justify-between">
                <dt className="text-muted">Status</dt>
                <dd>
                  <Badge value={selected.status} />
                </dd>
              </div>
            </dl>
            <div>
              <div className="text-xs font-medium uppercase tracking-wide text-muted">
                Modules granted
              </div>
              <div className="mt-2 flex flex-wrap gap-1.5">
                {(selected.claims.features ?? []).map((f) => (
                  <span
                    key={f}
                    className="rounded-full bg-electric/10 px-2 py-0.5 text-xs text-electric"
                  >
                    {f}
                  </span>
                ))}
              </div>
              <div className="mt-4 text-xs font-medium uppercase tracking-wide text-muted">
                Signature
              </div>
              <code className="mt-2 block break-all rounded-md bg-canvas p-3 font-mono text-[11px] text-ink">
                {selected.signature}
              </code>
            </div>
          </div>
          <details className="mt-4">
            <summary className="cursor-pointer text-sm text-electric">Claims JSON</summary>
            <pre className="mt-2 overflow-x-auto scroll-thin rounded-md bg-deep p-3 font-mono text-[11px] leading-relaxed text-cyan">
              {JSON.stringify(selected.claims, null, 2)}
            </pre>
          </details>
        </Card>
      )}

      <p className="mt-4 text-xs text-muted">
        Revoking is recorded here but cannot reach a router that is offline; replace the
        licence file on the router to enforce it.
      </p>
    </div>
  );
}
