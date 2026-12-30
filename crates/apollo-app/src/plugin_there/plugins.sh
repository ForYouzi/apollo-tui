#!/bin/sh
# What Apollo needs for plugins on a computer that has apollo-core and no Apollo. Apollo runs the
# jobs below there with `machine.exec`, and `follow` in a terminal of core.
#
# Usage: plugins.sh APP JOB [ARGUMENT]...

# Plugins find this file as `apollo` in APOLLO_BIN_PATH.
case ${0##*/} in
apollo)
    echo 'apollo is not on this computer: plugins here use apc (wiki: Plugins)' >&2
    exit 127
    ;;
esac

app=$1
job=$2
shift 2
text=$APOLLO_SCRIPT
unset APOLLO_SCRIPT
state=${XDG_STATE_HOME:-$HOME/.local/state}/$app
case ${APC_SESSION:-default} in
default) here=$state ;;
*) here=$state/sessions/$APC_SESSION ;;
esac
runs=$here/plugin-runs
table=$here/plugin-hooks
bin=$state/plugin-bin
tab=$(printf '\t')
# Core puts itself there on other machines, and not every PATH has that folder. Another program can
# be called `apc`, so the long name is better.
PATH=$PATH:$HOME/.local/bin
core=apollo-core
command -v apollo-core >/dev/null || core=apc
# Most commands at once, and how many of each plugin stay in the log.
MOST=32
KEPT=200
# This much of the output stays, and one byte more that says that there was more.
OUTPUT=65537

fail() {
    echo "$1" >&2
    exit 1
}

# Puts this file where plugins and `follow` find it.
settle() {
    [ -n "$text" ] || return 0
    if ! printf '%s\n' "$text" | cmp -s - "$bin/plugins.sh"; then
        mkdir -p "$bin" && printf '%s\n' "$text" >"$bin/new.$$" && chmod 755 "$bin/new.$$" &&
            mv -f "$bin/new.$$" "$bin/plugins.sh" || fail "cannot write to $bin"
    fi
    [ -h "$bin/apollo" ] || ln -s plugins.sh "$bin/apollo" 2>/dev/null
    return 0
}

started() {
    ps -o lstart= -p "$1" 2>/dev/null | sed 's/ *$//'
}

# Whether the run in this folder goes on.
goes_on() {
    [ ! -e "$1/code" ] || return 1
    if [ -s "$1/pid" ]; then
        { read -r pid && read -r since; } <"$1/pid"
        kill -0 "$pid" 2>/dev/null && [ "$(started "$pid")" = "$since" ]
        return
    fi
    # It is just starting.
    read -r since 2>/dev/null <"$1/started" && [ $(($(date +%s) - since)) -lt 10 ]
}

# The numbers of the runs, the last first.
numbers() {
    # shellcheck disable=SC2010 # Only numbers.
    ls "$runs" 2>/dev/null | grep '^[0-9][0-9]*$' | sort -rn
}

# PLUGIN ROOT CONFIG ABOUT PROGRAM [ARGUMENT]...: starts a command of a plugin. PLUGIN is the name
# of its folders, and ABOUT a line of JSON. Prints `limit`, or the number of the run and its time.
start() {
    plugin=$1 root=$2 config=$3 about=$4
    shift 4
    APOLLO_PLUGIN_ROOT=$root APOLLO_PLUGIN_CONFIG_DIR=$config
    APOLLO_PLUGIN_STATE_DIR=$state/plugins/$plugin APOLLO_BIN_PATH=$bin/apollo APOLLO_ENV=1
    export APOLLO_PLUGIN_ROOT APOLLO_PLUGIN_CONFIG_DIR APOLLO_PLUGIN_STATE_DIR APOLLO_BIN_PATH
    export APOLLO_ENV
    mkdir -p "$runs" "$config" "$APOLLO_PLUGIN_STATE_DIR" || fail "cannot write to $here"
    count=0 same=1
    for number in $(numbers); do
        run=$runs/$number
        if goes_on "$run"; then
            count=$((count + 1))
        elif read -r of 2>/dev/null <"$run/plugin" && [ "$of" = "$plugin" ]; then
            same=$((same + 1))
            [ "$same" -le "$KEPT" ] || rm -rf "$run"
        fi
    done
    number=$(cat "$runs/.next" 2>/dev/null)
    case $number in '' | *[!0-9]*) number=1 ;; esac
    # Who makes the folder has the number.
    until mkdir -m 700 "$runs/$number" 2>/dev/null; do
        [ -d "$runs/$number" ] || fail "cannot write to $runs"
        number=$((number + 1))
    done
    echo $((number + 1)) >"$runs/.next"
    run=$runs/$number
    since=$(date +%s)
    echo "$since" >"$run/started"
    echo "$plugin" >"$run/plugin"
    echo "$root" >"$run/root"
    printf '%s\n' "$about" >"$run/new" && mv "$run/new" "$run/about" || fail "cannot write to $run"
    if [ "$count" -ge "$MOST" ]; then
        echo limit >"$run/code"
        echo "limit $number $since"
        return
    fi
    carry "$run" "$root" "$@" </dev/null >/dev/null 2>&1 &
    printf '%s\n%s\n' "$!" "$(started $!)" >"$run/pid"
    echo "started $number $since"
}

# Runs a command to its end and notes what came of it.
carry() {
    run=$1 root=$2
    shift 2
    # It goes on when the terminal of `follow` closes.
    trap '' HUP
    code=126
    if cd "$root" 2>"$run/err"; then
        "$@" >"$run/out" 2>"$run/err"
        code=$?
    fi
    date +%s >"$run/ended"
    # What it left behind writes into the old files, which nobody has any more.
    for file in out err; do
        [ -e "$run/$file" ] || : >"$run/$file"
        head -c "$OUTPUT" "$run/$file" >"$run/$file.new" && mv "$run/$file.new" "$run/$file"
    done
    echo "$code" >"$run/code.new" && mv "$run/code.new" "$run/code"
}

size() {
    [ -e "$1" ] || { echo 0 && return; }
    size=$(($(wc -c <"$1")))
    [ "$size" -le "$OUTPUT" ] || size=$OUTPUT
    echo "$size"
}

line() {
    read -r line 2>/dev/null <"$1" || line=-
    echo "${line:--}"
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
        [ "$code" != - ] || goes_on "$run" || code=$(line "$run/code")
        [ "$code" != - ] || goes_on "$run" || code=lost
        out=$(size "$run/out") err=$(size "$run/err")
        echo "$number $(line "$run/started") $(line "$run/ended") $code $out $err"
        cat "$run/about"
        [ "$out" -eq 0 ] || head -c "$out" "$run/out"
        [ "$err" -eq 0 ] || head -c "$err" "$run/err"
    done
}

# Prints the folder of the state, then for each PATH what it leads to, the size and the text of
# the manifest.
manifests() {
    echo "$state"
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
        echo "$new"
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
    echo "$all/$$-$number"
}

# PLUGINS FOLDER...: removes the plugins in PLUGINS/installations in which none of the folders is,
# and none in which a command runs.
clean() {
    plugins=$(cd -P "$1" 2>/dev/null && pwd -P) || return 0
    shift
    for run in "$runs"/[0-9]*; do
        [ ! -e "$run/root" ] || ! goes_on "$run" || set -- "$@" "$(line "$run/root")"
    done
    for old in "$plugins"/installations/*/*/; do
        old=${old%/}
        [ -d "$old/checkout" ] || continue
        # Somebody installs it. After a day that broke off.
        [ -z "$(find "$old/.building" -mmin -1440 2>/dev/null)" ] || continue
        used=
        for folder; do
            case $(cd -P "$folder" 2>/dev/null && pwd -P)/ in "$old"/*) used=1 && break ;; esac
        done
        [ -n "$used" ] || rm -rf "$old"
    done
    find "$plugins/.new" -mindepth 1 -maxdepth 1 -mmin +1440 -exec rm -rf {} + 2>/dev/null
    return 0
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
function hook(name, a, data,    pane, ws, more, k) {
    pane = PANE[a]; ws = pane; sub(/:.*/, "", ws)
    more = about(ws, "", pane)
    if (CWD != "") more = more ",\"focused_pane_cwd\":" CWD
    if (AGENT != "") more = more ",\"focused_pane_agent\":\"" AGENT "\",\"focused_pane_status\":\"" STATUS "\""
    k = name; sub(/\./, "_", k)
    data = "{\"event\":\"" k "\",\"data\":{\"type\":\"" k "\",\"pane_id\":\"" pane "\",\"workspace_id\":\"" ws "\"" data "}}"
    HOOKS = HOOKS "hook\t" name "\t" a "\t" ws "\t" (TAB == "" ? "-" : TAB) "\t" pane "\t" data "\t{" substr(more, 2) ",\"invocation_source\":\"api\",\"correlation_id\":\"" name "\"}\n"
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
    VERSION = V["result|version"] + 0; FIRST = V["result|value"] != "{"
    for (at in V) if (split(at, K, "|") == 4 && K[2] == "value") {
        ENTRY[K[3]] = 1; HEARD[K[3], K[4]] = text(V[at])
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
    if (TYPE == "finished" && PANE[T] != "" && WHY != "killed" && !(("exit " PANE[T]) in ENTRY)) {
        CWD = IN[T]; SPACE = NAME[T]; AGENT = ""
        hook("pane.exited", T, "")
        ENTRY["exit " PANE[T]] = 1; HEARD["exit " PANE[T], "by"] = "script"; CHANGED = 1
    }
    # Nobody told hooks anything yet, so this is how it begins and no news.
    if (FIRST) { HOOKS = ""; CHANGED = 1 }
    if (!CHANGED) exit
    for (a in ENTRY) {
        one = "\"by\":\"" HEARD[a, "by"] "\""
        if (a !~ /^exit /) one = one ",\"agent\":\"" HEARD[a, "agent"] "\",\"status\":\"" HEARD[a, "status"] "\""
        value = value (value == "" ? "" : ",") "\"" a "\":{" one "}"
    }
    print "set\t{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"doc.set\",\"params\":{\"name\":\"tui.hooks.agents\",\"ephemeral\":true,\"version\":" VERSION ",\"value\":{" value "}}}"
    printf "%s%s", LABELS, HOOKS
}
'

# Takes over the hooks that a process left, and those of the start of core. Its input is `tui.hooks`
# and the layout; `waits` has the hooks that somebody else has, and since when; `over` has those
# that ran.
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
    if (V["result|value|started"] != "true") {
        id = sprintf("%013.0f-000001-script", now)
        changed = 1; MINE[++mine] = id; START[id] = 1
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
    next
}
NR == 2 {
    if (!answer($0)) exit 1
    print "waits\t" left
    if (changed) print "set\t{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"doc.set\",\"params\":{\"name\":\"tui.hooks\",\"ephemeral\":true,\"version\":" version ",\"value\":{\"started\":true,\"waiting\":{" value "}}}}"
    for (i = 1; i <= mine; i++) {
        id = MINE[i]
        print "over\t" id
        if (START[id]) print "hook\tstartup\t-\t-\t-\t-\t-\t{\"invocation_source\":\"startup\",\"correlation_id\":\"plugin.startup\"}"
        # Without its change of the layout, nothing happened.
        else if (LAYOUT[id] <= V["result|version"] + 0) {
            name = NAME[id]; sub(/_/, ".", name); SPACE = CWD = ""
            more = about(WS[id], IN[id], PANE[id])
            more = more ",\"invocation_source\":\"api\",\"correlation_id\":\"" name "\""
            print "hook\t" name "\t-\t" (WS[id] == "" ? "-" : WS[id]) "\t" (TAB == "" ? "-" : TAB) "\t" (PANE[id] == "" ? "-" : PANE[id]) "\t" JSON[id] "\t{" substr(more, 2) "}"
        }
    }
}
'

ask() {
    printf '{"jsonrpc":"2.0","id":1,"method":"%s","params":%s}\n' "$1" "$2"
}

# Looks after an event, given as core told it, and runs the hooks that have to hear of it. Who
# writes first what hooks heard runs them: a window of Apollo does the same.
look() {
    try=0
    while [ "$try" -lt 10 ]; do
        try=$((try + 1))
        answers=$({
            ask terminal.list '{}'
            ask doc.get '{"name":"tui.hooks.agents"}'
            ask doc.get '{"name":"tui.lease.hooks"}'
            ask doc.get '{"name":"apollo.layout"}'
        } | "$core" connect) || return
        found=$(printf '%s\n%s\n%s\n' "$1" "$terminals" "$answers" |
            awk -v held="$held" -v since="$since" "$JSON$LOOK") || return
        write=$(printf '%s\n' "$found" | sed -n "s/^set$tab//p")
        if [ -n "$write" ] && ! printf '%s\n' "$write" | "$core" connect | grep -q '"result"'; then
            continue
        fi
        terminals=$(printf '%s\n' "$answers" | head -n 1)
        while IFS=$tab read -r what a b c d e f g; do
            case $what in
            lease) held=$a since=$b quiet=$c ;;
            label) "$core" label "$a" "$b" >/dev/null 2>&1 ;;
            hook) tell "$a" "$b" "$c" "$d" "$e" "$f" "$g" ;;
            esac
        done <<END
$found
END
        case $1 in look | *'"terminals"'*) [ "$quiet" = 1 ] || left ;; esac
        return
    done
}

# Runs the hooks that wait for nobody.
left() {
    try=0
    while [ "$try" -lt 10 ]; do
        try=$((try + 1))
        answers=$({
            ask doc.get '{"name":"tui.hooks"}'
            ask doc.get '{"name":"apollo.layout"}'
        } | "$core" connect) || return
        found=$(printf '%s\n' "$answers" |
            awk -v waits="$waits" -v over="$over" "$JSON$LEFT") || return
        write=$(printf '%s\n' "$found" | sed -n "s/^set$tab//p")
        if [ -n "$write" ] && ! printf '%s\n' "$write" | "$core" connect | grep -q '"result"'; then
            continue
        fi
        # They are noted as over next time, which has to work before they are looked at again.
        over=
        while IFS=$tab read -r what a b c d e f g; do
            case $what in
            waits) waits=$a ;;
            over) over="$over $a" ;;
            hook) tell "$a" "$b" "$c" "$d" "$e" "$f" "$g" ;;
            esac
        done <<END
$found
END
        [ -n "$over" ] || return 0
    done
}

# EVENT TERMINAL WORKSPACE TAB PANE JSON CONTEXT: runs the hooks for an event.
tell() {
    APOLLO_PLUGIN_EVENT=$1 APC_TERMINAL_ID=$2 APOLLO_WORKSPACE_ID=$3 APOLLO_TAB_ID=$4
    APOLLO_PANE_ID=$5 APOLLO_PLUGIN_EVENT_JSON=$6 APOLLO_PLUGIN_CONTEXT_JSON=$7
    (
        export APOLLO_PLUGIN_EVENT APOLLO_PLUGIN_CONTEXT_JSON
        [ "$APC_TERMINAL_ID" = - ] && unset APC_TERMINAL_ID || export APC_TERMINAL_ID
        [ "$APOLLO_WORKSPACE_ID" = - ] || export APOLLO_WORKSPACE_ID
        [ "$APOLLO_TAB_ID" = - ] || export APOLLO_TAB_ID
        [ "$APOLLO_PANE_ID" = - ] || export APOLLO_PANE_ID
        [ "$APOLLO_PLUGIN_EVENT_JSON" = - ] || export APOLLO_PLUGIN_EVENT_JSON
        hooks() { :; }
        # shellcheck disable=SC1090 # Apollo writes it: the hooks of the plugins that are there.
        . "$table"
        hooks "$1"
    ) >/dev/null
}

# Runs hooks while no window of Apollo does. It ends when no plugin has any.
follow() {
    held='' since=0 terminals=- waits='' over=''
    while [ -e "$table" ]; do
        {
            "$core" events &
            events=$!
            # From time to time, as nobody tells when a lease runs out.
            while kill -0 "$events" 2>/dev/null; do
                sleep 5
                echo look
            done
        } | while read -r event; do
            [ -e "$table" ] || exit
            case $event in
            *'"type":"status"'* | *'"type":"finished"'* | *'"type":"labels"'* | look | *'"seq"'*'"terminals"'*) look "$event" ;;
            *'"name":"tui.lease.hooks"'*) look "$event" ;;
            esac
        done
        # The program that holds the terminal is gone, and nobody ended this.
        kill -0 "$PPID" 2>/dev/null || exit
        sleep 1
    done
}

settle
case $job in
start | logs | manifests | get | build | place | drop | clean) "$job" "$@" ;;
built) rm -f "$1/.building" ;;
hooks)
    # The hooks come on the input.
    mkdir -p "$here" && cat >"$table.new" && mv "$table.new" "$table" || fail "cannot write to $here"
    echo "$bin/plugins.sh"
    ;;
no-hooks) rm -f "$table" ;;
follow) follow ;;
*) fail "no job $job" ;;
esac
