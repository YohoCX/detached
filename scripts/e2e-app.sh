#!/bin/sh
# Builds the packages and starts this Mac's Detached.app with --self-test through LaunchServices, as Finder does.
# Extra arguments go to `open`, e.g. --env SHELL=/usr/bin/false to break the PATH probe.
set -eu
cd "$(dirname "$0")/.."

if [ "${HANDS_OFF_DRY:-0}" = 1 ]; then
  DETACHED_HANDS_OFF_WHAT="make e2e-app (Detached.app --self-test)" \
    bash ./scripts/hands-off.sh --gate
  exit 0
fi

if [ "$(uname -s)" != Darwin ]; then
  echo "not_run: e2e-app requires macOS (LaunchServices bundle self-test)"
  exit 0
fi

scripts/package.sh

tmp=$(mktemp -d)
hands_off_gated=0
finish() {
  status=$?
  rm -rf "$tmp"
  if [ "$hands_off_gated" -eq 1 ]; then
    bash ./scripts/hands-off.sh --release "$status" || true
  fi
  exit "$status"
}
trap finish EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

DETACHED_HANDS_OFF_WHAT="make e2e-app (Detached.app --self-test)" \
  bash ./scripts/hands-off.sh --gate
hands_off_gated=1
# `open` hands its own environment to the app; Finder gives launchd's PATH and the account's shell.
shell=$(dscl . -read "/Users/$USER" UserShell | sed 's/^UserShell: //')
# A temp config directory, so a crash report never lands in the real one.
env -i HOME="$HOME" USER="$USER" LOGNAME="$USER" SHELL="$shell" DETACHED_CONFIG_DIR="$tmp/config" \
  TMPDIR="$(getconf DARWIN_USER_TEMP_DIR)" PATH=/usr/bin:/bin:/usr/sbin:/sbin \
  open -n -W "$@" target/package/arm64/Detached.app --args --self-test "$tmp/report.json"
if [ ! -f "$tmp/report.json" ]; then
  echo "FAIL: the app wrote no report." >&2
  exit 1
fi
cat "$tmp/report.json"
echo
if grep -q '^  "ok": true' "$tmp/report.json"; then
  echo "PASS"
else
  echo "FAIL" >&2
  exit 1
fi
