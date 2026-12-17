#!/bin/sh
# Signs plugins/plugins.json with the plugin catalog's own minisign key, kept outside the repo:
# CI's fallback, and what plugins.yml runs with PLUGINS_SIGNING_KEY. The first run makes the key
# and prints its public half for core's plugins::catalog::CATALOG_KEY. With an entry.json, the
# entry goes in first, replacing the same id and version. Every signing raises the serial by one.
set -eu
cd "$(dirname "$0")/.."

dir=${DETACHED_PLUGINS_KEY_DIR:-$HOME/.config/detached-plugins}
key=$dir/plugins.key
pub=$dir/plugins.pub
catalog=plugins/plugins.json
src=crates/core/src/plugins/catalog.rs
for tool in minisign jq; do
  command -v "$tool" > /dev/null || { echo "Install $tool first." >&2; exit 1; }
done

if [ ! -f "$key" ]; then
  mkdir -p "$dir"
  chmod 700 "$dir"
  minisign -G -W -p "$pub" -s "$key"
  echo "Set CATALOG_KEY in $src to:"
  sed -n 2p "$pub"
  exit 0
fi

want=$(sed -n 2p "$pub")
have=$(sed -n 's/^pub const CATALOG_KEY: &str = "\(.*\)";$/\1/p' "$src")
[ "$want" = "$have" ] || { echo "CATALOG_KEY in $src is not $pub's key." >&2; exit 1; }

tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
if [ -n "${1:-}" ]; then
  jq --slurpfile e "$1" \
    '.plugins |= (map(select(.id != $e[0].id or .version != $e[0].version)) + $e)' \
    "$catalog" > "$tmp"
else
  cp "$catalog" "$tmp"
fi
jq '.serial += 1' "$tmp" > "$catalog"
minisign -S -s "$key" -m "$catalog"
minisign -V -q -P "$want" -m "$catalog"
echo "Signed serial $(jq .serial "$catalog"). Commit $catalog and its .minisig, then push to main."
