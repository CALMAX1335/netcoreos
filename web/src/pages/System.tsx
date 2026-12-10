import { useCallback, useEffect, useState } from "react";
import type { ReactNode } from "react";
import { api, formatDate } from "../api";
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
import type { Me } from "../api";

interface License {
  edition: string;
  license_id: string | null;
  business_id: string | null;
  features: string[];
  routers_max: number;
  admins_max: number;
  expires_at: string | null;
  commercial_valid: boolean;
  in_grace: boolean;
  signature_verified: boolean;
  core_features_always_on: boolean;
}

interface UserRow {
  id: string;
  username: string;
  role: string;
  active: boolean;
  created_at: string;
  last_login_at: string | null;
}

const assignableRoles = [
  "business_owner",
  "business_admin",
  "network_technician",
  "finance_officer",
  "read_only",
];

export default function System() {
  const [me, setMe] = useState<Me | null>(null);
  const [license, setLicense] = useState<License | null>(null);
  const [users, setUsers] = useState<UserRow[]>([]);
  const [logs, setLogs] = useState<string[]>([]);
  const [logAdapter, setLogAdapter] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const [m, l, u] = await Promise.all([
        api.get<Me>("/auth/me"),
        api.get<License>("/system/license"),
        api.get<{ users: UserRow[] }>("/users"),
      ]);
      setMe(m);
      setLicense(l);
      setUsers(u.users);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function loadLogs() {
    try {
      const res = await api.get<{ lines: string[]; adapter: string }>(
        "/system/logs?lines=200",
      );
      setLogs(res.lines);
      setLogAdapter(res.adapter);
    } catch (err) {
      setError(err);
    }
  }

  return (
    <div>
      <PageHeader
        title="System"
        subtitle="Licence, administrators, diagnostics and backups."
        actions={
          <Button variant="ghost" onClick={() => void load()}>
            Refresh
          </Button>
        }
      />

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

      <div className="space-y-4">
        <div className="grid gap-4 lg:grid-cols-2">
          <Card title="Licence and edition">
            {license ? (
              <div className="space-y-3 text-sm">
                <Row label="Edition">
                  <Badge value={license.edition} />
                </Row>
                <Row label="Licence ID">
                  <span className="font-mono text-xs">{license.license_id ?? "—"}</span>
                </Row>
                <Row label="Business">
                  <span className="font-mono text-xs">{license.business_id ?? "—"}</span>
                </Row>
                <Row label="Routers allowed">{license.routers_max}</Row>
                <Row label="Admins allowed">{license.admins_max}</Row>
                <Row label="Expires">{formatDate(license.expires_at)}</Row>
                <Row label="Signature">
                  {license.license_id ? (
                    <Badge value={license.signature_verified ? "active" : "invalid"} />
                  ) : (
                    <span className="text-xs text-muted">not required</span>
                  )}
                </Row>
                <Row label="Commercial validity">
                  <Badge value={license.commercial_valid ? "active" : "expired"} />
                </Row>
                {license.in_grace && (
                  <p className="rounded-md bg-warning/10 px-3 py-2 text-xs text-[#8A5F00]">
                    The licence has expired and is inside its grace window. Renew to
                    keep paid modules. Core router functions are unaffected.
                  </p>
                )}
                <div className="border-t border-line pt-3">
                  <div className="mb-2 text-xs font-medium uppercase tracking-wide text-muted">
                    Enabled modules
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {license.features.map((f) => (
                      <span
                        key={f}
                        className="rounded bg-canvas px-2 py-0.5 font-mono text-xs text-ink"
                      >
                        {f}
                      </span>
                    ))}
                  </div>
                </div>
                {license.core_features_always_on && (
                  <p className="text-xs leading-relaxed text-muted">
                    Core routing, firewall, DHCP/DNS, VPN, monitoring and local
                    administration are never gated. A missing licence cannot remove
                    them.
                  </p>
                )}
              </div>
            ) : (
              <Empty>Reading licence…</Empty>
            )}
          </Card>

          <Card title="Device">
            {me ? (
              <dl className="space-y-3 text-sm">
                <Row label="Tenant">
                  <span className="font-mono text-xs">{me.tenant}</span>
                </Row>
                <Row label="Version">{me.version}</Row>
                <Row label="System adapter">
                  <Badge value={me.system === "linux" ? "active" : "mock"} />
                  {me.system !== "mock" && (
                    <span className="ml-2 text-xs text-muted">{me.system}</span>
                  )}
                </Row>
                <Row label="Signed in as">{me.user.username}</Row>
                <Row label="Role">{me.user.role.replace(/_/g, " ")}</Row>
              </dl>
            ) : (
              <Empty>Reading session…</Empty>
            )}
            <div className="mt-5 border-t border-line pt-4">
              <div className="mb-2 flex items-center justify-between">
                <span className="text-xs font-medium uppercase tracking-wide text-muted">
                  Recent system log
                </span>
                <Button variant="ghost" onClick={() => void loadLogs()}>
                  Load
                </Button>
              </div>
              {logs.length === 0 ? (
                <p className="text-xs text-muted">
                  Not loaded. {logAdapter === "mock" && "The mock adapter has no kernel log."}
                </p>
              ) : (
                <pre className="max-h-52 overflow-auto rounded-md bg-deep p-3 font-mono text-[11px] leading-relaxed text-cyan scroll-thin">
                  {logs.join("\n")}
                </pre>
              )}
            </div>
          </Card>
        </div>

        <Card
          title="Administrators"
          actions={<NewUser onCreated={load} onError={setError} />}
        >
          {users.length === 0 ? (
            <Empty>No administrator accounts.</Empty>
          ) : (
            <Table head={["Username", "Role", "Active", "Created", "Last login", ""]}>
              {users.map((u) => (
                <tr key={u.id}>
                  <Td mono>{u.username}</Td>
                  <Td>{u.role.replace(/_/g, " ")}</Td>
                  <Td>
                    <Badge value={u.active ? "active" : "suspended"} />
                  </Td>
                  <Td>{formatDate(u.created_at)}</Td>
                  <Td>{formatDate(u.last_login_at)}</Td>
                  <Td>
                    <button
                      className="text-xs text-electric hover:underline"
                      onClick={async () => {
                        try {
                          await api.patch(`/users/${u.id}`, { active: !u.active });
                          await load();
                        } catch (err) {
                          setError(err);
                        }
                      }}
                    >
                      {u.active ? "deactivate" : "activate"}
                    </button>
                  </Td>
                </tr>
              ))}
            </Table>
          )}
        </Card>

        <Backup onNotice={setNotice} onError={setError} />
      </div>
    </div>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-4">
      <span className="text-xs uppercase tracking-wide text-muted">{label}</span>
      <span className="text-right">{children}</span>
    </div>
  );
}

function NewUser({
  onCreated,
  onError,
}: {
  onCreated: () => Promise<void>;
  onError: (e: unknown) => void;
}) {
  const [open, setOpen] = useState(false);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [role, setRole] = useState("read_only");
  const [busy, setBusy] = useState(false);

  if (!open) {
    return (
      <Button variant="ghost" onClick={() => setOpen(true)}>
        Add administrator
      </Button>
    );
  }

  async function submit() {
    setBusy(true);
    try {
      await api.post("/users", { username, password, role });
      setOpen(false);
      setUsername("");
      setPassword("");
      await onCreated();
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="flex flex-wrap items-end gap-2">
      <Input
        placeholder="username"
        value={username}
        onChange={(e) => setUsername(e.target.value)}
        className="w-36"
      />
      <Input
        type="password"
        placeholder="password"
        value={password}
        onChange={(e) => setPassword(e.target.value)}
        className="w-40"
      />
      <Select value={role} onChange={setRole}>
        {assignableRoles.map((r) => (
          <option key={r} value={r}>
            {r.replace(/_/g, " ")}
          </option>
        ))}
      </Select>
      <Button onClick={() => void submit()} disabled={busy}>
        Create
      </Button>
      <Button variant="ghost" onClick={() => setOpen(false)}>
        Cancel
      </Button>
    </div>
  );
}

function Backup({
  onNotice,
  onError,
}: {
  onNotice: (s: string) => void;
  onError: (e: unknown) => void;
}) {
  const [passphrase, setPassphrase] = useState("");
  const [busy, setBusy] = useState(false);

  async function exportBackup(includeSecrets: boolean) {
    setBusy(true);
    try {
      const res = await api.post<{
        filename: string;
        blob: string;
        size_bytes: number;
        includes_secrets: boolean;
      }>("/backup/export", { passphrase, include_secrets: includeSecrets });
      const bytes = Uint8Array.from(atob(res.blob), (c) => c.charCodeAt(0));
      const url = URL.createObjectURL(new Blob([bytes], { type: "application/octet-stream" }));
      const a = document.createElement("a");
      a.href = url;
      a.download = res.filename;
      a.click();
      URL.revokeObjectURL(url);
      onNotice(
        `Exported ${res.filename} (${res.size_bytes} bytes, ${
          res.includes_secrets ? "with secrets" : "redacted"
        }).`,
      );
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card title="Encrypted backup">
      <div className="grid gap-4 lg:grid-cols-[1fr_auto_auto] lg:items-end">
        <Field
          label="Passphrase"
          hint="At least 12 characters. It is never stored; losing it means losing the backup."
        >
          <Input
            type="password"
            value={passphrase}
            onChange={(e) => setPassphrase(e.target.value)}
            autoComplete="new-password"
          />
        </Field>
        <Button
          onClick={() => void exportBackup(true)}
          disabled={busy || passphrase.length < 12}
        >
          Export full backup
        </Button>
        <Button
          variant="ghost"
          onClick={() => void exportBackup(false)}
          disabled={busy || passphrase.length < 12}
        >
          Export redacted
        </Button>
      </div>
      <p className="mt-3 text-xs leading-relaxed text-muted">
        Backups are XChaCha20-Poly1305 encrypted with a key derived from the
        passphrase using Argon2id. A full backup includes password hashes and therefore
        must be handled as a secret. The redacted export removes secrets and sessions
        for data-portability requests.
      </p>
      <Restore onNotice={onNotice} onError={onError} />
    </Card>
  );
}

function Restore({
  onNotice,
  onError,
}: {
  onNotice: (s: string) => void;
  onError: (e: unknown) => void;
}) {
  const [file, setFile] = useState<File | null>(null);
  const [passphrase, setPassphrase] = useState("");
  const [confirm, setConfirm] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit() {
    if (!file) return;
    setBusy(true);
    try {
      const buffer = await file.arrayBuffer();
      const bytes = new Uint8Array(buffer);
      let binary = "";
      for (let i = 0; i < bytes.length; i += 1) binary += String.fromCharCode(bytes[i]);
      const res = await api.post<{ restored_at: string; warning: string }>(
        "/backup/restore",
        { passphrase, blob: btoa(binary), confirm },
      );
      onNotice(`Restored at ${formatDate(res.restored_at)}. ${res.warning}`);
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="mt-5 border-t border-line pt-4">
      <div className="mb-2 text-xs font-medium uppercase tracking-wide text-muted">
        Restore
      </div>
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4 lg:items-end">
        <Field label="Backup file">
          <input
            type="file"
            accept=".ncbk,application/octet-stream"
            onChange={(e) => setFile(e.target.files?.[0] ?? null)}
            className="w-full text-sm"
          />
        </Field>
        <Field label="Passphrase">
          <Input
            type="password"
            value={passphrase}
            onChange={(e) => setPassphrase(e.target.value)}
          />
        </Field>
        <Field label='Type "RESTORE"'>
          <Input value={confirm} onChange={(e) => setConfirm(e.target.value)} />
        </Field>
        <Button
          variant="danger"
          onClick={() => void submit()}
          disabled={busy || !file || passphrase.length < 12 || confirm !== "RESTORE"}
        >
          Replace database
        </Button>
      </div>
      <p className="mt-2 text-xs text-muted">
        Restore replaces every table on this router. Sign in again afterwards.
      </p>
    </div>
  );
}
