#!/bin/sh
# Remote-Control installer — downloads the latest release binary for this
# platform, verifies nothing (checksums are published; verify manually if
# you downloaded from an untrusted mirror), installs, and starts the service.
set -eu

REPO="live-by-unix/remote-control"
API="https://api.github.com/repos/$REPO/releases/latest"

os=$(uname -s | tr '[:upper:]' '[:lower:]')
arch=$(uname -m)
case "$arch" in
  arm64|aarch64) arch="aarch64" ;;
  x86_64|amd64)  arch="x86_64" ;;
  *) echo "unsupported arch: $arch" >&2; exit 1 ;;
esac
case "$os" in
  darwin) target="$arch-apple-darwin"; ext="tar.gz" ;;
  linux)  target="$arch-unknown-linux-gnu"; ext="tar.gz" ;;
  *) echo "unsupported OS: $os (use install.ps1 or build from source)" >&2; exit 1 ;;
esac

asset="remote-control-$target.$ext"
url=$(curl -fsSL "$API" | grep -o "\"browser_download_url\": *\"[^\"]*$asset\"" | head -1 | cut -d'"' -f4)
[ -n "$url" ] || { echo "no release asset for $target" >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$url" -o "$tmp/$asset"
tar -xzf "$tmp/$asset" -C "$tmp"
bin=$(find "$tmp" -name remote-control -type f | head -1)
[ -n "$bin" ] || { echo "binary not found in archive" >&2; exit 1; }

"$bin" install
"$bin" start || "$bin" serve &
echo "Remote-Control installed. Open http://127.0.0.1:8787"
