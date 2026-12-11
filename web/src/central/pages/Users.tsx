import { useCallback, useEffect, useState } from "react";
import { centralApi } from "../api";
import type { BusinessRow, UserRow } from "../types";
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

const platformRoles = ["platform_owner", "platform_support"];
const businessRoles = [
  "business_owner",
  "business_admin",
  "network_technician",
  "finance_officer",
  "read_only",
  "router_admin",
];

export default function Users() {
  const [rows, setRows] = useState<UserRow[]>([]);
  const [businesses, setBusinesses] = useState<BusinessRow[]>([]);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [role, setRole] = useState("business_admin");
  const [businessId, setBusinessId] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await centralApi.get<{ users: UserRow[] }>("/users");
      setRows(res.users);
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

  const needsBusiness = businessRoles.includes(role);

  async function create() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await centralApi.post<{ username: string }>("/users", {
        username,
        password,
        role,
        business_id: needsBusiness ? businessId : null,
      });
      setNotice(`User ${res.username} created with role ${role}.`);
      setUsername("");
      setPassword("");
      setBusinessId("");
      await load();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  async function toggle(user: UserRow) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await centralApi.patch(`/users/${user.id}`, { active: !user.active });
      setNotice(`${user.username} ${user.active ? "deactivated" : "activated"}.`);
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
        title="Users"
        subtitle="Platform staff and business accounts on this Central instance."
      />
      <ErrorBox error={error} />
      {notice && (
        <div className="mt-3 rounded-md border border-success/30 bg-success/5 px-3 py-2 text-sm text-success">
          {notice}
        </div>
      )}

      <Card title="Create a user" className="mt-4">
        <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
          <Field label="Username">
            <Input
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              autoComplete="off"
            />
          </Field>
          <Field label="Password" hint="At least 10 characters.">
            <Input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              autoComplete="new-password"
            />
          </Field>
          <Field label="Role">
            <Select value={role} onChange={setRole}>
              <optgroup label="Platform">
                {platformRoles.map((r) => (
                  <option key={r} value={r}>
                    {r}
                  </option>
                ))}
              </optgroup>
              <optgroup label="Business">
                {businessRoles.map((r) => (
                  <option key={r} value={r}>
                    {r}
                  </option>
                ))}
              </optgroup>
            </Select>
          </Field>
          <Field
            label="Business"
            hint={needsBusiness ? "Required for business roles." : "Not used by platform roles."}
          >
            <Select value={businessId} onChange={setBusinessId}>
              <option value="">Select a business</option>
              {businesses.map((b) => (
                <option key={b.id} value={b.id}>
                  {b.name}
                </option>
              ))}
            </Select>
          </Field>
        </div>
        <Button
          className="mt-4"
          disabled={
            busy ||
            username.trim().length < 3 ||
            password.length < 10 ||
            (needsBusiness && !businessId)
          }
          onClick={() => void create()}
        >
          {busy ? "Working…" : "Create user"}
        </Button>
      </Card>

      <Card title="Accounts" className="mt-4">
        {rows.length === 0 ? (
          <Empty>No accounts returned.</Empty>
        ) : (
          <Table head={["Username", "Role", "Scope", "Active", "Last login", "Created", ""]}>
            {rows.map((u) => (
              <tr key={u.id}>
                <Td>{u.username}</Td>
                <Td>{u.role.replace(/_/g, " ")}</Td>
                <Td mono>{u.business_id ?? "platform"}</Td>
                <Td>
                  <Badge value={u.active ? "active" : "suspended"} />
                </Td>
                <Td>{formatDate(u.last_login_at)}</Td>
                <Td>{formatDate(u.created_at)}</Td>
                <Td>
                  <button
                    className="text-xs text-electric hover:underline disabled:opacity-50"
                    disabled={busy}
                    onClick={() => void toggle(u)}
                  >
                    {u.active ? "deactivate" : "activate"}
                  </button>
                </Td>
              </tr>
            ))}
          </Table>
        )}
      </Card>
    </div>
  );
}
