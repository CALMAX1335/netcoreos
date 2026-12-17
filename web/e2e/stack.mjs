// Licensed-stack harness for the Playwright console suite.
//
// Starts a real netcore-central and a real netcore-agent, has Central sign a
// Professional licence, has the agent verify it offline, seeds one customer,
// then holds both processes open until Playwright shuts the run down.
//
// Nothing is mocked. The browser talks to the agent over the same /api proxy
// the router image uses. Required environment:
//
//   NETCORE_CENTRAL_EXE          path to netcore-central(.exe)
//   NETCORE_AGENT_EXE            path to netcore-agent(.exe)
//   NETCORE_CENTRAL_DATABASE_URL postgres:// URL for an empty, migrated
//                                Central database (the agent keeps its own
//                                SQLite file in the harness directory)
//
// Optional:
//   NETCORE_E2E_CENTRAL_PORT  default 19092
//   NETCORE_E2E_AGENT_PORT    default 8080 (web/vite.config.ts proxies here)
//   NETCORE_E2E_PREVIEW_PORT  default 4173 (written to state for reference)

import { spawn } from "node:child_process";
import { mkdirSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const statePath = path.join(here, ".state.json");

const centralExe = process.env.NETCORE_CENTRAL_EXE;
const agentExe = process.env.NETCORE_AGENT_EXE;
if (!centralExe || !agentExe) {
  console.error(
    "[stack] NETCORE_CENTRAL_EXE and NETCORE_AGENT_EXE must point at built binaries",
  );
  process.exit(1);
}
const centralDbUrl = process.env.NETCORE_CENTRAL_DATABASE_URL;
if (!centralDbUrl) {
  console.error(
    "[stack] NETCORE_CENTRAL_DATABASE_URL must point at an empty PostgreSQL database with the Central schema applied",
  );
  process.exit(1);
}

const centralPort = Number(process.env.NETCORE_E2E_CENTRAL_PORT ?? 19092);
const agentPort = Number(process.env.NETCORE_E2E_AGENT_PORT ?? 8080);
const previewPort = Number(process.env.NETCORE_E2E_PREVIEW_PORT ?? 4173);

const root = path.join(tmpdir(), "netcore-e2e-console");
rmSync(root, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 });
const centralDir = path.join(root, "central");
const agentDir = path.join(root, "agent");
mkdirSync(centralDir, { recursive: true });
mkdirSync(agentDir, { recursive: true });

// Test-only secrets. They exist for one run inside a temporary directory and
// are never reused outside this harness.
const ownerPassword = "E2E-Owner-Password-2026";
const agentPassword = "E2E-Admin-Password-2026";
const signingKey = "55".repeat(32);
const tokenSecret = "e2e-token-secret-".padEnd(40, "0");

const centralUrl = `http://127.0.0.1:${centralPort}`;
const agentUrl = `http://127.0.0.1:${agentPort}`;
const customerName = `E2E Console Customer ${Date.now().toString().slice(-6)}`;

let stopping = false;
const children = [];

function logTail(file, lines = 25) {
  try {
    const text = readFileSync(file, "utf8").trimEnd().split("\n");
    return text.slice(-lines).join("\n");
  } catch {
    return "(no log)";
  }
}

function shutdown(code) {
  if (stopping) return;
  stopping = true;
  for (const child of children) {
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
  }
  setTimeout(() => {
    for (const child of children) {
      if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
    }
    process.exit(code);
  }, 1500).unref();
}

process.on("SIGTERM", () => shutdown(0));
process.on("SIGINT", () => shutdown(0));

function fatal(message, logs = []) {
  console.error(`[stack] ${message}`);
  for (const file of logs) {
    console.error(`--- ${path.basename(file)}\n${logTail(file)}`);
  }
  shutdown(1);
  throw new Error(message);
}

function assertPortFree(port) {
  return new Promise((resolve, reject) => {
    const probe = createServer();
    probe.once("error", (error) => {
      reject(
        error.code === "EADDRINUSE"
          ? new Error(`port ${port} is already in use; stop the other process first`)
          : error,
      );
    });
    probe.once("listening", () => {
      probe.close(() => resolve());
    });
    probe.listen(port, "127.0.0.1");
  });
}

function start(name, exe, env, logFile) {
  const fd = openSync(logFile, "a");
  const child = spawn(exe, [], {
    env: { ...process.env, ...env },
    stdio: ["ignore", fd, fd],
    windowsHide: true,
  });
  children.push(child);
  child.on("exit", (code, signal) => {
    if (!stopping) {
      console.error(`[stack] ${name} exited unexpectedly (code=${code}, signal=${signal})`);
      shutdown(1);
    }
  });
  return child;
}

async function waitForHealth(name, base, child, logFile, timeoutMs = 25_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child.exitCode !== null || child.signalCode !== null) {
      fatal(`${name} exited before it answered /healthz`, [logFile]);
    }
    try {
      const res = await fetch(`${base}/healthz`, { signal: AbortSignal.timeout(1500) });
      if (res.ok) return;
    } catch {
      // not listening yet
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  fatal(`${name} did not answer /healthz within ${timeoutMs}ms`, [logFile]);
}

async function api(base, method, route, body, token) {
  const headers = {};
  if (body !== undefined) headers["content-type"] = "application/json";
  if (token) headers.authorization = `Bearer ${token}`;
  const res = await fetch(`${base}/api/v1${route}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(15_000),
  });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${route} -> ${res.status}: ${text}`);
  return text ? JSON.parse(text) : null;
}

async function main() {
  await assertPortFree(centralPort);
  await assertPortFree(agentPort);

  const centralLog = path.join(centralDir, "central.log");
  const agentLog = path.join(agentDir, "agent.log");

  const central = start(
    "central",
    centralExe,
    {
      NETCORE_DEV: "1",
      NETCORE_BIND: `127.0.0.1:${centralPort}`,
      NETCORE_CENTRAL_DATABASE_URL: centralDbUrl,
      NETCORE_TOKEN_SECRET: tokenSecret,
      NETCORE_CENTRAL_ADMIN_PASSWORD: ownerPassword,
      NETCORE_LICENSE_SIGNING_KEY: signingKey,
      RUST_LOG: "warn",
    },
    centralLog,
  );
  await waitForHealth("central", centralUrl, central, centralLog);

  const login = await api(centralUrl, "POST", "/auth/login", {
    username: "owner",
    password: ownerPassword,
  });
  const owner = login.token;

  const pub = await api(centralUrl, "GET", "/license-public-key", undefined, owner);
  if (!/^[0-9a-f]{64}$/.test(pub.public_key)) {
    fatal(`central returned a malformed public key: ${pub.public_key}`, [centralLog]);
  }

  const plan = await api(
    centralUrl,
    "POST",
    "/plans",
    {
      name: "E2E Professional",
      edition: "professional",
      price_monthly_cents: 250000,
      price_quarterly_cents: 700000,
      price_annual_cents: 2500000,
      routers_max: 2,
      admins_max: 3,
    },
    owner,
  );

  const business = await api(
    centralUrl,
    "POST",
    "/businesses",
    {
      name: "E2E Console ISP",
      business_type: "isp",
      country: "KE",
      contact_person: "E2E Operator",
      email: "e2e@example.test",
      phone: "254700555000",
    },
    owner,
  );

  const issued = await api(
    centralUrl,
    "POST",
    "/licenses",
    {
      business_id: business.id,
      plan_id: plan.id,
      billing_period: "monthly",
    },
    owner,
  );
  if (!issued.license?.signature || issued.license.signature.length !== 128) {
    fatal("central did not return a 64-byte Ed25519 signature", [centralLog]);
  }

  const licenceFile = path.join(root, "licence.json");
  writeFileSync(
    licenceFile,
    JSON.stringify({ claims: issued.license.claims, signature: issued.license.signature }),
    { encoding: "utf8" },
  );

  const agent = start(
    "agent",
    agentExe,
    {
      NETCORE_BIND: `127.0.0.1:${agentPort}`,
      NETCORE_DATA_DIR: agentDir,
      NETCORE_DB: path.join(agentDir, "agent.db"),
      NETCORE_TENANT: "e2e",
      NETCORE_TOKEN_SECRET: tokenSecret,
      NETCORE_ADMIN_PASSWORD: agentPassword,
      NETCORE_LICENSE_FILE: licenceFile,
      NETCORE_LICENSE_PUBKEY: pub.public_key,
      RUST_LOG: "warn",
    },
    agentLog,
  );
  await waitForHealth("agent", agentUrl, agent, agentLog);

  const agentLogin = await api(agentUrl, "POST", "/auth/login", {
    username: "admin",
    password: agentPassword,
  });
  const token = agentLogin.token;

  const licence = await api(agentUrl, "GET", "/system/license", undefined, token);
  if (licence.edition !== "professional") {
    fatal(`agent did not verify the licence: edition=${licence.edition}`, [agentLog]);
  }

  const customer = await api(
    agentUrl,
    "POST",
    "/billing/customers",
    {
      full_name: customerName,
      phone: `2547${Date.now().toString().slice(-8)}`,
      email: "e2e.customer@example.test",
    },
    token,
  );

  const state = {
    agent_password: agentPassword,
    customer_name: customerName,
    customer_id: customer.id,
    account_number: customer.account_number,
    edition: licence.edition,
    agent_port: agentPort,
    preview_port: previewPort,
  };
  writeFileSync(statePath, JSON.stringify(state, null, 2), { encoding: "utf8" });

  console.log(
    `[stack] ready: edition=${licence.edition} customer=${customer.account_number} ` +
      `agent=${agentUrl} preview=${previewPort} logs=${root}`,
  );
}

main().catch((error) => {
  if (stopping) return;
  console.error(`[stack] ${error?.stack ?? error}`);
  shutdown(1);
});
