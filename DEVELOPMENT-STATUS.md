# Development status

Last updated: 2026-12-09. This file is the honest ledger. If something is
not built, tested, or booted, it says so.

## Verified working

| Area | Evidence |
| --- | --- |
| Domain model (billing, invoices, payments, licences, RBAC) | `cargo test -p netcore-core` — pending first green run on this host |
| Host facts | `ENVIRONMENT-REPORT.md`; probed, not assumed |
| Rust toolchain | `rustc 1.100.1` GNU host, links and runs a test binary |
| Node toolchain | `node v26.14.0`, `npm 11.21.3` (portable, no system install) |
| Git | portable 2.56.1 |

The table above will be tightened as each row gains a recorded command and
its output. Nothing in this repository claims a build that has not run.

## Built, not yet verified by execution

- `netcore-core`: money, billing lifecycle, invoices, payment verification
  and idempotency, Ed25519 licences and entitlements, RBAC. Unit tests are
  written; they have not yet run to green on this machine.
- `netcore-api`: config, SQLite handle, migrations, Argon2 hashing, HMAC
  session tokens, request authentication, login rate limiter, error
  envelope.
- `netcore-agent`: HTTP service, all route modules, mock and Linux system
  adapters, encrypted backup and restore.
- `netcore-cli`, `netcore-central`: scaffolds. See "Not built".

## Not built

- `netcore-central` is a placeholder binary. The schema exists
  (`database/migrations/central/0001_init.sql`), the service does not.
- `netcore-cli` is a placeholder binary.
- Web dashboard: not yet written.
- OpenWrt image configuration, overlay and ImageBuilder scripts: not yet
  written.
- Windows manager (Tauri): not yet written; the local installer build is
  blocked on the host (see below).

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
2. Manual confirmation is allowed only for cash and bank transfer, and is
   recorded with the user who did it.
3. Idempotency keys are unique per tenant. A replay returns the original
   receipt; it never credits twice.
4. Community edition never requires activation and never loses core router
   functions, including when a licence expires.
5. Tenant data is scoped by `tenant_id` (router) or `business_id` (Central)
   in every query, not only in the UI.
6. Backups are encrypted with Argon2id-derived XChaCha20-Poly1305 keys. There
   is no unencrypted export that contains password hashes.

## Next

1. First green `cargo test` for `netcore-core` and `netcore-api`.
2. Finish `netcore-agent` compile and request-level tests against the mock
   adapter.
3. Build `netcore-central` (Postgres), then the CLI.
4. Web dashboard with the design tokens in `design-tokens.json`.
5. OpenWrt overlay, ImageBuilder config, CI workflow that produces a signed
   image on a Linux runner.
