#!/bin/sh
# installed by apollo
# managed by apollo; installing or updating it again overwrites this file.
# add your own hooks beside this file instead of editing it.
# APOLLO_INTEGRATION_ID=@ID@
# APOLLO_INTEGRATION_VERSION=@VERSION@

# Tells apollo-core what this agent does and which conversation it has open. It needs only `apc`.
# It prints nothing that the agent could read, never fails, and never makes it wait for long.

exec 2>/dev/null

agent=@AGENT@
folder_variable=@FOLDER@
action=${1:-session}
terminal=${APC_TERMINAL_ID:-}
line='
'

leave() {
  # Antigravity wants an object, whatever happened.
  [ "$agent" != agy ] || printf '{}\n'
  exit 0
}

[ -n "$terminal" ] || leave
case "$terminal" in *[!A-Za-z0-9/_.-]*) leave ;; esac
apc=$(command -v apc) || apc=${HOME:-}/.local/bin/apc
[ -x "$apc" ] || leave

# Prints `name value` for each asked text in the JSON on stdin, and a point after each object. The
# level is how many objects and lists it is in. Quotes split JSON into texts and what is between
# them, so that long texts cost no time.
texts() {
  LC_ALL=C awk -v RS='"' -v level="$1" -v asked=" $2 " '
    text {
      value = value $0
      for (n = 0; n < length($0) && substr($0, length($0) - n, 1) == "\\"; n++);
      if (n % 2) { value = value "\""; next }
      text = 0
      if (depth != level) next
      if (key == "") { last = value; next }
      if (value != "" && index(asked, " " key " ")) print key, value
      key = ""
      next
    }
    {
      if (depth == level && key == "" && $0 ~ /^[ \t\r\n]*:/) key = last
      if (key != "" && $0 !~ /^[ \t\r\n]*:[ \t\r\n]*$/) key = ""
      part = $0
      opened = gsub(/[[{]/, "", part)
      closed = gsub(/[]}]/, "", part)
      if (closed && depth >= level && depth - closed < level) print "."
      depth += opened - closed
      text = 1
      value = ""
    }'
}

# Sets `value` to the first of these fields that the agent sent.
field() {
  for name; do
    case "$line$fields$line" in
      *"$line$name "*)
        value=${line}${fields}${line}
        value=${value#*"$line$name "}
        value=${value%%"$line"*}
        return 0 ;;
    esac
  done
  value=
  return 1
}

# Runs apc with what comes on stdin, and ends it when core doesn't answer in time.
call() {
  {
    "$apc" "$@" <&4 &
    running=$!
    ( sleep 5 & nap=$!; trap 'kill $nap' TERM; wait $nap && kill $running ) >/dev/null &
    guard=$!
    wait $running
    kill $guard
  } 4<&0
}

# Reports a state. The agent goes on after a second at the latest, and the report after that alone.
state() {
  trap : ALRM
  # Closed first, because a shell can keep the old output while a function runs.
  ( exec </dev/null >/dev/null; call report "$1" --app "$agent" --source "apollo.$agent" ) &
  reporting=$!
  ( sleep 1 & nap=$!; trap 'kill $nap' TERM; wait $nap && kill -ALRM $$ ) >/dev/null &
  timer=$!
  wait $reporting
  kill $timer
}

# The numbers of this process and of those that started it, the nearest first.
ancestors() {
  if [ -r "/proc/$$/status" ]; then
    pid=$$
    while [ "${pid:-0}" -gt 1 ]; do
      printf '%s ' "$pid"
      pid=$(sed -n 's/^PPid:[^0-9]*//p' "/proc/$pid/status")
    done
  else
    ps -A -o pid= -o ppid= | awk -v pid=$$ '
      { parent[$1] = $2 }
      END { while (pid > 1 && n++ < 64) { printf "%s ", pid; pid = parent[pid] } }'
  fi
}

ask() {
  printf '{"jsonrpc":"2.0","id":%s,"method":"terminal.%s","params":{"terminal":"%s"%s}}\n' "$1" "$2" "$terminal" "$3"
}

# Finds the agent in what core tells: the nearest process above this one that is no shell. Then:
#   agent <pid>       unless it runs inside of another agent that has a conversation here
#   resume <argv>     how it starts again, when a client wrote that for this very process
#   forget now        a client wrote it for the one before, or wrote that this one can't
seen() {
  LC_ALL=C awk -v RS='"' -v chain="$1" -v agent="$agent" '
    function plain(s) { gsub(/\\"/, "\"", s); gsub(/\\\\/, "\\", s); return s }
    function number(s) { return sub(/^[ ]*:[ ]*/, "", s) && match(s, /^[0-9]+/) ? substr(s, 1, RLENGTH) : "" }
    function shell(name) {
      sub(/^.*[\/\\]/, "", name); sub(/^-/, "", name)
      return name ~ /^(sh|bash|dash|zsh|fish|ksh|mksh|csh|tcsh)$/
    }
    text {
      value = value $0
      for (n = 0; n < length($0) && substr($0, length($0) - n, 1) == "\\"; n++);
      if (n % 2) { value = value "\""; next }
      text = 0
      if (depth == 5 && first) { argv = value; first = 0 }
      if (depth == 3 && key != "") label[key] = value
      last = value
      key = ""
      next
    }
    {
      n = number($0)
      if (depth == 4 && n != "") {
        if (last == "pid") pid = n
        if (last == "started_ms") started = n
      }
      key = $0 ~ /^[ ]*:[ ]*$/ ? last : ""
      if (depth == 4 && last == "argv") first = 1
      if (depth >= 4 && $0 ~ /}/) { name[pid] = argv; since[pid] = started; here[pid] = 1; argv = "" }
      part = $0
      depth += gsub(/[[{]/, "", part) - gsub(/[]}]/, "", part)
      if (depth == 0) last = ""
      text = 1
      value = ""
    }
    END {
      count = split(chain, above, " ")
      for (i = 1; i <= count; i++) if (here[above[i]] && !shell(name[above[i]])) break
      if (i > count) exit
      print "agent", above[i]
      for (j = i + 1; j <= count; j++) if (above[j] == label["apollo.conversation-pid"]) { print "inside"; exit }
      resume = plain(label["apollo.resume"])
      if (resume == "") exit
      if (match(resume, /"argv":\["/)) {
        head = substr(resume, 1, RSTART - 1)
        argv = substr(resume, RSTART + 7, length(resume) - RSTART - 7)
        for (j = i; j <= count && (j == i || shell(name[above[j]])); j++)
          if (head == "{\"agent\":\"" agent "\",\"pid\":" above[j] ",\"started_ms\":" since[above[j]] ",") {
            print "resume", above[j], argv
            exit
          }
      }
      print "forget now"
    }'
}

# Writes the conversation on the terminal, and gives core the command that opens it again.
conversation() {
  case "$2" in '' | -* | *[!A-Za-z0-9._:-]*) return ;; esac
  [ ${#2} -le 200 ] || return
  fields=$({ ask 1 processes; ask 2 get; } | call connect | seen "$1")
  case "$line$fields" in *"${line}inside"*) return ;; esac
  field agent || return
  folder=
  [ -z "$folder_variable" ] || eval "folder=\${$folder_variable:-}"
  folder=$(printf '%s' "$folder" | sed 's/[\\"]/\\&/g')
  {
    ask 1 label ',"labels":{"apollo.conversation":"'"$agent/$2"'","apollo.conversation-pid":"'"$value"'","apollo.conversation-folder":"'"$folder"'"}'
    if field resume; then
      place=$2
      # Letta has one conversation without an id for each of its agents.
      case "$agent:$2" in letta:default:*) place='default","--agent","'${2#default:} ;; esac
      argv=$(printf '%s' "${value#* }" | sed 's/{conversation}/'"$place"'/')
      ask 2 resume ',"argv":'"$argv"',"pid":'"${value%% *}"',"key":"'"$agent/$2"'"'
    elif field forget; then
      ask 2 resume ',"argv":null'
    fi
  } | call connect
}

# A folder without its links, or as it is when it is not there.
real() { (cd "$1" && pwd -P) || printf '%s' "$1"; }

# The conversation that Devin lists for this folder.
devin_lists() {
  here=$(real "${DEVIN_PROJECT_DIR:-.}")
  devin list --format json </dev/null | texts 2 'id working_directory' | {
    id=
    folder=
    while read -r name value; do
      case "$name" in
        id) id=$value ;;
        working_directory) folder=$value ;;
        .)
          if [ -n "$id" ] && [ "$(real "$folder")" = "$here" ]; then
            printf '%s' "$id"
            break
          fi
          id=
          folder= ;;
      esac
    done
  }
}

fields=$(texts 1 'hook_event_name hookEventName session_id sessionId conversation_id conversationId agent_id transcript_path source prompt tool_name toolName notification_type notificationType stop_reason stopReason reason cursor_version')
field hook_event_name hookEventName
event=$value
listed=
case "$action" in
  session)
    field session_id sessionId
    id=$value
    case "$agent" in
      claude)
        # Cursor runs the hooks of Claude Code too, and has its own.
        [ "$event" = SessionStart ] && [ -z "${CURSOR_VERSION+set}" ] || leave
        ! field cursor_version agent_id || leave ;;
      codex)
        case "$event" in '' | SessionStart) ;; *) leave ;; esac
        field transcript_path || leave
        [ "${CODEX_THREAD_ID:-$id}" = "$id" ] || leave ;;
      copilot)
        case "$event" in
          SessionStart | sessionStart | session_start | session-start) ;;
          '') ! field prompt tool_name toolName notification_type notificationType stop_reason stopReason reason || leave ;;
          *) leave ;;
        esac ;;
      cursor)
        case "$event" in '' | sessionStart) ;; *) leave ;; esac
        [ -n "$id" ] || { field conversation_id conversationId; id=$value; } ;;
      devin)
        if [ -z "$id" ]; then
          field source
          case "$event:$value" in UserPromptSubmit:* | SessionStart:startup) leave ;; esac
          listed=yes
        fi ;;
      grok)
        case "$event" in '' | session_start | SessionStart | sessionStart) ;; *) leave ;; esac
        id=${GROK_SESSION_ID:-$id} ;;
      agy)
        field conversationId
        id=$value ;;
      letta)
        field conversation_id
        id=$value
        if [ "$id" = default ]; then
          field agent_id || leave
          id=default:$value
        fi ;;
    esac
    [ -n "$id$listed" ] || leave
    # The rest goes on alone: when it asks core, this process may be gone.
    chain=$(ancestors)
    (
      exec </dev/null >/dev/null
      trap '' HUP
      [ -z "$listed" ] || id=$(devin_lists)
      conversation "$chain" "$id"
    ) &
    ;;
  working | blocked | idle)
    # These are the only ones whose hooks tell their state.
    case "$agent" in kimi | mastracode) state "$action" ;; esac ;;
esac
leave
