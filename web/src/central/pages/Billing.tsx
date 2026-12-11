import { useCallback, useEffect, useState } from "react";
import { centralApi, formatMoney, kesToCents } from "../api";
import type { BusinessRow, Invoice, PlatformPayment } from "../types";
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

function paymentKey(): string {
  if (typeof crypto !== "undefined" && "randomUUID" in crypto) {
    return `central-ui-${crypto.randomUUID()}`;
  }
  return `central-ui-${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

export default function Billing() {
  const [rows, setRows] = useState<Invoice[]>([]);
  const [businesses, setBusinesses] = useState<BusinessRow[]>([]);
  const [status, setStatus] = useState("");
  const [open, setOpen] = useState<Invoice | null>(null);
  const [payments, setPayments] = useState<PlatformPayment[]>([]);
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const [creating, setCreating] = useState(false);
  const [businessId, setBusinessId] = useState("");
  const [amount, setAmount] = useState("");
  const [dueDays, setDueDays] = useState("14");
  const [description, setDescription] = useState("");

  const [payAmount, setPayAmount] = useState("");
  const [method, setMethod] = useState("cash");
  const [reference, setReference] = useState("");
  const [key, setKey] = useState(paymentKey);

  const load = useCallback(async () => {
    try {
      const query = new URLSearchParams({ limit: "200" });
      if (status) query.set("status", status);
      const res = await centralApi.get<{ invoices: Invoice[] }>(
        `/invoices?${query.toString()}`,
      );
      setRows(res.invoices);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, [status]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    centralApi
      .get<{ businesses: BusinessRow[] }>("/businesses?limit=200")
      .then((r) => setBusinesses(r.businesses))
      .catch((err) => setError(err));
  }, []);

  function openInvoice(invoice: Invoice) {
    setOpen(invoice);
    setPayAmount((invoice.balance_cents / 100).toFixed(2).replace(/\.00$/, ""));
    setMethod("cash");
    setReference("");
    setKey(paymentKey());
    setError(null);
    setNotice(null);
  }

  async function refreshOpen(id: string) {
    const res = await centralApi.get<{ invoice: Invoice; payments: PlatformPayment[] }>(
      `/invoices/${id}`,
    );
    setOpen(res.invoice);
    setPayments(res.payments);
  }

  useEffect(() => {
    if (!open) {
      setPayments([]);
      return;
    }
    let live = true;
    centralApi
      .get<{ invoice: Invoice; payments: PlatformPayment[] }>(`/invoices/${open.id}`)
      .then((res) => {
        if (!live) return;
        setOpen(res.invoice);
        setPayments(res.payments);
      })
      .catch((err) => {
        if (live) setError(err);
      });
    return () => {
      live = false;
    };
  }, [open?.id]);

  async function createInvoice() {
    const cents = kesToCents(amount);
    if (cents === null || cents <= 0) {
      setError(new Error("Enter a positive invoice amount in KES."));
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await centralApi.post<{ number: string }>("/invoices", {
        business_id: businessId,
        amount_cents: cents,
        due_days: Number(dueDays) || 14,
        description: description || null,
      });
      setNotice(`Invoice ${res.number} issued.`);
      setAmount("");
      setDescription("");
      setCreating(false);
      await load();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  async function recordPayment() {
    if (!open) return;
    const cents = kesToCents(payAmount);
    if (cents === null || cents <= 0) {
      setError(new Error("Enter a positive payment amount in KES."));
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await centralApi.post<{
        receipt_number: string;
        balance_cents: number;
        replayed: boolean;
      }>(`/invoices/${open.id}/payments`, {
        amount_cents: cents,
        method,
        reference: reference || null,
        idempotency_key: key,
      });
      setNotice(
        `Payment ${res.receipt_number} ${
          res.replayed ? "already recorded" : "recorded"
        }. Remaining balance ${formatMoney(res.balance_cents, open.currency)}.`,
      );
      setKey(paymentKey());
      setReference("");
      await Promise.all([load(), refreshOpen(open.id)]);
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  async function voidInvoice() {
    if (!open) return;
    if (!window.confirm(`Void ${open.number}? This cannot be undone.`)) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await centralApi.post(`/invoices/${open.id}/void`);
      setNotice(`Invoice ${open.number} voided.`);
      await Promise.all([load(), refreshOpen(open.id)]);
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div>
      <PageHeader
        title="Billing"
        subtitle="What each ISP owes the platform. Manual payments only; gateways need verification."
        actions={
          <Button variant="ghost" onClick={() => setCreating((v) => !v)}>
            {creating ? "Close" : "New invoice"}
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
        <Card title="Issue a platform invoice" className="mt-4">
          <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
            <Field label="Business">
              <Select value={businessId} onChange={setBusinessId}>
                <option value="">Select a business</option>
                {businesses.map((b) => (
                  <option key={b.id} value={b.id}>
                    {b.name}
                  </option>
                ))}
              </Select>
            </Field>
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
            <Field label="Description" hint="Optional.">
              <Input value={description} onChange={(e) => setDescription(e.target.value)} />
            </Field>
          </div>
          <Button
            className="mt-4"
            disabled={busy || !businessId || !amount.trim()}
            onClick={() => void createInvoice()}
          >
            {busy ? "Working…" : "Issue invoice"}
          </Button>
        </Card>
      )}

      <Card title="Platform invoices" className="mt-4">
        <div className="mb-4 w-48">
          <Select value={status} onChange={setStatus}>
            <option value="">Any status</option>
            <option value="issued">issued</option>
            <option value="overdue">overdue</option>
            <option value="paid">paid</option>
            <option value="void">void</option>
          </Select>
        </div>
        {rows.length === 0 ? (
          <Empty>No invoices match this filter.</Empty>
        ) : (
          <Table
            head={["Number", "Business", "Amount", "Paid", "Balance", "Due", "Status", ""]}
          >
            {rows.map((i) => (
              <tr key={i.id}>
                <Td mono>{i.number}</Td>
                <Td>{i.business_name}</Td>
                <Td mono>{formatMoney(i.amount_cents, i.currency)}</Td>
                <Td mono>{formatMoney(i.paid_cents, i.currency)}</Td>
                <Td mono>{formatMoney(i.balance_cents, i.currency)}</Td>
                <Td>{i.due_date}</Td>
                <Td>
                  <Badge value={i.status} />
                </Td>
                <Td>
                  <button
                    className="text-xs text-electric hover:underline"
                    onClick={() => openInvoice(i)}
                  >
                    open
                  </button>
                </Td>
              </tr>
            ))}
          </Table>
        )}
      </Card>

      {open && (
        <div className="mt-4 grid gap-4 xl:grid-cols-2">
          <Card
            title={`Invoice ${open.number}`}
            actions={
              open.paid_cents === 0 && ["issued", "overdue"].includes(open.status) ? (
                <Button variant="danger" disabled={busy} onClick={() => void voidInvoice()}>
                  Void
                </Button>
              ) : undefined
            }
          >
            <dl className="grid grid-cols-2 gap-3 text-sm">
              <div>
                <dt className="text-xs text-muted">Business</dt>
                <dd>{open.business_name}</dd>
              </div>
              <div>
                <dt className="text-xs text-muted">Status</dt>
                <dd className="mt-0.5">
                  <Badge value={open.status} />
                </dd>
              </div>
              <div>
                <dt className="text-xs text-muted">Amount</dt>
                <dd className="font-mono">{formatMoney(open.amount_cents, open.currency)}</dd>
              </div>
              <div>
                <dt className="text-xs text-muted">Balance</dt>
                <dd className="font-mono">{formatMoney(open.balance_cents, open.currency)}</dd>
              </div>
              <div>
                <dt className="text-xs text-muted">Issued</dt>
                <dd>{open.issue_date}</dd>
              </div>
              <div>
                <dt className="text-xs text-muted">Due</dt>
                <dd>{open.due_date}</dd>
              </div>
            </dl>

            <div className="mt-5 border-t border-line pt-4">
              <div className="mb-3 text-sm font-medium text-navy">Record a payment</div>
              {["issued", "overdue"].includes(open.status) ? (
                <div className="space-y-3">
                  <div className="grid gap-3 sm:grid-cols-2">
                    <Field label="Amount (Ksh)">
                      <Input
                        inputMode="decimal"
                        value={payAmount}
                        onChange={(e) => setPayAmount(e.target.value)}
                      />
                    </Field>
                    <Field
                      label="Method"
                      hint="Cash, bank transfer and manually confirmed M-Pesa only."
                    >
                      <Select value={method} onChange={setMethod}>
                        <option value="cash">cash</option>
                        <option value="bank_transfer">bank transfer</option>
                        <option value="mpesa_manual">M-Pesa (confirmed manually)</option>
                      </Select>
                    </Field>
                  </div>
                  <Field label="Reference" hint="Optional bank slip or M-Pesa code.">
                    <Input
                      value={reference}
                      onChange={(e) => setReference(e.target.value)}
                    />
                  </Field>
                  <p className="text-xs text-muted">
                    Idempotency key <code className="font-mono">{key.slice(0, 22)}…</code>{" "}
                    prevents a double-submit from recording twice.
                  </p>
                  <Button disabled={busy || !payAmount.trim()} onClick={() => void recordPayment()}>
                    {busy ? "Working…" : "Record payment"}
                  </Button>
                </div>
              ) : (
                <p className="text-sm text-muted">
                  This invoice is {open.status}; payments are accepted only on issued or overdue
                  invoices.
                </p>
              )}
            </div>
          </Card>

          <Card title="Payments on this invoice">
            {payments.length === 0 ? (
              <Empty>No payment recorded.</Empty>
            ) : (
              <Table head={["Receipt", "Amount", "Method", "Paid"]}>
                {payments.map((p) => (
                  <tr key={p.id}>
                    <Td mono>{p.receipt_number}</Td>
                    <Td mono>{formatMoney(p.amount_cents, open.currency)}</Td>
                    <Td>
                      <div>{p.method}</div>
                      <div className="text-xs text-muted">{p.gateway ?? "manual"}</div>
                    </Td>
                    <Td>{formatDate(p.paid_at)}</Td>
                  </tr>
                ))}
              </Table>
            )}
            <Button variant="ghost" className="mt-4" onClick={() => setOpen(null)}>
              Close invoice
            </Button>
          </Card>
        </div>
      )}
    </div>
  );
}
