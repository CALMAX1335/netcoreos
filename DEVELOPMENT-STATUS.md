# Development status

Last updated: 2026-12-12. This file is the honest ledger. If something is
not built, tested, or booted, it says so.

## Verified working

| Area | Evidence |
| --- | --- |
| Rust workspace builds | `cargo build --workspace` finished; `netcore-agent.exe`, `netcore-central.exe`, `netcore.exe` produced |
| Unit tests | `cargo test --workspace` — 66 passed, 0 failed: 42 core, 15 api, 5 agent, 4 central |
| Clippy | `cargo clippy --workspace --all-targets -- -D warnings` finished with no warnings |
| Formatting | `cargo fmt --all -- --check` clean (rustfmt 1.11.0) |
| Agent HTTP smoke | `scripts/smoke-agent.ps1` against the built binary: health, wrong password rejected 401, login, `/auth/me` reports Community on the mock adapter, interfaces and status readable, a paid module refused 403 `feature_not_entitled`, anonymous request rejected 401, logout revokes the session |
| Central HTTP smoke | `scripts/smoke-central.ps1` against the built binary and a throwaway SQLite file: owner login, plan, two businesses, invoice, manual payment, idempotent replay, overpayment refused 409, `mpesa_stk` refused 422, second business gets 404 on the first business's invoice read and payment, licence issued with a 64-byte Ed25519 signature. Also proves the public-key shape (ed25519, 64 hex), business detail returns `licence=professional subscriptions=1`, dashboard totals (`mrr=250000 outstanding=4000`), a settings write/read round-trip, a support ticket body read and resolution, and a cross-tenant ticket read refused 404 |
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
| Auth seam for the Postgres port | `netcore_api::auth::AuthStore` asks for a session row and a user row (`SessionRecord` / `UserRecord`, booleans already converted) instead of handing out `&Db`; the methods are async because a network database cannot block the request thread. `authenticate()` and the `AuthUser` extractor contain no SQL. Five unit tests drive the extractor with a fake store: live session accepted, revoked 401, expired 401, disabled 403, and a changed stored role applied immediately over the token. The agent implements the trait against SQLite; Central dispatches to SQLite or PostgreSQL from the same extractor |
| Central PostgreSQL backend, phases 1–4 | `NETCORE_CENTRAL_DATABASE_URL` switches `netcore-central` to PostgreSQL; absent keeps SQLite. An unreachable URL fails startup, never falls back. `/healthz` reports `database: postgres` or `sqlite`. Login, logout, `me`, password change, user list/create/patch and audit writes run on PostgreSQL through `pg.rs` and `routes/auth_pg.rs`. `routes/platform_pg.rs` serves businesses (create/list/detail/patch/status), routers, audit, support tickets, settings and dashboard. `routes/licensing_pg.rs` serves plans, licences (issue/list/detail/revoke), the public key and releases; `routes/billing_pg.rs` serves invoices (issue/list/detail/void) and payments (record/list), with idempotent replay, overpayment 409 and gateway 422. Every route is registered on both backends and each handler dispatches on `state.pg` before touching SQLite. Licence writes and payment writes are one transaction each; invoice numbers allocate under `pg_advisory_xact_lock`. Business-scope requests answer HTTP 501 `business_scope_not_ported` rather than reading rows through the BYPASSRLS connection. Schema application is opt-in (`NETCORE_CENTRAL_MIGRATE=1`) so a runtime account does not need DDL rights. `scripts/smoke-central-pg.ps1` on PostgreSQL 18.1 proves the auth/user surface, the platform surface, plans, invoice `PCI-2026-00001`, balance 4000 after a 1000 payment, replay returning the original receipt, both refusals, unpaid void, a 64-byte licence signature, public key 64 hex, business detail with one professional licence and one subscription, `mrr=250000 outstanding=4000`, the 501 business boundary and audit rows written in Postgres. `smoke-central.ps1`, both Playwright suites and 66 unit tests stay green |
| Central defect fixed: ticket scope assertion | `scripts/smoke-central.ps1` read `$ticket.id` before creating the ticket, so the cross-tenant ticket check requested an empty id and passed for the wrong reason. The ticket is now created before the check, and the 404 is against a real ticket id |
| Central platform console | `web/central.html` is a second Vite entry over the same design system: sign-in (Central address, username, password), Overview, Businesses, BusinessDetail, Plans, Licences, Billing, Payments, Routers, Support, Users, Audit, Settings. `npm run e2e:central` runs Playwright against the real `netcore-central` binary (ports 19094/4174) and the built console. It signs in through the form, onboards a business, creates a Professional plan, issues and downloads a signed licence (asserts a 128-hex signature and the offline claims), invoices Ksh 5,000, records a manual payment to zero balance, reads and resolves a support ticket body, creates a business admin, reloads to prove a setting persisted, and finds `license.issued` and `invoice.payment_recorded` in the audit log. Zero console errors; local run 2.0m |
| Central defect fixed: issue response shape | `POST /licenses` returned only `{id, claims, signature}` while `GET /licenses/:id` returns the full row. The console set that object as the selected licence and rendered `<Badge value={selected.status}>`; `undefined.replace` threw during render and React unmounted the whole page. The endpoint now returns the same shape as the GET, and `Badge` returns nothing for an absent value instead of crashing. Caught by the Central browser suite (blank screenshot, trace page error `Cannot read properties of undefined (reading 'replace')`) |
| Central defect fixed: business detail 500 | `GET /businesses/:id` selected `edition` from `licenses` instead of joining `subscription_plans`, producing `no such column: edition`. Now joins and returns licence, subscriptions and routers |
| API defect fixed: numeric query strings | `#[serde(flatten)] Page` rejected `?limit=200` with `invalid type: string "200", expected i64`, affecting `/businesses`, `/invoices`, `/payments` and `/routers`. Added an integer-or-string deserializer and three unit tests |
| Paid suite scoped | `playwright.config.ts` now matches `paid-console.spec.ts` only, so `e2e:paid` does not sweep in the Central spec, which needs its own harness and state file |
| PostgreSQL schema and RLS | `scripts/test-postgres-rls.ps1` on PostgreSQL 18.1 for Windows: throwaway cluster, schema applied, `netcore_app` (RLS) and `netcore_platform` (`BYPASSRLS`) created. The suite proves tenant A sees only its own business, invoice, payment, user, session, licence and audit rows; cannot read or update B's invoice by id; cannot insert a row for B; duplicate idempotency keys are refused inside one business but allowed across two; a licence cannot attach to another business's subscription; a second active licence is refused; a payment cannot reference another business's invoice; an unscoped app session sees nothing; the platform role sees every tenant. Rolled back, so no residue |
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
- PostgreSQL CI job: `.github/workflows/ci.yml` has a `postgres` job that
  applies the schema and runs the RLS suite against a `postgres:18` service.
  It has not executed on a runner yet; the local Windows run is the evidence
  above.
- Console CI job: the `console` job builds the services and runs both
  Playwright suites (router console and Central platform console) on Ubuntu.
  It has not executed on a runner; the local Windows runs are the evidence
  above.
- nginx on OpenWrt: the shipped directives were executed on nginx 1.30.9 for
  Windows with the same locations and proxy rules. The OpenWrt package build,
  `user nobody nogroup`, and the `/www/netcore` installation path have not
  run on a router.

## Not built

- No bootable image exists in this tree. The ImageBuilder script and CI
  workflow are written; neither has run.
- Windows manager (Tauri): source not yet written; the local installer build
  is blocked on the host (see below).
- `netcore-central` serves its whole API on PostgreSQL when
  `NETCORE_CENTRAL_DATABASE_URL` is set, but only to platform staff today.
  Billing, licensing, plans and platform operations are ported and gated;
  business-scope requests answer 501 `business_scope_not_ported` until the
  `netcore_app` tenant pool lands. The SQLite path still serves the full
  product and remains the default. Central must not be described as
  Postgres-backed until the tenant path and both browser suites run against
  the database. The plan, the measured surface, the RLS constraint and the
  phased gates live in `docs/CENTRAL-POSTGRES-PORT.md`.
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
   business's invoice gets 404, not a payment. The PostgreSQL target adds
   row-level security as a second line; the suite proves an unscoped session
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

1. Execute phase 5 of `docs/CENTRAL-POSTGRES-PORT.md`: add the `netcore_app`
   pool, `SET LOCAL netcore.business_id` per business request from the
   authenticated session, and run the isolation suite through the service, not
   only through psql. Then run both Playwright suites against a Postgres-backed
   Central.
2. Run the image workflow on a Linux runner, boot the result, and record the
   checksum and boot log here.
3. Write the Tauri Windows manager source. Building the installer stays
   blocked on this host (no MSVC/WebView2, no elevation).
4. Run the `console` CI job (both Playwright suites) on a Linux runner and
   record its first green result. No remote is configured here, so the job is
   written and not yet executed.
