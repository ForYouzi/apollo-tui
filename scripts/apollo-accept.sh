#!/bin/bash
# End-to-end acceptance: an apollo client against its apollo-server companion.
#
#   scripts/apollo-accept.sh <apollo>
#       [--local-only | --remote-only] [--apollo-server PATH]
#
# Everything runs under one fresh root $T (see apollo-env.sh): the inner
# env (HOME, XDG_*, APOLLO_CONFIG_PATH, sockets), an isolated tmux server at
# $T/tmux.sock, a fake `ssh` and a fake remote HOME. The outer HOME is a
# sentinel at $T/outer-home; step 6 checks nothing touched it. The script
# reads nothing outside $T but the binaries it runs.
#
# Each check prints `ok N <evidence>`, `not ok N <reason>` or `skip N
# <reason>` (inspection unavailable); any `not ok` makes the script exit 1
# after the remaining steps run.
set -u

HERE=$(cd "$(dirname "$0")" && pwd -P)
# shellcheck source=scripts/apollo-env.sh
. "$HERE/apollo-env.sh"

usage() {
    echo "usage: $(basename "$0") <apollo> [--local-only|--remote-only] [--apollo-server PATH]" >&2
    exit 2
}
die() {
    printf '%s\n' "$*" | sanitize >&2
    exit 2
}

APOLLO=
COMPANION=
MODE=all
while [ "$#" -gt 0 ]; do
    arg=$1
    shift
    case "$arg" in
        --local-only) MODE=local ;;
        --remote-only) MODE=remote ;;
        --apollo-server)
            [ "$#" -gt 0 ] && [ -z "$COMPANION" ] && [ -n "$1" ] || usage
            COMPANION=$1
            shift
            ;;
        -h | --help) usage ;;
        -*) usage ;;
        *)
            if [ -z "$APOLLO" ]; then
                APOLLO=$arg
            else
                usage
            fi
            ;;
    esac
done
[ -n "$APOLLO" ] || usage
if [ -n "$COMPANION" ]; then
    [ -x "$COMPANION" ] && [ -f "$COMPANION" ] || die "companion is not executable: $COMPANION"
    COMPANION=$(cd "$(dirname "$COMPANION")" && pwd -P)/$(basename "$COMPANION")
fi
[ -x "$APOLLO" ] || die "not executable: $APOLLO"
APOLLO=$(cd "$(dirname "$APOLLO")" && pwd -P)/$(basename "$APOLLO")
if [ -z "$COMPANION" ]; then
    COMPANION="$(dirname "$APOLLO")/apollo-server"
    [ -x "$COMPANION" ] && [ -f "$COMPANION" ] || die "companion is not executable: $COMPANION"
fi
[ -n "$PYTHON_BIN" ] || die "python3 not found"
FIXTURE="$HERE/../crates/apollo-app/tests/fixtures/apollo_full.toml"
[ -f "$FIXTURE" ] || die "missing fixture: $FIXTURE"
[ -n "$TMUX_BIN" ] || die "tmux not found"

FAILED=0
ok() { printf 'ok %s %s\n' "$1" "$2" | sanitize; }
not_ok() {
    printf 'not ok %s %s\n' "$1" "$2" | sanitize
    FAILED=1
}
skip() { printf 'skip %s %s\n' "$1" "$2" | sanitize; }
runs() { [ "$MODE" = all ] || [ "$MODE" = "$1" ]; }

# --- step 0: outer sentinel and launchd baseline ----------------------------
apollo_env_init
LAUNCHD0=$(launchd_apollo_jobs)
LAUNCHD_STATUS=$?
if [ "$LAUNCHD_STATUS" = 3 ]; then
    LAUNCHD_NOTE="launchd=n/a"
else
    LAUNCHD_NOTE="launchd apollo jobs=$(printf '%s' "$LAUNCHD0" | grep -c . || true)"
fi
ok 0 "sentinel HOME=$OUTER_HOME config.toml=${SENTINEL_SHA:0:12} mtime=$SENTINEL_MTIME; $LAUNCHD_NOTE"

# --- fixture world under $T ------------------------------------------------
RHOME="$T/rhome"
for d in "$T/fakebin" "$T/rbin" "$T/work" "$T/demo" "$T/repo/src" \
    "$RHOME/.config/apollo" "$RHOME/.config/apollo-dev" "$RHOME/.local/state" "$RHOME/.local/share" \
    "$RHOME/.cache" "$RHOME/run" "$RHOME/tmp"; do
    guard_dir "$d"
done
chmod 700 "$RHOME/run"
for f in "$AE_CONFIG" "$RHOME/.config/apollo/config.toml" "$RHOME/.config/apollo-dev/config.toml" \
    "$AE_HOME/.profile" "$RHOME/.profile" "$T/demo/osc8.sh" "$T/demo/notes.txt" "$T/bin/isolated" \
    "$T/fakebin/ssh" "$T/bin/apollo" "$T/bin/apollo-server" \
    "$T/rbin/apollo" "$T/rbin/apollo-server" "$T/host.bytes"; do
    guard_path "$f"
done
export PATH="$T/fakebin:$T/bin:/usr/bin:/bin:/usr/sbin:/sbin"
ln -s "$APOLLO" "$T/bin/apollo"
ln -s "$COMPANION" "$T/bin/apollo-server"
ln -s "$APOLLO" "$T/rbin/apollo"
ln -s "$COMPANION" "$T/rbin/apollo-server"

{
    echo "onboarding = false"
    cat "$FIXTURE"
    # Plain ssh: a managed config would place control sockets in /tmp/hssh-*.
    printf '\n[remote]\nmanage_ssh_config = false\n'
} >"$AE_CONFIG"
printf 'onboarding = false\n[ui]\nsidebar_start_collapsed = false\n' >"$RHOME/.config/apollo/config.toml"
printf 'onboarding = false\n[ui]\nsidebar_start_collapsed = false\n' >"$RHOME/.config/apollo-dev/config.toml"
# A fixed prompt keeps host and user names off every screen.
echo "PS1='\$ '" >"$AE_HOME/.profile"
echo "PS1='\$ '" >"$RHOME/.profile"

# Intercept OS URL openers on both sides of the simulated SSH connection.
# Emit a receipt only; no fixture link reaches a browser or the network.
for launcher in open xdg-open; do
    guard_path "$T/fakebin/$launcher"
    guard_path "$T/rbin/$launcher"
    cat >"$T/fakebin/$launcher" <<EOF
#!/bin/sh
[ "\$#" -eq 1 ] || exit 2
printf '%s\n' "\$1" >>'$T/keyboard-links.log'
EOF
    chmod +x "$T/fakebin/$launcher" || die 'cannot install test URL opener'
    cp "$T/fakebin/$launcher" "$T/rbin/$launcher" || die 'cannot install remote test URL opener'
done
guard_path "$T/keyboard-links.log"

# The link URL must not be typed into the pane, or plain-URL detection would
# wrap the typed text and hide a missing OSC 8 passthrough.
printf '%s\n' "printf '\\033]8;;https://linked.example\\033\\\\linked\\033]8;;\\033\\\\\\n'" \
    >"$T/demo/osc8.sh"
echo "notes" >"$T/demo/notes.txt"
# git under `env -i`: the isolated HOME and PATH, no GIT_* from the caller.
fixture_git() {
    (cd "$T/repo" && /usr/bin/env -i HOME="$AE_HOME" PATH=/usr/bin:/bin \
        GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null LANG=C \
        git -c user.name=accept -c user.email=accept@example.invalid "$@")
}
echo "fn a() {}" >"$T/repo/src/a.rs"
{ fixture_git init -q . && fixture_git add src/a.rs && fixture_git commit -q -m init; } ||
    die "could not make the git fixture"
echo "fn b() {}" >>"$T/repo/src/a.rs"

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
# PATH=$T/rbin first. No APOLLO_* var crosses over.
cat >"$T/fakebin/ssh" <<EOF
#!/bin/sh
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
exec /usr/bin/env -i HOME='$RHOME' USER='$SANITIZE_USER' LOGNAME='$SANITIZE_USER' \\
    PATH='$T/rbin':/usr/bin:/bin:/usr/sbin:/sbin \\
    XDG_CONFIG_HOME='$RHOME/.config' XDG_STATE_HOME='$RHOME/.local/state' \\
    XDG_DATA_HOME='$RHOME/.local/share' XDG_CACHE_HOME='$RHOME/.cache' \\
    XDG_RUNTIME_DIR='$RHOME/run' TMPDIR='$RHOME/tmp' SHELL=/bin/sh \\
    SSH_CONNECTION='$FAKE_SSH_CONNECTION' \\
    TERM=xterm-256color LANG=en_US.UTF-8 /bin/sh -c "\$*"
EOF
chmod 755 "$T/fakebin/ssh"

# shellcheck disable=SC2329 # used by stop_servers, the EXIT hook
remote_env_run() {
    /usr/bin/env -i HOME="$RHOME" PATH="$T/rbin:/usr/bin:/bin" \
        XDG_CONFIG_HOME="$RHOME/.config" XDG_STATE_HOME="$RHOME/.local/state" \
        XDG_DATA_HOME="$RHOME/.local/share" XDG_CACHE_HOME="$RHOME/.cache" \
        XDG_RUNTIME_DIR="$RHOME/run" TMPDIR="$RHOME/tmp" \
        SSH_CONNECTION="$FAKE_SSH_CONNECTION" "$@"
}

# Stops both servers with their own `server stop`. Run by the EXIT trap,
# which then signals only the pids recorded at spawn time.
# shellcheck disable=SC2329 # run by apollo_env_cleanup via APOLLO_ENV_STOP_HOOK
stop_servers() {
    if [ -S "$RHOME/.config/apollo/apollo.sock" ] || [ -S "$RHOME/.config/apollo-dev/apollo.sock" ]; then
        remote_env_run "$APOLLO" server stop >/dev/null 2>&1
    fi
    [ -S "$AE_SOCKET" ] && apollo_env_run "$APOLLO" server stop >/dev/null 2>&1
}
APOLLO_ENV_STOP_HOOK=stop_servers

# --- tmux helpers -------------------------------------------------------------
SESSION=accept
TAB_ROW_RE='(X [^ ]+ #1|│ +1( |$))'

# capture-pane -p -e with SGR stripped, so styled runs read as text.
cap() { tm capture-pane -p -e -t "$SESSION:$1" 2>/dev/null | sed $'s/\e\\[[0-9;:]*m//g'; }

# wait_for WINDOW ERE SECONDS: true once a captured line matches.
wait_for() {
    local deadline=$(($(date +%s) + $3))
    while [ "$(date +%s)" -le "$deadline" ]; do
        LC_ALL=C grep -Eq -- "$2" <<<"$(cap "$1")" && return 0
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
    [ -n "$pid" ] && apollo_record_pid "$pid"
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
            [ -n "$line" ] && { printf '%s\n' "${line%%│*}" | sed 's/ *$//'; return 0; }
            sleep 0.1
        done
    done
    return 1
}

screen_tail() { cap "$1" | grep -v '^ *$' | tail -n 6 | tr '\n' '|' | cut -c1-400; }

tm new-session -d -s "$SESSION" -n idle -x 160 -y 40 "/bin/sh -c 'while :; do sleep 60; done'" ||
    { not_ok 1 "isolated tmux would not start"; exit 1; }
apollo_record_pid "$(tm display-message -p -t "$SESSION:idle" '#{pid}' 2>/dev/null)"
tm set-option -g -t "$SESSION" history-limit 2000 >/dev/null 2>&1

# --- step 1: companion server on the isolated root --------------------------
(cd "$T/work" && exec "$T/bin/isolated" "$COMPANION" server) \
    </dev/null >"$T/server.out" 2>&1 &
SERVER_PID=$!
apollo_record_pid "$SERVER_PID"
CLIENT_SOCK="$AE_RUNTIME_DIR/apollo-client.sock"
for _ in $(seq 1 100); do
    [ -S "$CLIENT_SOCK" ] && break
    sleep 0.1
done
if [ -S "$CLIENT_SOCK" ] && kill -0 "$SERVER_PID" 2>/dev/null; then
    ok 1 "companion $("$COMPANION" --version) server pid=$SERVER_PID socket=$CLIENT_SOCK"
else
    not_ok 1 "companion server did not come up: $(tr '\n' ' ' <"$T/server.out" | cut -c1-200)"
    exit 1
fi

# Wait for the old overlay to disappear before starting the next chord. A
# lone Esc can otherwise still be pending in the terminal input decoder.
dismiss_keyboard_overlay() {
    local win=$1 marker=$2 deadline=$(($(date +%s) + 5)) screen
    tm send-keys -t "$SESSION:$win" Escape || { not_ok menu "$win: could not send Escape"; return 1; }
    while [ "$(date +%s)" -le "$deadline" ]; do
        screen=$(set -o pipefail; cap "$win") || { not_ok menu "$win: capture failed"; return 1; }
        if ! grep -Fq -- "$marker" <<<"$screen"; then return 0; fi
        sleep 0.1
    done
    not_ok menu "$win: Escape did not dismiss '$marker'"
    return 1
}

# Commands keep control mode on; Escape returns to typing. Call it once any
# prompt is closed.
end_control_mode() {
    wait_for "$1" 'Control Mode' 5 || { not_ok menu "$1: control mode ended early"; return 1; }
    dismiss_keyboard_overlay "$1" 'Control Mode'
}

# Both isolated configs use the default ctrl+q prefix.
check_keyboard_menu() {
    local win=$1 spec marker
    tm send-keys -t "$SESSION:$win" C-q F10
    if ! wait_for "$win" 'reload config' 5; then
        not_ok menu "$win: prefix+F10 did not show global menu"
        return
    fi
    tm send-keys -t "$SESSION:$win" Down Enter
    if ! wait_for "$win" 'then press any key' 5; then
        not_ok menu "$win: menu did not open keybinds"
        return
    fi
    ok menu "$win: prefix+F10 opened menu and Down/Enter opened keybinds"
    dismiss_keyboard_overlay "$win" 'then press any key' || return
    for spec in 'F7:Rename' 'F8:New tab' 'F9:Rename pane'; do
        marker=${spec#*:}
        tm send-keys -t "$SESSION:$win" C-q "${spec%%:*}"
        if ! wait_for "$win" "$marker" 5; then
            not_ok context "$win: prefix+${spec%%:*} missing $marker"
            return
        fi
        ok context "$win: prefix+${spec%%:*} opened the context menu"
        if [ "${spec%%:*}" = F9 ]; then
            tm send-keys -t "$SESSION:$win" Enter
            marker='esc cancel'
            if ! wait_for "$win" "$marker" 5; then
                not_ok context "$win: pane rename prompt did not open"
                return
            fi
            ok context "$win: Enter opened the pane rename prompt"
        fi
        dismiss_keyboard_overlay "$win" "$marker" || return
    done
}

check_palette_rename() {
    local win=$1 run=$2 workspace label="palette-$1"
    workspace=$(set -o pipefail; "$run" "$APOLLO" workspace list | "$PYTHON_BIN" -I -c '
import json, sys
(focused,) = [w["workspace_id"] for w in json.load(sys.stdin)["result"]["workspaces"] if w["focused"]]
print(focused)
') || { not_ok palette "$win: cannot identify the focused workspace"; return; }
    tm send-keys -t "$SESSION:$win" C-q W
    if ! wait_for "$win" 'esc cancel' 5 || ! wait_for "$win" 'rename workspace' 5; then
        not_ok palette "$win: direct workspace rename did not open"; return
    fi
    dismiss_keyboard_overlay "$win" 'esc cancel' || return
    tm send-keys -t "$SESSION:$win" C-q p
    if ! wait_for "$win" '[Cc]ommand [Pp]alette' 5; then
        not_ok palette "$win: prefix+p did not open the command palette"; return
    fi
    tm send-keys -t "$SESSION:$win" -l 'WoRkSpAcE ReNaMe'
    if ! wait_for "$win" 'WoRkSpAcE ReNaMe' 5 || ! wait_for "$win" '[Rr]ename workspace' 5; then
        not_ok palette "$win: filtered command row was not displayed"; return
    fi
    tm send-keys -t "$SESSION:$win" Enter
    if ! wait_for "$win" 'esc cancel' 5 || ! wait_for "$win" 'rename workspace' 5; then
        not_ok palette "$win: selected command did not open the workspace rename prompt"; return
    fi
    tm send-keys -t "$SESSION:$win" C-c
    tm send-keys -t "$SESSION:$win" -l "$label"
    tm send-keys -t "$SESSION:$win" Enter
    local deadline=$(($(date +%s) + 5))
    while [ "$(date +%s)" -le "$deadline" ]; do
        if (set -o pipefail; "$run" "$APOLLO" workspace get "$workspace" | "$PYTHON_BIN" -I -c '
import json, sys
w = json.load(sys.stdin)["result"]["workspace"]
sys.exit((w["workspace_id"], w["label"], w["focused"]) != (sys.argv[1], sys.argv[2], True))
' "$workspace" "$label"); then
            ok palette "$win: mixed-case search opened workspace rename and server confirmed the exact focused target"; return
        fi
        sleep 0.1
    done
    not_ok palette "$win: server did not confirm the requested rename of $workspace"
}

# Put a known URL immediately above the shell prompt. Split its literal so
# that matching it proves the command output, not the echoed keystrokes.
check_keyboard_link() {
    local win=$1 url="https://link.example/$1" deadline
    : >"$T/keyboard-links.log"
    tm send-keys -t "$SESSION:$win" -l "printf '\n%s%s\n' 'https://link.' 'example/$win'"
    tm send-keys -t "$SESSION:$win" Enter
    wait_for "$win" "https://link\.example/$win" 5 || { not_ok link "$win: URL not painted"; return; }
    tm send-keys -t "$SESSION:$win" C-q '['
    wait_for "$win" ' COPY ' 5 || { not_ok link "$win: copy mode not painted"; return; }
    tm send-keys -t "$SESSION:$win" Up Home o
    deadline=$(($(date +%s) + 5))
    while [ "$(date +%s)" -le "$deadline" ] && [ ! -s "$T/keyboard-links.log" ]; do sleep 0.1; done
    if [ "$(cat "$T/keyboard-links.log")" = "$url" ]; then
        ok link "$win: copy-cursor shortcut handed the exact URL to the fake opener"
    else
        not_ok link "$win: copy-cursor shortcut did not hand the exact URL to the fake opener"
    fi
    tm send-keys -t "$SESSION:$win" q
}

# At the right edge, trailing padding is absent from a plain tmux capture.
# Measure the left side in display columns so UTF-8 ellipsis in long hostnames
# never skews the divider coordinate on BSD awk.
display_state() {
    local cols
    cols=$(tm display-message -p -t "$SESSION:$1" '#{pane_width}') || return 1
    (set -o pipefail; cap "$1" | "$PYTHON_BIN" -I -c '
import re, sys, unicodedata
cols = int(sys.argv[1])
pat = re.compile(r"^» new +workspaces +(grouped|priority) +menu *$")
def width(s):
    return sum(0 if unicodedata.combining(c) else (2 if unicodedata.east_asian_width(c) in ("W", "F") else 1) for c in s)
for line in sys.stdin:
    parts = line.rstrip("\r\n").split("│")
    if len(parts) == 2:
        m = pat.match(parts[1])
        if m:
            print(f"{cols - width(parts[0])}:{m.group(1)}")
' "$cols")
}

check_keyboard_display() {
    local win=$1 initial width step want deadline
    initial=$(display_state "$win")
    case "$initial" in *:grouped) width=${initial%:*};; *) not_ok display "$win: expected grouped agent header, got $initial"; return;; esac
    # One prefix, then bare keys: control mode lasts until Escape.
    tm send-keys -t "$SESSION:$win" C-q || { not_ok display "$win: could not send the prefix"; return; }
    for step in "S-Left:$((width-1)):grouped" "S-Left:$((width-2)):grouped" "S-Right:$((width-1)):grouped" \
        "C-Left:$((width-2)):grouped" "C-Right:$((width-1)):grouped" \
        "C-Home:$width:grouped" "F6:$width:priority" "F6:$width:grouped"; do
        want=${step#*:}
        tm send-keys -t "$SESSION:$win" "${step%%:*}" || { not_ok display "$win: could not send ${step%%:*}"; return; }
        deadline=$(($(date +%s)+5))
        while [ "$(date +%s)" -le "$deadline" ] && [ "$(display_state "$win")" != "$want" ]; do sleep 0.1; done
        if [ "$(display_state "$win")" != "$want" ]; then not_ok display "$win: ${step%%:*} expected $want, got $(display_state "$win")"; return; fi
    done
    end_control_mode "$win" && round_trip "$win" typing-again >/dev/null ||
        { not_ok display "$win: Escape did not return to typing"; return; }
    ok display "$win: one prefix resized and reset the sidebar and switched agent order both ways; Escape returned to typing"
}

check_sidebar_drag() {
    local win=$1 initial width cols divider dest y=4 want deadline
    initial=$(display_state "$win")
    case "$initial" in *:grouped) width=${initial%:*};; *) not_ok drag "$win: cannot locate right sidebar"; return;; esac
    cols=$(tm display-message -p -t "$SESSION:$win" '#{pane_width}') || { not_ok drag "$win: no screen size"; return; }
    divider=$((cols-width+1)); dest=$((divider-4)); want="$((width+4)):grouped"
    tm send-keys -t "$SESSION:$win" -l "$(printf '\033[<0;%s;%sM\033[<32;%s;%sM\033[<0;%s;%sm' "$divider" "$y" "$dest" "$y" "$dest" "$y")"
    deadline=$(($(date +%s)+5))
    while [ "$(date +%s)" -le "$deadline" ] && [ "$(display_state "$win")" != "$want" ]; do sleep 0.1; done
    if [ "$(display_state "$win")" != "$want" ]; then not_ok drag "$win: dragging the displayed divider left did not widen the sidebar"; return; fi
    tm send-keys -t "$SESSION:$win" -l "$(printf '\033[<0;%s;%sM\033[<0;%s;%sm\033[<0;%s;%sM\033[<0;%s;%sm' "$dest" "$y" "$dest" "$y" "$dest" "$y" "$dest" "$y")"
    deadline=$(($(date +%s)+5))
    while [ "$(date +%s)" -le "$deadline" ] && [ "$(display_state "$win")" != "$initial" ]; do sleep 0.1; done
    if [ "$(display_state "$win")" = "$initial" ]; then ok drag "$win: right-divider drag widened by four cells and double-click reset the width"; else not_ok drag "$win: double-click did not reset the width"; fi
}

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
            not_ok 2 "configured label ' {icon} {name}{zoom} ' (X <name> #1) missing; tab row: $(cap local | grep -E "$TAB_ROW_RE" | tail -n1 | sed 's/│.*$//')"
        fi
    else
        not_ok 2 "apollo drew no tab row: $(screen_tail local)"
    fi
    check_keyboard_menu local
    check_keyboard_display local
    check_sidebar_drag local
    check_keyboard_link local
    check_palette_rename local apollo_env_run
    close_window local
fi

# --- step 3: apollo --remote through the fake ssh ----------------------------
if runs remote; then
    window remote "$APOLLO" --remote demo-host
    if wait_for remote "$TAB_ROW_RE" 40; then
        row=$(cap remote | grep -E "$TAB_ROW_RE" | tail -n1 | sed 's/│.*$//;s/  */ /g')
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
    check_keyboard_menu remote
    check_keyboard_display remote
    check_sidebar_drag remote
    check_keyboard_link remote
    check_palette_rename remote remote_env_run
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
            if grep -qF -- "$text" <<<"$(cap record | grep -v -e 'echo ' -e '&& sh osc8')"; then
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
        unchecked=
        for uri in https://linked.example https://plain.example/x \
            "file://$TC/demo/notes.txt" "file://$TC/repo/src/a.rs"; do
            osc8_has "$BYTES" "$uri"
            case $? in
                0) found="$found $uri" ;;
                3) unchecked="$unchecked $uri" ;;
                *) missing="$missing $uri" ;;
            esac
        done
        size=$(wc -c <"$BYTES" | tr -d ' ')
        [ -n "$found" ] && ok 4 "host bytes ($size) have ESC]8;<params>;<uri>ST for:$found"
        [ -n "$missing" ] && not_ok 4 "host bytes ($size) lack ESC]8;<params>;<uri>ST for:$missing"
        [ -n "$unchecked" ] && skip 4 "python3 unavailable; OSC 8 not inspected for:$unchecked"
    else
        not_ok 4 "recorded apollo drew no tab row: $(screen_tail record)"
    fi
    close_window record
fi

# --- step 5: apollo config check accepts the full fixture --------------------
if runs local; then
    want='config: ok'
    got=$("$T/bin/isolated" "$APOLLO" config check)
    code=$?
    if [ "$got" = "$want" ] && [ "$code" = 0 ]; then
        ok 5 "apollo config check exit=0: $got"
    else
        not_ok 5 "apollo config check exit=$code: $(echo "$got" | tr '\n' '|' | cut -c1-300)"
    fi
fi

# The server reply and the client frame arrive independently. Check the two
# fixture labels in the right sidebar, not in the tab or pane.
reorder_frame_matches() {
    (set -o pipefail; cap reorder | LC_ALL=C awk -F '│' -v want="$1" '
        NF > 1 {
            if (!body) { if ($NF ~ /^ workspaces/) body = 1; next }
            if ($NF ~ /(|) order-[AB]/ && match($NF, /order-[AB]/)) {
                seen = seen (seen ? "," : "") substr($NF, RSTART, RLENGTH)
            }
        }
        END { exit seen != want }
    ')
}

wait_reorder() {
    local run=$1 order=$2 deadline=$(($(date +%s) + 5)) ok_frame=0
    while [ "$(date +%s)" -le "$deadline" ]; do
        if "$run" "$APOLLO" workspace list | "$PYTHON_BIN" -I -c '
import json, sys
rows = json.load(sys.stdin)["result"]["workspaces"]
labels = [w["label"] for w in rows if w["label"] in ("order-A", "order-B")]
focus = [w["label"] for w in rows if w["focused"]]
sys.exit(labels != sys.argv[1].split(",") or focus != ["order-B"])
' "$order"; then
            tm send-keys -t "$SESSION:reorder" C-q w || return 1
            while [ "$(date +%s)" -le "$deadline" ]; do
                if reorder_frame_matches "$order"; then ok_frame=1; break; fi
                sleep 0.1
            done
            tm send-keys -t "$SESSION:reorder" Escape
            wait_for reorder '│ Agents' 5 || true
            [ "$ok_frame" -eq 1 ] && return 0
            return 1
        fi
        sleep 0.1
    done
    return 1
}

check_keyboard_reorder() {
    local kind=$1 run=$2 a b
    shift 2
    window reorder "$APOLLO" "$@" || { not_ok reorder "$kind: attach failed"; return; }
    if ! wait_for reorder "$TAB_ROW_RE" 40; then
        not_ok reorder "$kind: no shell frame"; close_window reorder; return
    fi
    for a in A B; do
        "$run" "$APOLLO" workspace create --label "order-$a" --cwd "$T/work" --focus >/dev/null ||
            { not_ok reorder "$kind: workspace fixture creation failed"; close_window reorder; return; }
    done
    if ! wait_reorder "$run" order-A,order-B; then
        not_ok reorder "$kind: focused fixture or initial order incorrect"; close_window reorder; return
    fi
    for b in 'S-Up:order-B,order-A' 'S-Down:order-A,order-B'; do
        tm send-keys -t "$SESSION:reorder" C-q "${b%%:*}"
        if wait_reorder "$run" "${b#*:}"; then
            ok reorder "$kind: ${b%%:*} reordered workspaces without changing focus"
        else
            not_ok reorder "$kind: ${b%%:*} did not produce ${b#*:} with order-B focused"
            break
        fi
    done
    close_window reorder
}
check_presented_navigator() {
    local kind=$1 run=$2 dest
    shift 2
    window nav "$APOLLO" "$@" || { not_ok navigator "$kind: attach failed"; return; }
    wait_for nav 'spaces' 40 || { not_ok navigator "$kind: no attached frame"; close_window nav; return; }
    dest=$(set -o pipefail; "$run" "$APOLLO" tab create --label nav-destination --no-focus |
        "$PYTHON_BIN" -I -c 'import json,sys; print(json.load(sys.stdin)["result"]["root_pane"]["pane_id"])') ||
        { not_ok navigator "$kind: destination tab creation failed"; close_window nav; return; }
    tm send-keys -t "$SESSION:nav" C-q g
    wait_for nav ' Go to ' 5 || { not_ok navigator "$kind: navigator did not open"; close_window nav; return; }
    tm send-keys -t "$SESSION:nav" -l '/nav-destination'
    # The detail row proves the highlighted target was painted, not merely that the query echoed.
    if ! wait_for nav " / nav-destination / $dest([[:space:]]|│|$)" 5; then
        not_ok navigator "$kind: destination was not presented"; close_window nav; return
    fi
    tm send-keys -t "$SESSION:nav" Enter
    if end_control_mode nav && round_trip nav nav-focus-ok >/dev/null &&
        "$run" "$APOLLO" pane wait-output "$dest" --source visible --regex '(?m)^nav-focus-ok[ \t]*\r?$' --timeout 5000 >/dev/null; then
        ok navigator "$kind: fresh Enter focused the presented pane and input reached it"
    else
        not_ok navigator "$kind: selected pane did not receive focus and input"
    fi
    close_window nav
}

tree_agent_names() {
    (set -o pipefail; "$1" "$APOLLO" agent list | "$PYTHON_BIN" -I -c '
import json,sys
print(sorted((a["pane_id"],a.get("name")) for a in json.load(sys.stdin)["result"]["agents"]))')
}

check_tree_agent_rename() {
    local kind=$1 run=$2 child=$3 name label before_local before_remote
    if [ "$kind" = remote ]; then
        before_local=$(tree_agent_names apollo_env_run) && before_remote=$(tree_agent_names "$run") || return 1
        tm send-keys -t "$SESSION:tree" r && wait_for tree 'verified Local' 5 || return 1
        ! grep -q 'esc cancel' <<<"$(cap tree)" || return 1
        [ "$(tree_agent_names apollo_env_run)" = "$before_local" ] && [ "$(tree_agent_names "$run")" = "$before_remote" ] || return 1
        ok rename 'remote: tree r explained why rename was unavailable and neither server changed'
    else
        window tree-observer "$APOLLO" && wait_for tree-observer 'ink-agent.*blocked' 10 || return 1
        for name in tree-name ''; do
            tm send-keys -t "$SESSION:tree" r && wait_for tree 'rename agent' 5 && wait_for tree 'esc cancel' 5 || return 1
            tm send-keys -t "$SESSION:tree" C-c || return 1
            if [ -n "$name" ]; then tm send-keys -t "$SESSION:tree" -l "$name" || return 1; fi
            tm send-keys -t "$SESSION:tree" Enter || return 1
            label=${name:-pi}
            wait_for tree-observer "│.* $label +! blocked([[:space:]]|▕)*$" 8 || return 1
            (set -o pipefail; "$run" "$APOLLO" agent get "$child" | "$PYTHON_BIN" -I -c '
import json,sys
a=json.load(sys.stdin)["result"]["agent"]
sys.exit((a["pane_id"],a.get("name"),a["focused"]) != (sys.argv[1],sys.argv[2] or None,False))' "$child" "$name") || return 1
            if [ -n "$name" ]; then
                tm send-keys -t "$SESSION:tree" C-q w && wait_for tree '│┃>.*tree-alpha' 5 &&
                    tm send-keys -t "$SESSION:tree" Down && wait_for tree "│┃>.* $label +! blocked" 5 || return 1
            fi
        done
        ok rename 'local: tree r renamed and cleared the nonfocused pane; server and a second client agreed'
    fi
}

check_tree_close_preview() {
    local kind=$1 run=$2 workspace=$3 other=$4 deadline
    tm send-keys -t "$SESSION:tree" C-q w && wait_for tree '│┃>.*tree-alpha' 5 &&
        tm send-keys -t "$SESSION:tree" Down Down Down && wait_for tree '│┃>.*beta-edited' 5 &&
        tm send-keys -t "$SESSION:tree" D && wait_for tree 'Close workspace[?]' 5 || return 1
    if ! wait_for tree 'beta-edited — 1 pane' 3; then
        tm send-keys -t "$SESSION:tree" Escape
        return 1
    fi
    tm send-keys -t "$SESSION:tree" Enter || return 1
    deadline=$(($(date +%s)+5))
    while [ "$(date +%s)" -le "$deadline" ]; do
        if (set -o pipefail; "$run" "$APOLLO" workspace list | "$PYTHON_BIN" -I -c '
import json,sys
ws={w["workspace_id"]: (w["label"],w["focused"]) for w in json.load(sys.stdin)["result"]["workspaces"]}
sys.exit(ws.get(sys.argv[1]) != ("tree-alpha",True) or sys.argv[2] in ws)' "$workspace" "$other"); then
            ok tree "$kind: D confirmed and closed only the displayed disposable workspace; server kept the original focus"
            return 0
        fi
        sleep 0.1
    done
    return 1
}

check_workspace_tree() {
    local kind=$1 run=$2 workspace child other agent_label marker="tree-input-$1" deadline
    shift 2
    window tree "$APOLLO" "$@" || { not_ok tree "$kind: attach failed"; return; }
    wait_for tree "$TAB_ROW_RE" 40 || { not_ok tree "$kind: no attached terminal"; close_window tree; return; }
    workspace=$(set -o pipefail; "$run" "$APOLLO" workspace create --label tree-alpha --cwd "$T/work" --focus |
        "$PYTHON_BIN" -I -c 'import json,sys; print(json.load(sys.stdin)["result"]["workspace"]["workspace_id"])') || { not_ok tree "$kind: first workspace fixture failed"; close_window tree; return; }
    child=$(set -o pipefail; "$run" "$APOLLO" tab create --workspace "$workspace" --label inspect --no-focus |
        "$PYTHON_BIN" -I -c 'import json,sys; print(json.load(sys.stdin)["result"]["root_pane"]["pane_id"])') || { not_ok tree "$kind: child pane fixture failed"; close_window tree; return; }
    if ! "$run" "$APOLLO" pane report-agent "$child" --source test --agent pi --state blocked >/dev/null ||
        ! "$run" "$APOLLO" agent rename "$child" ink-agent >/dev/null; then
        not_ok tree "$kind: agent fixture failed"; close_window tree; return
    fi
    other=$(set -o pipefail; "$run" "$APOLLO" workspace create --label tree-beta --cwd "$T/work" --no-focus |
        "$PYTHON_BIN" -I -c 'import json,sys; print(json.load(sys.stdin)["result"]["workspace"]["workspace_id"])') || { not_ok tree "$kind: second workspace fixture failed"; close_window tree; return; }
    if ! wait_for tree 'ink-agent' 10; then
        not_ok tree "$kind: agent did not appear in sidebar index"; close_window tree; return
    fi
    tm send-keys -t "$SESSION:tree" C-q w; wait_for tree '│┃>.*tree-alpha' 5 || { not_ok tree "$kind: no presented workspace preview"; close_window tree; return; }
    if ! wait_for tree 'tree-beta' 10 || ! (set -o pipefail; cap tree | awk -F '│' '
        NF>1 {
            s=$NF
            if (!body) { if (s ~ /^ workspaces/) body=1; next }
            if (!a && index(s,"tree-alpha")) a=NR
            if (!b && index(s,"tree-beta")) b=NR
            if (!c && index(s,"ink-agent")) c=NR
        }
        END {exit !(a && a<c && c<b)}'); then
        not_ok tree "$kind: agent not between its workspace and the next workspace"; close_window tree; return
    fi
    tm send-keys -t "$SESSION:tree" Left
    if ! wait_for tree 'tree-alpha.*1·blocked' 5 || grep -q 'ink-agent' <<<"$(cap tree)"; then
        not_ok tree "$kind: folding did not hide the agent and preserve its urgency"; close_window tree; return
    fi
    tm send-keys -t "$SESSION:tree" Right; wait_for tree 'ink-agent.*blocked' 5 || { not_ok tree "$kind: agent not restored after unfold"; close_window tree; return; }
    tm send-keys -t "$SESSION:tree" Down; wait_for tree '│┃>.*ink-agent' 5 || { not_ok tree "$kind: child was not visibly selected"; close_window tree; return; }
    if ! check_tree_agent_rename "$kind" "$run" "$child"; then
        not_ok rename "$kind: selected agent rename did not meet the server and client checks"; close_window tree-observer; close_window tree; return
    fi
    if [ "$kind" = local ]; then close_window tree-observer; agent_label=pi; else agent_label=ink-agent; fi
    tm send-keys -t "$SESSION:tree" C-q w; wait_for tree '│┃>.*tree-alpha' 5 || { not_ok tree "$kind: selector did not reopen after rename"; close_window tree; return; }
    tm send-keys -t "$SESSION:tree" Down; wait_for tree "│┃>.* $agent_label +! blocked" 5 || { not_ok tree "$kind: child was not reselected after rename"; close_window tree; return; }
    tm send-keys -t "$SESSION:tree" Enter
    if round_trip tree "$marker" >/dev/null && "$run" "$APOLLO" pane wait-output "$child" --source visible --regex "(?m)^${marker}[ \t]*\r?$" --timeout 5000 >/dev/null; then
        ok tree "$kind: folded branch kept blocked count and Enter sent input to the exact child pane"
    else
        not_ok tree "$kind: input did not reach the selected child"; close_window tree; return
    fi
    tm send-keys -t "$SESSION:tree" C-q w; wait_for tree '│┃>.*tree-alpha' 5 || { not_ok tree "$kind: selector did not reopen"; close_window tree; return; }
    # The expanded branch contains its agent and its plain terminal before beta.
    tm send-keys -t "$SESSION:tree" Down Down Down; wait_for tree '│┃>.*tree-beta' 5 || { not_ok tree "$kind: could not preview other workspace"; close_window tree; return; }
    tm send-keys -t "$SESSION:tree" r; wait_for tree 'esc cancel' 5 || { not_ok tree "$kind: previewed workspace rename prompt did not open"; close_window tree; return; }
    tm send-keys -t "$SESSION:tree" C-c; tm send-keys -t "$SESSION:tree" -l 'beta-edited'; tm send-keys -t "$SESSION:tree" Enter
    deadline=$(($(date +%s)+5))
    while [ "$(date +%s)" -le "$deadline" ]; do
        if (set -o pipefail; "$run" "$APOLLO" workspace list | "$PYTHON_BIN" -I -c '
import json,sys
ws = {w["workspace_id"]: (w["label"],w["focused"]) for w in json.load(sys.stdin)["result"]["workspaces"]}
sys.exit(ws.get(sys.argv[1]) != ("tree-alpha",True) or ws.get(sys.argv[2]) != ("beta-edited",False))
' "$workspace" "$other"); then
            ok tree "$kind: r renamed only the previewed workspace and left focus on its original workspace"
            check_tree_close_preview "$kind" "$run" "$workspace" "$other" || not_ok close "$kind: wrong workspace confirmation or server retained the wrong workspace"
            close_window tree; return
        fi
        sleep 0.1
    done
    not_ok tree "$kind: server did not confirm the unfocused workspace rename"; close_window tree
}

if runs local; then check_workspace_tree local apollo_env_run; fi
if runs remote; then check_workspace_tree remote remote_env_run --remote demo-host; fi
if runs local; then check_keyboard_reorder local apollo_env_run; fi
if runs remote; then check_keyboard_reorder remote remote_env_run --remote demo-host; fi
if runs local; then check_presented_navigator local apollo_env_run; fi
if runs remote; then check_presented_navigator remote remote_env_run --remote demo-host; fi

# Last fixture: one active remote and one disabled, uniquely named machine.
# Write only under the test XDG state root. Dev and release clients use
# different catalog directories, so seed both rather than infer the build.
check_navigator_reselection() {
    local dest
    dest=$(set -o pipefail; apollo_env_run "$APOLLO" tab create --label nav-local-recover --no-focus |
        "$PYTHON_BIN" -I -c 'import json,sys; print(json.load(sys.stdin)["result"]["root_pane"]["pane_id"])') || return 1
    tm send-keys -t "$SESSION:fold" C-q g && wait_for fold ' Go to ' 5 || return 1
    tm send-keys -t "$SESSION:fold" -l '/fold-child'
    wait_for fold 'fold-child / [^/]+ / [[:alnum:]_-]+' 5 || { echo 'remote pane detail not shown' >&2; return 1; }
    apollo_env_run "$APOLLO" machine disable 0123456789abcdef0123456789abcdef >/dev/null || return 1
    wait_for fold '0 terminals' 10 || { echo 'retired endpoint still listed' >&2; return 1; }
    tm send-keys -t "$SESSION:fold" C-u
    tm send-keys -t "$SESSION:fold" -l 'nav-local-recover'
    wait_for fold " / nav-local-recover / $dest([[:space:]]|│|$)" 5 || { echo 'local pane detail not shown' >&2; return 1; }
    tm send-keys -t "$SESSION:fold" Enter
    end_control_mode fold && round_trip fold nav-reselected >/dev/null &&
        apollo_env_run "$APOLLO" pane wait-output "$dest" --source visible --regex '(?m)^nav-reselected[ \t]*\r?$' --timeout 5000 >/dev/null
}

check_federated_palette_recent() {
    local dest profile=0123456789abcdef0123456789abcdef
    dest=$(set -o pipefail; remote_env_run "$APOLLO" workspace create --label recent-handoff --cwd "$T/work" --no-focus |
        "$PYTHON_BIN" -I -c 'import json,sys; print(json.load(sys.stdin)["result"]["root_pane"]["pane_id"])') || return 1
    remote_env_run "$APOLLO" pane report-agent "$dest" --source test --agent pi --state working >/dev/null || return 1
    remote_env_run "$APOLLO" agent rename "$dest" remote-reviewer >/dev/null || return 1
    apollo_env_run "$APOLLO" machine enable "$profile" >/dev/null || return 1
    wait_for fold 'remote-reviewer' 25 || { echo 'remote agent did not appear before opening palette' >&2; return 1; }
    tm send-keys -t "$SESSION:fold" C-q p && wait_for fold 'Command palette' 5 || return 1
    tm send-keys -t "$SESSION:fold" -l 'rEmOtE-rEvIeWeR fOcUs'
    if ! wait_for fold 'rEmOtE-rEvIeWeR fOcUs' 5 || ! wait_for fold 'focus agent · remote-reviewer' 5; then
        echo 'filtered row was not presented' >&2; return 1
    fi
    tm send-keys -t "$SESSION:fold" Enter
    if ! end_control_mode fold || ! round_trip fold palette-handoff-confirmed >/dev/null || ! remote_env_run "$APOLLO" pane wait-output "$dest" --source visible --regex '(?m)^palette-handoff-confirmed[ \t]*\r?$' --timeout 5000 >/dev/null; then
        echo 'input did not reach the exact remote pane' >&2; return 1
    fi
    "$PYTHON_BIN" -I - "$AE_STATE_HOME" "$profile" "$dest" <<'PYRECENT' || return 1
import json, pathlib, sys
root, profile, target = pathlib.Path(sys.argv[1]), *sys.argv[2:]
pair = ['focus_agent', target]
matches = [
    (key, history)
    for path in root.glob('*/client-shell/*.apollo-recents.json')
    for key, history in json.loads(path.read_text()).items()
    if pair in history['entries']
]
assert len(matches) == 1, 'expected exactly one history containing the completed focus'
key, history = matches[0]
assert key == 'ssh:' + profile and history['boot'] and history['entries'][0] == pair, 'incorrect destination or recent order'
PYRECENT
    close_window fold
    window fold "$APOLLO" || return 1
    # Remote metadata is visible before the restored endpoint accepts pane input.
    if ! wait_for fold '│┃ ┃ 󰏿 remote-reviewer +● working([[:space:]]|▕)*$' 30 ||
        ! round_trip fold palette-restart-ready >/dev/null ||
        ! remote_env_run "$APOLLO" pane wait-output "$dest" --source visible --regex '(?m)^palette-restart-ready[ \t]*\r?$' --timeout 5000 >/dev/null; then
        echo 'new client did not restore input to the original remote pane' >&2; return 1
    fi
    if ! tm send-keys -t "$SESSION:fold" C-q p || ! wait_for fold 'Command palette' 5; then
        echo 'palette did not open on the restored endpoint' >&2; return 1
    fi
    wait_for fold 'Recent · focus agent · remote-reviewer' 5 || { echo 'open palette did not show the persisted remote recent' >&2; return 1; }
}

check_keyboard_machine_fold() {
    local appdir catalog marker deadline actual want fold_pane total summary
    for appdir in apollo apollo-dev; do
        catalog="$AE_STATE_HOME/$appdir/client/endpoints.json"
        guard_path "$catalog"
        [ ! -e "$catalog" ] || { not_ok machine 'unexpected pre-existing fixture catalog'; return; }
        cat >"$catalog" <<'CATALOG'
{"version":1,"ssh":[{"id":"0123456789abcdef0123456789abcdef","label":"Demo online","target":"demo-host","session":"default","enabled":true},{"id":"fedcba9876543210fedcba9876543210","label":"Lab off","target":"offline-host","session":"default","enabled":false}]}
CATALOG
    done
    fold_pane=$(set -o pipefail; remote_env_run "$APOLLO" workspace create --label fold-child --cwd "$T/work" --no-focus |
        "$PYTHON_BIN" -I -c 'import json,sys; print(json.load(sys.stdin)["result"]["root_pane"]["pane_id"])') || { not_ok machine 'could not seed remote child'; return; }
    if ! remote_env_run "$APOLLO" pane report-agent "$fold_pane" --source test --agent pi --state blocked >/dev/null ||
        ! remote_env_run "$APOLLO" agent rename "$fold_pane" fold-blocker >/dev/null; then
        not_ok machine 'could not seed remote blocker'; return
    fi
    total=$(set -o pipefail; remote_env_run "$APOLLO" agent list | "$PYTHON_BIN" -I -c '
import json,sys
agents=json.load(sys.stdin)["result"]["agents"]
assert any(a["pane_id"]==sys.argv[1] and a["agent_status"]=="blocked" for a in agents)
print(len(agents))' "$fold_pane") || { not_ok machine 'server did not confirm the remote blocker'; return; }
    summary="$total agents · blocked"; [ "$total" -ne 1 ] || summary='1 agent · blocked'
    window fold "$APOLLO" || { not_ok machine 'federated window did not start'; return; }
    if ! wait_for fold 'fold-child' 30; then
        not_ok machine "remote child missing: $(screen_tail fold)"; close_window fold; return
    fi
    # The current local pane is the last local row in this fixture. Down
    # selects the following online machine, not any of its workspace rows.
    for marker in '▸' '▾'; do
        tm send-keys -t "$SESSION:fold" C-q g
        wait_for fold ' Go to ' 5 || { not_ok machine 'navigator did not open'; close_window fold; return; }
        tm send-keys -t "$SESSION:fold" Down Space
        want="$marker:0"; [ "$marker" = '▾' ] && want="$marker:1"
        deadline=$(($(date +%s)+5))
        while :; do
            actual=$(set -o pipefail; cap fold | awk -F '│' 'NF>1 {
                if ($NF ~ /▸ Demo online/) header="▸"; if ($NF ~ /▾ Demo online/) header="▾";
                if (index($NF,"fold-child")) child=1;
            } / Go to / {nav=1} END {if (!nav && header) print header ":" (child+0)}') || actual='capture failed'
            [ "$actual" = "$want" ] && break
            if [ "$(date +%s)" -gt "$deadline" ]; then
                not_ok machine "expected remote header and child $want, got $actual"; close_window fold; return
            fi
            sleep 0.1
        done
        if [ "$marker" = '▸' ]; then
            if ! (set -o pipefail; cap fold | awk -F '│' -v summary="$summary" '
                /▸ Demo online/ { row=NR }
                row && NR==row+1 && index($NF,summary) { found=1 }
                END {exit !found}'); then
                not_ok machine "folded remote header did not report server totals and urgency: $summary"; close_window fold; return
            fi
            ok machine "folded remote header kept server totals and urgency: $summary"
        fi
    done
    # shellcheck disable=SC2016 # The pane shell, not the harness, must expand $HOME.
    if end_control_mode fold &&
        [ "$(round_trip fold machine-still-local '$HOME' | sed -e $'s/\e\\]8;[^\e]*\e\\\\//g' -e 's/^ *//;s/ *$//')" = "machine-still-local $AE_HOME" ]; then
        ok machine 'keyboard folded and unfolded remote children while input stayed on Local'
    else
        not_ok machine 'shell input did not round-trip on the original local machine'
    fi
    if check_navigator_reselection; then
        ok navigator 'a newly presented search result opened after the selected remote machine was disabled'
    else
        not_ok navigator "search after remote disable did not reach the local pane: $(screen_tail fold)"
    fi
    if check_federated_palette_recent; then
        ok palette 'cross-machine focus reached the exact remote pane and its recent survived client restart'
        tm send-keys -t "$SESSION:fold" -l 'rEmOtE-rEvIeWeR'
        if wait_for fold 'rEmOtE-rEvIeWeR' 5 && wait_for fold 'focus agent · remote-reviewer' 5 &&
            ! grep -Fq 'Recent · focus agent · remote-reviewer' <<<"$(cap fold)"; then
            ok palette 'empty-query history does not promote or mark filtered commands'
        else
            not_ok palette 'search did not display the normal filtered command row'
        fi
    else
        not_ok palette "cross-machine recent: $(screen_tail fold)"
    fi
    close_window fold
}
if runs local && runs remote; then check_keyboard_machine_fold; fi

check_sidebar_restart_persistence() {
    local ws_a ws_b pane_a pane_b before_json after_json
    # The preceding recent-history check intentionally persists a remote selection.
    # Reset only that fixture profile so this local restart test starts on Local.
    if runs remote; then
        apollo_env_run "$APOLLO" machine disable 0123456789abcdef0123456789abcdef >/dev/null || {
            not_ok persist 'could not reset fixture endpoint selection'; return
        }
    fi
    ws_a=$(set -o pipefail; apollo_env_run "$APOLLO" workspace create --label persist-a --cwd "$T/work" --no-focus |
        "$PYTHON_BIN" -I -c 'import json,sys; d=json.load(sys.stdin)["result"]; print(d["workspace"]["workspace_id"], d["root_pane"]["pane_id"])') || { not_ok persist 'could not create persist-a workspace'; return; }
    pane_a=${ws_a#* }; ws_a=${ws_a%% *}
    ws_b=$(set -o pipefail; apollo_env_run "$APOLLO" workspace create --label persist-b --cwd "$T/work" --focus |
        "$PYTHON_BIN" -I -c 'import json,sys; d=json.load(sys.stdin)["result"]; print(d["workspace"]["workspace_id"], d["root_pane"]["pane_id"])') || { not_ok persist 'could not create persist-b workspace'; return; }
    pane_b=${ws_b#* }; ws_b=${ws_b%% *}
    window persist "$APOLLO" || { not_ok persist 'attach failed'; return; }
    if ! wait_for persist 'persist-a' 20 || ! wait_for persist 'persist-b' 10; then
        not_ok persist "sidebar missing fixture workspaces: $(screen_tail persist)"; close_window persist; return
    fi
    tm send-keys -t "$SESSION:persist" C-q w
    if ! wait_for persist '│┃>(|) persist-b' 10; then
        not_ok persist "could not select persist-b: $(screen_tail persist)"; close_window persist; return
    fi
    tm send-keys -t "$SESSION:persist" Left
    wait_for persist '│┃( |>) persist-b' 5 || { not_ok persist 'persist-b did not fold'; close_window persist; return; }
    tm send-keys -t "$SESSION:persist" Escape
    wait_for persist '│┃( |>) persist-b' 5 || { not_ok persist 'folded persist-b did not show in everyday view'; close_window persist; return; }
    before_json=$("$PYTHON_BIN" -I - "$AE_STATE_HOME" "$ws_a" "$ws_b" "$pane_a" "$pane_b" <<'PYMEM'
import json, pathlib, sys
root, ws_a, ws_b, pane_a, pane_b = sys.argv[1:6]
matches = []
for path in pathlib.Path(root).glob('*/client-shell/*.apollo-sidebar.json'):
    data = json.loads(path.read_text(encoding='utf-8'))
    if f'local\t{ws_a}' in data.get('workspace_inks', {}) and f'local\t{ws_b}' in data.get('workspace_inks', {}):
        matches.append(data)
assert len(matches) == 1, f'expected one sidebar memory file, got {len(matches)}'
m = matches[0]
assert f'local\t{ws_b}' in m.get('folded_workspaces', []), 'persist-b fold not saved'
print(json.dumps({
    'ws_a': m['workspace_inks'][f'local\t{ws_a}']['slot'],
    'ws_b': m['workspace_inks'][f'local\t{ws_b}']['slot'],
    'pane_a': m['item_inks'][f'local\t{pane_a}']['slot'],
    'pane_b': m['item_inks'][f'local\t{pane_b}']['slot'],
}, sort_keys=True))
PYMEM
) || { not_ok persist 'sidebar memory was not persisted before restart'; close_window persist; return; }
    close_window persist
    apollo_env_run "$APOLLO" server stop >/dev/null 2>&1 || { not_ok persist 'server stop failed'; return; }
    for _ in $(seq 1 100); do
        kill -0 "$SERVER_PID" 2>/dev/null || break
        sleep 0.1
    done
    (cd "$T/work" && exec "$T/bin/isolated" "$COMPANION" server) \
        </dev/null >>"$T/server.out" 2>&1 &
    SERVER_PID=$!
    apollo_record_pid "$SERVER_PID"
    for _ in $(seq 1 100); do
        [ -S "$CLIENT_SOCK" ] && break
        sleep 0.1
    done
    if [ ! -S "$CLIENT_SOCK" ] || ! kill -0 "$SERVER_PID" 2>/dev/null; then
        not_ok persist 'companion server did not restart'; return
    fi
    window persist "$APOLLO" || { not_ok persist 'reattach after restart failed'; return; }
    if ! wait_for persist 'persist-a' 20 || ! wait_for persist '│┃( |>) persist-b' 10; then
        not_ok persist "folded workspace did not restore after server restart: $(screen_tail persist)"
        close_window persist; return
    fi
    after_json=$("$PYTHON_BIN" -I - "$AE_STATE_HOME" "$ws_a" "$ws_b" "$pane_a" "$pane_b" <<'PYMEM'
import json, pathlib, sys
root, ws_a, ws_b, pane_a, pane_b = sys.argv[1:6]
matches = []
for path in pathlib.Path(root).glob('*/client-shell/*.apollo-sidebar.json'):
    data = json.loads(path.read_text(encoding='utf-8'))
    if f'local\t{ws_a}' in data.get('workspace_inks', {}) and f'local\t{ws_b}' in data.get('workspace_inks', {}):
        matches.append(data)
assert len(matches) == 1, f'expected one sidebar memory file after restart, got {len(matches)}'
m = matches[0]
assert f'local\t{ws_b}' in m.get('folded_workspaces', []), 'persist-b fold lost after restart'
print(json.dumps({
    'ws_a': m['workspace_inks'][f'local\t{ws_a}']['slot'],
    'ws_b': m['workspace_inks'][f'local\t{ws_b}']['slot'],
    'pane_a': m['item_inks'][f'local\t{pane_a}']['slot'],
    'pane_b': m['item_inks'][f'local\t{pane_b}']['slot'],
}, sort_keys=True))
PYMEM
) || { not_ok persist 'sidebar memory missing after restart'; close_window persist; return; }
    if [ "$before_json" = "$after_json" ]; then
        ok persist "sidebar colors and fold state survived real server restart ($after_json)"
    else
        not_ok persist "sidebar slots changed across restart: before=$before_json after=$after_json"
    fi
    close_window persist
}
if runs local; then check_sidebar_restart_persistence; fi

# --- step 6: nothing escaped into the outer sentinel or launchd -------------
if changed=$(apollo_sentinel_check); then
    ok 6 "outer sentinel config.toml sha+mtime unchanged; no apollo.sock, tmux socket or new file in it"
else
    not_ok 6 "outer sentinel changed:$changed"
fi
if [ "$LAUNCHD_STATUS" = 3 ]; then
    skip 6 "launchctl unavailable; launchd inspection skipped"
else
    LAUNCHD1=$(launchd_apollo_jobs)
    OURS=$(launchd_jobs_naming_root "$LAUNCHD0" "$LAUNCHD1")
    if [ "$LAUNCHD1" = "$LAUNCHD0" ]; then
        ok 6 "launchd dev.apollo.server jobs unchanged ($(printf '%s' "$LAUNCHD1" | grep -c . || true))"
    elif [ -z "$OURS" ]; then
        ok 6 "no launchd job names \$T; $(printf '%s\n' "$LAUNCHD1" | grep -cvxF -f <(printf '%s\n' "$LAUNCHD0") || true) new dev.apollo.server job(s) from other processes ignored"
    else
        not_ok 6 "launchd jobs from this run: $(printf '%s' "$OURS" | tr '\n' ' ')"
    fi
fi

exit "$FAILED"
