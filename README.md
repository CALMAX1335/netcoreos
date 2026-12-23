# NETCORE OS

**YOUR NETWORK. OUR FOCUS.**

NetCore OS is an independent router operating system and ISP management
platform for x86-64 hardware, built on OpenWrt and a Rust service layer.

- **Community** — free to download, boot and install. No key, no activation,
  no expiry. Full router: interfaces, routing, firewall, NAT, DHCP, DNS, VPN.
- **Professional** — adds hotspot, PPPoE, RADIUS, ISP billing, M-Pesa,
  SMS, advanced shaping, remote monitoring.
- **Enterprise** — adds multi-router and multi-branch management, central
  subscribers, advanced audit and API access, HA options.

NetCore Central is the separate SaaS portal the platform operator uses to
manage businesses, plans, licences, routers, SMS credits and revenue.

## Repository

```text
NETCORE-OS/
  backend/            Rust workspace: core domain, router API, Central API, CLI,
                      manager core (request/response logic for the Windows app)
  web/                React + TypeScript console served by the router
  manager/            Windows desktop manager: Tauri 2 shell + React UI
  openwrt/            ImageBuilder script, procd init, first-boot defaults, package Makefile
  branding/           Original SVG identity
  database/           Router (SQLite) and Central (PostgreSQL) schema migrations
  docs/               API reference and install guide
  .github/workflows/  CI and the manual image build
  releases/           Build artifacts and checksums (Windows installer and
                      SHA256SUMS.txt; the installer binary is gitignored)
```

The Windows manager is in `manager/` (Tauri 2 shell and React UI) with its
shared logic in `backend/crates/netcore-manager-core`. On this Windows host
it compiles and links with the GNU Rust toolchain, embeds the UI over Tauri's
custom protocol, and bundles a debug NSIS installer (unsigned). See
`manager/README.md` and `DEVELOPMENT-STATUS.md`.

## Build

Exact commands, including the Windows-without-elevation path, are in
`docs/INSTALL.md`. Short version on a Linux host:

```bash
cd backend && cargo build --release          # agent, Central, CLI
cd web && npm ci && npm run build            # console bundle
./openwrt/imagebuilder/build.sh              # OpenWrt ImageBuilder → IMG/ISO
cargo test --workspace                       # unit and integration tests
```

The agent's HTTP surface can be checked without a router:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/smoke-agent.ps1
```

Smoke scripts exist: `smoke-agent.ps1` (Community router surface on SQLite),
`smoke-central-pg.ps1` (Central on a throwaway PostgreSQL cluster: platform
billing and tenant isolation, with `-Playwright -Paid` for both browser
suites), and `smoke-e2e.ps1` (Central signs a licence, the agent verifies it
offline, paid modules unlock, and the CLI operates the router; it also starts
a throwaway PostgreSQL cluster). `smoke-manager-core.ps1` drives the Windows
manager's agent client (`netcore-manager-core`) against a real agent: health,
login, status, licence, logout and refusal of the revoked token.
`smoke-manager-ui.ps1` drives the built Manager window over WebView2 remote
debugging against a real agent: add router, probe, sign-in, status, licence,
theme, sign-out and remove. `test-manager-installer.ps1` installs the
Manager's NSIS installer silently, launches the installed app once,
uninstalls silently and fails on any residue (files, registry keys, WebView2
profile or shortcuts). Two database tests use throwaway clusters too:
`test-postgres-rls.ps1` (schema, role bootstrap and the RLS and
definer-function suites) and `test-central-tls-pool.ps1` (verified TLS,
per-role connection pools and their startup refusals, with `NETCORE_DEV`
unset). Each uses throwaway directories and process-scoped PowerShell flags.

On Windows without elevation, the Rust backend, CLI and console can be built
and tested; the OS image cannot. See `ENVIRONMENT-REPORT.md` and
`DEVELOPMENT-STATUS.md`.

## Editions and licensing

Core router functionality is never licensed, never expires and never depends
on a network call. Paid modules are separately compiled services gated by
signed entitlements. Details: `LICENSES.md` and `docs/API.md`.

## Status

`DEVELOPMENT-STATUS.md` is the single source of truth for what works, what is
blocked and what still needs hardware. Read it before believing any claim in
this README.

## Legal

NetCore OS is an independent product. It is not affiliated with, endorsed by,
or compatible with MikroTik RouterOS or WinBox. OpenWrt is used under its
licence; see `LICENSES.md`.
