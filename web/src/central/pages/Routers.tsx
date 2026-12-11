import { useCallback, useEffect, useState } from "react";
import { centralApi } from "../api";
import type { RouterRow } from "../types";
import { formatDate } from "../../api";
import {
  Badge,
  Card,
  Empty,
  ErrorBox,
  PageHeader,
  Select,
  Table,
  Td,
} from "../../components/ui";

export default function Routers() {
  const [rows, setRows] = useState<RouterRow[]>([]);
  const [status, setStatus] = useState("");
  const [error, setError] = useState<unknown>(null);

  const load = useCallback(async () => {
    try {
      const query = new URLSearchParams({ limit: "200" });
      if (status) query.set("status", status);
      const res = await centralApi.get<{ routers: RouterRow[] }>(
        `/routers?${query.toString()}`,
      );
      setRows(res.routers);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, [status]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <div>
      <PageHeader
        title="Routers"
        subtitle="Routers that have registered against this platform."
      />
      <ErrorBox error={error} />
      <Card title="Registered routers" className="mt-4">
        <div className="mb-4 w-48">
          <Select value={status} onChange={setStatus}>
            <option value="">Any status</option>
            <option value="active">active</option>
            <option value="offline">offline</option>
            <option value="suspended">suspended</option>
            <option value="removed">removed</option>
          </Select>
        </div>
        {rows.length === 0 ? (
          <Empty>No router has registered yet.</Empty>
        ) : (
          <Table
            head={["Name", "Business", "Installation", "Version", "Status", "Last seen", "Created"]}
          >
            {rows.map((r) => (
              <tr key={r.id}>
                <Td>{r.name}</Td>
                <Td>{r.business_name}</Td>
                <Td mono>{r.installation_id}</Td>
                <Td mono>{r.version ?? "—"}</Td>
                <Td>
                  <Badge value={r.status} />
                </Td>
                <Td>{formatDate(r.last_seen_at)}</Td>
                <Td>{formatDate(r.created_at)}</Td>
              </tr>
            ))}
          </Table>
        )}
      </Card>
    </div>
  );
}
