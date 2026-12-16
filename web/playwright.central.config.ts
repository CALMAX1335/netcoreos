import { defineConfig } from "@playwright/test";

// The platform console suite runs against a real netcore-central started by
// e2e/central-stack.mjs and the built console served by Vite preview. The
// browser signs in through the form; no API interception, no seeded state.
export default defineConfig({
  testDir: "./e2e",
  testMatch: "central-console.spec.ts",
  fullyParallel: false,
  workers: 1,
  // The suite drives the real binary through ~25 UI actions, a licence
  // download and two reloads. A loaded Windows host can double the runtime;
  // 180s keeps the gate about correctness rather than machine speed.
  timeout: 180_000,
  expect: { timeout: 10_000 },
  reporter: [["list"]],
  use: {
    baseURL: "http://127.0.0.1:4174",
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  webServer: [
    {
      command: "node e2e/central-stack.mjs",
      url: "http://127.0.0.1:19094/healthz",
      timeout: 120_000,
      reuseExistingServer: false,
    },
    {
      command: "npm run preview -- --host 127.0.0.1 --port 4174 --strictPort",
      url: "http://127.0.0.1:4174",
      timeout: 60_000,
      reuseExistingServer: false,
    },
  ],
});
