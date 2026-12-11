import { useCallback, useEffect, useState } from "react";
import { centralApi } from "../api";
import type { AuditEntry } from "../types";
import { formatDate } from "../../api";
import { Card, Empty, ErrorBox, Input, PageHeader, Table, Td } from "../../components/ui";

export default function Audit() {
  const [rows, setRows] = useState<AuditEntry[]>([]);
  const [action, setAction] = useState("");
  const [limit, setLimit] = useState("100");
  const [error, setError] = useState<unknown>(null);

  const load = useCallback(async () => {
    try {
      const query = new URLSearchParams({ limit });
      if (action.trim()) query.set("action", action.trim());
      const res = await centralApi.get<{ entries: AuditEntry[] }>(
        `/audit?${query.toString()}`,
      );
      setRows(res.entries);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, [action, limit]);

  useEffect(() => {
    const timer = window.setTimeout(() => void load(), 250);
    return () => window.clearTimeout(timer);
  }, [load]);

  return (
    <div>
      <PageHeader
        title="Audit"
        subtitle="Every platform action is recorded; entries never leave this database."
      />
      <ErrorBox error={error} />
      <Card title="Entries" className="mt-4">
        <div className="mb-4 flex flex-wrap gap-3">
          <div className="min-w-56 flex-1">
            <Input
              placeholder="Filter by exact action, e.g. license.issued"
              value={action}
              onChange={(e) => setAction(e.target.value)}
            />
          </div>
          <div className="w-32">
            <Input
              type="number"
              min={1}
              max={500}
              value={limit}
              onChange={(e) => setLimit(e.target.value)}
            />
          </div>
        </div>
        {rows.length === 0 ? (
          <Empty>No audit entries match this filter.</Empty>
        ) : (
          <Table head={["When", "Actor", "Role", "Action", "Target", "Detail", "IP"]}>
            {rows.map((e) => (
              <tr key={e.id}>
                <Td>{formatDate(e.created_at)}</Td>
                <Td>{e.actor}</Td>
                <Td>{e.role.replace(/_/g, " ")}</Td>
                <Td mono>{e.action}</Td>
                <Td mono>{e.target ?? "—"}</Td>
                <Td>{e.detail ?? "—"}</Td>
                <Td mono>{e.ip ?? "—"}</Td>
              </tr>
            ))}
          </Table>
        )}
      </Card>
    </div>
  );
}
