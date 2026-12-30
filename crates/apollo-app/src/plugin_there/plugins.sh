#!/bin/sh
# What a client of apollo-core needs for plugins on a computer that has only core. The client runs
# the jobs below there with `machine.exec`, and `follow` in a terminal of core.
#
# Usage: plugins.sh APP JOB [ARGUMENT]...
#
# Clients of several versions can use one computer at the same time. So what is in the folder
# `apollo.plugins`, in the documents `apollo.hooks` and `apollo.lease.hooks`, and what a table of
# hooks looks like, stays as it is or gets another name. Every change here needs a new number.
VERSION=1

app=$1
job=$2
shift 2
text=$APOLLO_SCRIPT
unset APOLLO_SCRIPT
state=${XDG_STATE_HOME:-$HOME/.local/state}
base=$state/apollo.plugins
here=$base/sessions/${APC_SESSION:-default}
runs=$here/runs
# A link for each hook that began, to the number of its run: so none begins twice.
marks=$here/once
table=$here/hooks
tab=$(printf '\t')
nl='
'
mask=$(umask)
# Core puts itself there on other machines, and not every PATH has that folder. Another program can
# be called `apc`, so that name is the last, and it has to say who it is.
PATH=$PATH:$HOME/.local/bin
core=apollo-core
if ! command -v apollo-core >/dev/null; then
    case $(apc --version 2>/dev/null </dev/null) in 'apollo-core '*) core=apc ;; esac
fi
# Most commands at once, and how many of each plugin stay in the log.
MOST=32
KEPT=200
# This much of the output stays, and one byte more that says that there was more.
OUTPUT=65537

fail() {
    echo "$1" >&2
    exit 1
}

pause() {
    sleep 0.1 2>/dev/null || sleep 1
}

# The version of the newest script that a client put here.
newest() {
    # shellcheck disable=SC2010 # Only numbers.
    ls "$base" 2>/dev/null | sed -n 's/^plugins-\([0-9][0-9]*\)\.sh$/\1/p' | sort -rn | head -n 1
}

# Puts this file where `follow` finds it, unless a newer one is there, and a program for plugins
# that look for Apollo.
settle() {
    [ -n "$text" ] || return 0
    now=$(newest)
    [ "${now:-0}" -lt "$VERSION" ] || return 0
    (
        umask 077
        mkdir -p "$base" && printf '%s\n' "$text" >"$base/new.$$" &&
            mv -f "$base/new.$$" "$base/plugins-$VERSION.sh" &&
            printf '%s\n' '#!/bin/sh' \
                "echo 'apollo is not on this computer: plugins here use apc (wiki: Plugins)' >&2" \
                'exit 127' >"$base/new.$$" && chmod 700 "$base/new.$$" &&
            mv -f "$base/new.$$" "$base/apollo"
    ) || fail "cannot write to $base"
    for old in "$base"/plugins-*.sh; do
        number=${old##*/plugins-}
        [ "${number%.sh}" -ge "$VERSION" ] 2>/dev/null || rm -f "$old"
    done
}

# When a process began. The text must be the same whoever asks.
started() {
    if [ -r "/proc/$1/stat" ]; then
        sed 's/.*) //' "/proc/$1/stat" 2>/dev/null | cut -d ' ' -f 20
    else
        LC_ALL=C TZ=UTC0 ps -o lstart= -p "$1" 2>/dev/null | sed 's/ *$//'
    fi
}

# Whether the run in this folder goes on.
goes_on() {
    [ ! -e "$1/code" ] || return 1
    if [ -s "$1/pid" ]; then
        { read -r pid && read -r when; } <"$1/pid"
        kill -0 "$pid" 2>/dev/null && [ "$(started "$pid")" = "$when" ]
        return
    fi
    # It is just starting, and may not have noted when.
    if read -r when 2>/dev/null <"$1/started"; then
        [ $(($(date +%s) - when)) -lt 10 ]
    else
        [ -n "$(find "$1" -prune -mmin -1 2>/dev/null)" ]
    fi
}

# The numbers of the runs, the last first.
numbers() {
    # shellcheck disable=SC2010 # Only numbers.
    ls "$runs" 2>/dev/null | grep '^[0-9][0-9]*$' | sort -rn
}

# ONCE PLUGIN ROOT CONFIG ABOUT PROGRAM [ARGUMENT]...: starts a command of a plugin. ONCE names what
# it is for: a second start with the same name gives the first one. PLUGIN is the name of its
# folders, and ABOUT a line of JSON. Prints `limit` or `started`, the number of the run and its time.
start() {
    once=$1 plugin=$2 root=$3 config=$4 about=$5
    shift 5
    APOLLO_PLUGIN_ROOT=$root APOLLO_PLUGIN_CONFIG_DIR=$config
    APOLLO_PLUGIN_STATE_DIR=$state/$app/plugins/$plugin APOLLO_BIN_PATH=$base/apollo APOLLO_ENV=1
    export APOLLO_PLUGIN_ROOT APOLLO_PLUGIN_CONFIG_DIR APOLLO_PLUGIN_STATE_DIR APOLLO_BIN_PATH
    export APOLLO_ENV
    since=$(date +%s)
    [ ! -h "$marks/$once" ] || { began && return; }
    mkdir -p "$config" "$APOLLO_PLUGIN_STATE_DIR" || fail "cannot write to $config"
    umask 077
    mkdir -p "$runs" "$marks" || fail "cannot write to $here"
    last=$(numbers | head -n 1)
    number=$(cat "$runs/.next" 2>/dev/null)
    case $number in '' | *[!0-9]*) number=1 ;; esac
    [ "$number" -gt "${last:-0}" ] || number=$((last + 1))
    # Who makes the folder has the number.
    until mkdir "$runs/$number" 2>/dev/null; do
        [ -d "$runs/$number" ] || fail "cannot write to $runs"
        number=$((number + 1))
    done
    mine=$number
    echo $((mine + 1)) >"$runs/.next"
    run=$runs/$mine
    echo "$since" >"$run/started"
    printf '%s\n' "$plugin" >"$run/plugin"
    printf '%s\n' "$root" >"$run/root"
    printf '%s\n' "$about" >"$run/new" && mv "$run/new" "$run/about" || fail "cannot write to $run"
    # Those that begin at the same moment see each other by their numbers.
    count=0 same=1
    for number in $(numbers); do
        [ "$number" -lt "$mine" ] || continue
        if goes_on "$runs/$number"; then
            count=$((count + 1))
        elif [ "$(line "$runs/$number/plugin")" = "$plugin" ]; then
            same=$((same + 1))
            [ "$same" -le "$KEPT" ] || rm -rf "${runs:?}/$number"
        fi
    done
    if [ "$count" -ge "$MOST" ]; then
        echo limit >"$run/code"
        echo "limit $mine $since"
        return
    fi
    # In a subshell: for a function dash keeps the old output open, and this would wait for the end.
    said=$( (carry "$once" "$run" "$root" "$@") 3>&1 >/dev/null 2>&1 </dev/null &)
    if [ "$said" = begun ]; then
        echo "started $mine $since"
        return
    fi
    rm -rf "$run"
    began || fail "cannot write to $marks"
}

# Prints the run that has the mark.
began() {
    first=$(readlink "$marks/$once") && [ -n "$first" ] || return
    at=$(line "$runs/$first/started")
    [ "$at" != - ] || at=$since
    echo "started $first $at"
}

# Runs a command to its end and notes what came of it. Says on 3 that it begins.
carry() {
    once=$1 run=$2 root=$3
    shift 3
    # It goes on when the terminal of `follow` closes.
    trap '' HUP
    me=$(exec sh -c 'echo "$PPID"')
    printf '%s\n%s\n' "$me" "$(started "$me")" >"$run/pid.new" && mv "$run/pid.new" "$run/pid"
    # Whoever makes the link is the one that runs it. If this process dies before, somebody else
    # does; if it dies after, the command has begun.
    ln -s "${run##*/}" "$marks/$once" || return
    echo begun >&3
    exec 3>&-
    code=126
    if cd "$root" 2>"$run/err"; then
        mkfifo "$run/out.pipe" "$run/err.pipe"
        keep "$run/out" <"$run/out.pipe" &
        keep "$run/err" <"$run/err.pipe" &
        (
            umask "$mask"
            "$@"
        ) >"$run/out.pipe" 2>"$run/err.pipe"
        code=$?
        rm -f "$run/out.pipe" "$run/err.pipe"
        # What it left behind can hold them open.
        tries=0
        until [ -e "$run/out.end" ] && [ -e "$run/err.end" ] || [ "$tries" -ge 10 ]; do
            tries=$((tries + 1))
            pause
        done
    fi
    date +%s >"$run/ended"
    # What still comes goes into the old files, which nobody has any more.
    for file in out err; do
        [ -e "$run/$file" ] || : >"$run/$file"
        cat "$run/$file" >"$run/$file.new" && mv "$run/$file.new" "$run/$file"
        rm -f "$run/$file.end"
    done
    echo "$code" >"$run/code.new" && mv "$run/code.new" "$run/code"
}

# FILE: keeps the beginning of the input, each byte at once, and lets the rest go.
keep() {
    dd bs=1 count="$OUTPUT" >"$1" 2>/dev/null
    cat >/dev/null
    [ -e "${1%/*}/ended" ] || : >"$1.end"
}

size() {
    [ -e "$1" ] || { echo 0 && return; }
    size=$(($(wc -c <"$1")))
    [ "$size" -le "$OUTPUT" ] || size=$OUTPUT
    echo "$size"
}

line() {
    read -r line 2>/dev/null <"$1" || line=-
    printf '%s\n' "${line:--}"
}

# BEFORE MOST [PLUGIN]: the last runs with a number below BEFORE, the last first. For each a line
# with its number, start, end, code and the sizes of its output, a line about it, and the output.
logs() {
    before=$1 most=$2 plugin=$3
    for number in $(numbers); do
        [ "$most" -gt 0 ] || break
        run=$runs/$number
        [ "$number" -lt "$before" ] && [ -e "$run/about" ] || continue
        [ -z "$plugin" ] || [ "$(line "$run/plugin")" = "$plugin" ] || continue
        most=$((most - 1))
        code=$(line "$run/code")
        if [ "$code" = - ] && ! goes_on "$run"; then
            # It can have ended just now.
            code=$(line "$run/code")
            [ "$code" != - ] || code=lost
        fi
        out=$(size "$run/out") err=$(size "$run/err")
        echo "$number $(line "$run/started") $(line "$run/ended") $code $out $err"
        cat "$run/about"
        [ "$out" -eq 0 ] || head -c "$out" "$run/out"
        [ "$err" -eq 0 ] || head -c "$err" "$run/err"
    done
}

# Prints the folder of the state, the folder of the session and the newest script that a client put
# here with its version. Then for each PATH what it leads to, the size and the text of the manifest.
manifests() {
    now=$(newest)
    printf '%s\n' "$state/$app" "$base" "$here" "$base/plugins-$now.sh" "$now"
    for path; do
        file=$path
        [ ! -d "$file" ] || file=${file%/}/apollo-plugin.toml
        if [ -f "$file" ] && [ -r "$file" ] && folder=$(cd -P "$(dirname "$file")" && pwd -P); then
            printf '%s\n%s\n' "$folder/$(basename "$file")" "$(($(wc -c <"$file")))"
            cat "$file"
        else
            printf '%s\n-\n' "$path"
        fi
    done
}

# PLUGINS URL REF: gets a repository. Prints its folder and the commit.
get() {
    new=$1/.new
    mkdir -p "$new" && new=$(mktemp -d "$new/XXXXXX") || fail "cannot write to $1"
    export GIT_TERMINAL_PROMPT=0
    if said=$({
        git init "$new" && cd "$new" && git remote add origin "$2" &&
            git fetch --depth 1 origin "$3" && git checkout --detach FETCH_HEAD
    } 2>&1 >/dev/null); then
        printf '%s\n' "$new"
        git -C "$new" rev-parse HEAD
    else
        rm -rf "$new"
        fail "$said"
    fi
}

# FOLDER PROGRAM [ARGUMENT]...: runs a command that builds a plugin, and prints the end of what it
# wrote.
build() {
    cd "$1" || exit 126
    shift
    said=$(mktemp -d) || exit 126
    (
        unset APC_SESSION APC_SOCKET APC_TERMINAL_ID
        "$@"
    ) >"$said/out" 2>"$said/err"
    code=$?
    tail -c "$OUTPUT" "$said/out"
    tail -c "$OUTPUT" "$said/err" >&2
    rm -rf "$said"
    exit "$code"
}

# FOLDER...: removes what `get` or `place` made.
drop() {
    for folder; do
        case $folder in */.new/* | */installations/*/*) rm -rf "$folder" ;; esac
    done
}

# PLUGINS NAME FOLDER: moves what `get` made to where plugins stay. Prints the new folder.
place() {
    all=$1/installations/$2
    mkdir -p "$all" || fail "cannot write to $1"
    number=0
    until mkdir "$all/$$-$number" 2>/dev/null; do
        [ -d "$all/$$-$number" ] || fail "cannot write to $all"
        number=$((number + 1))
    done
    : >"$all/$$-$number/.building"
    mv "$3" "$all/$$-$number/checkout" || fail "cannot write to $all"
    printf '%s\n' "$all/$$-$number"
}

# What says of any session which plugins it uses: the list, and the lists and terminals of the cores
# that run. Fails if one can't be asked.
in_use() {
    cat "$plugins/registry.json" 2>/dev/null
    sessions=$("$core" --json server ls) || return
    # shellcheck disable=SC2016
    sessions=$(printf '%s\n' "$sessions" | awk "$JSON"'{
        parse($0)
        for (i = 0; (at = "sessions|" i "|session") in V; i++)
            if (V["sessions|" i "|running"] == "true") print text(V[at])
    }') || return
    for session in $sessions; do
        answers=$({
            ask terminal.list '{}'
            ask doc.get '{"name":"tui.plugins"}'
        } | (
            unset APC_SOCKET
            APC_SESSION=$session
            export APC_SESSION
            "$core" connect
        )) || return
        [ "$(printf '%s\n' "$answers" | grep -c '"result"')" -eq 2 ] || return
        printf '%s\n' "$answers"
    done
}

# PLUGINS FOLDER...: removes the plugins in PLUGINS/installations in which none of the folders is,
# and that no session uses. Also forgets old runs.
clean() {
    find "$base"/sessions/*/runs -mindepth 1 -maxdepth 1 -name '[0-9]*' -mtime +30 2>/dev/null |
        while read -r run; do goes_on "$run" || rm -rf "$run"; done
    plugins=$(cd -P "$1" 2>/dev/null && pwd -P) || return 0
    shift
    find "$plugins/.new" -mindepth 1 -maxdepth 1 -mmin +1440 -exec rm -rf {} + 2>/dev/null
    used=$(in_use) || return 0
    for run in "$base"/sessions/*/runs/[0-9]*; do
        [ ! -e "$run/root" ] || ! goes_on "$run" || set -- "$@" "$(line "$run/root")"
    done
    for old in "$plugins"/installations/*/*/; do
        old=${old%/}
        [ -d "$old/checkout" ] || continue
        # Somebody installs it. After a day that broke off.
        [ -z "$(find "$old/.building" -mmin -1440 2>/dev/null)" ] || continue
        case $used in *"${old#"$plugins"}/checkout"*) continue ;; esac
        for folder; do
            case $(cd -P "$folder" 2>/dev/null && pwd -P)/ in "$old"/*) continue 2 ;; esac
        done
        rm -rf "$old"
    done
}

# Reads a line of JSON into V: `V["a|0|b"]` is what `.a[0].b` has, a text with its quotes.
# shellcheck disable=SC2016
JSON='
function here() { return D == 0 ? "" : (P[D] == "" ? "" : P[D] "|") N[D] }
# Keys keep their order for `written`.
function put(v,    h) {
    h = here()
    if (D && !(h in V)) KEYS[P[D], ++COUNT[P[D]]] = N[D]
    V[h] = v
    return h
}
function literal() { if (L != "") { put(L); L = "" } }
function parse(s,    q, n, i, j, m, c, t, k) {
    split("", V); split("", COUNT); D = 0; L = ""; KEY = 0
    n = split(s, q, "\"")
    for (i = 1; i <= n; i++) {
        t = q[i]; m = length(t)
        for (j = 1; j <= m; j++) {
            c = substr(t, j, 1)
            if (c == "{" || c == "[") {
                k = put(c)
                D++; P[D] = k; O[D] = c == "{"; N[D] = 0; KEY = O[D]
            } else if (c == "}" || c == "]") { literal(); D--; KEY = 0
            } else if (c == ",") { literal(); if (O[D]) KEY = 1; else N[D]++
            } else if (c == ":") KEY = 0
            else if (c != " ") L = L c
        }
        if (i == n) break
        t = q[++i]
        while (match(t, /\\+$/) && RLENGTH % 2) t = t "\"" q[++i]
        if (KEY) N[D] = t; else put("\"" t "\"")
    }
}
function text(v) { return substr(v, 2, length(v) - 2) }
# What is at this place, as JSON.
function written(at,    v, i, k, list) {
    v = V[at]
    if (v != "{" && v != "[") return v
    for (i = 1; i <= COUNT[at]; i++) {
        k = KEYS[at, i]
        list = list (i > 1 ? "," : "") (v == "{" ? "\"" k "\":" : "") written(at "|" k)
    }
    return v list (v == "{" ? "}" : "]")
}
function answer(s) { parse(s); return V["result"] == "{" }
# What the layout says about a pane, or else a tab or a workspace, for a hook. TAB is the tab.
function about(ws, tab, pane,    at, w, t, more) {
    TAB = tab
    for (at in V) {
        if (pane != "" && V[at] == "{" && at ~ /\|panes\|[^|]*$/ && substr(at, length(at) - length(pane)) == "|" pane) {
            t = at; sub(/\|panes\|.*/, "", t); TAB = text(V[t "|id"])
        } else if (pane == "" && tab != "" && V[at] == "\"" tab "\"" && at ~ /\|tabs\|[0-9]+\|id$/) { t = at; sub(/\|id$/, "", t)
        } else if (V[at] == "\"" ws "\"" && at ~ /\|workspaces\|[0-9]+\|id$/) { w = at; sub(/\|id$/, "", w) }
    }
    if (ws != "") more = more ",\"workspace_id\":\"" ws "\""
    if (SPACE == "" && V[w "|name"] ~ /^"/) SPACE = V[w "|name"]
    if (SPACE != "") more = more ",\"workspace_label\":" SPACE
    if (CWD != "" || w != "") more = more ",\"workspace_cwd\":" (CWD != "" ? CWD : V[w "|cwd"])
    if (TAB != "") more = more ",\"tab_id\":\"" TAB "\""
    if (t != "") more = more ",\"tab_label\":" (V[t "|name"] ~ /^"/ ? V[t "|name"] : "\"" substr(t, match(t, /[0-9]+$/)) + 1 "\"")
    if (pane != "") more = more ",\"focused_pane_id\":\"" pane "\""
    return more
}
'

# Finds out what hooks have to hear. It gets the event of core, the terminals as they were, and the
# answers about the terminals, what hooks heard, who runs them and the layout, a line each.
# shellcheck disable=SC2016
LOOK='
function agent_status(word, turn, seen, was) {
    if (word == "working" || word == "blocked") return word
    if (word == "error") return "blocked"
    if (seen == "" && (was == "working" || was == "blocked") && turn > 0) { UNSEEN = turn - 1; return "done" }
    return seen != "" && turn > seen + 0 ? "done" : "idle"
}
function hook(name, a, data,    pane, ws, more, k, id) {
    # Nobody told anything about agents yet: this is how it begins, and no news.
    if (FIRST && name != "pane.exited") return
    pane = PANE[a]; ws = pane; sub(/:.*/, "", ws)
    more = about(ws, "", pane)
    if (CWD != "") more = more ",\"focused_pane_cwd\":" CWD
    if (AGENT != "") more = more ",\"focused_pane_agent\":\"" AGENT "\",\"focused_pane_status\":\"" STATUS "\""
    k = name; sub(/\./, "_", k)
    data = "{\"event\":\"" k "\",\"data\":{\"type\":\"" k "\",\"pane_id\":\"" pane "\",\"workspace_id\":\"" ws "\"" data "}}"
    id = sprintf("%013.0f-%06d-script", now, ++COUNTED)
    WAITING = WAITING (WAITING == "" ? "" : ",") "\"" id "\":{\"owner\":\"script\",\"teller\":\"script\",\"since_ms\":" sprintf("%.0f", now) ",\"event\":" data "}"
    HOOKS = HOOKS "hook\t" id "\t" name "\t" a "\t" ws "\t" (TAB == "" ? "-" : TAB) "\t" pane "\t" data "\t{" substr(more, 2) ",\"invocation_source\":\"api\",\"correlation_id\":\"" name "\"}\n"
}
# Keeps what is asked of each terminal.
function keep(prefix,    i, a, at) {
    for (i = 0; (at = prefix "|" i) in V; i++) {
        a = text(V[at "|address"])
        if (index(a, "/")) continue
        KNOWN[a] = 1
        PANE[a] = text(V[at "|labels|apollo.pane"])
        if (V[at "|labels|apollo.detached"] ~ /1/ || V[at "|labels|tui.popup"] != "") PANE[a] = ""
        SEEN[a] = text(V[at "|labels|apollo.seen"])
        NAME[a] = V[at "|labels|apollo.space-name"]
        TURN[a] = V[at "|turn"] + 0
        WORD[a] = text(V[at "|status|state"]); APP[a] = text(V[at "|status|app"])
        IN[a] = V[at "|foreground|cwd"] ~ /^"/ ? V[at "|foreground|cwd"] : V[at "|cwd"]
    }
}
NR == 1 {
    parse($0)
    if (V["params|type"] ~ /"(status|finished)"/) {
        T = text(V["params|terminal"]); TYPE = text(V["params|type"])
        TOLD = text(V["params|data|status|state"]); TOLD_APP = text(V["params|data|status|app"])
        WHY = text(V["params|data|reason"])
    }
    next
}
NR == 2 { if ($0 != "-") { parse($0); keep("result|terminals") } ; next }
NR == 3 {
    if (!answer($0)) exit 1
    # What is not in the list any more keeps what was known, for the event of its end.
    keep("result|terminals")
    for (i = 0; ("result|terminals|" i) in V; i++) LIVE[text(V["result|terminals|" i "|address"])] = 1
    next
}
NR == 4 {
    if (!answer($0)) exit 1
    VERSION = V["result|version"] + 0; FIRST = V["result|value|agents"] != "{"
    for (at in V) {
        n = split(at, K, "|")
        if (n == 5 && K[3] == "agents") { ENTRY[K[4]] = 1; HEARD[K[4], K[5]] = text(V[at]) }
        else if (n == 4 && K[3] == "exits") EXITS[K[4]] = 1
    }
    for (i = 1; i <= COUNT["result|value"]; i++) {
        k = KEYS["result|value", i]; at = "result|value|" k
        if (k == "waiting") { WAITING = written(at); WAITING = substr(WAITING, 2, length(WAITING) - 2) }
        else if (k != "agents" && k != "exits") OTHERS = OTHERS ",\"" k "\":" written(at)
    }
    next
}
NR == 5 {
    if (!answer($0)) exit 1
    lease = V["result|version"]; now = V["result|now_ms"] + 0
    if (lease != held) { held = lease; since = now }
    quiet = V["result|value|expires_ms"] + 0 > 0 && now - since < 20000 ? 1 : 0
    # Its owner can have another clock, so only this counts: was it given back or not renewed?
    print "lease\t" held "\t" sprintf("%.0f", since) "\t" quiet
    if (quiet) exit
    next
}
NR == 6 {
    if (!answer($0)) exit 1
    if (T != "" && TYPE == "status" && KNOWN[T]) { WORD[T] = TOLD; if (TOLD_APP != "") APP[T] = TOLD_APP }
    for (a in KNOWN) {
        was = HEARD[a, "status"]; had = HEARD[a, "agent"]
        if (PANE[a] == "" || !LIVE[a]) {
            if ((a in ENTRY) && !LIVE[a]) { delete ENTRY[a]; CHANGED = 1 }
        } else {
            CWD = IN[a]; SPACE = NAME[a]
            if (WORD[a] == "") {
                # An agent that never told anything is known to clients only.
                if (!(a in ENTRY) || was == "unknown") continue
                AGENT = ""; STATUS = ""
                hook("pane.agent_detected", a, ",\"released\":true")
                delete ENTRY[a]; CHANGED = 1
                continue
            }
            UNSEEN = ""
            AGENT = APP[a] != "" ? APP[a] : had
            STATUS = agent_status(WORD[a], TURN[a], SEEN[a], was)
            if (AGENT == "" || ((a in ENTRY) && AGENT == had && STATUS == was)) continue
            if (UNSEEN != "") LABELS = LABELS "label\t" a "\tapollo.seen=" UNSEEN "\n"
            if (AGENT != had) hook("pane.agent_detected", a, ",\"agent\":\"" AGENT "\"")
            if (STATUS != was) hook("pane.agent_status_changed", a, ",\"agent_status\":\"" STATUS "\",\"agent\":\"" AGENT "\"")
            ENTRY[a] = 1; HEARD[a, "agent"] = AGENT; HEARD[a, "status"] = STATUS; HEARD[a, "by"] = "script"
            CHANGED = 1
        }
    }
    # A pane whose program runs again can end again.
    for (a in LIVE) if (PANE[a] in EXITS) { delete EXITS[PANE[a]]; CHANGED = 1 }
    for (at in V) if (at ~ /\|panes\|[^|]*\|terminal$/) {
        k = at; sub(/\|terminal$/, "", k); sub(/.*\|/, "", k); SHOWN[k] = 1
        # It ended before it was seen with this pane.
        if (T != "" && PANE[T] == "" && V[at] == "\"" T "\"") PANE[T] = k
    }
    for (k in EXITS) if (!(k in SHOWN)) { delete EXITS[k]; CHANGED = 1 }
    if (TYPE == "finished" && PANE[T] != "" && WHY != "killed" && !LIVE[T] && !(PANE[T] in EXITS)) {
        CWD = IN[T]; SPACE = NAME[T]; AGENT = ""
        hook("pane.exited", T, "")
        EXITS[PANE[T]] = 1; CHANGED = 1
    }
    if (FIRST) CHANGED = 1
    if (!CHANGED) exit
    for (a in ENTRY) {
        value = value (value == "" ? "" : ",") "\"" a "\":{\"agent\":\"" HEARD[a, "agent"] "\",\"status\":\"" HEARD[a, "status"] "\",\"by\":\"" HEARD[a, "by"] "\"}"
    }
    for (k in EXITS) exits = exits (exits == "" ? "" : ",") "\"" k "\":true"
    print "set\t{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"doc.set\",\"params\":{\"name\":\"apollo.hooks\",\"ephemeral\":true,\"version\":" VERSION ",\"value\":{" substr(OTHERS ",", 2) "\"waiting\":{" WAITING "},\"agents\":{" value "},\"exits\":{" exits "}}}}"
    printf "%s%s", LABELS, HOOKS
}
'

# Takes over the hooks that a process left, and those of the beginning of a session. Its input is
# `apollo.hooks` and the layout; `begins` says whether the session does so now; `waits` has the
# hooks that somebody else has, and since when; `over` has those that began.
# shellcheck disable=SC2016
LEFT='
function id_of(at, what,    v) {
    v = V[at "|" what "_id"]
    if (v == "") v = V[at "|workspace|" what "_id"]
    if (v == "") v = V[at "|tab|" what "_id"]
    if (v == "") v = V[at "|pane|" what "_id"]
    return v ~ /^"/ ? text(v) : ""
}
NR == 1 {
    if (!answer($0)) exit 1
    version = V["result|version"] + 0; now = V["result|now_ms"] + 0
    n = split(waits, K, " ")
    for (i = 1; i <= n; i++) { split(K[i], pair, "="); SINCE[pair[1]] = pair[2] }
    n = split(over, K, " ")
    for (i = 1; i <= n; i++) OVER[K[i]] = 1
    if (V["result|value|started"] != "true") changed = 1
    if (V["result|value|started"] != "true" && begins == 1) {
        id = sprintf("%013.0f-000000-script", now)
        MINE[++mine] = id; START[id] = 1
        value = "\"" id "\":{\"owner\":\"script\",\"teller\":\"script\",\"since_ms\":" sprintf("%.0f", now) "}"
    }
    all = "result|value|waiting"
    for (i = 1; i <= COUNT[all]; i++) {
        id = KEYS[all, i]; at = all "|" id
        if (id in OVER) { changed = 1; continue }
        owner = text(V[at "|owner"]); known = id "/" owner
        # Clocks of computers differ, so what counts is how long this was seen.
        if (owner == "script" || ((known in SINCE) && now - SINCE[known] >= 60000)) {
            MINE[++mine] = id
            V[at "|owner"] = "\"script\""
            if (owner != "script") changed = 1
            LAYOUT[id] = V[at "|layout"] + 0
            if (V[at "|event"] == "{") {
                NAME[id] = text(V[at "|event|event"]); JSON[id] = written(at "|event")
                data = at "|event|data"
                WS[id] = id_of(data, "workspace"); IN[id] = id_of(data, "tab"); PANE[id] = id_of(data, "pane")
                if (WS[id] == "") WS[id] = text(V[data "|workspace_ids|0"])
            } else START[id] = 1
        } else left = left (left == "" ? "" : " ") known "=" ((known in SINCE) ? SINCE[known] : sprintf("%.0f", now))
        value = value (value == "" ? "" : ",") "\"" id "\":" written(at)
    }
    for (i = 1; i <= COUNT["result|value"]; i++) {
        k = KEYS["result|value", i]
        if (k != "waiting" && k != "started") others = others ",\"" k "\":" written("result|value|" k)
    }
    next
}
NR == 2 {
    if (!answer($0)) exit 1
    print "waits\t" left
    if (changed) print "set\t{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"doc.set\",\"params\":{\"name\":\"apollo.hooks\",\"ephemeral\":true,\"version\":" version ",\"value\":{\"started\":true,\"waiting\":{" value "}" others "}}}"
    for (i = 1; i <= mine; i++) {
        id = MINE[i]
        print "over\t" id
        if (START[id]) print "hook\t" id "\tstartup\t-\t-\t-\t-\t-\t{\"invocation_source\":\"startup\",\"correlation_id\":\"plugin.startup\"}"
        # Without its change of the layout, nothing happened.
        else if (LAYOUT[id] <= V["result|version"] + 0) {
            name = NAME[id]; sub(/_/, ".", name); SPACE = CWD = ""
            more = about(WS[id], IN[id], PANE[id])
            more = more ",\"invocation_source\":\"api\",\"correlation_id\":\"" name "\""
            print "hook\t" id "\t" name "\t-\t" (WS[id] == "" ? "-" : WS[id]) "\t" (TAB == "" ? "-" : TAB) "\t" (PANE[id] == "" ? "-" : PANE[id]) "\t" JSON[id] "\t{" substr(more, 2) "}"
        }
    }
}
'

ask() {
    printf '{"jsonrpc":"2.0","id":1,"method":"%s","params":%s}\n' "$1" "$2"
}

# Whether a session begins: no terminal has a program that ran before this core did. It is no
# beginning when core restarts or crashed and the programs lived on. 2: core doesn't say.
begins() {
    # The time first: with it after, core would look younger than it is.
    facts=$({
        ask doc.get '{"name":"apollo.clock"}'
        ask server.status '{}'
        ask terminal.list '{}'
    } | "$core" connect) || return 2
    # Linux knows only the second in which it started, so a program can seem that much older.
    step=0
    [ ! -r /proc/self/stat ] || step=1000
    # shellcheck disable=SC2016
    old=$(printf '%s\n' "$facts" | awk "$JSON"'
        !answer($0) { exit 1 }
        NR == 1 { now = V["result|now_ms"] }
        NR == 2 {
            start = now - V["result|uptime_ms"]
            printf "%.0f\n", start
        }
        NR == 3 {
            for (i = 0; (at = "result|terminals|" i) in V; i++)
                if (V[at "|pid"] ~ /^[0-9]/ && V[at "|address"] !~ /\// && V[at "|created_ms"] + 0 < start)
                    print text(V[at "|address"]), V[at "|pid"]
        }') || return 2
    start=$(printf '%s\n' "$old" | head -n 1)
    printf '%s\n' "$old" | sed 1d | while read -r id pid; do
        ask terminal.processes "{\"terminal\":\"$id\"}" | "$core" connect |
            awk -v pid="$pid" -v step="$step" -v start="$start" "$JSON"'{
                if (!answer($0)) exit
                for (i = 0; (at = "result|processes|" i) in V; i++)
                    if (V[at "|pid"] == pid && V[at "|started_ms"] + step < start + 0) print "old"
            }'
    done | grep -q old && return 1
    return 0
}

# Looks after an event, given as core told it, and runs the hooks that have to hear of it. They are
# noted with what hooks heard, in one step. Who does that first runs them: a client does the same.
# Fails when it has to be done again.
look() {
    try=0
    while [ "$try" -lt 10 ]; do
        [ "$try" -eq 0 ] || pause
        try=$((try + 1))
        answers=$({
            ask terminal.list '{}'
            ask doc.get '{"name":"apollo.hooks"}'
            ask doc.get '{"name":"apollo.lease.hooks"}'
            ask doc.get '{"name":"apollo.layout"}'
        } | "$core" connect) || return
        found=$(printf '%s\n%s\n%s\n' "$1" "$terminals" "$answers" |
            awk -v held="$held" -v since="$since" "$JSON$LOOK") || return
        write=$(printf '%s\n' "$found" | sed -n "s/^set$tab//p")
        if [ -n "$write" ] && ! printf '%s\n' "$write" | "$core" connect | grep -q '"result"'; then
            continue
        fi
        terminals=$(printf '%s\n' "$answers" | head -n 1)
        run_found
        case $1 in look | *'"terminals"'*) [ "$quiet" = 1 ] || again=1 ;; esac
        [ -z "$again" ] || left
        return
    done
    return 1
}

# Does what LOOK and LEFT found. Every hook has its mark, so nothing runs twice when this ends in
# the middle and somebody does it again.
run_found() {
    while IFS=$tab read -r what a b c d e f g h; do
        case $what in
        lease) held=$a since=$b quiet=$c ;;
        waits) waits=$a ;;
        label) "$core" label "$a" "$b" >/dev/null 2>&1 ;;
        over) over="$over $a" ;;
        hook)
            tell "$a" "$b" "$c" "$d" "$e" "$f" "$g" "$h"
            over="$over $a" again=1
            ;;
        esac
    done <<END
$found
END
}

# Runs the hooks that wait for nobody, and notes those that began as over.
left() {
    try=0
    while [ "$try" -lt 10 ]; do
        [ "$try" -eq 0 ] || pause
        try=$((try + 1))
        again=
        answers=$({
            ask doc.get '{"name":"apollo.hooks"}'
            ask doc.get '{"name":"apollo.layout"}'
        } | "$core" connect) || return
        begins=0
        case $answers in
        *'"started":true'*) ;;
        *)
            begins
            case $? in 0) begins=1 ;; 2) return 1 ;; esac
            ;;
        esac
        found=$(printf '%s\n' "$answers" |
            awk -v begins="$begins" -v waits="$waits" -v over="$over" "$JSON$LEFT") || return
        write=$(printf '%s\n' "$found" | sed -n "s/^set$tab//p")
        if [ -n "$write" ] && ! printf '%s\n' "$write" | "$core" connect | grep -q '"result"'; then
            continue
        fi
        over=
        run_found
        if [ -z "$over" ]; then
            # Nobody can begin these again.
            case $answers in *'"waiting":{}'*) find "$marks" -type l -mmin +60 -exec rm -f {} + 2>/dev/null ;; esac
            return 0
        fi
    done
    return 1
}

# ID EVENT TERMINAL WORKSPACE TAB PANE JSON CONTEXT: runs the hooks for an event.
tell() {
    once=$1
    APOLLO_PLUGIN_EVENT=$2 APC_TERMINAL_ID=$3 APOLLO_WORKSPACE_ID=$4 APOLLO_TAB_ID=$5
    APOLLO_PANE_ID=$6 APOLLO_PLUGIN_EVENT_JSON=$7 APOLLO_PLUGIN_CONTEXT_JSON=$8
    (
        export APOLLO_PLUGIN_EVENT APOLLO_PLUGIN_CONTEXT_JSON
        for name in APC_TERMINAL_ID APOLLO_WORKSPACE_ID APOLLO_TAB_ID APOLLO_PANE_ID APOLLO_PLUGIN_EVENT_JSON; do
            eval "[ \"\$$name\" = - ]" && unset "$name" || export "${name?}"
        done
        hooks() { :; }
        # shellcheck disable=SC1090 # A client writes it: the hooks of the plugins that are there.
        . "$table"
        hooks "$APOLLO_PLUGIN_EVENT"
    ) >/dev/null
}

# Looks after an event, and first after those that it could not yet.
hear() {
    later=$later$1$nl
    while [ -n "$later" ]; do
        if ! look "${later%%"$nl"*}"; then
            failed=$((failed + 1))
            [ "$failed" -ge 20 ] || return
        fi
        failed=0
        later=${later#*"$nl"}
    done
}

# Runs hooks while no helper of a client does. It ends when no plugin has any.
follow() {
    held='' since=0 quiet=0 terminals=- waits='' over='' again='' later='' failed=0
    while [ -s "$table" ]; do
        {
            "$core" events &
            events=$!
            # From time to time, as nobody tells when a lease runs out.
            while kill -0 "$events" 2>/dev/null; do
                sleep 5
                echo look
            done
        } | while read -r event; do
            [ -s "$table" ] || exit
            case $event in
            *'"type":"status"'* | *'"type":"finished"'* | *'"type":"labels"'* | look) hear "$event" ;;
            *'"seq"'*'"terminals"'* | *'"name":"apollo.lease.hooks"'*) hear "$event" ;;
            esac
        done
        # The program that holds the terminal is gone, and nobody ended this.
        kill -0 "$PPID" 2>/dev/null || exit
        sleep 1
    done
}

settle
case $job in
start | logs | manifests | get | build | place | drop | clean | follow) "$job" "$@" ;;
built) rm -f "$1/.building" ;;
*) fail "no job $job" ;;
esac
