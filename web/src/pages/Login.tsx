import { useState, type FormEvent } from "react";
import { useAuth } from "../auth";
import { ErrorBox } from "../components/ui";

export default function Login() {
  const { login } = useAuth();
  const [username, setUsername] = useState("admin");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await login(username, password);
    } catch (err) {
      setError(err);
      setPassword("");
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="grid min-h-full lg:grid-cols-2">
      <div className="relative hidden flex-col justify-between overflow-hidden bg-deep p-12 lg:flex">
        <div className="flex items-center gap-3">
          <img src="/brand/mark.svg" alt="" className="h-10 w-10" />
          <div>
            <div className="text-base font-semibold tracking-wide text-white">NETCORE</div>
            <div className="text-[11px] uppercase tracking-[0.3em] text-cyan">OS</div>
          </div>
        </div>
        <div>
          <h1 className="max-w-md text-4xl font-semibold leading-tight text-white">
            Your network.
            <br />
            <span className="text-cyan">Our focus.</span>
          </h1>
          <p className="mt-4 max-w-md text-sm leading-relaxed text-white/60">
            Router control, hotspot and PPPoE billing, and subscriber management.
            Running on this device. No cloud required.
          </p>
        </div>
        <div className="flex gap-8 text-xs text-white/40">
          <span>Community edition</span>
          <span>No activation</span>
          <span>Offline first</span>
        </div>
        <div
          aria-hidden
          className="pointer-events-none absolute -right-24 top-1/4 h-96 w-96 rounded-full bg-electric/20 blur-3xl"
        />
      </div>

      <div className="flex items-center justify-center px-6 py-16">
        <form onSubmit={submit} className="w-full max-w-sm">
          <div className="mb-8 lg:hidden">
            <img src="/brand/mark.svg" alt="NetCore" className="h-10 w-10" />
          </div>
          <h2 className="text-2xl font-semibold text-navy">Sign in</h2>
          <p className="mt-1 text-sm text-muted">
            Use the administrator account created on first boot.
          </p>

          <div className="mt-6 space-y-4">
            <label className="block">
              <span className="mb-1.5 block text-xs font-medium uppercase tracking-wide text-muted">
                Username
              </span>
              <input
                autoComplete="username"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                className="w-full rounded-md border border-line bg-white px-3 py-2.5 text-sm focus:border-electric focus:outline-none"
                required
              />
            </label>
            <label className="block">
              <span className="mb-1.5 block text-xs font-medium uppercase tracking-wide text-muted">
                Password
              </span>
              <input
                type="password"
                autoComplete="current-password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                className="w-full rounded-md border border-line bg-white px-3 py-2.5 text-sm focus:border-electric focus:outline-none"
                required
              />
            </label>
          </div>

          {error !== null && (
            <div className="mt-4">
              <ErrorBox error={error} />
            </div>
          )}

          <button
            type="submit"
            disabled={busy}
            className="mt-6 w-full rounded-md bg-electric px-4 py-2.5 text-sm font-semibold text-white transition hover:bg-[#0F63D6] disabled:opacity-60"
          >
            {busy ? "Signing in…" : "Sign in"}
          </button>

          <p className="mt-6 text-xs leading-relaxed text-muted">
            The first-boot password is printed once on the router console. If it was
            lost, recover access from the serial console — it is never stored in plain
            text.
          </p>
        </form>
      </div>
    </div>
  );
}
