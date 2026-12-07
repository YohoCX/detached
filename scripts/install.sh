#!/bin/sh
# Installs or updates Detached from the latest GitHub release; run it again to update:
#   curl -fsSL https://github.com/YohoCX/detached/releases/latest/download/install.sh | sh
set -eu

# A function, so a truncated download runs nothing.
main() {
  url=${DETACHED_URL:-https://github.com/YohoCX/detached/releases/latest/download/Detached-macos-arm64.zip}
  dir=${DETACHED_DIR:-/Applications}
  [ "$(uname -s)" = Darwin ] || { echo "This script installs the macOS app only." >&2; exit 1; }
  if [ -z "${DETACHED_URL:-}" ] && [ "$(sw_vers -productVersion | cut -d. -f1)" -lt 15 ]; then
    echo "Detached needs macOS 15." >&2
    exit 1
  fi
  # Apple silicon says 1 even to a shell under Rosetta.
  if [ -z "${DETACHED_URL:-}" ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" != 1 ]; then
    echo "Detached needs Apple silicon; Intel Macs can install v0.8.0, see the README." >&2
    exit 1
  fi
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT

  echo "Downloading $url"
  curl -fL --progress-bar "$url" -o "$tmp/Detached.zip"
  ditto -x -k "$tmp/Detached.zip" "$tmp"
  codesign --verify --deep --strict "$tmp/Detached.app"
  codesign -dvv "$tmp/Detached.app" 2>&1 | grep -q 'Authority=Detached Dev' ||
    { echo "Detached.app is not signed by Detached Dev." >&2; exit 1; }
  # Not notarized: a quarantined copy would be blocked by Gatekeeper.
  xattr -dr com.apple.quarantine "$tmp/Detached.app"

  if pgrep -qf "Detached.app/Contents/MacOS/detached"; then
    echo "Quitting Detached."
    osascript -e 'quit app "Detached"'
  fi
  mkdir -p "$dir"
  rm -rf "$dir/Detached.app"
  mv "$tmp/Detached.app" "$dir/"
  echo "Installed $dir/Detached.app"
}

main
