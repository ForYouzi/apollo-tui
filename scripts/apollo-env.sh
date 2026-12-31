# shellcheck shell=bash
# Isolation helper for apollo end-to-end scripts. Source it, then call
# `apollo_env_init`. Bash 3.2 compatible (macOS /bin/bash).
#
# apollo_env_init makes one fresh root $T (`mktemp -d /tmp/apollo-accept.*`)
# and two environments under it:
# - outer: this shell's own env. HOME=$T/outer-home holds a sentinel
#   .config/apollo/config.toml, TMUX_TMPDIR points into it, and no XDG_*,
#   APOLLO_*, APC_* or GIT_* var is left. Anything that escapes isolation
#   lands there, and apollo_sentinel_check reports it.
# - inner: what apollo_env_run, `isolated` and tmux panes get through
#   `env -i`: HOME, XDG_*, TMPDIR and APOLLO_CONFIG_PATH in $T. Its core is
#   the one whose socket is in that XDG_RUNTIME_DIR. SSH_CONNECTION is set in
#   both, so core starts directly and never submits a job to the user's
#   launchd domain. APOLLO_TEST_DESKTOP names the only folder where Apollo
#   finds programs of the desktop (openers, clipboard, sound, notifications).
# Every path is checked by guard_dir/guard_path: `..` or `.` parts, links,
# or a resolved path outside $T exit 2.
# The EXIT trap calls the function named by APOLLO_ENV_STOP_HOOK (an
# inherited value is cleared), signals only pids recorded with
# apollo_record_pid whose start time still matches, and removes only $T.
#
# Nothing here reads files outside $T. The caller's HOME, user and host
# names are kept as strings only, so sanitize can hide them.

SANITIZE_HOME=${HOME:-}
SANITIZE_USER=$(id -un 2>/dev/null) || SANITIZE_USER=
SANITIZE_HOST=$(hostname -s 2>/dev/null) || SANITIZE_HOST=
unset APOLLO_ENV_STOP_HOOK
TMUX_BIN=$(command -v tmux) || TMUX_BIN=
if [ -z "$TMUX_BIN" ]; then
    for c in /opt/homebrew/bin/tmux /usr/local/bin/tmux /usr/bin/tmux; do
        [ -x "$c" ] && TMUX_BIN=$c && break
    done
fi
LSOF_BIN=$(command -v lsof) || LSOF_BIN=
[ -n "$LSOF_BIN" ] || { [ -x /usr/sbin/lsof ] && LSOF_BIN=/usr/sbin/lsof; }
PYTHON_BIN=$(command -v python3) || PYTHON_BIN=
FAKE_SSH_CONNECTION="127.0.0.1 1 127.0.0.1 2"
T=
TC=
APOLLO_PID_FILE=
# Read before apollo_env_init removes it.
TEST_CORE_DIR=${APOLLO_TEST_CORE:-}

# Sets CORE to the apollo-core in the folder $1, else in $APOLLO_TEST_CORE,
# else in PATH. Call it before apollo_env_init. False when there is none.
find_core() {
    local dir=${1:-$TEST_CORE_DIR}
    if [ -n "$dir" ]; then CORE=$dir/apollo-core; else CORE=$(command -v apollo-core) || return 1; fi
    [ -f "$CORE" ] && [ -x "$CORE" ] || return 1
    CORE=$(cd "$(dirname "$CORE")" && pwd -P)/apollo-core
}

# Prints stdin with $T, the caller's HOME, user and host names hidden.
# Works before apollo_env_init too.
sanitize() {
    S_T=$T S_TC=$TC S_HOME=$SANITIZE_HOME S_USER=$SANITIZE_USER S_HOST=$SANITIZE_HOST \
        /usr/bin/perl -pe '
        BEGIN {
            @pairs = grep { length($_->[0]) > 1 }
                ([$ENV{S_TC}, q($T)], [$ENV{S_T}, q($T)], [$ENV{S_HOME}, q(~)]);
        }
        for my $p (@pairs) { s/\Q$p->[0]\E/$p->[1]/g }
        s/\b\Q$ENV{S_USER}\E\b/<user>/g if length $ENV{S_USER};
        s/\b\Q$ENV{S_HOST}\E\b/<host>/g if length $ENV{S_HOST};
    '
}

_reject() {
    printf 'unsafe path: %s\n' "$1" | sanitize >&2
    exit 2
}

# Makes the dir $1 under $T one part at a time; a link part is refused, so
# nothing is ever created through one.
_walk_dir() {
    local p=$1 rel part dir=$T
    case "/$p/" in */../* | */./*) _reject "$p" ;; esac
    case "$p" in
        "$T") return 0 ;;
        "$T"/?*) rel=${p#"$T"/} ;;
        *) _reject "$p" ;;
    esac
    local IFS=/
    for part in $rel; do
        [ -n "$part" ] || continue
        dir="$dir/$part"
        [ -L "$dir" ] && _reject "$p"
        [ -d "$dir" ] || mkdir "$dir" 2>/dev/null || _reject "$p"
    done
}

# Creates the dir $1 and checks it resolves inside $T.
guard_dir() {
    local resolved
    _walk_dir "$1"
    resolved=$(cd "$1" && pwd -P) || _reject "$1"
    case "$resolved/" in "$TC"/*) ;; *) _reject "$1" ;; esac
}

# Creates the parent of the file path $1 and checks both stay inside $T.
guard_path() {
    local p=$1
    case "/$p/" in */../* | */./*) _reject "$p" ;; esac
    case "$p" in "$T"/?*) ;; *) _reject "$p" ;; esac
    guard_dir "$(dirname "$p")"
    [ -L "$p" ] && _reject "$p"
    return 0
}

_sha() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d' ' -f1
    else
        sha256sum "$1" | cut -d' ' -f1
    fi
}

# Try GNU first: GNU stat -f can print filesystem data even when it fails.
_mtime() { stat -c '%Y' "$1" 2>/dev/null || stat -f '%m' "$1"; }

_lstart() { ps -o lstart= -p "$1" 2>/dev/null; }

# Milliseconds since the epoch.
now_ms() {
    /usr/bin/perl -MTime::HiRes=time -e 'printf "%d\n", time * 1000'
}

# One root; the inner env, the outer sentinel and the trap.
apollo_env_init() {
    local v
    unset APOLLO_ENV_STOP_HOOK
    T=$(mktemp -d /tmp/apollo-accept.XXXXXX) || exit 2
    case "$T" in /tmp/apollo-accept.?*) ;; *) exit 2 ;; esac
    TC=$(cd "$T" && pwd -P) || exit 2
    APOLLO_PID_FILE=$T/.pids
    : >"$APOLLO_PID_FILE"
    trap apollo_env_cleanup EXIT
    trap 'exit 130' INT TERM HUP

    AE_HOME=$T/home
    AE_CONFIG_HOME=$T/xdg/config
    AE_STATE_HOME=$T/xdg/state
    AE_DATA_HOME=$T/xdg/data
    AE_CACHE_HOME=$T/xdg/cache
    AE_RUNTIME_DIR=$T/run
    AE_TMPDIR=$T/tmp
    AE_CONFIG=$T/cfg/config.toml
    for v in "$AE_HOME" "$AE_CONFIG_HOME" "$AE_STATE_HOME" "$AE_DATA_HOME" \
        "$AE_CACHE_HOME" "$AE_RUNTIME_DIR" "$AE_TMPDIR" "$T/bin" "$T/outer-tmp"; do
        guard_dir "$v"
    done
    guard_path "$AE_CONFIG"
    chmod 700 "$AE_RUNTIME_DIR"

    OUTER_HOME=$T/outer-home
    SENTINEL_CONFIG=$OUTER_HOME/.config/apollo/config.toml
    SENTINEL_SOCKET=$OUTER_HOME/.config/apollo/apollo.sock
    SENTINEL_TMUX_DIR=$OUTER_HOME/tmux
    guard_dir "$SENTINEL_TMUX_DIR"
    chmod 700 "$SENTINEL_TMUX_DIR"
    guard_path "$SENTINEL_CONFIG"
    printf '# sentinel: nothing may change this file\n' >"$SENTINEL_CONFIG"
    touch -t 200001010000 "$SENTINEL_CONFIG"
    SENTINEL_SHA=$(_sha "$SENTINEL_CONFIG")
    SENTINEL_MTIME=$(_mtime "$SENTINEL_CONFIG")

    export HOME=$OUTER_HOME
    export TMUX_TMPDIR=$SENTINEL_TMUX_DIR
    export TMPDIR=$T/outer-tmp
    export SSH_CONNECTION=$FAKE_SSH_CONNECTION
    unset TMUX TMUX_PANE XDG_CONFIG_HOME XDG_STATE_HOME XDG_DATA_HOME \
        XDG_CACHE_HOME XDG_RUNTIME_DIR
    for v in $(compgen -e); do
        case "$v" in APOLLO_* | APC_* | GIT_*) unset "$v" ;; esac
    done
}

# The inner env as `NAME=value` lines, for `env -i`.
apollo_env_vars() {
    printf '%s\n' \
        "HOME=$AE_HOME" "USER=$SANITIZE_USER" "LOGNAME=$SANITIZE_USER" \
        "XDG_CONFIG_HOME=$AE_CONFIG_HOME" "XDG_STATE_HOME=$AE_STATE_HOME" \
        "XDG_DATA_HOME=$AE_DATA_HOME" "XDG_CACHE_HOME=$AE_CACHE_HOME" \
        "XDG_RUNTIME_DIR=$AE_RUNTIME_DIR" "TMPDIR=$AE_TMPDIR" \
        "APOLLO_CONFIG_PATH=$AE_CONFIG" "APOLLO_TEST_DESKTOP=$T/fakebin" \
        "APOLLO_DISABLE_SOUND=1" "SSH_CONNECTION=$FAKE_SSH_CONNECTION" \
        "PATH=$PATH" "SHELL=/bin/sh" "TERM=xterm-256color" \
        "COLORTERM=truecolor" "LANG=en_US.UTF-8"
}

# Runs a command under exactly the inner env.
apollo_env_run() {
    local vars=() line
    while IFS= read -r line; do vars+=("$line"); done < <(apollo_env_vars)
    /usr/bin/env -i "${vars[@]}" "$@"
}

# The isolated tmux server; never the default one.
tm() {
    [ -n "$TMUX_BIN" ] || { echo "tmux: not found" >&2; return 127; }
    "$TMUX_BIN" -S "$T/tmux.sock" -f /dev/null "$@"
}

# Records `pid|start time` in $T/.pids; call it right after the spawn (works
# from subshells too). The trap signals a pid only while its start matches.
apollo_record_pid() {
    local start
    [ -n "$APOLLO_PID_FILE" ] || return 0
    start=$(_lstart "$1")
    [ -n "$start" ] && printf '%s|%s\n' "$1" "$start" >>"$APOLLO_PID_FILE"
    return 0
}

# Pids holding the unix socket $1. Returns 3 when no lsof or /proc/net/unix
# exists to tell (inspection unavailable, not a failure).
socket_holders() {
    if [ -n "$LSOF_BIN" ]; then
        "$LSOF_BIN" -t "$1" 2>/dev/null
        return 0
    fi
    if [ -r /proc/net/unix ]; then
        local inode fd pid
        inode=$(awk -v p="$1" '$NF == p { print $7; exit }' /proc/net/unix)
        [ -n "$inode" ] || return 0
        for fd in /proc/[0-9]*/fd/*; do
            if [ "$(readlink "$fd" 2>/dev/null)" = "socket:[$inode]" ]; then
                pid=${fd#/proc/}
                echo "${pid%%/*}"
            fi
        done | sort -u
        return 0
    fi
    return 3
}

# Labels of apollo-core's launchd jobs in the user's domain (read only). Returns 3
# without launchctl.
launchd_apollo_jobs() {
    [ -x /bin/launchctl ] || return 3
    /bin/launchctl list 2>/dev/null | awk '$3 ~ /^io\.github\.foryouzi\.apollo-core\./ { print $3 }' | sort
}

# True when file $1 holds an OSC 8 open for exactly URI $2:
# ESC ] 8 ; params ; URI, then ESC \ or BEL. Returns 3 without python3.
osc8_has() {
    [ -n "$PYTHON_BIN" ] || return 3
    "$PYTHON_BIN" -I -c '
import re, sys
data = open(sys.argv[1], "rb").read()
uri = re.escape(sys.argv[2].encode())
pattern = rb"\x1b\]8;[^;\x07\x1b]*;" + uri + rb"(?:\x1b\\|\x07)"
sys.exit(0 if re.search(pattern, data) else 1)
' "$1" "$2"
}

# Of the labels in $2 that are not in $1 (newline lists), prints those whose
# launchd record (`launchctl print`, read only) names $T: jobs from this run.
launchd_jobs_naming_root() {
    local label uid
    uid=$(id -u)
    printf '%s\n' "$2" | while IFS= read -r label; do
        [ -n "$label" ] || continue
        printf '%s\n' "$1" | grep -qxF -- "$label" && continue
        /bin/launchctl print "gui/$uid/$label" 2>/dev/null |
            grep -qF -e "$T" -e "$TC" && echo "$label"
    done
    return 0
}

# Prints what changed in the outer sentinel; false when anything did.
apollo_sentinel_check() {
    local problems='' extra
    [ "$(_sha "$SENTINEL_CONFIG" 2>/dev/null)" = "$SENTINEL_SHA" ] ||
        problems="$problems config.toml-sha"
    [ "$(_mtime "$SENTINEL_CONFIG" 2>/dev/null)" = "$SENTINEL_MTIME" ] ||
        problems="$problems config.toml-mtime"
    [ -e "$SENTINEL_SOCKET" ] && problems="$problems apollo.sock"
    [ -z "$(ls -A "$SENTINEL_TMUX_DIR" 2>/dev/null)" ] ||
        problems="$problems tmux-socket"
    extra=$(cd "$OUTER_HOME" && find . -mindepth 1 \
        ! -path ./.config ! -path ./.config/apollo ! -path ./.config/apollo/config.toml \
        ! -path ./tmux | head -n 5 | tr '\n' ' ')
    [ -z "$extra" ] || problems="$problems new:$extra"
    printf '%s\n' "$problems"
    [ -z "$problems" ]
}

# wait_agent_row WINDOW MARK NAME WORD SECONDS: an agent in the sidebar on the screen that cap()
# prints, whose status is the line below its name. MARK is the edge and the sign of the selection.
# shellcheck disable=SC2034 # used by the scripts that source this one
HERE_EDGE='▌ ' OTHER_EDGE='▎ ' ANY_EDGE='(▌|▎)[ >]' SELECTED='(▌|▎)>'
wait_agent_row() {
    local deadline=$(($(date +%s) + $5)) end='([[:space:]]|▕)*' time='(<1m|(≥)?[0-9]+[mhd])'
    while [ "$(date +%s)" -le "$deadline" ]; do
        cap "$1" | awk 'NR > 1 { print last "\t" $0 } { last = $0 }' |
            LC_ALL=C grep -Eq -- "│$2 [^ ]+ $3$end"$'\t'".*│(▌|▎) +$4( · ([^ ]+ · )?$time)?$end\$" && return 0
        sleep 0.2
    done
    return 1
}

apollo_env_cleanup() {
    local status=$? entry pid start pass entries=()
    set +eu
    trap - EXIT
    if [ -n "${APOLLO_ENV_STOP_HOOK:-}" ] &&
        declare -F "$APOLLO_ENV_STOP_HOOK" >/dev/null; then
        "$APOLLO_ENV_STOP_HOOK"
    fi
    [ -S "$T/tmux.sock" ] && tm kill-server 2>/dev/null
    if [ -f "$APOLLO_PID_FILE" ] && [ ! -L "$APOLLO_PID_FILE" ]; then
        while IFS= read -r entry; do entries+=("$entry"); done <"$APOLLO_PID_FILE"
    fi
    for pass in TERM KILL; do
        for entry in ${entries[@]+"${entries[@]}"}; do
            pid=${entry%%|*}
            start=${entry#*|}
            if [ -n "$start" ] && [ "$(_lstart "$pid")" = "$start" ]; then
                kill "-$pass" "$pid" 2>/dev/null
            fi
        done
        [ "$pass" = TERM ] && [ "${#entries[@]}" -gt 0 ] && sleep 1
    done
    case "$T" in
        /tmp/apollo-accept.?*) rm -rf "$T" ;;
    esac
    exit "$status"
}
