# Development status

Last updated: 2026-12-17. This file is the honest ledger. If something is
not built, tested, or booted, it says so.

## Verified working

| Area | Evidence |
| --- | --- |
| Rust workspace builds | `cargo build --workspace` finished; `netcore-agent.exe`, `netcore-central.exe`, `netcore.exe` produced |
| Unit tests | `cargo test --workspace` — 66 passed, 0 failed: 42 core, 15 api, 5 agent, 4 central |
| Clippy | `cargo clippy --workspace --all-targets -- -D warnings` finished with no warnings |
| Formatting | `cargo fmt --all -- --check` clean (rustfmt 1.11.0) |
| Agent HTTP smoke | `scripts/smoke-agent.ps1` against the built binary: health, wrong password rejected 401, login, `/auth/me` reports Community on the mock adapter, interfaces and status readable, a paid module refused 403 `feature_not_entitled`, anonymous request rejected 401, logout revokes the session |
| Central gate on PostgreSQL | `scripts/smoke-central-pg.ps1` against the built binary on a throwaway PostgreSQL 18.1 cluster: owner login, plan, two businesses, invoice, manual payment, idempotent replay, overpayment refused 409, `mpesa_stk` refused 422, second business gets 404 on the first business's invoice read and payment, licence issued with a 64-byte Ed25519 signature. Also proves the public-key shape (ed25519, 64 hex), business detail returns `licence=professional subscriptions=1`, dashboard totals (`mrr=250000 outstanding=4000`), a settings write/read round-trip, a support ticket body read and resolution, and a cross-tenant ticket read refused 404 |
| End-to-end licence chain | `scripts/smoke-e2e.ps1`: Central signs a Professional licence, the agent starts with `NETCORE_LICENSE_FILE` and `NETCORE_LICENSE_PUBKEY`, verifies the signature offline, and reports edition `professional` with 13 modules. No online check. |
| CLI against a live agent | Same script: login via `--password-stdin`, `license`, `status`, `interfaces`, `customers add`, `customers`, `invoices`, `pay` (balance 4000 after 1000 on a 5000 invoice), and a 5,382-byte redacted encrypted backup |
| Paid module unlocked by licence | Same script: a hotspot user is created under the signed licence, the exact operation the Community smoke sees refused with 403 |
| Licence public key endpoint | `GET /api/v1/license-public-key` returns the 64-hex Ed25519 verifying key; the e2e run configured the agent from it, never from a hand-copied value |
| Console in a real browser | `web/dist` served by `vite preview` with its `/api` proxy pointed at the agent: login, Overview with live figures, Network, Subscribers, Billing and System all render; zero console errors |
| Console telemetry feed | The WebSocket feed advanced the Overview sample time from 9:04:13 to 9:04:18 without a reload — live frames, not a reconnect label |
| Console write path | Disabled `eth1` through the Network page (row became `down · disabled`), then re-enabled it (`up`); both actions hit the agent and re-read state |
| Paid console path | A temporary stack ran Central with a signing key and a fresh agent that loaded the issued Professional licence. Through the browser at `localhost:4173`: Overview reported `professional` with licence `active`, Billing issued invoice `NC-202612-000001` (Ksh 5,000), recorded cash payment `RCP-202612-183039`, and the summary moved today/month/profit to Ksh 5,000 with outstanding Ksh 0 and the invoice marked `paid`. System listed the paid modules (hotspot, billing, radius, pppoe, sms, cloud backup) and `signature active`. Zero console errors on every page. Defect found and fixed: the System adapter row rendered `mockmock` because the badge and the raw value both printed; the row now shows one badge |
| Paid console regression suite | `web/e2e/paid-console.spec.ts` runs under Playwright against `web/e2e/stack.mjs`, which starts the real Central and agent binaries, has Central sign a Professional licence, has the agent verify it offline, and seeds one customer. The suite logs in, creates a PPPoE package, issues a manual invoice and pays it, attaches the package to the customer, invoices the subscription, pays that invoice and confirms the subscription becomes active, reloads to prove the figures come from the agent, checks the System licence and enabled modules, and fails on any console error. Local runs pass in 30-50s; ports 8080, 19092 and 4173 are closed and no node process remains afterwards |
| nginx console path | nginx 1.30.9 for Windows, config mirroring `openwrt/overlay/etc/nginx/nginx.conf`: `nginx -t` valid, index and deep path `/some/deep/path` both 200 HTML, hashed JS served with `Cache-Control: max-age=2592000, public, immutable` and a 30-day expiry, JS gzip-encoded, unauthenticated `/api/v1/system/status` 401 through the proxy. Browser login on port 8088 succeeded, the WebSocket upgrade worked and the live sample time advanced; zero console errors |
| Console builds | `npm run typecheck` and `npm run build` green: 63 modules, two HTML entries (`index.html`, `central.html`), `main` 45.96 kB, `central` 57.72 kB, shared vendor 172.14 kB, CSS 16.93 kB (gzip 11.64 / 14.34 / 56.23 / 4.14 kB) |
| Auth seam for the Postgres port | `netcore_api::auth::AuthStore` asks for a session row and a user row (`SessionRecord` / `UserRecord`, booleans already converted) instead of handing out `&Db`; the methods are async because a network database cannot block the request thread. `authenticate()` and the `AuthUser` extractor contain no SQL. Five unit tests drive the extractor with a fake store: live session accepted, revoked 401, expired 401, disabled 403, and a changed stored role applied immediately over the token. The agent implements the trait against SQLite; Central implements it over `PgDb` |
| Central PostgreSQL backend, phases 1–7 | `netcore-central` runs only on PostgreSQL. `NETCORE_CENTRAL_DATABASE_URL` is required; absent, malformed or unreachable fails startup and never falls back. `/healthz` reports `database: postgres`. `database/migrations/central/0001_init.sql` are deleted; `netcore-api`'s SQLite wrapper is gated behind the `sqlite` feature enabled only by the agent, so `cargo tree -p netcore-central` does not name `rusqlite`. `routes/auth.rs`, `platform.rs`, `billing.rs` and `licensing.rs` are the single set of handlers over `pg.rs`. Login, logout, `me`, password change, user management and audit writes run on PostgreSQL; platform routes serve businesses, routers, audit, support tickets, settings and dashboard; licensing serves plans, licences, the public key and releases; billing serves invoices and payments with idempotent replay, overpayment 409 and gateway 422. Licence and payment writes are one transaction each; invoice numbers allocate under `pg_advisory_xact_lock`. Schema application is opt-in (`NETCORE_CENTRAL_MIGRATE=1`) so a runtime account does not need DDL rights. `scripts/smoke-central.ps1` and the old SQLite smoke are deleted; `scripts/smoke-e2e.ps1` now starts its own throwaway PostgreSQL cluster with `NETCORE_CENTRAL_MIGRATE=0` |
| Central tenant connection and browser gates | `PgDb` holds a second connection that switches to `netcore_app` and verifies `current_user` at startup; a failure means startup fails, not a downgrade. Every business-scoped query opens a transaction, runs `set_config('netcore.business_id', $1, true)` from the authenticated session, executes and commits. Business sessions now read their own dashboard, business, routers, tickets, settings, audit, invoices, users and payments, pay their own invoice, and create or patch users in their own business through the tenant transaction; a request that names another business is forced back to the caller's tenant. Platform-only handlers answer 403. `scripts/smoke-central-pg.ps1` on PostgreSQL 18.1 proves the full surface: auth and users, businesses, routers, tickets, settings, plans, invoice `PCI-2026-00001`, balance 4000 after a 1000 payment, replay returning the original receipt, overpayment 409, `mpesa_stk` 422, unpaid void, a 64-byte licence signature, public key 64 hex, business detail with one professional licence and one subscription, `mrr=250000 outstanding=6500`, a tenant payment leaving balance 2500 with scoped lists, a business-created user forced into its own tenant, cross-tenant 404s, platform-write 403s, and a direct psql RLS proof (bare `netcore_app` 0 invoices; scoped 3 invoices / 1 business / 2 users). `e2e:central` and `e2e:paid` both pass with Central on PostgreSQL (`.ps1 -Playwright -Paid`), zero console errors |
| Phase 7 gate (SQLite removed from Central) | After the deletion and the `netcore-api` `sqlite` feature gate: `cargo fmt --all -- --check` clean, `cargo clippy --workspace --all-targets -- -D warnings` clean, `cargo test --workspace` 66 passed (42 core, 15 api, 5 agent, 4 central), `cargo tree -p netcore-central` does not mention `rusqlite`, and Central was built alone so its binary links no SQLite. `scripts/smoke-central-pg.ps1 -Playwright -Paid` green on PostgreSQL 18.1: full HTTP surface with the direct psql RLS proof, `e2e:central` 1 passed, `e2e:paid` 1 passed. `scripts/smoke-e2e.ps1` green on its own throwaway cluster: Central reports `database=postgres`, licence verified offline, CLI payment and backup, hotspot created under the paid licence. Harness fix: `smoke-central-pg.ps1` invokes npm through a helper so a native stderr line cannot abort the gate under the Stop preference; only the exit code is judged |
| Definer authentication (post-port hardening) | Login, session resolution, logout and password change run on the tenant connection as `netcore_app` through eight `SECURITY DEFINER` functions in `database/migrations/central/0002_auth_functions.postgres.sql`, owned by `netcore_auth` (`NOLOGIN`, `BYPASSRLS`), `search_path` pinned to `pg_catalog`, `EXECUTE` revoked from `PUBLIC` and granted only to `netcore_app` by `postgres_bootstrap.sql`. `PgDb` calls them on the tenant connection; the platform connection serves no authentication query. `PgDb::connect` verifies all eight resolve and are executable by `netcore_app` and fails startup otherwise; `apply_schema` applies 0002 after 0001. All harnesses (`test-postgres-rls`, `smoke-central-pg`, `smoke-e2e`) and both CI jobs now apply every `database/migrations/central/*.postgres.sql` in name order before the bootstrap. Gate: RLS suite green (metadata, ownership, `search_path`, privileges, unscoped authenticate/login/user/password/session behaviour, cross-business session refused, password change keeps only the caller's session); fmt clean, clippy `-D warnings` clean, 66 tests pass; a missing definer grant refuses startup with the explicit config message (checked by revoking `EXECUTE` on `netcore_authenticate`). Final binary: `smoke-e2e.ps1` green; `smoke-central-pg.ps1 -Playwright -Paid` green on PostgreSQL 18.1 before a CASE-only rewrite of the startup probe (`e2e:central` 1 passed 1.3m, `e2e:paid` 1 passed 37.6s); after that rewrite the HTTP surface and `e2e:central` passed (2.4m) in the combined run, `e2e:paid` hit its 90s timeout at the payment click while host load stretched browser steps, and passed standalone against a fresh PostgreSQL database (1 passed, 1.2m). Two browser timeouts during the gate runs were host-load stalls (90s page creation; 90s budget consumed), not API errors: every API call returned 200 |
| Database TLS and per-role pools | `PgDb` holds two `deadpool-postgres` pools (platform and tenant), sized by `NETCORE_CENTRAL_DB_POOL_SIZE` (default 8, 1..=64), waiting up to `NETCORE_CENTRAL_DB_POOL_TIMEOUT` seconds for a free connection (default 30). Tenant connections run `SET ROLE netcore_app` as they are created unless `NETCORE_CENTRAL_APP_DATABASE_URL` supplies a `netcore_app` login. Transport is rustls (`tokio-postgres-rustls`, ring): roots are the bundled Mozilla set plus `NETCORE_CENTRAL_DATABASE_CA`; verification is always on. `sslmode` is `disable`, `prefer` (default) or `require`; outside `NETCORE_DEV=1` both URLs must set `sslmode=require` or startup fails. `scripts/test-central-tls-pool.ps1` on a throwaway PostgreSQL 18.1 cluster with `ssl = on` and a private OpenSSL CA: production startup with verified TLS (2/2 then 4/4 pooled connections at TLSv1.3); with requests held on an `ACCESS EXCLUSIVE` table lock the tenant pool opened a second connection (3 total: 1 platform + 2 tenant) and the platform pool opened a second (4 total: 2 + 2), and the blocked requests completed with 200 after the lock cleared; startup refused an unknown CA (`UnknownIssuer`), a missing CA file, a platform URL and an app URL without `sslmode=require`, pool size 0, pool timeout 0, and a server with `ssl = off` (`server does not support TLS`); `NETCORE_CENTRAL_APP_DATABASE_URL` had the tenant connection signed in as `netcore_app` (`pg_stat_activity`) with login and `me` working. Gate: `cargo fmt --all -- --check` clean, `cargo build -p netcore-central` OK, clippy `-D warnings` clean, `cargo test --workspace` 66 passed (42 core, 15 api, 5 agent, 4 central), `cargo tree -p netcore-central -i rusqlite` finds no package; `test-postgres-rls.ps1` green; `smoke-e2e.ps1` green; `Cargo.lock` adds only the pool/TLS crates (12 packages added, none removed); `smoke-central-pg.ps1 -Playwright -Paid` green on the pooled binary: HTTP surface green, `e2e:central` 1 passed (2.1m), `e2e:paid` 1 passed (1.8m) |
| Central platform console | `web/central.html` is a second Vite entry over the same design system: sign-in (Central address, username, password), Overview, Businesses, BusinessDetail, Plans, Licences, Billing, Payments, Routers, Support, Users, Audit, Settings. `npm run e2e:central` runs Playwright against the real `netcore-central` binary (ports 19094/4174) and the built console. It signs in through the form, onboards a business, creates a Professional plan, issues and downloads a signed licence (asserts a 128-hex signature and the offline claims), invoices Ksh 5,000, records a manual payment to zero balance, reads and resolves a support ticket body, creates a business admin, reloads to prove a setting persisted, and finds `license.issued` and `invoice.payment_recorded` in the audit log. Zero console errors; local run 2.0m |
| Central defect fixed: issue response shape | `POST /licenses` returned only `{id, claims, signature}` while `GET /licenses/:id` returns the full row. The console set that object as the selected licence and rendered `<Badge value={selected.status}>`; `undefined.replace` threw during render and React unmounted the whole page. The endpoint now returns the same shape as the GET, and `Badge` returns nothing for an absent value instead of crashing. Caught by the Central browser suite (blank screenshot, trace page error `Cannot read properties of undefined (reading 'replace')`) |
| Central defect fixed: Settings draft wiped by mount-time load | `Settings.tsx` cleared the edit draft (`setEdits({})`) inside `load()`, which runs on mount. The initial `GET /settings` could resolve after the operator started typing and silently reset the draft, leaving `Save` disabled (`Save 0 change(s)`) — the Central browser suite timed out 180s at that click. `load()` no longer touches the draft; it clears only after a successful save. The spec now waits for the seeded `platform_currency` row before typing. Re-run `e2e:central` 1 passed (2.1m) |
| Central defect fixed: business detail 500 | `GET /businesses/:id` selected `edition` from `licenses` instead of joining `subscription_plans`, producing `no such column: edition`. Now joins and returns licence, subscriptions and routers |
| API defect fixed: numeric query strings | `#[serde(flatten)] Page` rejected `?limit=200` with `invalid type: string "200", expected i64`, affecting `/businesses`, `/invoices`, `/payments` and `/routers`. Added an integer-or-string deserializer and three unit tests |
| Paid suite scoped | `playwright.config.ts` now matches `paid-console.spec.ts` only, so `e2e:paid` does not sweep in the Central spec, which needs its own harness and state file |
| PostgreSQL schema and RLS | `scripts/test-postgres-rls.ps1` on PostgreSQL 18.1 for Windows: throwaway cluster, every migration applied (0001 schema, 0002 auth functions), bootstrap creates `netcore_app` (RLS), `netcore_platform` (`BYPASSRLS`) and `netcore_auth` (`NOLOGIN`, `BYPASSRLS`, owns the definer functions). The suite proves tenant A sees only its own business, invoice, payment, user, session, licence and audit rows; cannot read or update B's invoice by id; cannot insert a row for B; duplicate idempotency keys are refused inside one business but allowed across two; a licence cannot attach to another business's subscription; a second active licence is refused; a payment cannot reference another business's invoice; an unscoped app session sees nothing on direct table access; the platform role sees every tenant. It also asserts each auth function is `SECURITY DEFINER`, owned by `netcore_auth`, pinned to `search_path = pg_catalog`, executable by `netcore_app` and not by `PUBLIC`, and works unscoped: resolves a business and a platform session, refuses a session claiming another business, refuses an unknown user, revokes on logout, and changes a password while keeping only the caller's session. Rolled back, so no residue |
| Host facts | `ENVIRONMENT-REPORT.md`; probed, not assumed |
| Rust toolchain | `rustc 1.100.1` GNU host; MinGW-w64 16.2.0 at `%USERPROFILE%\.netcore-toolchain\mingw` supplies `dlltool` and the C compiler for `rusqlite` |
| Node toolchain | `node v26.14.0`, `npm 11.21.3` (portable, no system install) |
| Git | portable 2.56.1; repository initialised, first commit `8d6e17e`, later milestones recorded in `git log` |

## Built and compiled, not yet verified end to end

- Backups: encryption, tamper rejection and dump/restore round-trips pass as
  unit tests, and the CLI exports a real encrypted file. Restoring a file
  taken from a real router has not been done.
- Linux system adapter: compiled, never executed. Only the mock adapter has
  served requests on this host.
- PostgreSQL CI jobs: `.github/workflows/ci.yml` has a `postgres` job that
  applies the schema and runs the RLS suite against a `postgres:18` service,
  and a `console` job that provisions a `postgres:18` service, creates a
  separate database per Playwright suite with the schema and role bootstrap,
  and runs both browser suites with `NETCORE_CENTRAL_DATABASE_URL`. Neither
  job has executed on a runner yet; the local Windows runs are the evidence
  above.
- Central in production conditions: verified TLS and per-role connection pools
  are proven on a throwaway cluster (`scripts/test-central-tls-pool.ps1`), and
  production mode (`NETCORE_DEV` unset) refuses database URLs without
  `sslmode=require`. Authentication runs as `netcore_app` through the
  `netcore_auth` definer functions on the tenant pool; platform staff operations
  and audit writes use the platform pool. No production deployment or
  sustained-load pool sizing has been run; see `docs/CENTRAL-POSTGRES-PORT.md`.
- nginx on OpenWrt: the shipped directives were executed on nginx 1.30.9 for
  Windows with the same locations and proxy rules. The OpenWrt package build,
  `user nobody nogroup`, and the `/www/netcore` installation path have not
  run on a router.

## Not built

- No bootable image exists in this tree. The ImageBuilder script and CI
  workflow are written; neither has run.
- Windows manager (Tauri): source not yet written; the local installer build
  is blocked on the host (see below).
- CI: the `postgres:18` and `console` jobs are written but have never run on a
  runner.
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
   business's invoice gets 404, not a payment. PostgreSQL enforces the same
   rule again with row-level security; the suite proves an unscoped session
   sees zero rows and a scoped session cannot write outside its tenant.
6. Backups are encrypted with Argon2id-derived XChaCha20-Poly1305 keys. There
   is no unencrypted export that contains password hashes.
7. A licence is valid only when its Ed25519 signature verifies. Central
   refuses to issue one without a signing key rather than inventing a
   placeholder.
8. The console reports what the API says. Community shows "signature not
   required", a mock adapter says "mock"; nothing is labelled active that was
   not verified.

## Next

1. Run the `postgres` and `console` CI jobs (RLS plus both Playwright suites)
   on a Linux runner and record the first green result. No remote is
   configured here, so the jobs are written and not yet executed.
2. Run the image workflow on a Linux runner, boot the result, and record the
   checksum and boot log here.
3. Write the Tauri Windows manager source. Building the installer stays
   blocked on this host (no MSVC/WebView2, no elevation).
