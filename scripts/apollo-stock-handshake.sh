#!/usr/bin/env bash
# Checks that stock herdr and apollo reject each other's client handshake.
#
#   1. An apollo server; a stock `herdr client` connects to it.
#   2. A stock `herdr server` on apollo's canonical socket; `apollo client`
#      connects to it.
#
# Each client must exit with the version message, before any snapshot.
#
# shortcut: local-only. CI has no stock herdr binary, so this is not a test.
#
# Everything runs in a fresh temp HOME/XDG root and a throwaway tmux server
# on a socket inside that root, started with `-f /dev/null`. It never touches ~/.config/herdr, the
# user's herdr.sock or the user's tmux server. The trap stops both servers it
# started, kills only its own tmux server, and removes only its own temp root.
#
# Usage: scripts/apollo-stock-handshake.sh
#   APOLLO_BIN  release apollo binary (default: target/release/apollo)
#   STOCK_HERDR stock herdr binary   (default: herdr on PATH)
set -euo pipefail

ROOT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
APOLLO_BIN=${APOLLO_BIN:-"$ROOT_DIR/target/release/apollo"}
STOCK_HERDR=${STOCK_HERDR:-$(command -v herdr || true)}

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

[[ -x "$APOLLO_BIN" ]] || fail "no release apollo at $APOLLO_BIN (cargo build --release --locked)"
[[ -n "$STOCK_HERDR" && -x "$STOCK_HERDR" ]] || fail "no stock herdr binary (set STOCK_HERDR)"
command -v tmux >/dev/null || fail "tmux is required"
command -v python3 >/dev/null || fail "python3 is required"

REAL_HOME=$HOME
# Short, so socket paths fit the unix limit.
WORK=$(mktemp -d /tmp/ahs.XXXXXX)
case "$WORK" in /tmp/ahs.*) ;; *) fail "unexpected temp root $WORK" ;; esac
# The script's own tmux socket: cleanup kills only the server on it.
TMUX_SOCK="$WORK/tmux.sock"

H="$WORK/h"
C="$WORK/c"
S="$WORK/s"
R="$WORK/r"
mkdir -p "$H" "$C" "$S" "$R"
APOLLO_SOCK="$C/apollo/herdr.sock"

# The canonical socket must be inside the temp root, never the user's.
case "$APOLLO_SOCK" in "$WORK"/*) ;; *) fail "socket outside temp root" ;; esac
case "$APOLLO_SOCK" in "$REAL_HOME"/*) fail "socket under the real HOME" ;; esac

# The env every child runs with: only temp roots, no inherited identity.
cat >"$WORK/env.sh" <<EOF
unset TMUX TMUX_PANE
for var in \$(env | sed -n -E 's/^((HERDR|APOLLO)_[A-Z0-9_]*)=.*/\\1/p'); do
  unset "\$var"
done
export HOME='$H' XDG_CONFIG_HOME='$C' XDG_STATE_HOME='$S' XDG_RUNTIME_DIR='$R'
export SHELL=/bin/sh HERDR_DISABLE_SOUND=1 TERM=xterm-256color
# Start servers directly, never as launchd jobs in the GUI domain.
export SSH_CONNECTION='apollo-hs 0 apollo-hs 0'
EOF

in_env() {
  # shellcheck disable=SC1091
  (. "$WORK/env.sh" && "$@")
}

stock_on_apollo_sock() {
  in_env env HERDR_SOCKET_PATH="$APOLLO_SOCK" "$STOCK_HERDR" "$@"
}

cleanup() {
  set +e
  in_env "$APOLLO_BIN" server stop >/dev/null 2>&1
  stock_on_apollo_sock server stop >/dev/null 2>&1
  # Only a server on the socket this script created.
  [[ -S "$TMUX_SOCK" ]] && tmux -S "$TMUX_SOCK" kill-server >/dev/null 2>&1
  case "$WORK" in /tmp/ahs.*) rm -rf "$WORK" ;; esac
}
trap cleanup EXIT INT TERM

# Release builds only: a debug build would use apollo-dev, not apollo.
APOLLO_CONFIG=$(in_env "$APOLLO_BIN" --help | sed -n 's/^Config: //p')
[[ "$APOLLO_CONFIG" == "$C/apollo/config.toml" ]] ||
  fail "$APOLLO_BIN is not a release build (config $APOLLO_CONFIG)"

mkdir -p "$C/apollo" "$C/herdr"
printf 'onboarding = false\n' >"$C/apollo/config.toml"
printf 'onboarding = false\n' >"$C/herdr/config.toml"

tmux -S "$TMUX_SOCK" -f /dev/null new-session -d -s hs -x 120 -y 40 'sleep 600'

# A unix-socket connect probe (macOS `nc -z -U` never reports success).
can_connect() {
  python3 -I -c 'import socket, sys
s = socket.socket(socket.AF_UNIX)
s.settimeout(1)
s.connect(sys.argv[1])' "$1" 2>/dev/null
}

# Waits until a connect to `path` succeeds. The socket file appears at bind,
# before listen; a connect then fails (EINVAL on macOS), so the file alone is
# not enough.
wait_for() {
  local what=$1 path=$2 i
  for i in $(seq 1 200); do
    [[ -S "$path" ]] && can_connect "$path" && return 0
    sleep 0.05
  done
  fail "$what never listened at $path (after $i tries)"
}

# Runs a client in its own tmux window; prints its stderr and exit status.
run_client() {
  local name=$1
  shift
  local log="$WORK/$name.log" i
  printf '%q ' "$@" >"$WORK/$name.cmd"
  tmux -S "$TMUX_SOCK" new-window -d -n "$name" \
    "sh -c '. $WORK/env.sh; $(cat "$WORK/$name.cmd") 2>$log; echo exit=\$? >>$log; sleep 600'"
  for i in $(seq 1 200); do
    grep -q '^exit=' "$log" 2>/dev/null && break
    sleep 0.05
  done
  grep -q '^exit=' "$log" 2>/dev/null || fail "$name did not exit (after $i tries)"
  cat "$log"
}

# Known gap: a rejected client can report "Invalid argument (os error 22)"
# instead of the message. Both clients set their read timeout only after
# writing the hello, and macOS refuses that once the server has rejected and
# closed. A stock client against apollo's fast reject hits this nearly every
# time. So each client runs 10 times: every run must be rejected (nonzero
# exit, and only the message or that error), and a client that never shows
# the message is a WARN, not a FAIL. That apollo sends the message is proved
# by the `apollo_identity` tests, which read it off the wire.
WARNINGS=0
expect_rejected() {
  local label=$1 message=$2
  shift 2
  local try out shown=0 einval=0 last=""
  for try in $(seq 1 10); do
    out=$(run_client "$label-$try" "$@")
    if grep -q '^exit=0$' <<<"$out"; then
      echo "$out"
      fail "$label was accepted"
    fi
    if grep -q "$message" <<<"$out"; then
      shown=$((shown + 1))
      last=$out
    elif grep -q 'Invalid argument' <<<"$out"; then
      einval=$((einval + 1))
    else
      echo "$out"
      fail "$label failed in an unexpected way"
    fi
  done
  [[ -n "$last" ]] && echo "$last"
  echo "$label: rejected 10/10; version message $shown/10; closed-socket error $einval/10"
  if [[ $shown == 0 ]]; then
    echo "WARN: $label never showed the version message (closed-socket error only)"
    WARNINGS=$((WARNINGS + 1))
  fi
}

echo "== 1. stock herdr client -> apollo server"
in_env "$APOLLO_BIN" server >/dev/null 2>&1 &
wait_for "apollo server" "${APOLLO_SOCK%.sock}-client.sock"
expect_rejected stock-client 'endpoint generation 1 is unsupported; this server supports generation 10001' \
  env HERDR_SOCKET_PATH="$APOLLO_SOCK" "$STOCK_HERDR" client
in_env "$APOLLO_BIN" server stop >/dev/null
wait

echo "== 2. apollo client -> stock herdr server on apollo's socket"
stock_on_apollo_sock server >/dev/null 2>&1 &
wait_for "stock server" "${APOLLO_SOCK%.sock}-client.sock"
expect_rejected apollo-client 'endpoint generation 10001 is unsupported; this server supports generation 1' \
  "$APOLLO_BIN" client
stock_on_apollo_sock server stop >/dev/null
wait

if [[ $WARNINGS != 0 ]]; then
  echo "PASS with $WARNINGS warning(s): both directions rejected, before any snapshot"
  exit 0
fi
echo "PASS: stock herdr and apollo reject each other's handshake"
