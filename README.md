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
  backend/            Rust workspace: core domain, router API, Central API, CLI
  web-dashboard/      React + TypeScript dashboard served by the router
  windows-manager/    Tauri 2 desktop application
  netcore-central/    Central frontend (Vite/React) and deployment assets
  firmware/           OpenWrt ImageBuilder config, overlay, build scripts
  installer/          Live/install/recovery flow and first-boot wizard
  branding/           Original SVG identity, tokens, wallpapers
  database/           Migrations and seeds for SQLite and PostgreSQL
  scripts/            Build, test, package
  tests/              Cross-crate integration, security, billing, boot tests
  documentation/      Manuals, API reference, security, development
  releases/           Build artifacts and checksums (generated)
```

## Build

Prerequisites and the exact commands are in `documentation/development/build.md`.
Short version on a Linux host:

```bash
./scripts/build-packages.sh     # backend + CLI
./scripts/build-dashboard.sh    # web bundle
./scripts/build-iso.sh          # OpenWrt ImageBuilder → ISO/IMG
./scripts/run-tests.sh          # unit + integration
./scripts/package-release.sh    # checksums + release tree
```

On Windows without elevation, the Rust backend, CLI and dashboard can be built
and tested; the OS image cannot. See `ENVIRONMENT-REPORT.md`.

## Editions and licensing

Core router functionality is never licensed, never expires and never depends
on a network call. Paid modules are separately compiled services gated by
signed entitlements. Details: `LICENSES.md`, `documentation/security/licensing.md`.

## Status

`DEVELOPMENT-STATUS.md` is the single source of truth for what works, what is
blocked and what still needs hardware. Read it before believing any claim in
this README.

## Legal

NetCore OS is an independent product. It is not affiliated with, endorsed by,
or compatible with MikroTik RouterOS or WinBox. OpenWrt is used under its
licence; see `LICENSES.md`.
