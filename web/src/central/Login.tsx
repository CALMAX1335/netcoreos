import { useState, type FormEvent } from "react";
import { useCentralAuth } from "./auth";
import { getApiBase } from "./api";
import { ErrorBox, Field, Input } from "../components/ui";

export default function CentralLogin() {
  const { login } = useCentralAuth();
  const [base, setBase] = useState(getApiBase());
  const [username, setUsername] = useState("owner");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await login(base, username, password);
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
            <div className="text-[11px] uppercase tracking-[0.3em] text-cyan">Central</div>
          </div>
        </div>
        <div>
          <h1 className="max-w-md text-4xl font-semibold leading-tight text-white">
            The platform
            <br />
            <span className="text-cyan">behind every router.</span>
          </h1>
          <p className="mt-4 max-w-md text-sm leading-relaxed text-white/60">
            Onboard ISPs, sign licences, invoice for the platform and watch router
            health. Each ISP keeps its subscriber data on its own router.
          </p>
        </div>
        <div className="flex gap-8 text-xs text-white/40">
          <span>Ed25519 licences</span>
          <span>Per-tenant scope</span>
          <span>Offline verification</span>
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
          <h2 className="text-2xl font-semibold text-navy">Sign in to Central</h2>
          <p className="mt-1 text-sm text-muted">
            Platform owner or business account. The address is where this
            deployment's Central service listens.
          </p>

          <div className="mt-6 space-y-4">
            <Field
              label="Central address"
              hint="Stored in this browser. Changing it ends the current session."
            >
              <Input
                value={base}
                onChange={(e) => setBase(e.target.value)}
                placeholder="http://127.0.0.1:9090"
                spellCheck={false}
                autoComplete="off"
                required
              />
            </Field>
            <Field label="Username">
              <Input
                autoComplete="username"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                required
              />
            </Field>
            <Field label="Password">
              <Input
                type="password"
                autoComplete="current-password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                required
              />
            </Field>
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
            Central runs on the platform operator's host, not on an ISP router.
            If the address uses HTTPS, the browser requires Central or its proxy
            to serve HTTPS too.
          </p>
        </form>
      </div>
    </div>
  );
}
