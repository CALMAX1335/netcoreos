#!/bin/sh
# Build a NetCore OS image with the OpenWrt ImageBuilder.
#
# Requires: Linux x86_64 host, curl or wget, tar, zstd, ~4 GB free disk.
# The ImageBuilder is pinned; override with OPENWRT_VERSION.
#
# Nothing here pretends to have run on Windows. If you are on Windows, run this
# in the CI workflow (.github/workflows/image.yml) or on a Linux machine.

set -eu

VERSION="${OPENWRT_VERSION:-24.10.0}"
TARGET="${OPENWRT_TARGET:-x86/64}"
PROFILE="${OPENWRT_PROFILE:-generic}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="${WORK:-$ROOT/.build}"
DIST="$ROOT/dist"
OUT="$DIST/netcore-os-${VERSION}-${PROFILE}"

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

case "$(uname -s)" in
  Linux) ;;
  *) die "ImageBuilder requires Linux. Detected $(uname -s)." ;;
esac

need() { command -v "$1" >/dev/null 2>&1 || die "missing required tool: $1"; }
need tar
need zstd
need tr
need make
if command -v curl >/dev/null 2>&1; then
  FETCH="curl -fsSL -o"
elif command -v wget >/dev/null 2>&1; then
  FETCH="wget -q -O"
else
  die "need curl or wget"
fi

TARGET_SLUG="$(printf '%s' "$TARGET" | tr '/' '-')"
ARCHIVE="openwrt-imagebuilder-${VERSION}-${TARGET_SLUG}.Linux-x86_64.tar.zst"
URL="https://downloads.openwrt.org/releases/${VERSION}/targets/${TARGET}/${ARCHIVE}"

mkdir -p "$WORK" "$DIST"

if [ ! -f "$WORK/$ARCHIVE" ]; then
  say "fetching $URL"
  $FETCH "$WORK/$ARCHIVE" "$URL" || die "download failed; check OPENWRT_VERSION and network access"
fi

if [ -n "${OPENWRT_SHA256:-}" ]; then
  printf '%s  %s\n' "$OPENWRT_SHA256" "$WORK/$ARCHIVE" | sha256sum -c - \
    || die "checksum mismatch for $ARCHIVE"
else
  say "warning: OPENWRT_SHA256 not set; archive integrity is not verified"
fi

say "extracting"
rm -rf "$WORK/imagebuilder"
mkdir -p "$WORK/imagebuilder"
tar --zstd -xf "$WORK/$ARCHIVE" -C "$WORK/imagebuilder" --strip-components=1

cd "$WORK/imagebuilder"

# The agent is a static musl binary baked into the overlay. It is not fetched
# from a package feed: the image must be reproducible from this tree.
AGENT="$ROOT/openwrt/overlay/usr/sbin/netcore-agent"
[ -f "$AGENT" ] || die "missing $AGENT — cross-compile it first:
  rustup target add x86_64-unknown-linux-musl
  cargo build --release -p netcore-agent --target x86_64-unknown-linux-musl
  cp target/x86_64-unknown-linux-musl/release/netcore-agent openwrt/overlay/usr/sbin/"
file "$AGENT" | grep -q 'ELF' || die "$AGENT is not a Linux ELF binary"

# Base packages. Core networking only; nothing commercial is required to boot.
# dnsmasq-full replaces the default dnsmasq package; -dnsmasq removes the
# default so the two do not clash over the same files.
PACKAGES=""
PACKAGES="$PACKAGES base-files ca-bundle -dnsmasq dnsmasq-full dropbear firewall4"
PACKAGES="$PACKAGES ip-full ipset iptables-nft nftables"
PACKAGES="$PACKAGES kmod-nft-core kmod-nft-nat kmod-nft-offload"
PACKAGES="$PACKAGES kmod-wireguard wireguard-tools"
PACKAGES="$PACKAGES nginx"
PACKAGES="$PACKAGES chrony logrotate"
PACKAGES="$PACKAGES ${NETCORE_EXTRA_PACKAGES:-}"

if [ -n "${NETCORE_IPK:-}" ]; then
  say "adding package repository $NETCORE_IPK"
  printf 'src netcore %s\n' "$NETCORE_IPK" >> repositories.conf
fi

FILES="$ROOT/openwrt/overlay"

say "building image for $TARGET/$PROFILE"
make image \
  PROFILE="$PROFILE" \
  PACKAGES="$PACKAGES" \
  FILES="$FILES" \
  EXTRA_IMAGE_NAME="netcore" \
  CONFIG_TARGET_PER_DEVICE_ROOTFS=y

mkdir -p "$OUT"
find bin/targets -type f \( -name '*.img.gz' -o -name '*.img' -o -name '*.iso' -o -name '*.manifest' -o -name '*.sha256' \) \
  -exec cp {} "$OUT/" \;

if [ -n "${NETCORE_SIGNING_KEY:-}" ]; then
  say "signing artifacts with $NETCORE_SIGNING_KEY"
  for f in "$OUT"/*.img.gz "$OUT"/*.img; do
    [ -f "$f" ] || continue
    openssl dgst -sha256 -sign "$NETCORE_SIGNING_KEY" -out "$f.sig" "$f"
  done
fi

say "artifacts:"
(cd "$OUT" && sha256sum -- * 2>/dev/null || true)
say "done. Nothing was booted on this host."
