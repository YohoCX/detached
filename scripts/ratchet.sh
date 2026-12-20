#!/usr/bin/env bash
# Fails when any structure baseline's total debt grows against the merge-base with origin/main
# (or RATCHET_BASE).
set -euo pipefail
cd "$(dirname "$0")/.."

base=$(git merge-base HEAD "${RATCHET_BASE:-origin/main}" 2>/dev/null || true)
if [ -z "$base" ]; then
  echo "not_run: ratchet (no merge-base with ${RATCHET_BASE:-origin/main})"
  exit 0
fi

debt_of() {
  case "$1" in
    files.txt)
      awk '{ sub(/\r$/, "") } NF >= 3 && $1 !~ /^#/ { lim = ($2 == "test") ? 3000 : 800; v = $3 + 0; if (v > lim) d += v - lim } END { print d + 0 }'
      ;;
    fns.txt)
      awk '{ sub(/\r$/, "") } NF >= 3 && $1 !~ /^#/ { v = $3 + 0; if (v > 120) d += v - 120 } END { print d + 0 }'
      ;;
    *)
      awk '{ sub(/\r$/, "") } NF >= 3 && $1 !~ /^#/ { d += $3 + 0 } END { print d + 0 }'
      ;;
  esac
}

dir="crates/core/tests/baseline"
if [ ! -d "$dir" ]; then
  echo "not_run: ratchet (missing $dir)"
  exit 0
fi

fail=0
for path in "$dir"/*.txt; do
  [ -e "$path" ] || continue
  name=${path##*/}
  git cat-file -e "$base:$path" 2>/dev/null || continue
  base_debt=$(git show "$base:$path" | debt_of "$name")
  cur_debt=$(debt_of "$name" < "$path")
  if [ "$cur_debt" -gt "$base_debt" ]; then
    diff=$((cur_debt - base_debt))
    echo "ratchet: $name debt grew from $base_debt to $cur_debt (+$diff); split or fix the code instead of raising the baseline" >&2
    fail=1
  fi
done

exit "$fail"
