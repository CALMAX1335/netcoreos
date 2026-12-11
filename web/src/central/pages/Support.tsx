import { useCallback, useEffect, useState } from "react";
import { centralApi } from "../api";
import type { BusinessRow, TicketDetail, TicketRow } from "../types";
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

const ticketStatuses = ["open", "pending", "resolved", "closed"];

export default function Support() {
  const [rows, setRows] = useState<TicketRow[]>([]);
  const [businesses, setBusinesses] = useState<BusinessRow[]>([]);
  const [selected, setSelected] = useState<TicketDetail["ticket"] | null>(null);
  const [businessId, setBusinessId] = useState("");
  const [subject, setSubject] = useState("");
  const [body, setBody] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await centralApi.get<{ tickets: TicketRow[] }>("/support/tickets");
      setRows(res.tickets);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    centralApi
      .get<{ businesses: BusinessRow[] }>("/businesses?limit=200")
      .then((r) => setBusinesses(r.businesses))
      .catch((err) => setError(err));
  }, []);

  async function create() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await centralApi.post<{ id: string }>("/support/tickets", {
        business_id: businessId,
        subject,
        body,
      });
      setNotice(`Ticket ${res.id} opened.`);
      setSubject("");
      setBody("");
      await load();
      await open(res.id);
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  async function open(id: string) {
    setError(null);
    try {
      const res = await centralApi.get<TicketDetail>(`/support/tickets/${id}`);
      setSelected(res.ticket);
    } catch (err) {
      setError(err);
    }
  }

  async function setStatus(id: string, next: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await centralApi.patch(`/support/tickets/${id}`, { status: next });
      setNotice(`Ticket set to ${next}.`);
      if (selected?.id === id) {
        const res = await centralApi.get<TicketDetail>(`/support/tickets/${id}`);
        setSelected(res.ticket);
      }
      await load();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div>
      <PageHeader title="Support" subtitle="Tickets raised by licensed businesses." />
      <ErrorBox error={error} />
      {notice && (
        <div className="mt-3 rounded-md border border-success/30 bg-success/5 px-3 py-2 text-sm text-success">
          {notice}
        </div>
      )}

      <div className="mt-4 grid gap-4 xl:grid-cols-3">
        <Card title="Open a ticket" className="xl:col-span-1">
          <div className="space-y-3">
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
            <Field label="Subject">
              <Input value={subject} onChange={(e) => setSubject(e.target.value)} />
            </Field>
            <Field label="Body">
              <textarea
                rows={4}
                value={body}
                onChange={(e) => setBody(e.target.value)}
                className="w-full rounded-md border border-line bg-white px-3 py-2 text-sm text-ink focus:border-electric focus:outline-none"
              />
            </Field>
            <Button
              disabled={busy || !businessId || !subject.trim() || !body.trim()}
              onClick={() => void create()}
            >
              {busy ? "Working…" : "Open ticket"}
            </Button>
          </div>
        </Card>

        <Card title="Tickets" className="xl:col-span-2">
          {rows.length === 0 ? (
            <Empty>No tickets opened.</Empty>
          ) : (
            <Table head={["Subject", "Business", "Status", "Updated", ""]}>
              {rows.map((t) => (
                <tr key={t.id}>
                  <Td>{t.subject}</Td>
                  <Td>{t.business_name}</Td>
                  <Td>
                    <Badge value={t.status} />
                  </Td>
                  <Td>{formatDate(t.updated_at)}</Td>
                  <Td>
                    <button
                      className="text-xs text-electric hover:underline"
                      onClick={() => void open(t.id)}
                    >
                      open
                    </button>
                  </Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>
      </div>

      {selected && (
        <Card
          title={selected.subject}
          className="mt-4"
          actions={
            <Button variant="ghost" onClick={() => setSelected(null)}>
              Close
            </Button>
          }
        >
          <div className="flex flex-wrap items-center gap-3 text-sm">
            <Badge value={selected.status} />
            <span className="text-muted">{selected.business_name}</span>
            <span className="text-muted">opened {formatDate(selected.created_at)}</span>
            <span className="font-mono text-xs text-muted">{selected.id}</span>
          </div>
          <p className="mt-4 whitespace-pre-wrap rounded-md border border-line bg-canvas p-4 text-sm leading-relaxed">
            {selected.body}
          </p>
          <div className="mt-4 flex flex-wrap items-end gap-3">
            <div className="w-48">
              <Field label="Ticket status">
                <Select
                  value={selected.status}
                  onChange={(v) => void setStatus(selected.id, v)}
                >
                  {ticketStatuses.map((s) => (
                    <option key={s} value={s}>
                      {s}
                    </option>
                  ))}
                </Select>
              </Field>
            </div>
            <span className="pb-2 text-xs text-muted">
              Changing the selection updates the ticket; there is no separate save step.
            </span>
          </div>
        </Card>
      )}
    </div>
  );
}
