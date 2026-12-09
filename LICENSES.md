# Licensing map

NetCore OS is not one product with one switch. It is a free router operating
system plus separately licensed commercial modules. This file states exactly
which licence applies to which part.

## Summary

| Part | Path | Licence | Cost |
| --- | --- | --- | --- |
| Router OS, core stack, agent, API, CLI, web UI | `backend/`, `web/`, `openwrt/` | Apache-2.0 | Free, no key |
| Community edition | whole product, unlicensed | Apache-2.0 | Free, no key, no expiry |
| Professional and Enterprise module source | same crates | Apache-2.0 | Already in the tree |
| Commercial entitlement (activation, support, updates) | issued by Central | Commercial EULA | Paid subscription |
| NetCore Central | `backend/crates/netcore-central/` | Apache-2.0 | Operated by the platform owner |
| Brand assets | `branding/` | All rights reserved | Trademark of NetCore OS |

The source being Apache-2.0 and a module being commercially enabled are two
different things. The licence grants the code; the signed entitlement grants
the right to run paid modules and receive commercial support. No Apache-2.0
right is withdrawn by the EULA.

## What "free" means here

Community edition is not a trial and not crippled:

- Core routing, firewall, DHCP/DNS, WireGuard VPN, monitoring, backup,
  restore, local administration and updates are always available.
- No activation, no licence key, no server contact, no telemetry, no expiry.
- Licence verification is offline and additive. A missing, expired or
  invalid licence can only remove paid modules; it can never remove a core
  capability or block local login. This is enforced in
  `backend/crates/netcore-core/src/license.rs` (`Entitlements::has` returns
  `true` for every core feature before reading the licence at all) and
  asserted in its unit tests.

## Commercial entitlement terms

A commercial entitlement is licensed per business, per edition, with a signed
Ed25519 licence issued by NetCore Central. The licence payload carries:

- edition, enabled features, router limit, admin limit, issue and expiry
- a grace window after expiry, after which paid modules stop and core
  features continue

The private signing key exists only inside Central. The public key is
installed on each router through `NETCORE_LICENSE_PUBKEY`.

## Third-party components

All third-party crates and npm packages remain under their own licences.
Dependency licence texts are not vendored into this tree; generate them with
`cargo deny` or `cargo-about` before a release. Notable components:

- OpenWrt base image — GPL-2.0 and other licences, per package
- Linux kernel — GPL-2.0
- Rust crates — see `Cargo.lock` after the first build
- React, Vite, Tailwind CSS — MIT

The full Apache-2.0 text is in `LICENSE` at the repository root.

## Trademark

"NetCore OS", the marks, and the logo files in `branding/` are not covered
by Apache-2.0. A rebuild may not present itself as an official NetCore OS
release. Use your own branding for derivative distributions.
