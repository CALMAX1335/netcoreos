# NETCORE OS — Development Environment Report

Generated: 2026-12-09
Host inspected by: automated environment probe (PowerShell 5.1, `Get-CimInstance`, `Get-Command`)

This report records observed facts only. No credentials, API keys or secrets are
included, and none were read.

---

## 1. Host machine

| Property | Observed value |
|---|---|
| Operating system | Microsoft Windows 11 Pro (build 22000) |
| Manufacturer / model | LENOVO 81MX |
| CPU | Intel Celeron N4000 @ 1.10 GHz |
| Cores / threads | 2 / 2 |
| RAM | 4,108,922,880 bytes (3.83 GiB usable) |
| Virtualization firmware enabled | **No** |
| Current user elevation | Standard user (not Administrator) |

### Disk

| Volume | Used | Free |
|---|---|---|
| C: | 33.3 GB | 141.9 GB |
| D: | 285.0 GB | 215.1 GB |
| E: | 10.1 GB | 10.5 GB |
| F: | 4.6 GB | 52.7 GB |

Working drive is C:. Total free space is sufficient for source, Node
dependencies and Rust build artifacts. It is **not** sufficient for a full
OpenWrt buildroot tree plus toolchain plus staging plus images (typically
35–60 GB, and that is before swap).

## 2. Languages and toolchains found

| Tool | Status |
|---|---|
| Git | Missing (portable Git provisioned into `.netcore-toolchain`, see §5) |
| Rust / Cargo | Missing |
| Node.js / npm | Missing |
| Python | Missing — `python.exe` resolves to the Microsoft Store stub |
| Docker | Missing |
| make | Missing |
| gcc / g++ | Missing |
| cmake | Missing |
| QEMU | Missing |
| 7-Zip | Missing |
| GitHub CLI | Missing |
| Java | Missing |
| winget / Chocolatey / Scoop | All missing |

## 3. Virtualization and Linux build capability

| Check | Result |
|---|---|
| `wsl.exe` present | Yes (inbox stub, no distribution installed) |
| `wsl --status` / `wsl --list` | Returns usage text; WSL platform not configured |
| Hypervisor / VT-x exposed to OS | No (`VirtualizationFirmwareEnabled = False`) |
| Administrator rights | No |

**Consequence:** this machine cannot host a Linux build environment. WSL2
requires both firmware virtualization and an elevated install plus a reboot;
neither is available. Docker Desktop has the same prerequisite. There is no
local path to `make`, `dd`, `mkfs`, `mksquashfs`, GRUB or the OpenWrt
ImageBuilder.

## 4. Network reachability

| Endpoint | Result |
|---|---|
| `https://downloads.openwrt.org` | Reachable, HTTP 200 |
| `https://api.github.com` | Reachable, HTTP 200 |
| `https://nodejs.org/dist` | Reachable (Node archive retrieved) |
| `https://static.rust-lang.org` | Reachable |

Outbound HTTPS works. Downloads are viable; builds that need a POSIX host are not.

## 5. Toolchain provisioned for this session

A user-scoped, no-admin toolchain is installed under
`C:\Users\Neptune\.netcore-toolchain`:

| Component | Path | Purpose |
|---|---|---|
| Git (portable) | `.netcore-toolchain\git\bin\git.exe` | repository history |
| Node.js (portable LTS) | `.netcore-toolchain\node\node-*\node.exe` | dashboard and Tauri frontend builds |
| Rust (rustup, GNU host) | `%USERPROFILE%\.cargo\bin` | backend, CLI, tests |
| MinGW-w64 (portable) | `.netcore-toolchain\mingw64` | linker for the GNU Rust host |

MSVC Build Tools are **not** installed and cannot be installed without
elevation. The Rust GNU host is used instead. This is sufficient for the
router backend, Central backend, CLI, and the Tauri manager shell (built with
the GNU toolchain against the WebView2 runtime already present).

## 6. What can and cannot be produced on this host

| Deliverable | Local feasibility | Path |
|---|---|---|
| Source repository, backend, billing, Central, CLI | Yes | Rust GNU toolchain |
| Web dashboard production bundle | Yes | Node + Vite |
| Unit, integration, billing, tenant-isolation tests | Yes | `cargo test`, Vitest |
| Branding assets (SVG) | Yes | authored in-repo |
| OpenWrt image (`.iso`, `.img`, `.img.gz`) | **No** | Linux host or CI runner |
| BIOS/UEFI boot verification | **No** locally | QEMU on Linux/CI, then hardware |
| Windows Manager installer | Yes, release and debug profiles, unsigned | GNU Rust + WebView2 + Tauri CLI via npm; NSIS fetched by the CLI |
| Live payment / SMS verification | **No** | requires merchant credentials |
| Hardware throughput testing | **No** | requires the target x86-64 box and a 50 Mbps line |

## 7. Recommended build configuration

**Local (this machine)**

- Rust: `x86_64-pc-windows-gnu`, `--profile minimal`, `-j 2`.
- Node: LTS, `npm ci`, Vite production build.
- Tests: `cargo test --workspace`, `npm run test`.
- Keep `CARGO_TARGET_DIR` on D: to avoid filling C:.

**Image build (required host)**

- Ubuntu 24.04 LTS, x86-64, 4 vCPU, 8 GB RAM, 60 GB SSD.
- Packages: `build-essential git rsync unzip wget file libncurses5-dev
  zlib1g-dev gawk gettext libssl-dev xsltproc zstd qemu-system-x86 ovmf`.
- Method: OpenWrt **ImageBuilder** for x86/64 (not a full buildroot compile).
  The pinned release is recorded in `firmware/openwrt/VERSION`.
- Outputs: `NETCORE-OS-1.0-x86_64.iso`, `.img`, `-combined.img.gz`.

**CI**

- GitHub Actions `ubuntu-24.04` runner, 4-core. Workflow
  `.github/workflows/image.yml` runs the same script used on a build host.
  Artifacts are unsigned until a release key is provisioned. Image workflow
  run #6 (`51277155059`, commit `b14f592`) built six x86/64 `.img.gz` images
  and uploaded them as artifact `netcore-os-image` (zip 104,927,896 bytes,
  30-day retention); per-file SHA-256 checksums are in
  `releases/openwrt/24.10.0-x86-64-SHA256SUMS.txt`. Structure verified (gzip
  plus OpenWrt `FWx0` trailer); not booted.

## 8. Missing dependencies and next actions

| Missing | Blocks | Next action |
|---|---|---|
| Linux boot host (Actions runner active) | ISO/IMG boot verification | The image workflow has built the artifact (run #6); boot it on a Linux/QEMU host or hardware and record the result |
| Code-signing certificate | signed Manager installer and updates | Provision a certificate; sign the NSIS installer on a build machine |
| Clean Windows VM / LAN router | installed-app verification | Install the unsigned installer on a clean VM and drive it against a real router |
| QEMU + OVMF | boot test | Install on the Linux host; run `tests/installer/boot-test.sh` |
| PayWave Express credentials | live payments | Merchant account + documented endpoint set |
| M-Pesa Daraja credentials | live STK push | Safaricom developer account, sandbox first |
| Ego SMS credentials | live SMS | Provider account |
| Release signing key + code-signing certificate | signed updates, signed installer | Generate offline; keep private key off routers |
| Physical x86-64 router + 50 Mbps line | throughput and hardware matrix | Bench test after image build |

## 9. MCP and tool inventory

Discovered through the environment's tool search API. No MCP server provides
Git, filesystem, CI, deployment or package management on this host.

| Namespace | Tools | Use here |
|---|---|---|
| `browser` | 44 (tabs, snapshot, click, fill, console, network, screenshots, Lighthouse, CPU/heap/trace) | dashboard verification, screenshots |
| `automation` | 5 (create, list, pause, resume, delete) | scheduled checks, not used for builds |
| `opencode` | 10 (sessions, worktrees, models, MCP resources/events) | worktree and session management |
| `generate_image` | 1 | optional raster brand assets |
| `generate_video` | 1 | not used |
| `classify` | 1 | not used |

Terminal, file read/write and web fetch are harness-native, not MCP.

## 10. Constraints carried into the build

1. No elevation. Nothing may require Administrator.
2. No Linux execution locally. Image and boot tests are CI/host-only and are
   reported as such, never as passed.
3. 3.83 GiB RAM. Rust builds run at `-j 2`; no parallel workspace builds.
4. No third-party credentials. Payment and SMS adapters ship disabled, with
   documented request/response contracts and no fabricated confirmations.
5. Virtualization disabled. No local VM can be created, even if WSL were
   installed later, until firmware settings change.
