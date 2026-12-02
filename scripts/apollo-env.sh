# shellcheck shell=bash
# Isolation helper for apollo end-to-end scripts. Source it, then call
# `apollo_env_init`. Bash 3.2 compatible (macOS /bin/bash).
#
# apollo_env_init makes one fresh `mktemp -d` root $T and exports HOME,
# XDG_*, TMPDIR, HERDR_CONFIG_PATH and HERDR_SOCKET_PATH under it; each is
# checked to live under $T, else the script exits 2. The EXIT trap runs
# $APOLLO_ENV_STOP_HOOK (if set), kills only the pids recorded with
# apollo_record_pid, and removes only $T.
#
# Read-only, before init: REAL_HOME keeps the caller's HOME for snapshots
# that must never be printed or written.

REAL_HOME=$HOME
# Resolved before any PATH change: the isolated PATH has no Homebrew dirs.
TMUX_BIN=$(command -v tmux) || { echo "tmux not found" >&2; exit 2; }
ME=$(id -un)
HOST_SHORT=$(hostname -s 2>/dev/null || echo localhost)
APOLLO_PIDS=()
T=
TC=

# One root; every runtime path below it.
apollo_env_init() {
    # Short base: apollo's remote forward socket goes in $TMPDIR and must fit
    # sun_path (103 bytes); under /var/folders it would fall back to /tmp.
    T=$(mktemp -d /tmp/apollo-accept.XXXXXX) || exit 2
    case "$T" in /tmp/apollo-accept.*) ;; *) exit 2 ;; esac
    TC=$(cd "$T" && pwd -P) || exit 2
    trap apollo_env_cleanup EXIT
    trap 'exit 130' INT TERM HUP

    mkdir -p "$T/home" "$T/xdg/config" "$T/xdg/state" "$T/xdg/data" \
        "$T/xdg/cache" "$T/run" "$T/tmp" "$T/cfg" "$T/bin" || exit 2
    chmod 700 "$T/run"

    export HOME="$T/home"
    export XDG_CONFIG_HOME="$T/xdg/config"
    export XDG_STATE_HOME="$T/xdg/state"
    export XDG_DATA_HOME="$T/xdg/data"
    export XDG_CACHE_HOME="$T/xdg/cache"
    export XDG_RUNTIME_DIR="$T/run"
    export TMPDIR="$T/tmp"
    export HERDR_CONFIG_PATH="$T/cfg/config.toml"
    export HERDR_SOCKET_PATH="$T/run/herdr.sock"
    export HERDR_DISABLE_SOUND=1
    unset HERDR_CLIENT_SOCKET_PATH HERDR_SESSION HERDR_ENV HERDR_STARTUP_CWD \
        TMUX TMUX_PANE

    for v in "$HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$XDG_DATA_HOME" \
        "$XDG_CACHE_HOME" "$XDG_RUNTIME_DIR" "$TMPDIR" "$HERDR_CONFIG_PATH" \
        "$HERDR_SOCKET_PATH"; do
        case "$v" in "$T"/*) ;; *) exit 2 ;; esac
    done
}

# The exported isolated env as `NAME=value` words, for `env -i`.
apollo_env_vars() {
    printf '%s\n' \
        "HOME=$HOME" "USER=$ME" "LOGNAME=$ME" \
        "XDG_CONFIG_HOME=$XDG_CONFIG_HOME" "XDG_STATE_HOME=$XDG_STATE_HOME" \
        "XDG_DATA_HOME=$XDG_DATA_HOME" "XDG_CACHE_HOME=$XDG_CACHE_HOME" \
        "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" "TMPDIR=$TMPDIR" \
        "HERDR_CONFIG_PATH=$HERDR_CONFIG_PATH" \
        "HERDR_SOCKET_PATH=$HERDR_SOCKET_PATH" "HERDR_DISABLE_SOUND=1" \
        "PATH=$PATH" "SHELL=/bin/sh" "TERM=xterm-256color" \
        "COLORTERM=truecolor" "LANG=en_US.UTF-8"
}

# Runs a command under exactly the isolated env.
apollo_env_run() {
    local vars=() line
    while IFS= read -r line; do vars+=("$line"); done < <(apollo_env_vars)
    /usr/bin/env -i "${vars[@]}" "$@"
}

# The isolated tmux server; never the default one.
tm() {
    "$TMUX_BIN" -S "$T/tmux.sock" -f /dev/null "$@"
}

# Records a pid (with its exe) the trap may kill.
apollo_record_pid() {
    local comm
    comm=$(ps -o comm= -p "$1" 2>/dev/null) || return 0
    [ -n "$comm" ] && APOLLO_PIDS+=("$1 $comm")
}

# $T, the username, host and real HOME replaced, for printed evidence.
sanitize() {
    sed -e "s#$TC#\$T#g" -e "s#$T#\$T#g" -e "s#$REAL_HOME#~#g" \
        -e "s#$ME#<user>#g" -e "s#$HOST_SHORT#<host>#g"
}

# Milliseconds since the epoch.
now_ms() {
    /usr/bin/perl -MTime::HiRes=time -e 'printf "%d\n", time * 1000'
}

apollo_env_cleanup() {
    local status=$? entry pid comm
    set +e
    trap - EXIT
    [ -n "${APOLLO_ENV_STOP_HOOK:-}" ] && "$APOLLO_ENV_STOP_HOOK"
    [ -S "$T/tmux.sock" ] && tm kill-server 2>/dev/null
    for pass in TERM KILL; do
        for entry in ${APOLLO_PIDS[@]+"${APOLLO_PIDS[@]}"}; do
            pid=${entry%% *}
            comm=${entry#* }
            if kill -0 "$pid" 2>/dev/null &&
                [ "$(ps -o comm= -p "$pid" 2>/dev/null)" = "$comm" ]; then
                kill "-$pass" "$pid" 2>/dev/null
            fi
        done
        [ "$pass" = TERM ] && sleep 1
    done
    case "$T" in
        /tmp/apollo-accept.?*) rm -rf "$T" ;;
    esac
    exit "$status"
}
