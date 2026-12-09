# NETCORE OS — Architecture

> YOUR NETWORK. OUR FOCUS.

This document describes the shape of the system as built, not as imagined.
Anything marked **(not yet built)** or **(blocked)** is tracked in
`DEVELOPMENT-STATUS.md` with the reason and the next action.

---

## 1. Five products, one contract

| Product | Code | Ships as | Runtime |
|---|---|---|---|
| NetCore OS Router | `backend/`, `firmware/`, `router-services/` | x86-64 image | OpenWrt 24.10.x + Rust |
| NetCore Web | `web-dashboard/` | static bundle in the image | React 18 + Vite |
| NetCore OS Manager | `windows-manager/` | `NetCore-OS-Manager-Setup.exe` | Tauri 2 + React |
| NetCore Central | `netcore-central/`, `backend/crates/netcore-central` | SaaS deployment | Rust + PostgreSQL |
| NetCore ISP Billing | `backend/crates/netcore-agent`, `isp-billing/` | part of the router + Central | Rust + SQLite/PostgreSQL |

The shared contract is three things:

1. **`netcore-core`** — domain types and rules (money, billing lifecycle,
   invoices, payments, licences, RBAC). Both binaries depend on it, so the
   router and Central cannot disagree about what "expired" or "paid" means.
2. **OpenAPI 3.1** — `documentation/api/openapi.yaml`, the only description
   of the HTTP surface.
3. **Signed licences** — Ed25519 claims, verified offline.

## 2. Router data flow

```text
browser / Windows Manager
        │ HTTPS (443)  REST + WebSocket
        ▼
┌──────────────────────────────────────────────┐
│ netcore-agent (Rust, axum)                   │
│  auth · RBAC · audit · rate limit            │
│  billing engine (SQLite, WAL)                │
│  licence verifier (Ed25519 public key only)  │
└───────┬───────────────┬──────────────────────┘
        │ SystemAdapter │ Repository
        ▼               ▼
   uci / ubus /       SQLite
   nft / ip / tc      /var/lib/netcore/netcore.db
        │
        ▼
   Linux kernel: netfilter, nftables, dnsmasq,
   pppd, hostapd, WireGuard, FreeRADIUS
```

### SystemAdapter

All kernel-touching operations go through the `SystemAdapter` trait
(`backend/crates/netcore-agent/src/system/`). Two implementations exist:

- `UciSystem` — issues real `uci`, `ubus`, `nft`, `ip`, `tc` and `wg`
  commands. Used on the router.
- `MockSystem` — deterministic in-memory implementation used by tests and by
  developer machines. It never claims to be a router; the API reports
  `"system": "mock"` in `/api/v1/system/info` so no UI can mistake it for
  production data.

The adapter boundary is what makes the dashboard testable without hardware,
and what keeps the API honest: a feature that is not implemented in the
adapter returns 501, not a fabricated value.

## 3. Configuration ownership

| Layer | Owns | Never owns |
|---|---|---|
| UCI | interfaces, DHCP, firewall zones, rules | subscribers, invoices |
| SQLite | subscribers, packages, invoices, payments, audits | kernel state |
| Central PostgreSQL | businesses, plans, licences, router registry | subscriber data (unless Enterprise central subscribers is enabled and authorized) |

The router is the source of truth for its own network state. Central is the
source of truth for commercial state. A Central outage cannot stop routing,
DHCP, DNS or firewall operation.

## 4. Licensing

```text
Central (private key)                 Router (public key only)
  LicenseClaims ──sign──▶ SignedLicense ──verify──▶ Entitlements
                                                   │
                                    core features ─┴─ always allowed
                                    paid modules ──── gated
```

- Core features (`core_network`, `firewall`, `dhcp_dns`, `vpn`, `monitoring`)
  are hard-coded as always entitled. There is no code path that revokes them.
- Expiry affects paid modules and Central-dependent services only.
- `grace_days` is part of the signed claims; the router cannot extend it
  locally without breaking the signature.
- The private key exists only in the Central deployment's secret store. It is
  never written into an image, repository or router filesystem.

## 5. Multi-tenancy (Central)

Every business-scoped row carries `business_id`. Enforcement is layered:

1. **Session** — the token contains `business_id` and `role`.
2. **Middleware** — rejects any request whose path/body tenant differs from
   the session tenant, except for platform roles.
3. **Query layer** — every statement includes `business_id = ?`; repository
   functions cannot be called without a tenant context.
4. **Database** — PostgreSQL row-level security policies on business tables
   as a final backstop (schema in `database/migrations/central`).
5. **Tests** — `tests/integration/tenant_isolation.rs` attempts cross-tenant
   reads and writes and asserts 404/403, never 200.

## 6. Payments

Two completely separate configurations:

| | Platform owner | ISP |
|---|---|---|
| Purpose | subscription payments for Professional/Enterprise | subscriber internet payments |
| Credentials | `NETCORE_PAYWAVE_*` in Central's secret store | per-business, encrypted at rest |
| Ledger | `platform_payments` | `payments` |
| Callback path | `/api/v1/platform/payments/callback` | `/api/v1/billing/payments/callback` |

Rules encoded in `netcore-core::payments`:

- A browser redirect never confirms a payment.
- Confirmation requires a server-to-server verification response whose
  amount equals the intent amount.
- `(tenant, gateway, external_ref)` and `(tenant, idempotency_key)` are
  unique. Replays return the original record, never a second credit.
- Electronic payments cannot be confirmed by the manual path.

Live gateway calls are disabled unless credentials are present. Without them
the adapter returns `503 gateway_not_configured`; it does not simulate success.

## 7. Images

Built with the OpenWrt **ImageBuilder**, not a full buildroot compile.

```text
firmware/openwrt/
  VERSION                 pinned release + checksums
  imagebuilder/           downloaded by script, gitignored
  configs/x86_64.seed     kernel/driver selection
  packages.txt            package manifest
  files/                  overlay: branding, netcore CLI, init, first boot
  scripts/build-image.sh  reproducible build (Linux)
```

Outputs: `NETCORE-OS-1.0-x86_64.iso`, `.img`, `-combined.img.gz`, plus
`sha256sums.txt`. BIOS and UEFI both supported by the OpenWrt x86/64 GRUB
image; live mode is the ISO's default, permanent install via the installer
flow in `installer/`.

## 8. Security model

- Argon2id password hashing; per-user salt; no plaintext recovery.
- Session tokens: HMAC-SHA256, short TTL, stored as hashes, revocable.
- RBAC matrix in `netcore-core::rbac`, tested.
- Rate limiting on auth endpoints; lockout after repeated failures.
- Audit log is append-only in the API; no delete endpoint exists.
- Secrets from environment or encrypted file; never committed.
- HTTPS terminated by the router's web server; HSTS on.
- Update packages signed; licence signatures verified offline.
- Backup archives encrypted with a key derived from an operator passphrase.

## 9. Deliberate non-goals

- No WinBox compatibility, no RouterOS binaries, no proprietary assets.
- No fabricated router statistics. The mock adapter is labelled.
- No unverified throughput claims. Performance figures require hardware
  testing and are reported only when measured.
