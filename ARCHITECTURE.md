# NETCORE OS — Architecture

> YOUR NETWORK. OUR FOCUS.

This document describes the shape of the system as it exists in this tree.
Anything not built is named as such; `DEVELOPMENT-STATUS.md` is the ledger.

## 1. Products

| Product | Code | State |
|---|---|---|
| NetCore OS Router | `backend/crates/netcore-agent`, `openwrt/` | source complete, builds and passes tests on Windows; the musl cross-build is wired into the manual `image` workflow, which has not run yet; not booted on hardware |
| NetCore Console | `web/` | source complete; Vite build |
| NetCore Central | `backend/crates/netcore-central` | source complete; PostgreSQL schema, not deployed |
| NetCore CLI | `backend/crates/netcore-cli` | source complete |
| NetCore OS Manager (Windows) | `manager/` (Tauri 2 shell, React UI), `backend/crates/netcore-manager-core` | source complete; core crate built and tested in the workspace; UI and Tauri shell built with the GNU Rust host and WebView2; debug NSIS installer produced (unsigned); not tested on a clean machine or against a hardware router |

The shared contract is two things:

1. **`netcore-core`** — money, billing lifecycle, invoices, payments,
   licences, RBAC. Both services depend on it, so the router and Central
   cannot disagree about what "paid" or "expired" means.
2. **Signed licences** — Ed25519 claims, verified offline by the router.

The HTTP surface is documented in `docs/API.md`. It is prose, not an
OpenAPI file; no OpenAPI document exists yet.

## 2. Router data flow

```text
browser
   │ HTTP (LAN)  REST + WebSocket
   ▼
nginx  ── static /www/netcore
   │  proxy /api/ → 127.0.0.1:8080
   ▼
netcore-agent (Rust, axum)
   auth · RBAC · audit · rate limit
   billing engine (SQLite, WAL)
   licence verifier (Ed25519 public key only)
   │
   ├── SystemAdapter ──► uci / ip / nft / tc / wg
   └── SQLite ─────────► /etc/netcore/netcore.db
```

### SystemAdapter

All kernel-touching operations go through the `SystemAdapter` trait
(`backend/crates/netcore-agent/src/system/mod.rs`). Two implementations:

- `LinuxSystem` — issues real `uci`, `ip`, `nft`, `tc` and `wg` commands.
  Compiled on Linux; not runtime-tested on this Windows host.
- `MockSystem` — deterministic in-memory implementation for development and
  tests. It changes no kernel state. The API reports `"adapter": "mock"` in
  `/api/v1/system/status` and `/api/v1/interfaces`, so no screen can mistake
  it for production data.

An operation the adapter cannot perform returns 501, not a fabricated value.

## 3. Configuration ownership

| Layer | Owns | Never owns |
|---|---|---|
| UCI | interfaces, DHCP, firewall zones, rules | subscribers, invoices |
| Router SQLite | subscribers, packages, invoices, payments, audit | kernel state |
| Central database | businesses, plans, licences, router registry, platform invoices | subscriber data |

The router is the source of truth for its own network state. Central is the
source of truth for commercial state. A Central outage cannot stop routing,
DHCP, DNS or firewall operation.

Central runs only on PostgreSQL. `NETCORE_CENTRAL_DATABASE_URL` is required and
an absent or unreachable URL fails startup; the SQLite Central path was removed
in phase 7 (the router keeps SQLite). Platform staff are served on a `BYPASSRLS`
connection; business sessions and authentication run on a second connection as
`netcore_app`, with the tenant set transaction-locally from the authenticated
session, and read their own businesses, routers, tickets, audit, invoices,
payments and users. Authentication calls narrow `SECURITY DEFINER` functions
owned by `netcore_auth`, so the login path does not use the platform
connection. Both HTTP and browser suites run against it. Remaining caveats —
database TLS, pooling and a CI run — are named in
`docs/CENTRAL-POSTGRES-PORT.md`.

## 4. Licensing

```text
Central (private key)                 Router (public key only)
  LicenseClaims ──sign──▶ SignedLicense ──verify──▶ Entitlements
                                                   │
                                    core features ─┴─ always allowed
                                    paid modules ──── gated
```

- Core features (`core_network`, `firewall`, `dhcp_dns`, `vpn`, `monitoring`)
  are hard-coded as always entitled in `Entitlements::has`. There is no code
  path that revokes them.
- Expiry affects paid modules only, after the signed `grace_days` window.
- The private key is read from `NETCORE_LICENSE_SIGNING_KEY` in the Central
  process. It is never written into the repository, an image or a router.
- Without a key, Central refuses to issue a licence with 503. It does not
  invent a signature.
- The matching public key is served by `GET /api/v1/license-public-key`, so a
  router is provisioned from the platform rather than from a copied constant.
  It is public by design: verification is offline and needs no shared secret.

## 5. Multi-tenancy (Central)

Every business-scoped row carries `business_id`. Enforcement as built:

1. **Session** — the token carries the tenant (`platform` or a business id).
2. **Scope** — `AppState::scope` decides, once per request, whether the caller
   may see all businesses or exactly one. Every query takes its value from
   there.
3. **Lookups** — a cross-business request returns 404, not 403, so the caller
   learns nothing about whether the row exists.
4. **Tests** — unit tests in `netcore-central/src/state.rs` assert the scope
   matrix and that a business role cannot pass a platform permission.

The PostgreSQL schema carries the same isolation as row-level security:
`netcore_app` is scoped by `current_setting('netcore.business_id')`,
`netcore_platform` holds `BYPASSRLS`, and an unscoped session sees zero rows
on direct table access. `scripts/test-postgres-rls.ps1` proves the policies on
PostgreSQL 18.1, including blocked cross-tenant writes and composite foreign
keys. The service serves every Central route on PostgreSQL: platform sessions
use the platform pool, business sessions use the `netcore_app` pool and set
the tenant inside each transaction. Both are `deadpool-postgres` pools (size
`NETCORE_CENTRAL_DB_POOL_SIZE`, default 8 per role) connecting through rustls
with verified server certificates (bundled Mozilla roots plus optional
`NETCORE_CENTRAL_DATABASE_CA`); outside `NETCORE_DEV=1` both database URLs
must set `sslmode=require` or startup fails. Authentication — login
lookup, session resolution, logout, password change, `me` — runs as
`netcore_app` through eight narrow `SECURITY DEFINER` functions owned by
`netcore_auth` (`NOLOGIN`, `BYPASSRLS`; `search_path` pinned to `pg_catalog`;
`EXECUTE` granted only to `netcore_app`), so the login path does not ride on
`BYPASSRLS`. Business-reachable handlers keep an explicit `business_id` filter
as the second check; platform-only handlers answer 403. It is keyed by the
verified token identity and takes no tenant from the request.
`scripts/smoke-central-pg.ps1` drives both audiences, proves with a bare
`netcore_app` session that an unscoped connection reads zero rows, and runs
both Playwright suites with Central on PostgreSQL.

## 6. Payments

Two separate configurations, and neither ships live:

| | Platform owner | ISP |
|---|---|---|
| Purpose | ISP subscriptions | subscriber internet payments |
| Ledger | `platform_payments` | `payments` |
| Gateway | none configured | none configured |

Rules encoded in `netcore-core::payments` and enforced by the routes:

- A browser redirect never confirms a payment.
- Confirmation requires a server-side verification response whose amount
  equals the intent amount.
- `(tenant, idempotency_key)` is unique. A replay returns the original
  receipt, never a second credit.
- The manual endpoint accepts `cash`, `bank_transfer` and `mpesa_manual`
  only. `mpesa_stk` and `paywave` return 422
  `gateway_verification_required`.
- Overpayment is rejected, not clamped.

No gateway adapter is shipped enabled, because no merchant credentials or
provider contracts exist. There are no callback routes pretending to receive
provider traffic.

## 7. Images

Built with the OpenWrt **ImageBuilder**, not a full buildroot compile (this
host has 4 GB RAM and 2 cores; a buildroot compile is not realistic).

```text
openwrt/
  imagebuilder/build.sh      fetch, verify, assemble, sign
  overlay/                   procd init, uci-defaults, nginx config
  package/netcore-agent/     SDK package Makefile
  overlay/etc/nginx/         console + /api proxy
```

The agent is cross-compiled as a static musl binary and baked into the
overlay; the console bundle goes to `/www/netcore`. The ImageBuilder script
refuses to run on anything but Linux and refuses to build if the agent binary
is missing or not an ELF.

No image is stored in this tree. The manual CI workflow
(`.github/workflows/image.yml`) builds the images on a Linux runner. Run #6
(`51277155059`, commit `b14f592`) produced six `.img.gz` files for x86/64
generic (ext4 and squashfs; combined, combined-efi and rootfs), each accepted
by the verify step only when `gzip -t` passes or exits 2 with
`decompression OK, trailing garbage ignored` (OpenWrt sysupgrade metadata)
and the final 16-byte trailer starts with `FWx0`. The artifact
`netcore-os-image` carries the files; per-file checksums are recorded in
`releases/openwrt/24.10.0-x86-64-SHA256SUMS.txt`. The workflow does not boot
the images; boot verification is still outstanding.

## 8. Security model

- Argon2id password hashing; per-user salt; no plaintext recovery.
- Session tokens: HMAC-SHA256, short TTL, stored as hashes, revocable; the
  role is re-read from the database on every request.
- RBAC matrix in `netcore-core::rbac`.
- Login rate limiting with source lockout.
- Audit log is append-only in the API; no delete endpoint exists.
- Secrets from environment or a root-only secret file; never committed.
- Licence signatures verified offline; core features never gated.
- Backup archives encrypted with an Argon2id-derived XChaCha20-Poly1305 key.

Gaps, stated rather than papered over:

- The console is served over HTTP on the LAN. TLS termination is not
  configured; do not expose it beyond a trusted network.
- Central's database TLS and per-role pools are proven on a throwaway cluster
  (`scripts/test-central-tls-pool.ps1`), including pool growth under a held
  table lock; pool sizing under sustained production load is untested.
- The manual `image` workflow has not run yet; CI run #1 passed all six jobs
  in `.github/workflows/ci.yml`.
- The update client (signed manifests) is a stub: `/updates/check` returns
  501.
- MFA columns exist in the schema; no MFA flow is implemented.

## 9. Deliberate non-goals

- No WinBox compatibility, no RouterOS binaries, no proprietary assets.
- No fabricated router statistics. The mock adapter is labelled in the API.
- No unverified throughput claims. Performance figures require hardware
  testing and are reported only when measured.
- No fake payment confirmations, no guessed third-party endpoints.
