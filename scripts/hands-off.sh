#!/usr/bin/env bash
# Warns the owner before a macOS run that takes keyboard or mouse focus.
# Ported from shellio (MIT, see LICENSE-shellio.txt in this directory).
#
#   hands-off.sh <command> [<arg>...]   warn, run command, announce desktop is free
#   hands-off.sh --gate                 warn only; caller takes focus and calls --release
#   hands-off.sh --release <code>       announce "desktop is free" after --gate
#
# Env:
#   HANDS_OFF=0                      skip the gate (CI)
#   HANDS_OFF_DRY=1                  print what the panel would show and exit 0
#   DETACHED_HANDS_OFF_DIR           state dir (default: <git-common-dir>/../target/hands-off)
#   DETACHED_HANDS_OFF_COUNTDOWN     countdown seconds (default: 10)
#   DETACHED_HANDS_OFF_HEARTBEAT     status repeat interval while deferred (default: 30)
#   DETACHED_HANDS_OFF_WHAT          label shown on the panel (default: command or "tests")
#   DETACHED_HANDS_OFF_BEFORE        optional executable run after countdown, before command
#   DETACHED_HANDS_OFF_AFTER         optional executable run after command if BEFORE ran
set -Eeuo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"

usage() {
  echo "usage: $0 <command> [<arg>...]" >&2
  exit 2
}

[[ $# -ge 1 ]] || usage
mode=run
case "$1" in
  --gate)
    [[ $# -eq 1 ]] || usage
    mode=gate
    ;;
  --release)
    [[ $# -eq 2 && "$2" =~ ^[0-9]+$ ]] || usage
    mode=release
    ;;
  -*) usage ;;
esac

common="$(git -C "$root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
if [[ -n "$common" ]]; then
  default_dir="$(dirname "$common")/target/hands-off"
else
  default_dir="$root/target/hands-off"
fi
dir="${DETACHED_HANDS_OFF_DIR:-$default_dir}"
countdown="${DETACHED_HANDS_OFF_COUNTDOWN:-10}"
heartbeat="${DETACHED_HANDS_OFF_HEARTBEAT:-30}"
what="${DETACHED_HANDS_OFF_WHAT:-$*}"
if [[ "$mode" != run ]]; then
  what="${DETACHED_HANDS_OFF_WHAT:-tests}"
fi
before_hook="${DETACHED_HANDS_OFF_BEFORE:-}"
after_hook="${DETACHED_HANDS_OFF_AFTER:-}"
for value in "$countdown" "$heartbeat"; do
  if ! [[ "$value" =~ ^[1-9][0-9]*$ ]]; then
    echo "hands-off: DETACHED_HANDS_OFF_COUNTDOWN and _HEARTBEAT must be positive integer seconds" >&2
    exit 2
  fi
done
not_before="$dir/not-before"

clock() {
  date -r "$1" +%H:%M:%S 2>/dev/null || date -d "@$1" +%H:%M:%S
}

if [[ "${HANDS_OFF_DRY:-0}" == "1" ]]; then
  if [[ "$mode" == release ]]; then
    printf 'hands-off dry run:\n'
    printf '  release: desktop is free, exit code %s\n' "$2"
    printf '  notification: Detached tests - Desktop is free, exit code %s\n' "$2"
    exit 0
  fi
  printf 'hands-off dry run:\n'
  printf '  title: Detached tests\n'
  printf '  headline: Tests starting in %s s\n' "$countdown"
  printf '  message: Do not touch the keyboard or mouse until "desktop is free".\n'
  printf '  what: %s\n' "$what"
  printf '  buttons: Defer 5 min | Defer 10 min | Start now\n'
  printf '  state: %s\n' "$not_before"
  if [[ -f "$not_before" ]]; then
    saved_until="$(cat "$not_before" 2>/dev/null || true)"
    now_dry="$(date +%s)"
    if [[ "$saved_until" =~ ^[0-9]+$ ]] && ((saved_until > now_dry)); then
      printf '  deferred until: %s\n' "$(clock "$saved_until")"
    fi
  fi
  if [[ "$mode" == run ]]; then
    printf '  command: %s\n' "$*"
  fi
  exit 0
fi

if [[ "${HANDS_OFF:-1}" == "0" ]]; then
  if [[ "$mode" == run ]]; then
    exec "$@"
  fi
  exit 0
fi

# Nested --gate/--release inside a live hands-off.sh wrapper stay silent.
inside_wrapper() {
  local pid="${DETACHED_HANDS_OFF_ACTIVE:-}" command
  [[ "$pid" =~ ^[1-9][0-9]*$ && "$pid" != "$$" ]] || return 1
  command="$(ps -p "$pid" -o command= 2>/dev/null)" || return 1
  [[ "$command" == *hands-off.sh* ]]
}

if [[ "$mode" != run ]] && inside_wrapper; then
  exit 0
fi

if [[ "$(uname -s)" != Darwin ]] && ! command -v osascript >/dev/null 2>&1; then
  if [[ "$mode" == release ]]; then
    exit 0
  fi
  echo "hands-off: not_run: macOS only (osascript unavailable)" >&2
  if [[ "$mode" == run ]]; then
    exec "$@"
  fi
  exit 0
fi

mkdir -p "$dir"

child=""
panel=""
signal=""
hooked=0
started=0
# bash 3.2 passes exit code 0 to EXIT traps after set -u errors; track the code explicitly.
result=1

log() {
  printf '%s %s\n' "$(date +%H:%M:%S)" "$*" >>"$dir/log"
}

say() {
  echo "hands-off: $*" >&2
  log "$*"
}

sigcode() {
  if [[ "$1" == INT ]]; then echo 130; else echo 143; fi
}

on_signal() {
  signal="$1"
  if [[ -n "$panel" ]]; then
    kill "$panel" 2>/dev/null || true
  fi
  if [[ -n "$child" ]]; then
    kill -s "$1" -- "-$child" 2>/dev/null || kill -s "$1" "$child" 2>/dev/null || true
  fi
}

notify() {
  osascript \
    -e 'on run argv' \
    -e 'display notification (item 1 of argv) with title "Detached tests" sound name "Glass"' \
    -e 'end run' \
    "$1" >/dev/null 2>>"$dir/log" || log "notification not shown"
}

finish() {
  local status="$result"
  trap '' INT TERM
  set +eu
  if ((hooked)) && [[ -n "$after_hook" ]]; then
    if "$after_hook" </dev/null >>"$dir/log" 2>&1; then
      log "AFTER $after_hook exited 0"
    else
      say "AFTER $after_hook failed, stand may remain torn down: log $dir/log"
      status=1
    fi
  fi
  if ((started)); then
    say "desktop is free, exit code $status"
    notify "Desktop is free, exit code $status"
  fi
  exit "$status"
}

if [[ "$mode" == release ]]; then
  say "desktop is free, exit code $2"
  notify "Desktop is free, exit code $2"
  exit 0
fi

trap finish EXIT
trap 'on_signal INT' INT
trap 'on_signal TERM' TERM

stop_if_signalled() {
  [[ -z "$signal" ]] && return 0
  say "interrupted by $signal before start${1:+, }${1:-}"
  result="$(sigcode "$signal")"
  exit "$result"
}

wait_not_before() {
  local resume_at now left
  [[ -f "$not_before" ]] || return 0
  resume_at="$(cat "$not_before" 2>/dev/null || true)"
  if ! [[ "$resume_at" =~ ^[0-9]+$ ]]; then
    log "not-before '$resume_at' is not epoch seconds, removing"
    rm -f "$not_before"
    return 0
  fi
  now="$(date +%s)"
  ((resume_at > now)) || return 0
  say "deferred by owner until $(clock "$resume_at"), will warn again before start"
  while :; do
    stop_if_signalled "deferral until $(clock "$resume_at") kept"
    now="$(date +%s)"
    left=$((resume_at - now))
    ((left > 0)) || break
    # Background sleep lets wait return immediately on a signal.
    sleep "$((left < heartbeat ? left : heartbeat))" &
    wait "$!" 2>/dev/null || true
    stop_if_signalled "deferral until $(clock "$resume_at") kept"
    now="$(date +%s)"
    if ((resume_at > now)); then
      say "waiting until $(clock "$resume_at"), $((resume_at - now)) s left"
    fi
  done
}

# Sets PICK to the panel's choice (returns 0) or error output (returns 1).
PICK=""
ask() {
  local out="$dir/panel.out" code=0
  : >"$out"
  osascript -l JavaScript "$here/hands-off-panel.js" "$countdown" "$what" >"$out" 2>&1 &
  panel=$!
  while :; do
    code=0
    wait "$panel" 2>/dev/null || code=$?
    kill -0 "$panel" 2>/dev/null || break
    if [[ -n "$signal" ]]; then
      kill "$panel" 2>/dev/null || true
    fi
  done
  panel=""
  PICK="$(tr '\n' ' ' <"$out" | sed 's/ *$//')"
  ((code == 0))
}

while :; do
  wait_not_before
  stop_if_signalled
  say "warning on screen: starting in $countdown s"
  if ! ask; then
    stop_if_signalled
    say "warning not shown (osascript: ${PICK:-no output}), starting without it"
    break
  fi
  stop_if_signalled
  case "$PICK" in
    start)
      say "countdown expired"
      break
      ;;
    now)
      say "owner started run immediately"
      break
      ;;
    "defer "*)
      secs="${PICK#defer }"
      if [[ "$secs" =~ ^[1-9][0-9]*$ ]]; then
        resume_at=$(($(date +%s) + secs))
        echo "$resume_at" >"$not_before"
        say "owner deferred run by $((secs / 60)) min $((secs % 60)) s, until $(clock "$resume_at")"
        continue
      fi
      ;;
  esac
  say "panel returned '$PICK', starting run"
  break
done

rm -f "$not_before"
if [[ "$mode" == gate ]]; then
  say "start: $what"
  result=0
  exit 0
fi
started=1
say "start: $*"

if [[ -n "$before_hook" ]]; then
  hooked=1
  if ! "$before_hook" </dev/null >>"$dir/log" 2>&1; then
    say "BEFORE $before_hook failed, command will not run"
    result=1
    exit 1
  fi
  log "BEFORE $before_hook exited 0"
fi

# Own process group so signals reach all descendants of the command.
set -m
DETACHED_HANDS_OFF_ACTIVE=$$ "$@" </dev/null &
child=$!
set +m
if [[ -n "$signal" ]]; then
  on_signal "$signal"
fi

code=0
while :; do
  code=0
  wait "$child" 2>/dev/null || code=$?
  # A signal-interrupted wait returns before the child exits.
  kill -0 "$child" 2>/dev/null || break
  sleep 0.1
done

if [[ -n "$signal" ]]; then
  log "command interrupted by $signal, exited $code"
  result="$(sigcode "$signal")"
else
  log "command exited $code"
  result="$code"
fi
exit "$result"
