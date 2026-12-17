// Central-only harness for the platform console suite.
//
// Starts a real netcore-central against an empty PostgreSQL database and a
// deterministic Ed25519 signing key, then stays alive while Playwright drives
// the built console. Nothing is mocked and no browser state is seeded: the
// test signs in through the form with the owner password this process
// generated. scripts/smoke-central-pg.ps1 -Playwright creates the database
// with the schema and role grants.
//
// Required environment:
//   NETCORE_CENTRAL_EXE          path to netcore-central(.exe)
//   NETCORE_CENTRAL_DATABASE_URL postgres:// URL for an empty, migrated database
//
// Optional:
//   NETCORE_E2E_CENTRAL_PORT  default 19094
//   NETCORE_E2E_PREVIEW_PORT  default 4174

import { spawn } from "node:child_process";
import { mkdirSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const statePath = path.join(here, ".central-state.json");

const centralExe = process.env.NETCORE_CENTRAL_EXE;
if (!centralExe) {
  console.error("[central-stack] NETCORE_CENTRAL_EXE must point at a built binary");
  process.exit(1);
}
const centralDbUrl = process.env.NETCORE_CENTRAL_DATABASE_URL;
if (!centralDbUrl) {
  console.error(
    "[central-stack] NETCORE_CENTRAL_DATABASE_URL must point at an empty PostgreSQL database with the Central schema applied",
  );
  process.exit(1);
}

const centralPort = Number(process.env.NETCORE_E2E_CENTRAL_PORT ?? 19094);
const previewPort = Number(process.env.NETCORE_E2E_PREVIEW_PORT ?? 4174);

const root = path.join(tmpdir(), "netcore-e2e-central");
rmSync(root, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 });
mkdirSync(root, { recursive: true });

// Test-only secrets. One run, one temporary directory, never reused.
const ownerPassword = "E2E-Central-Owner-2026";
const signingKey = "77".repeat(32);
const tokenSecret = "e2e-central-token-".padEnd(40, "0");

const centralUrl = `http://127.0.0.1:${centralPort}`;

let stopping = false;
let child = null;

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
  if (child && child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
  setTimeout(() => {
    if (child && child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
    process.exit(code);
  }, 1500).unref();
}

process.on("SIGTERM", () => shutdown(0));
process.on("SIGINT", () => shutdown(0));

function fatal(message, logFile) {
  console.error(`[central-stack] ${message}`);
  if (logFile) console.error(`--- ${path.basename(logFile)}\n${logTail(logFile)}`);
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
    probe.once("listening", () => probe.close(() => resolve()));
    probe.listen(port, "127.0.0.1");
  });
}

async function waitForHealth(logFile, timeoutMs = 25_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child.exitCode !== null || child.signalCode !== null) {
      fatal("central exited before it answered /healthz", logFile);
    }
    try {
      const res = await fetch(`${centralUrl}/healthz`, {
        signal: AbortSignal.timeout(1500),
      });
      if (res.ok) return;
    } catch {
      // not listening yet
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  fatal(`central did not answer /healthz within ${timeoutMs}ms`, logFile);
}

async function main() {
  await assertPortFree(centralPort);

  const logFile = path.join(root, "central.log");
  const fd = openSync(logFile, "a");
  child = spawn(centralExe, [], {
    env: {
      ...process.env,
      NETCORE_DEV: "1",
      NETCORE_BIND: `127.0.0.1:${centralPort}`,
      NETCORE_CENTRAL_DATABASE_URL: centralDbUrl,
      NETCORE_TOKEN_SECRET: tokenSecret,
      NETCORE_CENTRAL_ADMIN_PASSWORD: ownerPassword,
      NETCORE_LICENSE_SIGNING_KEY: signingKey,
      RUST_LOG: "warn",
    },
    stdio: ["ignore", fd, fd],
    windowsHide: true,
  });
  child.on("exit", (code, signal) => {
    if (!stopping) {
      console.error(
        `[central-stack] central exited unexpectedly (code=${code}, signal=${signal})`,
      );
      shutdown(1);
    }
  });

  await waitForHealth(logFile);

  const state = {
    owner_password: ownerPassword,
    central_url: centralUrl,
    preview_port: previewPort,
  };
  writeFileSync(statePath, JSON.stringify(state, null, 2), { encoding: "utf8" });
  console.log(
    `[central-stack] ready: ${centralUrl} preview=${previewPort} logs=${root}`,
  );
}

main().catch((error) => {
  if (stopping) return;
  console.error(`[central-stack] ${error?.stack ?? error}`);
  shutdown(1);
});
