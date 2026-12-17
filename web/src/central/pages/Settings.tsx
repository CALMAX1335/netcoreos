import { useEffect, useMemo, useState } from "react";
import { centralApi } from "../api";
import type { SettingRow } from "../types";
import { formatDate } from "../../api";
import {
  Button,
  Card,
  Empty,
  ErrorBox,
  Field,
  Input,
  PageHeader,
  Table,
  Td,
} from "../../components/ui";

export default function Settings() {
  const [rows, setRows] = useState<SettingRow[]>([]);
  const [edits, setEdits] = useState<Record<string, string>>({});
  const [newKey, setNewKey] = useState("");
  const [newValue, setNewValue] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function load() {
    try {
      const res = await centralApi.get<{ settings: SettingRow[] }>("/settings");
      setRows(res.settings);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }

  useEffect(() => {
    void load();
  }, []);

  const keys = useMemo(() => {
    const known = new Set(rows.map((r) => r.key));
    return [...rows.map((r) => r.key), ...Object.keys(edits).filter((k) => !known.has(k))];
  }, [rows, edits]);

  function valueFor(key: string): string {
    return key in edits ? edits[key] : (rows.find((r) => r.key === key)?.value ?? "");
  }

  function addKey() {
    const key = newKey.trim();
    if (!key) return;
    setEdits((e) => ({ ...e, [key]: newValue }));
    setNewKey("");
    setNewValue("");
    setNotice(null);
  }

  async function save() {
    if (Object.keys(edits).length === 0) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await centralApi.put<{ changed: number }>("/settings", {
        settings: edits,
      });
      setNotice(`${res.changed} setting(s) saved.`);
      // Clear the draft here, after the write. The mount-time load must not
      // touch edits: it can resolve after the operator has already started
      // typing and would silently drop the draft.
      setEdits({});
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
        title="Settings"
        subtitle="Platform-scoped key/value records on this Central instance."
      />
      <ErrorBox error={error} />
      {notice && (
        <div className="mt-3 rounded-md border border-success/30 bg-success/5 px-3 py-2 text-sm text-success">
          {notice}
        </div>
      )}

      <Card title="Add a setting" className="mt-4">
        <div className="flex flex-wrap items-end gap-3">
          <div className="min-w-56 flex-1">
            <Field label="Key">
              <Input
                value={newKey}
                onChange={(e) => setNewKey(e.target.value)}
                placeholder="support_email"
              />
            </Field>
          </div>
          <div className="min-w-56 flex-1">
            <Field label="Value">
              <Input value={newValue} onChange={(e) => setNewValue(e.target.value)} />
            </Field>
          </div>
          <Button variant="ghost" disabled={!newKey.trim()} onClick={addKey}>
            Add to draft
          </Button>
        </div>
      </Card>

      <Card
        title="Platform settings"
        className="mt-4"
        actions={
          <Button disabled={busy || Object.keys(edits).length === 0} onClick={() => void save()}>
            {busy ? "Saving…" : `Save ${Object.keys(edits).length} change(s)`}
          </Button>
        }
      >
        {keys.length === 0 ? (
          <Empty>No settings stored.</Empty>
        ) : (
          <Table head={["Key", "Value", "Updated"]}>
            {keys.map((key) => (
              <tr key={key}>
                <Td mono>{key}</Td>
                <Td>
                  <Input
                    value={valueFor(key)}
                    onChange={(e) => setEdits((s) => ({ ...s, [key]: e.target.value }))}
                  />
                </Td>
                <Td>
                  {key in edits
                    ? "unsaved"
                    : formatDate(rows.find((r) => r.key === key)?.updated_at)}
                </Td>
              </tr>
            ))}
          </Table>
        )}
        <p className="mt-4 text-xs text-muted">
          These records are stored by Central exactly as entered. Core services ignore a key
          unless a documented feature reads it; adding one here does not configure a gateway,
          SMTP server or payment provider by itself.
        </p>
      </Card>
    </div>
  );
}
