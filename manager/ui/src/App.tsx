import { useEffect, useState } from "react";
import type { FormEvent, ReactNode } from "react";

import {
  addRouter,
  listRouters,
  login,
  logout,
  openConsole,
  probeRouter,
  removeRouter,
  routerLicense,
  routerStatus,
} from "./api";
import type { Health, License, LoginUser, LoginView, Router, Status } from "./api";

type Theme = "light" | "dark";
type Probe = "checking" | "online" | "offline";
type Tone = "ok" | "bad" | "warn" | "info" | "muted";

function initialTheme(): Theme {
  const stored = localStorage.getItem("netcore.manager.theme");
  if (stored === "light" || stored === "dark") return stored;
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function message(err: unknown): string {
  if (typeof err === "string") return err;
  if (err instanceof Error) return err.message;
  return String(err);
}

const money = new Intl.NumberFormat("en-KE", {
  style: "currency",
  currency: "KES",
  maximumFractionDigits: 0,
});

function formatMoney(cents: number): string {
  return money.format(cents / 100);
}

function formatUptime(secs: number): string {
  const days = Math.floor(secs / 86400);
  const hours = Math.floor((secs % 86400) / 3600);
  const minutes = Math.floor((secs % 3600) / 60);
  if (days > 0) return `${days}d ${hours}h`;
  if (hours > 0) return `${hours}h ${minutes}m`;
  return `${minutes}m`;
}

function formatKb(kb: number): string {
  if (kb >= 1024 * 1024) return `${(kb / 1024 / 1024).toFixed(1)} GiB`;
  if (kb >= 1024) return `${(kb / 1024).toFixed(1)} MiB`;
  return `${kb} KiB`;
}

function formatDate(value: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleDateString(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
  });
}

function roleLabel(role: string): string {
  return role.replaceAll("_", " ");
}

export default function App() {
  const [routers, setRouters] = useState<Router[]>([]);
  const [warning, setWarning] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [probes, setProbes] = useState<Record<string, Probe>>({});
  const [health, setHealth] = useState<Health | null>(null);
  const [signedIn, setSignedIn] = useState(false);
  const [loginUser, setLoginUser] = useState<LoginUser | null>(null);
  const [status, setStatus] = useState<Status | null>(null);
  const [license, setLicense] = useState<License | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [theme, setTheme] = useState<Theme>(initialTheme);

  const [showAdd, setShowAdd] = useState(false);
  const [name, setName] = useState("");
  const [address, setAddress] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [confirmRemove, setConfirmRemove] = useState(false);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem("netcore.manager.theme", theme);
  }, [theme]);

  useEffect(() => {
    void refresh();
  }, []);

  useEffect(() => {
    if (!selectedId) {
      setHealth(null);
      setStatus(null);
      setLicense(null);
      setSignedIn(false);
      setLoginUser(null);
      return;
    }
    let cancelled = false;
    const id = selectedId;
    setHealth(null);
    setStatus(null);
    setLicense(null);
    setSignedIn(false);
    setLoginUser(null);
    setPassword("");
    setConfirmRemove(false);
    setError(null);
    void (async () => {
      try {
        const h = await probeRouter(id);
        if (cancelled) return;
        setHealth(h);
        setProbes((p) => ({ ...p, [id]: "online" }));
      } catch {
        if (!cancelled) setProbes((p) => ({ ...p, [id]: "offline" }));
        return;
      }
      try {
        const [s, l] = await Promise.all([routerStatus(id), routerLicense(id)]);
        if (!cancelled) {
          setStatus(s);
          setLicense(l);
          setSignedIn(true);
        }
      } catch {
        // No live session. The sign-in form is the next step.
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [selectedId]);

  async function refresh() {
    setError(null);
    try {
      const list = await listRouters();
      setRouters(list.routers);
      setWarning(list.warning);
      setProbes((current) => {
        const next: Record<string, Probe> = {};
        for (const router of list.routers) {
          next[router.id] = current[router.id] ?? "checking";
        }
        return next;
      });
      for (const router of list.routers) {
        void probeRouter(router.id)
          .then(() => setProbes((p) => ({ ...p, [router.id]: "online" })))
          .catch(() => setProbes((p) => ({ ...p, [router.id]: "offline" })));
      }
      setSelectedId((current) =>
        current && list.routers.some((r) => r.id === current) ? current : null,
      );
    } catch (err) {
      setError(message(err));
    }
  }

  async function loadStatus(id: string) {
    const [s, l] = await Promise.all([routerStatus(id), routerLicense(id)]);
    setStatus(s);
    setLicense(l);
    setSignedIn(true);
  }

  async function handleAdd(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const router = await addRouter(name, address);
      setName("");
      setAddress("");
      setShowAdd(false);
      await refresh();
      setSelectedId(router.id);
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleRemove() {
    if (!selectedId) return;
    const id = selectedId;
    setBusy(true);
    setError(null);
    try {
      await removeRouter(id);
      setSelectedId(null);
      await refresh();
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
      setConfirmRemove(false);
    }
  }

  async function handleLogin(event: FormEvent) {
    event.preventDefault();
    if (!selectedId) return;
    const id = selectedId;
    setBusy(true);
    setError(null);
    try {
      const view: LoginView = await login(id, username, password);
      setLoginUser(view.user);
      setPassword("");
      await loadStatus(id);
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleLogout() {
    if (!selectedId) return;
    setBusy(true);
    try {
      await logout(selectedId);
    } catch {
      // The local session is gone even if the router could not be reached.
    }
    setSignedIn(false);
    setLoginUser(null);
    setStatus(null);
    setLicense(null);
    setPassword("");
    setBusy(false);
  }

  async function refreshDetail() {
    if (!selectedId) return;
    const id = selectedId;
    setBusy(true);
    setError(null);
    try {
      const h = await probeRouter(id);
      setHealth(h);
      setProbes((p) => ({ ...p, [id]: "online" }));
      if (signedIn) {
        try {
          await loadStatus(id);
        } catch (err) {
          setSignedIn(false);
          setStatus(null);
          setLicense(null);
          setError(message(err));
        }
      }
    } catch (err) {
      setProbes((p) => ({ ...p, [id]: "offline" }));
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleOpenConsole() {
    if (!selectedId) return;
    try {
      await openConsole(selectedId);
    } catch (err) {
      setError(message(err));
    }
  }

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <Logo />
          <div>
            <div className="brand-name">NETCORE OS</div>
            <div className="brand-sub">Manager</div>
          </div>
        </div>
        <div className="topbar-actions">
          <button className="ghost" onClick={() => void refresh()} disabled={busy}>
            Refresh
          </button>
          <button
            className="ghost"
            onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
          >
            {theme === "dark" ? "Light theme" : "Dark theme"}
          </button>
        </div>
      </header>

      <div className="shell">
        <aside className="sidebar">
          <div className="sidebar-head">
            <h2>Routers</h2>
            <button className="primary small" onClick={() => setShowAdd((v) => !v)}>
              Add
            </button>
          </div>

          {warning && <div className="notice warn">{warning}</div>}

          {routers.length === 0 && (
            <p className="empty">
              No routers yet. Add the address of a NetCore OS router on this
              network.
            </p>
          )}

          <ul className="router-list">
            {routers.map((router) => (
              <li key={router.id}>
                <button
                  className={router.id === selectedId ? "router active" : "router"}
                  onClick={() => setSelectedId(router.id)}
                >
                  <span className={`dot ${probes[router.id] ?? "checking"}`} />
                  <span className="router-text">
                    <span className="router-name">{router.name}</span>
                    <span className="router-url">{router.base_url}</span>
                  </span>
                </button>
              </li>
            ))}
          </ul>

          {showAdd && (
            <form className="card add-card" onSubmit={handleAdd}>
              <h3>Add a router</h3>
              <label>
                Name
                <input
                  value={name}
                  onChange={(event) => setName(event.target.value)}
                  placeholder="Head office"
                />
              </label>
              <label>
                Address
                <input
                  value={address}
                  onChange={(event) => setAddress(event.target.value)}
                  placeholder="http://192.168.10.1"
                />
              </label>
              <p className="hint">
                The manager stores the address only. Sign-in happens in the app;
                credentials are not saved.
              </p>
              <div className="row">
                <button className="primary" type="submit" disabled={busy}>
                  Add router
                </button>
                <button className="ghost" type="button" onClick={() => setShowAdd(false)}>
                  Cancel
                </button>
              </div>
            </form>
          )}
        </aside>

        <main className="detail">
          {error && <div className="notice error">{error}</div>}

          {!selectedId && <EmptyState onAdd={() => setShowAdd(true)} />}

          {selectedId &&
            (() => {
              const id = selectedId;
              const router = routers.find((r) => r.id === id);
              if (!router) return null;
              return (
                <>
                  <div className="detail-head">
                    <div>
                      <h1>{router.name}</h1>
                      <p className="mono">{router.base_url}</p>
                    </div>
                    <div className="row">
                      <button className="ghost" onClick={() => void handleOpenConsole()}>
                        Open console
                      </button>
                      {confirmRemove ? (
                        <>
                          <button
                            className="danger ghost"
                            onClick={() => void handleRemove()}
                            disabled={busy}
                          >
                            Remove
                          </button>
                          <button className="ghost" onClick={() => setConfirmRemove(false)}>
                            Cancel
                          </button>
                        </>
                      ) : (
                        <button className="danger ghost" onClick={() => setConfirmRemove(true)}>
                          Remove
                        </button>
                      )}
                    </div>
                  </div>

                  <div className="badges">
                    <Badge
                      tone={
                        probes[id] === "online"
                          ? "ok"
                          : probes[id] === "offline"
                            ? "bad"
                            : "muted"
                      }
                    >
                      {probes[id] === "online"
                        ? "reachable"
                        : probes[id] === "offline"
                          ? "unreachable"
                          : "checking"}
                    </Badge>
                    {health && (
                      <Badge tone="muted">
                        {health.product} {health.version}
                      </Badge>
                    )}
                    {health && (
                      <Badge tone={health.status === "ok" ? "ok" : "bad"}>
                        health {health.status}
                      </Badge>
                    )}
                  </div>

                  {!signedIn && (
                    <form className="card signin" onSubmit={handleLogin}>
                      <h2>Sign in</h2>
                      <p className="hint">
                        Credentials go to the router over{" "}
                        {router.base_url.startsWith("https:") ? "HTTPS" : "HTTP"}.
                        The session stays in this app and is not written to disk.
                      </p>
                      <label>
                        Username
                        <input
                          value={username}
                          onChange={(event) => setUsername(event.target.value)}
                          autoComplete="username"
                        />
                      </label>
                      <label>
                        Password
                        <input
                          type="password"
                          value={password}
                          onChange={(event) => setPassword(event.target.value)}
                          autoComplete="current-password"
                        />
                      </label>
                      <div className="row">
                        <button
                          className="primary"
                          type="submit"
                          disabled={busy || !username || !password}
                        >
                          Sign in
                        </button>
                        <button
                          className="ghost"
                          type="button"
                          onClick={() => void refreshDetail()}
                          disabled={busy}
                        >
                          Test connection
                        </button>
                      </div>
                    </form>
                  )}

                  {signedIn && status && (
                    <StatusPanel
                      status={status}
                      license={license}
                      loginUser={loginUser}
                      onRefresh={() => void refreshDetail()}
                      onSignOut={() => void handleLogout()}
                      busy={busy}
                    />
                  )}
                </>
              );
            })()}
        </main>
      </div>
    </div>
  );
}

function StatusPanel({
  status,
  license,
  loginUser,
  onRefresh,
  onSignOut,
  busy,
}: {
  status: Status;
  license: License | null;
  loginUser: LoginUser | null;
  onRefresh: () => void;
  onSignOut: () => void;
  busy: boolean;
}) {
  return (
    <section className="status">
      <div className="section-head">
        <div>
          <h2>Router status</h2>
          <p className="hint">
            {loginUser
              ? `Signed in as ${loginUser.username} (${roleLabel(loginUser.role)})`
              : "Signed in"}{" "}
            · adapter {status.adapter} · API {status.version}
          </p>
        </div>
        <div className="row">
          <button className="ghost" onClick={onRefresh} disabled={busy}>
            Refresh
          </button>
          <button className="ghost" onClick={onSignOut} disabled={busy}>
            Sign out
          </button>
        </div>
      </div>

      <div className="cards">
        <article className="card stat">
          <h3>System</h3>
          <dl>
            <div>
              <dt>Hostname</dt>
              <dd>{status.system.hostname}</dd>
            </div>
            <div>
              <dt>Model</dt>
              <dd>{status.system.model}</dd>
            </div>
            <div>
              <dt>Kernel</dt>
              <dd className="mono">{status.system.kernel}</dd>
            </div>
            <div>
              <dt>Uptime</dt>
              <dd>{formatUptime(status.system.uptime_secs)}</dd>
            </div>
            <div>
              <dt>Memory</dt>
              <dd>
                {formatKb(status.system.mem_available_kb)} free of{" "}
                {formatKb(status.system.mem_total_kb)}
              </dd>
            </div>
            <div>
              <dt>Storage</dt>
              <dd>
                {formatKb(status.system.storage_free_kb)} free of{" "}
                {formatKb(status.system.storage_total_kb)}
              </dd>
            </div>
          </dl>
        </article>

        <article className="card stat">
          <h3>Subscribers</h3>
          <div className="figures">
            <Figure label="Customers" value={status.counts.customers} />
            <Figure
              label="Active subscriptions"
              value={status.counts.active_subscriptions}
            />
            <Figure label="Hotspot sessions" value={status.counts.hotspot_sessions} />
            <Figure label="PPPoE sessions" value={status.counts.pppoe_sessions} />
          </div>
        </article>

        <article className="card stat">
          <h3>Money</h3>
          <div className="figures">
            <Figure label="Collected today" value={formatMoney(status.revenue_today_cents)} />
            <Figure label="Outstanding" value={formatMoney(status.outstanding_cents)} />
          </div>
        </article>

        <article className="card stat">
          <h3>Licence</h3>
          <div className="badges">
            <Badge tone="info">{status.edition}</Badge>
            <Badge tone={status.license.valid ? "ok" : "muted"}>
              {status.license.valid ? "commercial valid" : "community"}
            </Badge>
            {status.license.in_grace && <Badge tone="warn">grace period</Badge>}
            <Badge tone={status.license.verified ? "ok" : "muted"}>
              {status.license.verified ? "signature verified" : "signature not required"}
            </Badge>
          </div>
          <dl>
            <div>
              <dt>Expires</dt>
              <dd>
                {status.license.expires_at
                  ? formatDate(status.license.expires_at)
                  : "no expiry"}
              </dd>
            </div>
            {license && (
              <div>
                <dt>Features</dt>
                <dd>{license.features.length} enabled</dd>
              </div>
            )}
            {license && (
              <div>
                <dt>Limits</dt>
                <dd>
                  {license.routers_max} router(s), {license.admins_max} admin(s)
                </dd>
              </div>
            )}
          </dl>
          {license && license.features.length > 0 && (
            <div className="chips">
              {license.features.map((feature) => (
                <span className="chip" key={feature}>
                  {feature.replaceAll("_", " ")}
                </span>
              ))}
            </div>
          )}
        </article>
      </div>
    </section>
  );
}

function Figure({ label, value }: { label: string; value: number | string }) {
  return (
    <div className="figure">
      <span className="figure-value">{value}</span>
      <span className="figure-label">{label}</span>
    </div>
  );
}

function Badge({ tone, children }: { tone: Tone; children: ReactNode }) {
  return <span className={`badge ${tone}`}>{children}</span>;
}

function EmptyState({ onAdd }: { onAdd: () => void }) {
  return (
    <div className="empty-state">
      <Logo size={56} />
      <h1>Manage your routers</h1>
      <p>
        Add a NetCore OS router on this network. The manager checks that it is
        reachable, then shows its status and licence after you sign in.
      </p>
      <button className="primary" onClick={onAdd}>
        Add the first router
      </button>
    </div>
  );
}

function Logo({ size = 32 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden="true">
      <rect width="64" height="64" rx="14" fill="#071426" />
      <rect
        x="1"
        y="1"
        width="62"
        height="62"
        rx="13"
        fill="none"
        stroke="#1677FF"
        strokeOpacity=".35"
      />
      <path
        d="M18 44V22l14 12V22"
        fill="none"
        stroke="#1677FF"
        strokeWidth="4.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path
        d="M32 34l14-12v22"
        fill="none"
        stroke="#00C2D7"
        strokeWidth="4.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <circle cx="18" cy="22" r="3.2" fill="#00C2D7" />
      <circle cx="46" cy="44" r="3.2" fill="#1677FF" />
    </svg>
  );
}
