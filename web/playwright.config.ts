import { defineConfig } from "@playwright/test";

// The suite runs against the real binaries: `e2e/stack.mjs` brings up Central
// and a licensed agent, and Vite serves the built console with the same /api
// proxy shape the router image uses. No mocked API, no seeded browser state.
export default defineConfig({
  testDir: "./e2e",
  // The Central platform suite has its own harness and config; keep this
  // default suite to the router console so `e2e:paid` never sweeps it in.
  testMatch: "paid-console.spec.ts",
  fullyParallel: false,
  workers: 1,
  timeout: 90_000,
  expect: { timeout: 10_000 },
  reporter: [["list"]],
  use: {
    baseURL: "http://127.0.0.1:4173",
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  webServer: [
    {
      command: "node e2e/stack.mjs",
      url: "http://127.0.0.1:8080/healthz",
      timeout: 120_000,
      reuseExistingServer: false,
    },
    {
      command: "npm run preview -- --host 127.0.0.1 --port 4173 --strictPort",
      url: "http://127.0.0.1:4173",
      timeout: 60_000,
      reuseExistingServer: false,
    },
  ],
});
