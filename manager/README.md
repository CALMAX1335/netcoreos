# NetCore OS Manager (Windows)

A desktop client for operators who keep a handful of NetCore OS routers on
a LAN. It keeps a local list of routers, checks that each one is reachable,
signs in to one router at a time, shows the router's system status and
licence state, and opens the full router console in the default browser.

It is not a router: it has no datastore of its own beyond the router list,
no billing logic, and no licence signing. Everything it shows comes from the
router's agent API (`/healthz`, `/api/v1/auth/*`, `/api/v1/system/*`).

## Layout

```text
manager/
  ui/                 React 18 + Vite 5 + TypeScript frontend (port 5175)
  src-tauri/          Tauri 2 shell: window, commands, capabilities, icons
backend/crates/netcore-manager-core/
                      Request/response types, agent client, router store
scripts/make-manager-icons.ps1   Renders the manager icons from the mark
scripts/smoke-manager-core.ps1   Drives the core client against a real agent
scripts/smoke-manager-ui.ps1     Drives the real window against a real agent
scripts/manager-ui-driver.mjs    CDP driver used by the UI smoke
scripts/test-manager-installer.ps1  Silent install/uninstall residue test
```

The core logic lives in the Rust workspace
(`backend/crates/netcore-manager-core`) so URL rules, the router store and
the agent client are unit tested on the same gate as the rest of the
backend. `manager/src-tauri` is a **detached** Cargo package (it declares an
empty `[workspace]`), so `cargo build --workspace` in `backend/` stays fast
and free of the Tauri/WebView2 build stack.

## Security properties

- The router list is the only file the manager writes:
  `routers.json` in the app config directory (`os.netcore.manager`),
  holding names and base URLs only. A corrupt file is not silently
  discarded: it is moved to `routers.corrupt-<unix>` and the warning is
  shown in the UI.
- Usernames and passwords are sent only inside the sign-in call and are
  held in the webview's form state until submit. They are never written to
  disk, never logged, and never kept in the Rust process after login.
- Session tokens live in the Tauri process memory (`AppState`) only. They
  are never written to disk and disappear when the app exits. A 401 from
  the router clears the token locally; sign-out revokes it on the router.
- Router addresses are normalised before storage: http or https with a host
  and optional port, no path, query, fragment or embedded credentials. An
  https address is verified by rustls; there is no unverified TLS mode.
- The Tauri webview runs with a strict CSP (`default-src 'self'` with
  `connect-src 'self' ipc: http://ipc.localhost` so Tauri IPC can use its
  custom protocol; inline styles only), and the capability set is
  `core:default` plus `opener:default` — the UI can only call the commands
  below and open a URL in the browser.

## Tauri commands

| Command | Purpose |
| --- | --- |
| `list_routers` | Return the stored routers and any load warning |
| `add_router` / `remove_router` | Edit and persist the router list |
| `probe_router` | `GET /healthz` — reachability, product, version |
| `login` | `POST /api/v1/auth/login` — keeps the token in memory |
| `router_status` | `GET /api/v1/system/status` |
| `router_license` | `GET /api/v1/system/license` |
| `logout` | `POST /api/v1/auth/logout` and drop the token |
| `open_console` | Open the router's console in the default browser |

Every HTTP call is synchronous `ureq` and runs on `spawn_blocking`, so a
slow or unreachable router never freezes the window.

## Build

The frontend builds anywhere Node 20+ is installed:

```powershell
cd manager\ui
npm.cmd install
npm.cmd run typecheck
npm.cmd run build          # writes manager\ui\dist
```

The Windows desktop build needs:

- Rust for Windows — MSVC or GNU; this host builds with
  `x86_64-pc-windows-gnu` and MinGW-w64;
- Node 20+; the Tauri CLI 2 is a devDependency in `manager/package.json`
  (`npm ci` in `manager/` installs it, no global install or `cargo install`);
- the **WebView2 runtime** (present on current Windows 10/11; the NSIS
  installer bootstraps it on older systems);
- NSIS, which the Tauri CLI downloads for the installer bundle.

From `manager/`:

```powershell
npm.cmd ci
npm.cmd run desktop:dev                # dev: Vite on :5175, window loads devUrl
npm.cmd run desktop:build -- --debug   # embeds ui\dist, builds the NSIS installer
npm.cmd run desktop:build              # release profile
```

`desktop:build` runs `beforeBuildCommand` (`npm run build`) from `manager/`,
so `ui/dist` is rebuilt and embedded in the exe; the window then loads
`http://tauri.localhost/` through Tauri's custom protocol. A plain
`cargo build` in `manager/src-tauri` does **not** embed the UI: it is dev mode
and expects the Vite dev server on `http://localhost:5175`.

Outputs land under the Cargo target directory (`CARGO_TARGET_DIR` if set,
otherwise `manager/src-tauri/target`):

```text
<target>\debug\netcore-manager.exe            (debug, unoptimized)
<target>\debug\bundle\nsis\NetCore OS Manager_1.0.0_x64-setup.exe
<target>\release\netcore-manager.exe          (release profile)
<target>\release\bundle\nsis\NetCore OS Manager_1.0.0_x64-setup.exe
```

Tauri names the installer `<productName>_<version>_x64-setup.exe`; the spaces
come from the product name. The installer produced on this host is **unsigned**
(no code-signing certificate). `WebView2Loader.dll` sits beside the exe in the
target directory and the installer bundles it.

The installer carries an NSIS hook, `src-tauri/nsis-hooks.nsh`, wired through
`bundle.windows.nsis.installerHooks`. On uninstall it removes the
install-path key (`HKCU\Software\netcore\NetCore OS Manager`, pruning the
empty `netcore` parent) and the WebView2 profile
(`%LOCALAPPDATA%\os.netcore.manager`); it skips that cleanup when the
uninstaller runs with `/UPDATE`, so an upgrade keeps its data. The router
list in `%APPDATA%\os.netcore.manager` is left to the installer's
"Delete app data" option.

`scripts\test-manager-installer.ps1 -Installer <setup.exe>` installs with
`/S`, checks the files, Add/Remove entry, install-path key and shortcuts,
launches the installed app once to create its profile, uninstalls with `/S`
and fails if any of that remains. It refuses to run unless the baseline is
clean.

The icons under `manager\src-tauri\icons\` are generated, not hand-kept:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-manager-icons.ps1
```

They redraw the same mark and colours as `branding/mark.svg` with
System.Drawing (PNG sizes 32, 128, 256 and a 16/32/48/256 PNG ICO).

## Tests

```powershell
# Unit tests and lints for the core (part of the backend workspace gate)
cd backend
cargo test -p netcore-manager-core
cargo clippy -p netcore-manager-core --all-targets -- -D warnings

# Live check: the real client against a real agent with the mock adapter
cargo build -p netcore-manager-core --example manager_probe
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\smoke-manager-core.ps1 `
  -ProbeExe <target>\debug\examples\manager_probe.exe `
  -AgentExe <target>\debug\netcore-agent.exe
```

`smoke-manager-core.ps1` generates a password, passes it to the agent in
the environment and pipes it to the probe on stdin, then asserts health,
login, status, licence, logout, and that the revoked token is refused 401.

The full desktop check drives the real window over the Chrome DevTools
Protocol (WebView2 remote debugging) against a real agent:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\smoke-manager-ui.ps1 `
  -ManagerExe <target>\debug\netcore-manager.exe `
  -AgentExe <target>\debug\netcore-agent.exe
```

It adds the router, waits for the reachability probe, signs in, checks the
status and licence panels, switches to the dark theme, signs out, removes the
router, and writes screenshots to `%TEMP%\netcore-manager-ui-smoke`.

## Host status

On this host (`x86_64-pc-windows-gnu`, no MSVC, no elevation, WebView2 159
present) the core crate is built, linted and tested in the backend workspace,
the UI typechecks and builds, and the Tauri shell compiles, links and runs
under the Tauri CLI 2.13.1. `npm.cmd run desktop:build -- --debug` produced
both the custom-protocol `netcore-manager.exe` (UI embedded) and the NSIS
installer (unsigned, 27,991,217 bytes, SHA-256
`754703DDC8D58C51B0C195F04AB7CF659D0FA48FE8117EE2B5DC9C26F264D6C0`).
`scripts\test-manager-installer.ps1` passes on the rebuilt installer from a
clean baseline: silent install, installed launch creating the WebView2
profile, silent uninstall exit 0 and no residue (install directory,
Add/Remove key, install-path key, `netcore` parent key, WebView2 profile,
shortcuts, roaming data). `scripts\smoke-manager-ui.ps1` passes end to end
against a real `netcore-agent.exe`, both on the target build and on the
installed exe (followed by silent uninstall with no residue).
`npm.cmd run desktop:build` without `--debug` (release profile) finished in
52m15s: `release\netcore-manager.exe` 25,351,215 bytes and the unsigned
release NSIS installer 4,986,890 bytes (4.76 MiB), SHA-256
`38A2E5DFDC1A3A9CCCAB008DD84269CE09186E7783D21DCA0E912577E80E6980`.
`scripts\test-manager-installer.ps1` passes on the release installer from a
clean baseline, and the installed release exe passes
`scripts\smoke-manager-ui.ps1` with silent uninstall leaving no residue.
`releases/windows/` carries this release installer and its checksum. Code
signing has not been done; the installer has not been tried on a clean
Windows machine or against a hardware router. See `DEVELOPMENT-STATUS.md`
for the exact state.
