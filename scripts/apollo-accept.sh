#!/bin/bash
# End-to-end acceptance: an apollo client against a stock herdr server.
#
#   scripts/apollo-accept.sh <apollo> [stock=/opt/homebrew/bin/herdr]
#       [--local-only | --remote-only]
#
# Everything runs under one fresh `mktemp -d` root $T (see apollo-env.sh):
# HOME, XDG_*, HERDR_CONFIG_PATH, sockets, an isolated tmux server at
# $T/tmux.sock, a fake `ssh` and a fake remote HOME. The real ~/.config/herdr
# and default tmux server are only read (step 0) and compared (step 6).
#
# Each check prints `ok N <evidence>` or `not ok N <reason>`; any failure
# makes the script exit 1 after the remaining steps run.
set -u

usage() {
    echo "usage: $0 <apollo> [stock-herdr] [--local-only|--remote-only]" >&2
    exit 2
}

APOLLO=
STOCK=
MODE=all
for arg in "$@"; do
    case "$arg" in
        --local-only) MODE=local ;;
        --remote-only) MODE=remote ;;
        -h | --help) usage ;;
        -*) usage ;;
        *)
            if [ -z "$APOLLO" ]; then
                APOLLO=$arg
            elif [ -z "$STOCK" ]; then
                STOCK=$arg
            else
                usage
            fi
            ;;
    esac
done
[ -n "$APOLLO" ] || usage
STOCK=${STOCK:-/opt/homebrew/bin/herdr}
[ -x "$APOLLO" ] || { echo "not executable: $APOLLO" >&2; exit 2; }
[ -x "$STOCK" ] || { echo "not executable: $STOCK" >&2; exit 2; }
APOLLO=$(cd "$(dirname "$APOLLO")" && pwd -P)/$(basename "$APOLLO")
STOCK_REAL=$(cd "$(dirname "$STOCK")" && pwd -P)/$(basename "$STOCK")

HERE=$(cd "$(dirname "$0")" && pwd -P)
FIXTURE="$HERE/../tests/fixtures/apollo_full.toml"
[ -f "$FIXTURE" ] || { echo "missing fixture: $FIXTURE" >&2; exit 2; }

# shellcheck source=scripts/apollo-env.sh
. "$HERE/apollo-env.sh"

FAILED=0
ok() { printf 'ok %s %s\n' "$1" "$2" | sanitize; }
not_ok() {
    printf 'not ok %s %s\n' "$1" "$2" | sanitize
    FAILED=1
}
runs() { [ "$MODE" = all ] || [ "$MODE" = "$1" ]; }

# --- step 0: read-only snapshot of the real state --------------------------
ORIG_TMUX_TMPDIR=${TMUX_TMPDIR-}
real_stat() {
    if [ -e "$REAL_HOME/.config/herdr" ]; then
        stat -f '%m %z' "$REAL_HOME/.config/herdr"
    else
        echo absent
    fi
}
real_sha() {
    if [ -f "$REAL_HOME/.config/herdr/config.toml" ]; then
        shasum -a 256 "$REAL_HOME/.config/herdr/config.toml" | cut -d' ' -f1
    else
        echo absent
    fi
}
# The default tmux server's session names, read only; never printed.
real_tmux() {
    if [ -n "$ORIG_TMUX_TMPDIR" ]; then
        TMUX_TMPDIR=$ORIG_TMUX_TMPDIR "$TMUX_BIN" list-sessions -F '#{session_name}' 2>/dev/null
    else
        env -u TMUX_TMPDIR -u TMUX "$TMUX_BIN" list-sessions -F '#{session_name}' 2>/dev/null
    fi
    return 0
}
STAT0=$(real_stat)
SHA0=$(real_sha)
TMUX0=$(real_tmux | shasum -a 256 | cut -d' ' -f1)
TMUX0_COUNT=$(real_tmux | grep -c . || true)

apollo_env_init
ok 0 "snapshot ~/.config/herdr=${STAT0%% *}:${STAT0#* } config.toml=${SHA0:0:12} tmux-sessions=$TMUX0_COUNT"

# --- fixture world under $T ------------------------------------------------
RHOME="$T/rhome"
mkdir -p "$T/fakebin" "$T/rbin" "$T/work" "$T/demo" "$T/repo/src" \
    "$RHOME/.config/herdr" "$RHOME/.local/state" "$RHOME/.local/share" \
    "$RHOME/.cache" "$RHOME/run" "$RHOME/tmp" || exit 2
chmod 700 "$RHOME/run"
for v in "$RHOME" "$T/fakebin" "$T/rbin"; do
    case "$v" in "$T"/*) ;; *) exit 2 ;; esac
done
export PATH="$T/fakebin:$T/bin:/usr/bin:/bin:/usr/sbin:/sbin"
ln -s "$STOCK_REAL" "$T/bin/herdr"
ln -s "$STOCK_REAL" "$T/rbin/herdr"

{
    echo "onboarding = false"
    cat "$FIXTURE"
    # Plain ssh: a managed config would place control sockets in /tmp/hssh-*.
    printf '\n[remote]\nmanage_ssh_config = false\n'
} >"$HERDR_CONFIG_PATH"
echo "onboarding = false" >"$RHOME/.config/herdr/config.toml"
# A fixed prompt keeps host and user names off every screen.
echo "PS1='\$ '" >"$HOME/.profile"
echo "PS1='\$ '" >"$RHOME/.profile"

echo "linked" >"$T/demo/osc8.txt"
# The link URL must not be typed into the pane, or plain-URL detection would
# wrap the typed text and hide a missing OSC 8 passthrough.
printf '%s\n' "printf '\\033]8;;https://linked.example\\033\\\\linked\\033]8;;\\033\\\\\\n'" \
    >"$T/demo/osc8.sh"
echo "notes" >"$T/demo/notes.txt"
(
    cd "$T/repo" || exit 1
    export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
    /usr/bin/git init -q . &&
        echo "fn a() {}" >src/a.rs &&
        /usr/bin/git add src/a.rs &&
        /usr/bin/git -c user.name=accept -c user.email=accept@example.invalid \
            commit -q -m init &&
        echo "fn b() {}" >>src/a.rs
) || exit 2

# `isolated CMD...` runs CMD under exactly the isolated env (tmux panes too).
{
    echo '#!/bin/sh'
    printf 'cd %q || exit 2\n' "$T/work"
    printf 'exec /usr/bin/env -i'
    while IFS= read -r line; do printf ' %q' "$line"; done < <(apollo_env_vars)
    printf ' "$@"\n'
} >"$T/bin/isolated"
chmod 755 "$T/bin/isolated"

# The fake ssh: drops options up to the host, then runs the remote command
# with /bin/sh -c in the fake remote HOME, its own XDG dirs and state, and
# PATH=$T/rbin first. No HERDR_* var crosses over.
cat >"$T/fakebin/ssh" <<EOF
#!/bin/sh
echo \$\$ >>'$T/ssh.pids'
query=
host=
while [ \$# -gt 0 ]; do
    case "\$1" in
        -G) query=1; shift ;;
        -O) exit 255 ;;
        -[BbcDEeFIiJLlmoPpQRSWw]) shift 2 ;;
        -[BbcDEeFIiJLlmoPpQRSWw]?*) shift ;;
        --) shift; host=\$1; shift; break ;;
        -*) shift ;;
        *) host=\$1; shift; break ;;
    esac
done
[ "\$host" = demo-host ] || { echo "fake ssh: unknown host \$host" >&2; exit 255; }
[ -z "\$query" ] || exit 0
[ \$# -gt 0 ] || { echo "fake ssh: no remote command" >&2; exit 255; }
cd '$RHOME' || exit 255
exec /usr/bin/env -i HOME='$RHOME' USER='$ME' LOGNAME='$ME' \\
    PATH='$T/rbin':/usr/bin:/bin:/usr/sbin:/sbin \\
    XDG_CONFIG_HOME='$RHOME/.config' XDG_STATE_HOME='$RHOME/.local/state' \\
    XDG_DATA_HOME='$RHOME/.local/share' XDG_CACHE_HOME='$RHOME/.cache' \\
    XDG_RUNTIME_DIR='$RHOME/run' TMPDIR='$RHOME/tmp' SHELL=/bin/sh \\
    TERM=xterm-256color LANG=en_US.UTF-8 /bin/sh -c "\$*"
EOF
chmod 755 "$T/fakebin/ssh"

# shellcheck disable=SC2329 # used by stop_servers, the EXIT hook
remote_env_run() {
    /usr/bin/env -i HOME="$RHOME" PATH="$T/rbin:/usr/bin:/bin" \
        XDG_CONFIG_HOME="$RHOME/.config" XDG_STATE_HOME="$RHOME/.local/state" \
        XDG_DATA_HOME="$RHOME/.local/share" XDG_CACHE_HOME="$RHOME/.cache" \
        XDG_RUNTIME_DIR="$RHOME/run" TMPDIR="$RHOME/tmp" "$@"
}

# Servers on a socket under $T: pids of `server` processes holding it.
# shellcheck disable=SC2329 # used by stop_servers, the EXIT hook
socket_server_pids() {
    local pid
    for pid in $(lsof -t "$1" 2>/dev/null); do
        ps -o args= -p "$pid" 2>/dev/null | tr ' ' '\n' | grep -qx server && echo "$pid"
    done
}

# shellcheck disable=SC2329 # run by apollo_env_cleanup via APOLLO_ENV_STOP_HOOK
stop_servers() {
    local pid
    for pid in $(socket_server_pids "$RHOME/.config/herdr/herdr-client.sock"); do
        apollo_record_pid "$pid"
    done
    if [ -f "$T/ssh.pids" ]; then
        while read -r pid; do apollo_record_pid "$pid"; done <"$T/ssh.pids"
    fi
    for entry in ${WINDOW_PIDS[@]+"${WINDOW_PIDS[@]}"}; do
        [ -n "$entry" ] && apollo_record_pid "$entry"
    done
    [ -S "$RHOME/.config/herdr/herdr.sock" ] &&
        remote_env_run "$STOCK_REAL" server stop >/dev/null 2>&1
    [ -S "$HERDR_SOCKET_PATH" ] && apollo_env_run "$STOCK_REAL" server stop >/dev/null 2>&1
}
APOLLO_ENV_STOP_HOOK=stop_servers
WINDOW_PIDS=()

# --- tmux helpers -------------------------------------------------------------
SESSION=accept
TAB_ROW_RE='(X [^ ]+ #1|│ +1( |$))'

# capture-pane -p -e with SGR stripped, so styled runs read as text.
cap() { tm capture-pane -p -e -t "$SESSION:$1" 2>/dev/null | sed $'s/\e\\[[0-9;:]*m//g'; }

# wait_for WINDOW ERE SECONDS: true once a captured line matches.
wait_for() {
    local deadline=$(($(date +%s) + $3))
    while [ "$(date +%s)" -le "$deadline" ]; do
        cap "$1" | grep -Eq -- "$2" && return 0
        sleep 0.1
    done
    return 1
}

# Starts CMD... in a new isolated-env window; records its pane pid.
window() {
    local name=$1
    shift
    local cmd="$T/bin/isolated"
    local a
    for a in "$@"; do cmd="$cmd $(printf '%q' "$a")"; done
    tm new-window -d -t "$SESSION" -n "$name" "$cmd" || return 1
    local pid
    pid=$(tm display-message -p -t "$SESSION:$name" '#{pane_pid}' 2>/dev/null)
    [ -n "$pid" ] && WINDOW_PIDS+=("$pid") && apollo_record_pid "$pid"
}

close_window() { tm kill-window -t "$SESSION:$1" 2>/dev/null; sleep 0.3; }

# Types `echo WORD...` until a line shows the output (not the typed line).
round_trip() {
    local win=$1 word=$2 line
    shift 2
    for _ in 1 2 3; do
        tm send-keys -t "$SESSION:$win" "echo $word $*" Enter
        for _ in $(seq 1 50); do
            line=$(cap "$win" | grep -v echo | grep -m1 -- "$word")
            [ -n "$line" ] && { echo "${line##*│}"; return 0; }
            sleep 0.1
        done
    done
    return 1
}

screen_tail() { cap "$1" | grep -v '^ *$' | tail -n 6 | tr '\n' '|' | cut -c1-400; }

tm new-session -d -s "$SESSION" -n idle -x 160 -y 40 "/bin/sh -c 'while :; do sleep 60; done'" ||
    { not_ok 1 "isolated tmux would not start"; exit 1; }
tm set-option -g -t "$SESSION" history-limit 2000 >/dev/null 2>&1

# --- step 1: stock server on the isolated root -------------------------------
(cd "$T/work" && exec "$T/bin/isolated" "$STOCK_REAL" server) \
    </dev/null >"$T/server.out" 2>&1 &
SERVER_PID=$!
apollo_record_pid "$SERVER_PID"
CLIENT_SOCK="$T/run/herdr-client.sock"
for _ in $(seq 1 100); do
    [ -S "$CLIENT_SOCK" ] && break
    sleep 0.1
done
if [ -S "$CLIENT_SOCK" ] && kill -0 "$SERVER_PID" 2>/dev/null; then
    ok 1 "stock $("$STOCK_REAL" --version) server pid=$SERVER_PID socket=$CLIENT_SOCK"
else
    not_ok 1 "stock server did not come up: $(tr '\n' ' ' <"$T/server.out" | cut -c1-200)"
    exit 1
fi

# --- step 2: apollo attaches, shows the label, round-trips -------------------
if runs local; then
    window local "$APOLLO"
    if wait_for local "$TAB_ROW_RE" 20; then
        if line=$(round_trip local rt-ok); then
            ok 2 "round-trip: $line"
        else
            not_ok 2 "echo rt-ok did not round-trip: $(screen_tail local)"
        fi
        label=$(cap local | grep -Eo 'X [^ ]+ #1' | head -n1)
        if [ -n "$label" ]; then
            ok 2 "label: '$label'"
        else
            not_ok 2 "configured label ' {icon} {name}{zoom} ' (X <name> #1) missing; tab row: $(cap local | grep -E "$TAB_ROW_RE" | tail -n1 | sed 's/^.*│//')"
        fi
    else
        not_ok 2 "apollo drew no tab row: $(screen_tail local)"
    fi
    close_window local

    # --- latency: start to first tab row, same server -----------------------
    first_row_ms() {
        local t0 t1
        t0=$(now_ms)
        window lat "$1" || return 1
        while :; do
            cap lat | grep -Eq -- "$TAB_ROW_RE" && break
            [ $(($(now_ms) - t0)) -gt 20000 ] && { close_window lat; return 1; }
        done
        t1=$(now_ms)
        close_window lat
        echo $((t1 - t0))
    }
    median3() { printf '%s\n' "$@" | sort -n | sed -n 2p; }
    a1=$(first_row_ms "$APOLLO") a2=$(first_row_ms "$APOLLO") a3=$(first_row_ms "$APOLLO")
    s1=$(first_row_ms "$STOCK_REAL") s2=$(first_row_ms "$STOCK_REAL") s3=$(first_row_ms "$STOCK_REAL")
    if [ -n "$a1" ] && [ -n "$a2" ] && [ -n "$a3" ] && [ -n "$s1" ] && [ -n "$s2" ] && [ -n "$s3" ]; then
        A=$(median3 "$a1" "$a2" "$a3")
        S=$(median3 "$s1" "$s2" "$s3")
        echo "latency apollo=${A} stock=${S} (median of 3; apollo $a1/$a2/$a3, stock $s1/$s2/$s3)"
        if [ "$((A * 2))" -gt "$((S * 3 + 200))" ]; then
            not_ok latency "apollo ${A}ms > 1.5x stock ${S}ms + 100ms"
        fi
    else
        not_ok latency "a client drew no tab row within 20s"
    fi
fi

# --- step 3: apollo --remote through the fake ssh ----------------------------
if runs remote; then
    window remote "$APOLLO" --remote demo-host
    if wait_for remote "$TAB_ROW_RE" 40; then
        row=$(cap remote | grep -E "$TAB_ROW_RE" | tail -n1 | sed 's/^.*│//;s/  */ /g')
        # shellcheck disable=SC2016 # $HOME expands in the remote pane
        if line=$(round_trip remote rt-ok '$HOME'); then
            case "$line" in
                *"$RHOME"* | *"$(cd "$RHOME" && pwd -P)"*)
                    ok 3 "remote tab row '$row'; $line" ;;
                *) not_ok 3 "rt-ok ran outside the fake remote HOME: $line" ;;
            esac
        else
            not_ok 3 "remote echo rt-ok did not round-trip: $(screen_tail remote)"
        fi
    else
        not_ok 3 "apollo --remote drew no tab row: $(screen_tail remote)"
    fi
    close_window remote
fi

# --- step 4: host bytes carry OSC 8 links ------------------------------------
if runs local; then
    BYTES="$T/host.bytes"
    window record /usr/bin/script -q -F "$BYTES" "$APOLLO"
    if wait_for record "$TAB_ROW_RE" 20; then
        tm send-keys -t "$SESSION:record" "cd $T/demo && sh osc8.sh" Enter
        sleep 0.5
        tm send-keys -t "$SESSION:record" "echo https://plain.example/x" Enter
        sleep 0.5
        tm send-keys -t "$SESSION:record" "ls" Enter
        sleep 0.5
        tm send-keys -t "$SESSION:record" "cd $T/repo && git --no-pager status" Enter
        wait_for record 'modified: +src/a\.rs' 10 || true
        sleep 1.5
        # Plumbing: the pane output reached the screen, so a missing link
        # below is the link layer, not the recording.
        shown=
        unseen=
        for text in linked plain.example/x notes.txt src/a.rs; do
            if cap record | grep -v -e 'echo ' -e '&& sh osc8' | grep -qF -- "$text"; then
                shown="$shown $text"
            else
                unseen="$unseen $text"
            fi
        done
        if [ -z "$unseen" ]; then
            ok 4 "screen shows:$shown"
        else
            not_ok 4 "screen lacks:$unseen ($(screen_tail record))"
        fi
        missing=
        found=
        for want in "]8;;https://linked.example" "]8;;https://plain.example/x" \
            "]8;;file://@/demo/notes.txt" "]8;;file://@/repo/src/a.rs"; do
            hit=
            case "$want" in
                *@*)
                    for root in "$TC" "$T"; do
                        w=${want/@/$root}
                        LC_ALL=C grep -aqF -- "$w" "$BYTES" && hit=$w && break
                    done
                    ;;
                *) LC_ALL=C grep -aqF -- "$want" "$BYTES" && hit=$want ;;
            esac
            if [ -n "$hit" ]; then
                found="$found ${hit#]8;;}"
            else
                missing="$missing ${want/@/\$T}"
            fi
        done
        size=$(wc -c <"$BYTES" | tr -d ' ')
        [ -n "$found" ] && ok 4 "host bytes ($size) link:$found"
        [ -n "$missing" ] && not_ok 4 "host bytes ($size) lack OSC 8 for:$missing"
    else
        not_ok 4 "recorded apollo drew no tab row: $(screen_tail record)"
    fi
    close_window record
fi

# --- step 5: stock reads the same file ---------------------------------------
if runs local; then
    want=$'config: issues found\nunknown config section [apollo]; ignoring section'
    got=$("$T/bin/isolated" "$STOCK_REAL" config check)
    code=$?
    if [ "$got" = "$want" ] && [ "$code" = 1 ]; then
        ok 5 "stock config check exit=1: $(echo "$got" | tr '\n' '|')"
    else
        not_ok 5 "stock config check exit=$code: $(echo "$got" | tr '\n' '|' | cut -c1-300)"
    fi
    # [ui] tab_bar_position = "bottom" (default top) still applies in stock.
    window stockui "$STOCK_REAL"
    if wait_for stockui "$TAB_ROW_RE" 20; then
        rows=$(cap stockui | grep -nE "$TAB_ROW_RE" | cut -d: -f1 | tr '\n' ' ')
        total=$(cap stockui | wc -l | tr -d ' ')
        last=$(cap stockui | grep -nE "$TAB_ROW_RE" | tail -n1 | cut -d: -f1)
        if [ "$last" -ge $((total - 1)) ] && ! cap stockui | head -n1 | grep -Eq "$TAB_ROW_RE"; then
            ok 5 "stock applies [ui] with [apollo] present: tab row on line ${rows% }/$total (bottom)"
        else
            not_ok 5 "stock tab row on line(s) ${rows% } of $total; [ui] bottom not applied"
        fi
    else
        not_ok 5 "stock client drew no tab row: $(screen_tail stockui)"
    fi
    close_window stockui
fi

# --- step 6: the real state is unchanged -------------------------------------
STAT1=$(real_stat)
SHA1=$(real_sha)
TMUX1=$(real_tmux | shasum -a 256 | cut -d' ' -f1)
if [ "$STAT1" = "$STAT0" ] && [ "$SHA1" = "$SHA0" ] && [ "$TMUX1" = "$TMUX0" ]; then
    ok 6 "real ~/.config/herdr stat, config.toml sha and tmux sessions unchanged"
else
    diffs=
    [ "$STAT1" = "$STAT0" ] || diffs="$diffs stat"
    [ "$SHA1" = "$SHA0" ] || diffs="$diffs config.toml"
    [ "$TMUX1" = "$TMUX0" ] || diffs="$diffs tmux-sessions"
    not_ok 6 "real state changed:$diffs"
fi

exit "$FAILED"
