# Installing and running NetCore OS

This guide covers the parts that run on this machine today, and the image
build that needs a Linux host. Nothing here claims a boot test that has not
happened; see `DEVELOPMENT-STATUS.md`.

## 1. Prerequisites

| Tool | Version used here | Notes |
| --- | --- | --- |
| Rust | 1.100.1, `x86_64-pc-windows-gnu` | `rustup` default host on this machine |
| MinGW-w64 | 16.2.0 (WinLibs, UCRT, posix, SEH) | Provides `gcc`, `dlltool`, `ar` for `rusqlite`'s bundled SQLite. On Windows set its `bin` directory first on `PATH`. |
| Node.js | v26.14.0 | `npm` ships with it. `npm.ps1` may be blocked by the execution policy; use `npm.cmd`. |
| PostgreSQL | 18.1 (Windows binaries) | Central's only datastore, plus the smoke gates' throwaway clusters. Default `%TEMP%\netcore-pg\pgsql\bin`; `-PgBin` overrides. |
| Linux host | Ubuntu 24.04 | Required for the OpenWrt ImageBuilder. Not emulated here. |

On Windows:

```powershell
$env:PATH = "C:\Users\<you>\.netcore-toolchain\mingw\mingw64\bin;$env:USERPROFILE\.cargo\bin;" + $env:PATH
$env:CARGO_TARGET_DIR = "D:\netcore-target"   # optional, keeps C: free
```

The GNU host toolchain is deliberate. A GNU-built `netcore-agent.exe` links
against the MinGW runtime, not the MSVC runtime.

## 2. Build the Rust workspace

```bash
cd backend
cargo test --workspace
cargo build --release
```

Binaries land in `target/release/` (or `%CARGO_TARGET_DIR%\release`):
`netcore-agent`, `netcore-central`, `netcore`.

## 3. Run the router agent locally (mock adapter)

The mock adapter is what makes development possible without a router. It
changes no kernel state; reads and writes are simulated and labelled as such.

```bash
export NETCORE_DEV=1                 # ephemeral token secret; never for production
export NETCORE_BIND=127.0.0.1:8080
export NETCORE_DATA_DIR=./devdata
export NETCORE_DB=./devdata/netcore.db
export NETCORE_TENANT=local
./target/release/netcore-agent
```

On first start it creates the schema and, if no user exists, prints the
generated `admin` password once. To choose it yourself, set
`NETCORE_ADMIN_PASSWORD` before the first start. The password is hashed with
Argon2id; it is never written in clear text.

To check the whole HTTP surface end to end, run the smoke test. It starts a
throwaway agent on port 18080, logs in, reads the session, interfaces, system
status and customers, and asserts that an anonymous request is rejected:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/smoke-agent.ps1 `
  -AgentExe .\target\debug\netcore-agent.exe
```

`-ExecutionPolicy Bypass` is process-scoped. The default policy on this host
blocks `.ps1` files outright, which is why the script must be launched this
way; it changes no machine setting.

The Linux adapter is selected on a Linux target. It reads interfaces,
routes and neighbours through `ip`, and network configuration through UCI.
It is compiled but cannot be exercised on this Windows host.

### Licence verification

The agent verifies a commercial licence offline with an Ed25519 public key:

```bash
export NETCORE_LICENSE_PUBKEY=<64 hex chars>
export NETCORE_LICENSE_FILE=/etc/netcore/licence.json
```

`netcore-central` publishes the verifying key at
`GET /api/v1/license-public-key` so provisioning never extracts it from the
platform host. It is a public key, not a secret.

With neither set the agent runs as Community: every core router function is
available and paid modules are refused. That is the intended default.

## 4. Run NetCore Central

Central is the platform operator's service. It has its own PostgreSQL database
and its own payment/SMS configuration; it never reuses a router's credentials.
There is no SQLite backend for Central.

Apply the migrations and role bootstrap as an administrator, in name order:

```bash
for f in database/migrations/central/*.postgres.sql; do
  psql "$ADMIN_DSN" -v ON_ERROR_STOP=1 -f "$f"
done
psql "$ADMIN_DSN" -v ON_ERROR_STOP=1 -f database/tests/postgres_bootstrap.sql
```

Then start the service. Production requires verified TLS, so the URLs carry
`sslmode=require` and the server's CA is supplied as a PEM file:

```bash
export NETCORE_BIND=127.0.0.1:9090
export NETCORE_CENTRAL_DATABASE_URL="postgres://netcore_platform:<password>@db.example.net:5432/netcore_central?sslmode=require"
export NETCORE_CENTRAL_DATABASE_CA=/etc/netcore-central/db-ca.pem   # private CA root(s), when needed
export NETCORE_TOKEN_SECRET="$(openssl rand -hex 32)"
export NETCORE_LICENSE_SIGNING_KEY="$(openssl rand -hex 32)"   # Ed25519 seed
./target/release/netcore-central
```

If `NETCORE_CENTRAL_APP_DATABASE_URL` is used, it must set `sslmode=require`
too.

`NETCORE_LICENSE_SIGNING_KEY` is the private Ed25519 seed. Without it Central
starts but refuses to issue licences — it will not invent a signature. Back
the key up; every router trusts its public half.

On first start Central creates an `owner` account. Set
`NETCORE_CENTRAL_ADMIN_PASSWORD` to choose the password, or read the generated
one from the console. Change it after signing in.

`NETCORE_CENTRAL_DATABASE_URL` is required: an absent or unreachable URL fails
startup instead of falling back. Platform staff operations run on the login in
that URL, which needs `BYPASSRLS`. Business sessions and authentication run on
a second connection that must be `netcore_app`, the role the row-level
policies are written for. Authentication calls eight `SECURITY DEFINER`
functions owned by `netcore_auth` (`NOLOGIN`, `BYPASSRLS`); the bootstrap
creates that role, assigns the functions and grants `EXECUTE` to `netcore_app`
only, so the login path never runs on the platform connection. Central checks
at startup that the functions resolve and are executable and refuses to start
otherwise. Grant membership once:

```sql
GRANT netcore_app TO netcore_platform;   -- one direction only
```

or set `NETCORE_CENTRAL_APP_DATABASE_URL` to a dedicated `netcore_app` login
instead. Central verifies `current_user` at startup and refuses to start if the
tenant connection is not `netcore_app` — it will not serve business data on the
platform connection. `NETCORE_CENTRAL_MIGRATE=1` applies the Postgres schema on
boot, which needs DDL rights; leave it off in production and apply the
migrations with an administrator role.

Database transport is rustls with certificate verification always on.
Trusted roots are the bundled Mozilla set plus any PEM certificates in
`NETCORE_CENTRAL_DATABASE_CA` (one or more roots; an unreadable or empty file
fails startup). `sslmode` accepts `disable`, `prefer` (default) and `require`:
`prefer` uses verified TLS when the server offers it and plaintext only when
the server says it does not support TLS; `require` refuses plaintext. There is
no unverified mode, so a hostname or CA mismatch fails the connection instead
of downgrading it. With `NETCORE_DEV` unset, Central refuses to start unless
every configured database URL sets `sslmode=require`; `NETCORE_DEV=1` exists
for loopback development and the repository harnesses.

Connections are pooled per role (platform and tenant) with
`deadpool-postgres`. `NETCORE_CENTRAL_DB_POOL_SIZE` sets the maximum
connections per pool (default 8, allowed 1 to 64) and
`NETCORE_CENTRAL_DB_POOL_TIMEOUT` the seconds a request waits for a free
connection (default 30). Each Central process can hold up to twice the pool
size; size it against the server's `max_connections`.

The PostgreSQL schema and its row-level security are proven separately:
`scripts/test-postgres-rls.ps1` creates a throwaway cluster, applies every
`*.postgres.sql` migration under `database/migrations/central` and the role
bootstrap, and asserts tenant isolation plus the metadata, privileges and
unscoped behaviour of the definer authentication functions. It needs the
PostgreSQL binaries and leaves no database behind:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/test-postgres-rls.ps1 `
  -PgBin C:\path\to\pgsql\bin
```

`scripts/smoke-central-pg.ps1` does the same and then drives the full HTTP
surface against the real binary, including a business paying its own invoice
and being refused another tenant's. `-Playwright -Paid` additionally runs both
browser suites with Central on PostgreSQL. `scripts/test-central-tls-pool.ps1`
starts Central in production mode against a throwaway cluster with `ssl = on`
and a private CA made with OpenSSL, and proves verified TLS on every pooled
connection, pool growth for both roles, the TLS/pool startup refusals and the
dedicated `netcore_app` login:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/test-central-tls-pool.ps1 `
  -CentralExe .\target\debug\netcore-central.exe `
  -OpenSsl C:\path\to\openssl.exe
```

Remaining limits: pool sizing under real load is untested, and the manual
`image` workflow has not run yet. CI run #1 on GitHub Actions passed all six
jobs. See `docs/CENTRAL-POSTGRES-PORT.md`.

To prove the full commercial chain — Central signs, the router verifies
offline, paid modules unlock, the CLI operates the router — run:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/smoke-e2e.ps1 `
  -CentralExe .\target\debug\netcore-central.exe `
  -AgentExe .\target\debug\netcore-agent.exe `
  -CliExe .\target\debug\netcore.exe
```

It starts a throwaway PostgreSQL cluster for Central and the agent as separate
processes, fetches the verifying key from `GET /api/v1/license-public-key`,
writes the signed licence to disk, and asserts that the agent reports
`professional` with the paid modules enabled. It then uses the CLI to create a
customer, issue and pay an invoice, export a backup, and create a hotspot user
— the same operation Community refuses. Each run uses a fresh temporary
directory, a throwaway cluster and smoke-only keys. `-PgBin` points at the
PostgreSQL `bin` directory (default `%TEMP%\netcore-pg\pgsql\bin`).

## 5. Run the console

```bash
cd web
npm ci
npm run dev      # Vite dev server, proxies /api to 127.0.0.1:8080
npm run build    # typecheck plus production bundle in web/dist
```

Serve `web/dist` from the router's web server. The console talks to the agent
through `/api/v1`; the WebSocket at `/events` carries telemetry.

The production bundle has been driven in a browser against a live mock agent:
login, all five pages, live WebSocket frames, and an interface disable/enable
round trip. The same locations and proxy rules were then executed on nginx
1.30.9: static assets with a 30-day immutable cache, gzip, SPA fallback, the
`/api` proxy and the WebSocket upgrade all behaved. The OpenWrt package build
and its `/www/netcore` path have not run on a router yet.

### Paid console regression suite

The licence-gated path has an automated browser test. It starts the real
Central and agent binaries, has Central sign a Professional licence, has the
agent verify it offline, seeds a customer, then creates a package, attaches it
to the customer, issues and pays the subscription invoice, and confirms the
subscription activates. Central needs an empty, migrated PostgreSQL database
named by `NETCORE_CENTRAL_DATABASE_URL`; the agent uses its own temporary
SQLite file.

The full gate creates a throwaway cluster, prepares both the paid and Central
databases, runs both suites and removes everything on exit:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/smoke-central-pg.ps1 `
  -CentralExe D:\netcore-target\debug\netcore-central.exe `
  -AgentExe D:\netcore-target\debug\netcore-agent.exe `
  -Playwright -Paid -NodeBin C:\path\to\node-v26.14.0-win-x64
```

To run Playwright directly, prepare a PostgreSQL database (apply every
`*.postgres.sql` migration under `database/migrations/central` and
`postgres_bootstrap.sql`), build the workspace and console, then run:

```powershell
cd web
npm ci
npx playwright install chromium
$env:NETCORE_CENTRAL_EXE = "D:\netcore-target\debug\netcore-central.exe"
$env:NETCORE_AGENT_EXE = "D:\netcore-target\debug\netcore-agent.exe"
$env:NETCORE_CENTRAL_DATABASE_URL = "postgres://netcore_platform:<password>@127.0.0.1:5432/netcore_e2e"
npm run e2e:paid
```

The harness uses ports 8080 (agent), 19092 (Central) and 4173 (preview); it
refuses to start if one is already listening. Test-only keys and passwords are
generated inside a temporary directory and never reused. The `console` job in
`.github/workflows/ci.yml` provisions a `postgres:18` service for the same
suites on Ubuntu.

### Central platform console

Central serves a separate console for the platform operator: sign-in,
Overview, Businesses, Plans, Licences, Billing, Payments, Routers, Support,
Users, Audit and Settings. It is a second Vite entry (`central.html`) built
from the same design system; the router console stays at `index.html`. It asks
for the Central service address at sign-in because Central runs on a different
host from the router, and stores that address in the browser only.

The same PostgreSQL requirement applies: the suite's harness needs
`NETCORE_CENTRAL_DATABASE_URL` for an empty, migrated database. Prepare one as
above, then run:

```powershell
cd web
npm ci
npx playwright install chromium
$env:NETCORE_CENTRAL_EXE = "D:\netcore-target\debug\netcore-central.exe"
$env:NETCORE_CENTRAL_DATABASE_URL = "postgres://netcore_platform:<password>@127.0.0.1:5432/netcore_e2e_central"
npm run e2e:central
```

The suite starts a real `netcore-central` on port 19094, serves the built
console on 4174, and drives the full operator flow through the form: onboard a
business, create a Professional plan, issue and download a signed licence
(asserting the 128-hex signature and offline claims), invoice Ksh 5,000,
record a manual payment to zero balance, read and resolve a support ticket,
create a business admin, persist a setting across a reload, and find the
matching audit entries. It fails on any console error. The CI `console` job
runs it after the paid router suite.

## 6. NetCore OS Manager (Windows desktop)

The manager is a Tauri 2 desktop client for an operator with a few NetCore OS
routers on a LAN. It keeps a local router list, checks that each router is
reachable, signs in to one router at a time, shows system status and licence
state, and opens the full router console in the default browser. Its source
is in three parts:

- `manager/ui` — React 18, Vite 5, TypeScript (dev server on port 5175);
- `manager/src-tauri` — the Tauri 2 shell, commands and capabilities;
- `backend/crates/netcore-manager-core` — the router list store, URL rules
  and agent HTTP client. It is a workspace member, so the backend gate tests
  it like any other crate.

Core checks and a live smoke against a real agent (mock adapter, Community):

```powershell
cd backend
cargo test -p netcore-manager-core
cargo clippy -p netcore-manager-core --all-targets -- -D warnings
cargo build -p netcore-manager-core --example manager_probe
cd ..
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\smoke-manager-core.ps1 `
  -ProbeExe D:\netcore-target\debug\examples\manager_probe.exe `
  -AgentExe D:\netcore-target\debug\netcore-agent.exe
```

The smoke starts a throwaway agent, generates a password and passes it in
the environment, and runs the manager's own client through health, login,
status, licence, logout, and a revoked-token refusal (HTTP 401).

The UI builds on any host with Node 20+:

```powershell
cd manager\ui
npm.cmd install
npm.cmd run typecheck
npm.cmd run build        # writes manager\ui\dist
```

Icons are rendered from the same mark as `branding/mark.svg` by a script
(no SVG renderer needed):

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-manager-icons.ps1
```

The Tauri shell builds on Windows with either the MSVC or GNU Rust toolchain;
this host built it with `x86_64-pc-windows-gnu` and MinGW-w64. It needs
Node 20+ (the Tauri CLI 2 is a devDependency in `manager/package.json`), the
WebView2 runtime, and NSIS for the bundle step (Tauri downloads NSIS itself).
From `manager/`:

```powershell
npm.cmd ci
npm.cmd run desktop:build -- --debug   # or: npm.cmd run desktop:build for release
```

That runs `npm run build` in `ui/`, embeds `ui/dist` into the exe, and writes
the NSIS installer to `<target>\debug\bundle\nsis\NetCore OS Manager_1.0.0_x64-setup.exe`
(`<target>` is `CARGO_TARGET_DIR` when set, otherwise `manager\src-tauri\target`).
The window then loads `http://tauri.localhost/` through Tauri's custom
protocol. A plain `cargo build` in `manager/src-tauri` is dev mode and expects
the Vite dev server at `http://localhost:5175`.

Both profiles produce the installer; the release build
(`npm.cmd run desktop:build`) on this host wrote a 4,986,890-byte installer
(SHA-256 `38A2E5DFDC1A3A9CCCAB008DD84269CE09186E7783D21DCA0E912577E80E6980`)
from a 25,351,215-byte release exe. The installer produced on this host is
unsigned (no code-signing certificate). `scripts\test-manager-installer.ps1`
verifies silent install, the installed launch's profile and a zero-residue
silent uninstall. `scripts\smoke-manager-ui.ps1` drives the built exe over
WebView2 remote debugging against a real `netcore-agent.exe` (`-ManagerExe`,
`-AgentExe`); it covers add, reachability probe, sign-in, status, licence,
theme, sign-out and remove. Build details and host status are in
`manager/README.md` and `DEVELOPMENT-STATUS.md`.

What the manager stores: `routers.json` in the app config directory
(`os.netcore.manager` on Windows), holding names and base URLs only. A
corrupt file is moved aside to `routers.corrupt-<unix>`, not silently
dropped. Usernames and passwords are used only for the sign-in call; session
tokens live in the Tauri process memory, are never written to disk and
disappear when the app exits. See `manager/README.md`.

Uninstalling removes the install directory, the Add/Remove entry and
shortcuts. `manager/src-tauri/nsis-hooks.nsh`, wired through
`bundle.windows.nsis.installerHooks`, also removes the install-path
registry key `HKCU\Software\netcore\NetCore OS Manager` (pruning
`HKCU\Software\netcore` when empty) and the WebView2 profile
`%LOCALAPPDATA%\os.netcore.manager`; that cleanup is skipped when the
uninstaller runs with `/UPDATE`, so an upgrade keeps its data. The router
list in `%APPDATA%\os.netcore.manager` is removed only when the installer's
"Delete app data" option is chosen. `scripts\test-manager-installer.ps1`
verifies silent install, the installed app's profile, silent uninstall and
the absence of residue on a clean baseline.

## 7. CLI

```bash
./target/release/netcore --url http://127.0.0.1:8080 login --username admin
./target/release/netcore status
./target/release/netcore customers
./target/release/netcore invoices
./target/release/netcore license
./target/release/netcore backup --out router.ncbk
```

The session token is stored in the user's config directory, not a password.
`backup` asks for a passphrase of at least 12 characters and writes an
XChaCha20-Poly1305 encrypted file. `scripts/smoke-e2e.ps1` exercises these
commands against a live licensed agent.

## 8. Build a bootable image (Linux only)

The ImageBuilder script refuses to run on Windows. On a Linux host:

```bash
export OPENWRT_VERSION=24.10.0
export OPENWRT_TARGET=x86/64
export OPENWRT_PROFILE=generic
export OPENWRT_SHA256=<checksum from downloads.openwrt.org>
# Provide the agent package: either a feed URL or build it with the SDK.
export NETCORE_IPK=/path/to/packages
./openwrt/imagebuilder/build.sh
```

Artefacts are written to `dist/netcore-os-<version>-<profile>/`. The script
does not boot them. Boot verification must be recorded in
`DEVELOPMENT-STATUS.md` before any file is described as bootable.

The CI workflow `.github/workflows/image.yml` (manual trigger) runs the same
script on an Ubuntu runner. Run #6 (`51277155059`, commit `b14f592`) built
six `.img.gz` images for x86/64 generic and verified each one's gzip payload
plus the trailing OpenWrt `FWx0` metadata trailer; the files are uploaded as
the `netcore-os-image` artifact (per-file checksums in
`releases/openwrt/24.10.0-x86-64-SHA256SUMS.txt`). The workflow does not boot
the image; boot verification is still required before calling an image
bootable.

## 9. First boot on hardware

1. Write the `.img` to the target disk (not to the USB stick you are booting
   from).
2. Boot in UEFI or BIOS mode. The default WAN firewall is closed on first
   boot by `/etc/uci-defaults/99-netcore`.
3. The agent listens on loopback only. Reach the console through the LAN
   address printed on the console, never from the WAN.
4. The console is served by nginx over plain HTTP on port 80, LAN-only. Put a
   certificate and a TLS server block in `/etc/nginx/nginx.conf` before any
   wider exposure; the login token is a bearer token.
5. The first-boot administrator password is printed once on the serial
   console. There is no recovery account and no default password.

## Troubleshooting

| Symptom | Cause | Fix |
| --- | --- | --- |
| `dlltool.exe: program not found` | MinGW `bin` is not on `PATH` | prepend the WinLibs `mingw64\bin` directory |
| `npm.ps1 cannot be loaded` | PowerShell execution policy | call `npm.cmd`, or use `cmd /c npm ci` |
| Agent exits with `NETCORE_TOKEN_SECRET is required` | production mode without a secret | set a 32-byte secret, or `NETCORE_DEV=1` for local work only |
| Central exits with `NETCORE_CENTRAL_DATABASE_URL is required` | Central runs only on PostgreSQL | apply the schema, then set the DSN for a migrated database |
| Central exits with `tenant role unavailable` | service login cannot assume `netcore_app` | `GRANT netcore_app TO netcore_platform` or set `NETCORE_CENTRAL_APP_DATABASE_URL` |
| Central returns 503 on licence issue | no signing key configured | set `NETCORE_LICENSE_SIGNING_KEY` and restart |
| Console shows `feed offline` | WebSocket blocked or agent not running | check the agent log and the nginx upgrade headers |
