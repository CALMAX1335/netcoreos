# Development status

Last updated: 2026-12-09. This file is the honest ledger. If something is
not built, tested, or booted, it says so.

## Verified working

| Area | Evidence |
| --- | --- |
| Rust workspace builds | `cargo build --workspace` finished; `netcore-agent.exe`, `netcore-central.exe`, `netcore.exe` produced |
| Unit tests | `cargo test --workspace` — 58 passed, 0 failed: 42 core, 7 api, 5 agent, 4 central |
| Clippy | `cargo clippy --workspace --all-targets -- -D warnings` finished with no warnings |
| Formatting | `cargo fmt --all -- --check` clean (rustfmt 1.11.0) |
| Agent HTTP smoke | `scripts/smoke-agent.ps1` against the built binary: health, wrong password rejected 401, login, `/auth/me` reports Community on the mock adapter, interfaces and status readable, a paid module refused 403 `feature_not_entitled`, anonymous request rejected 401, logout revokes the session |
| Central HTTP smoke | `scripts/smoke-central.ps1` against the built binary and a throwaway SQLite file: owner login, plan, two businesses, invoice, manual payment, idempotent replay, overpayment refused 409, `mpesa_stk` refused 422, second business gets 404 on the first business's invoice read and payment, licence issued with a 64-byte Ed25519 signature |
| CLI entry point | `netcore --help` lists login, status, interfaces, customers, invoices, pay, backup, license |
| Console builds | `npm run build` — TypeScript and Vite green, 44 modules, 212.63 kB JS / 15.97 kB CSS in `web/dist` |
| Host facts | `ENVIRONMENT-REPORT.md`; probed, not assumed |
| Rust toolchain | `rustc 1.100.1` GNU host; MinGW-w64 16.2.0 at `%USERPROFILE%\.netcore-toolchain\mingw` supplies `dlltool` and the C compiler for `rusqlite` |
| Node toolchain | `node v26.14.0`, `npm 11.21.3` (portable, no system install) |
| Git | portable 2.56.1; repository initialised, first commit `8d6e17e`, verified milestone `36e79bf` |

## Built and compiled, not yet verified end to end

- `netcore-cli`: compiles and its help surface runs. The commands themselves
  have not been exercised against a live agent; only `--help` is recorded.
- Web console: the production bundle builds, but it has not been exercised in
  a browser against a running agent. The WebSocket telemetry feed has never
  been observed.
- Backups: encryption, tamper rejection and dump/restore round-trips pass as
  unit tests. Restoring a file taken from a real router has not been done.
- Linux system adapter: compiled, never executed. Only the mock adapter has
  served requests on this host.
- Central on PostgreSQL: the SQLite form is smoke-tested; the PostgreSQL
  schema with row-level security has never been applied to a server.

## Not built

- No bootable image exists in this tree. The ImageBuilder script and CI
  workflow are written; neither has run.
- Windows manager (Tauri): source not yet written; the local installer build
  is blocked on the host (see below).
- `netcore-central` applies the SQLite schema. A PostgreSQL schema with
  row-level security is written (`database/migrations/central/0001_init.postgres.sql`)
  but the binary is not wired to PostgreSQL; it must not be described as
  Postgres-backed until that lands and is tested.
- Hardware throughput and long-run stability: untested, no target device.

## Blocked on this host — with the reason

| Item | Blocker |
| --- | --- |
| Bootable `.img` / `.iso` and BIOS/UEFI boot tests | No Linux host, no WSL (virtualization disabled in firmware), no admin rights. ImageBuilder cannot run on Windows. |
| `NetCore-OS-Manager-Setup.exe` | Needs MSVC Build Tools and WebView2; installing either requires elevation. A GNU build of Tauri is not a supported target combination for the Windows installer. |
| Live PayWave / M-Pesa / Ego SMS verification | No merchant credentials, no provider endpoint contracts. Adapters ship disabled and refuse to fabricate a confirmation. |
| 50 Mbps throughput and long-run stability testing | No target router hardware. Results from a 2-core Celeron laptop would be meaningless. |

None of these are worked around by fake artefacts. There is no image in this
tree. If a file claims to be bootable, it was built somewhere else and its
checksum belongs in `dist/`.

## Correctness rules this codebase holds itself to

1. A payment is confirmed only by a server-side gateway verification. A
   browser redirect or a client-side "success" screen confirms nothing.
2. Manual confirmation is allowed only for cash, bank transfer, and manually
   keyed M-Pesa with a reference. Gateway methods (`mpesa_stk`, `paywave`)
   are refused with 422 rather than confirmed by hand. The acting user is
   recorded.
3. Idempotency keys are unique per tenant. A replay returns the original
   receipt; it never credits twice.
4. Community edition never requires activation and never loses core router
   functions, including when a licence expires.
5. Tenant data is scoped by `tenant_id` (router) or `business_id` (Central)
   in every query, not only in the UI. A business session that names another
   business's invoice gets 404, not a payment.
6. Backups are encrypted with Argon2id-derived XChaCha20-Poly1305 keys. There
   is no unencrypted export that contains password hashes.
7. A licence is valid only when its Ed25519 signature verifies. Central
   refuses to issue one without a signing key rather than inventing a
   placeholder.

## Next

1. Write request-level tests against the agent's mock adapter: licensing gates
   (unlicensed Community refusal of paid modules, expired licence) and tenant
   scoping, in the same style as the Central smoke.
2. Exercise the CLI commands against a live agent, not just `--help`.
3. Serve `web/dist` through the nginx config and drive the console in a
   browser; record the WebSocket feed result.
4. Wire Central to PostgreSQL, apply the RLS schema, and run the same tenant
   isolation tests against it.
5. Build and boot an image on a Linux runner, then write the result here.
6. Write the Tauri Windows manager source. Building the installer stays
   blocked on this host (no MSVC/WebView2, no elevation).
