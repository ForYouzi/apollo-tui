#!/bin/bash
# Real screenshots of the local Apollo pair and a stock apollo SSH fixture.
#
#   scripts/apollo-screenshots.sh <apollo> [stock=/opt/homebrew/bin/apollo]
#   scripts/apollo-screenshots.sh --privacy-check <dir>
#
# Everything runs under one fresh root $T (see apollo-env.sh): the local
# server, an isolated tmux server at $T/tmux.sock with one 160x40 pane per
# client, a demo git project in the isolated HOME ($T/home/apollo-demo), a
# fake `claude` on PATH, a fake `ssh` and a fake remote HOME ($T/rhome). The
# user and host on every screen are `demo` and `apollo`/`demo-host`.
#
# Scenes, each a `capture-pane -p -e` to $T/out/<name>.ansi: hero, prefix,
# workspace-tree, command-palette, shortcut-help, navigator, links, split, zoom,
# remote. Each is rendered to SVG by apollo-ansi-to-svg.py
# (links twice: `links` underlines the cells inside OSC 8 links, which the
# capture keeps; `links-plain` does not). tmux keeps no images, so the local
# client runs under apollo-graphics-host.py, which acts as a Kitty graphics
# host and records the images Apollo places; each local scene keeps a copy of
# that record and the renderer draws it over the text. The demo agent shows
# assets/logo.svg inline. The privacy gate then checks every
# .ansi and .svg; only when it passes are the SVGs turned into PNGs with
# `rsvg-convert -w 1600` and written to assets/screenshots/.
set -u

HERE=$(cd "$(dirname "$0")" && pwd -P)
# shellcheck source=scripts/apollo-env.sh
. "$HERE/apollo-env.sh"
REPO=$(cd "$HERE/.." && pwd -P)

usage() {
    echo "usage: $(basename "$0") <apollo> [stock-apollo] | --privacy-check <dir>" >&2
    exit 2
}
die() {
    printf '%s\n' "$*" | sanitize >&2
    exit 2
}

# Prints the rules file $1 breaks, comma separated; nothing when clean. The
# matched text itself is never printed.
privacy_hits() {
    P_OS=$OSTYPE P_USER=$SANITIZE_USER P_HOST=$SANITIZE_HOST P_HOME=$SANITIZE_HOME \
        /usr/bin/perl -0777 -ne '
        my $t = $_;
        my @hit;
        my ($u, $h, $home) = @ENV{qw(P_USER P_HOST P_HOME)};
        # Git Bash may qualify id -un even when the prompt shows only the account.
        my @users = ($u);
        push @users, $1 if $ENV{P_OS} =~ /^(?:cygwin|msys)/ && $u =~ /^[^+\\]+[+\\](.+)$/;
        push @hit, "real user name" if grep { length && $t =~ /\b\Q$_\E\b/i } @users;
        push @hit, "real host name" if length $h && $t =~ /\b\Q$h\E\b/i;
        push @hit, "real HOME" if length($home) > 1 && index($t, $home) >= 0;
        push @hit, "/Users/" if index($t, "/Users/") >= 0;
        # The isolated root holds the demo HOME at $T/home; any other /home/
        # path but /home/demo is a real one.
        (my $n = $t) =~ s{(?:/private)?/tmp/apollo-accept\.[A-Za-z0-9]+}{<T>}g;
        push @hit, "/home/" if $n =~ m{(?<!<T>)/home/(?!demo\b)};
        # SGR first: `\e[1mdemo@` has no word break before `demo`.
        (my $a = $t) =~ s/\e\[[0-9;:]*m//g;
        $a =~ s/\bdemo@//g;
        push @hit, "@ other than demo@" if index($a, "@") >= 0;
        push @hit, "token-looking string" if $t =~ m{
            (?:gh[pousr]_|github_pat_)[A-Za-z0-9_]{20,}
            | \bsk-[A-Za-z0-9_-]{20,}
            | \bxox[abprs]-[A-Za-z0-9-]{10,}
            | \bAKIA[0-9A-Z]{16}\b
            | -----BEGIN\ [A-Z\ ]*PRIVATE\ KEY
            | (?<![A-Za-z0-9_+/=-])(?=[A-Za-z0-9_+/=-]*[0-9])(?=[A-Za-z0-9_+/=-]*[A-Za-z])
              [A-Za-z0-9_+/=-]{40,}
        }x;
        print join(", ", @hit);
    ' "$1"
}

# Fails when any .ansi or .svg in dir $1 breaks a rule, or none exists.
privacy_check() {
    local file hits found=0 failed=0
    for file in "$1"/*.ansi "$1"/*.svg; do
        [ -f "$file" ] || continue
        found=1
        hits=$(privacy_hits "$file")
        if [ -n "$hits" ]; then
            printf 'privacy: %s: %s\n' "$(basename "$file")" "$hits"
            failed=1
        fi
    done
    if [ "$found" = 0 ]; then
        echo "privacy: no .ansi or .svg to check"
        return 1
    fi
    [ "$failed" = 0 ] || return 1
    echo "privacy ok"
}

if [ "${1:-}" = --privacy-check ]; then
    [ $# = 2 ] && [ -d "$2" ] || usage
    privacy_check "$2"
    exit $?
fi

[ $# -ge 1 ] && [ $# -le 2 ] || usage
case "$1" in -*) usage ;; esac
APOLLO=$1
STOCK=${2:-/opt/homebrew/bin/apollo}
[ -x "$APOLLO" ] || die "not executable: $APOLLO"
[ -x "$STOCK" ] || die "not executable: $STOCK"
[ -n "$PYTHON_BIN" ] || die "python3 not found"
APOLLO=$("$PYTHON_BIN" -I -c 'from pathlib import Path; import sys; print(Path(sys.argv[1]).resolve(strict=True))' "$APOLLO") || die "cannot resolve apollo"
COMPANION=$(dirname "$APOLLO")/apollo-server
[ -x "$COMPANION" ] || die "install the matching apollo-server beside apollo to capture live status"
version=$("$APOLLO" --version) && [[ "$version" == apollo\ * ]] &&
    [ "$("$COMPANION" --version)" = "apollo-server ${version#apollo }" ] || die "Apollo pair does not match"
printf 'capturing %s\n' "$version"
STOCK_REAL=$(cd "$(dirname "$STOCK")" && pwd -P)/$(basename "$STOCK")
FIXTURE=$REPO/crates/apollo-app/tests/fixtures/dot_configs_apollo.toml
SHOTS_DIR=$REPO/assets/screenshots
RENDER=$HERE/apollo-ansi-to-svg.py
GRAPHICS_HOST=$HERE/apollo-graphics-host.py
# Host cell pixels for the recorded images, in the renderer's 8.4:18 cell ratio.
CELL_PX_W=14
CELL_PX_H=30
[ -f "$FIXTURE" ] || die "missing fixture: $FIXTURE"
grep -qx 'onboarding = false' "$FIXTURE" || die "fixture lacks onboarding = false"
[ -n "$TMUX_BIN" ] || die "tmux not found"
RSVG=$(command -v rsvg-convert) || die "rsvg-convert not found"

# Resolve the fonts before isolation. The rasterizer must not depend on the
# caller's HOME or accept a missing-glyph box as an authentic CLI icon.
FC_MATCH=$(command -v fc-match) || die "fontconfig is required for the capture fonts"
icon_face='Symbols Nerd Font Mono'
[ "$("$FC_MATCH" -f '%{family}' "$icon_face:charset=f03ff")" = "$icon_face" ] || die "install Symbols Nerd Font Mono with the Pi glyph"
icon_font=$("$FC_MATCH" -f '%{file}' "$icon_face:charset=f03ff") || die "cannot resolve icon font"
text_face='Rec Mono St.Helens'
for face_style in Regular Bold Italic 'Bold Italic'; do
    [ "$("$FC_MATCH" -f '%{family}|%{style}' "$text_face:style=$face_style")" = "$text_face|$face_style" ] || die "install $text_face ($face_style) for capture text"
done
text_font=$("$FC_MATCH" -f '%{file}' "$text_face:style=Regular") || die "cannot resolve text font"
bold_font=$("$FC_MATCH" -f '%{file}' "$text_face:style=Bold") || die "cannot resolve bold font"
italic_font=$("$FC_MATCH" -f '%{file}' "$text_face:style=Italic") || die "cannot resolve italic font"
bold_italic_font=$("$FC_MATCH" -f '%{file}' "$text_face:style=Bold Italic") || die "cannot resolve bold italic font"

# --- isolated world under $T --------------------------------------------------
apollo_env_init
# Stage text/icon faces for Fontconfig renderers. macOS CoreText also uses
# installed system fallback for non-PUA symbols. Never expose source font paths
# in distributable SVGs or write a user font cache.
guard_dir "$T/render-fonts"
guard_dir "$T/render-font-cache"
cp "$icon_font" "$T/render-fonts/icons.ttf" || die "cannot stage capture icons"
cp "$text_font" "$T/render-fonts/text.ttf" || die "cannot stage capture text face"
cp "$bold_font" "$T/render-fonts/bold.ttf" || die "cannot stage capture bold face"
cp "$italic_font" "$T/render-fonts/italic.ttf" || die "cannot stage capture italic face"
cp "$bold_italic_font" "$T/render-fonts/bold-italic.ttf" || die "cannot stage capture bold italic face"
cat >"$T/render-fonts.conf" <<FONTS
<?xml version="1.0"?><fontconfig><dir>$T/render-fonts</dir><cachedir>$T/render-font-cache</cachedir></fontconfig>
FONTS
# HOME resolved (/private/tmp on macOS) so the prompt's \w shortens to ~.
HOME_REAL=$TC/home
DEMO=$AE_HOME/apollo-demo
DEMO_REAL=$HOME_REAL/apollo-demo
RHOME=$T/rhome
RHOME_REAL=$TC/rhome
OUT=$T/out
for d in "$DEMO/src" "$T/fakebin" "$T/rbin" "$T/work" "$OUT" \
    "$RHOME/.config/apollo" "$RHOME/.local/state" "$RHOME/.local/share" \
    "$RHOME/.cache" "$RHOME/run" "$RHOME/tmp" "$RHOME/web-api/src"; do
    guard_dir "$d"
done
chmod 700 "$RHOME/run"
for f in "$AE_CONFIG" "$AE_HOME/.shrc" "$AE_HOME/.gitconfig" "$RHOME/.shrc" \
    "$RHOME/.config/apollo/config.toml" "$T/bin/isolated" "$T/bin/claude" "$T/bin/review-demo" \
    "$T/fakebin/ssh" "$T/bin/apollo" "$T/rbin/apollo"; do
    guard_path "$f"
done
export PATH="$T/fakebin:$T/bin:/usr/bin:/bin:/usr/sbin:/sbin"
ln -s "$STOCK_REAL" "$T/bin/apollo"
ln -s "$STOCK_REAL" "$T/rbin/apollo"

{
    # This demo runs both endpoints on the capture machine. Never publish its real hostname.
    # Keep the documented narrow-layout gallery at 40 columns, independent of defaults.
    awk '$0 == "[apollo.ui.tab_icons]" { icons = 1; next } /^\[/ { icons = 0 } !icons { print }' "$FIXTURE" |
    sed -e 's/type = "session"/type = "text", text = "apollo"/' -e '/^[[]ui[]]$/a\
sidebar_width = 40
'
    # Safe glyph-only copy of current appearance; never read the live config here.
    cat "$HERE/fixtures/apollo-capture-icons.toml"
    # Plain ssh: a managed config would place control sockets in /tmp/hssh-*.
    printf '\n[remote]\nmanage_ssh_config = false\n'
} >"$AE_CONFIG"
echo "onboarding = false" >"$RHOME/.config/apollo/config.toml"
# sh reads $ENV in interactive shells; fixed, fake user and host names.
# shellcheck disable=SC2016 # \w and \$ are prompt escapes, not expansions
printf '%s\n' "PS1='demo@apollo:\\w\\$ '" >"$AE_HOME/.shrc"
# shellcheck disable=SC2016
printf '%s\n' "PS1='demo@demo-host:\\w\\$ '" >"$RHOME/.shrc"
cat >"$AE_HOME/.gitconfig" <<'EOF'
[user]
	name = demo
	email = demo@example.invalid
[init]
	defaultBranch = main
[core]
	pager = cat
[color]
	ui = always
EOF

# --- the demo project -----------------------------------------------------------
cat >"$DEMO/Cargo.toml" <<'EOF'
[package]
name = "apollo-demo"
version = "0.1.0"
edition = "2021"

[dependencies]
EOF
cat >"$DEMO/src/lib.rs" <<'EOF'
/// Builds the greeting the demo prints.
pub fn greet(name: &str) -> String {
    format!("Hello, {name}!")
}

#[cfg(test)]
mod tests {
    #[test]
    fn greets_by_name() {
        assert_eq!(super::greet("Apollo"), "Hello, Apollo!");
    }
}
EOF
cat >"$DEMO/src/main.rs" <<'EOF'
use apollo_demo::greet;

fn main() {
    let name = std::env::args().nth(1).unwrap_or_else(|| "world".into());
    println!("{}", greet(&name));
}
EOF
printf '# apollo-demo\n\nA tiny project for the Apollo TUI screenshots.\n' >"$DEMO/README.md"
printf -- '- Cmd+click a path to open it\n- ctrl+q is the prefix\n' >"$DEMO/notes.txt"
demo_git() {
    (cd "$DEMO" && /usr/bin/env -i HOME="$HOME_REAL" PATH=/usr/bin:/bin \
        GIT_CONFIG_NOSYSTEM=1 LANG=C \
        GIT_AUTHOR_DATE=2026-11-30T10:00:00Z GIT_COMMITTER_DATE=2026-11-30T10:00:00Z \
        git "$@")
}
{ demo_git init -q . && demo_git add -A && demo_git commit -q -m "Greet by name"; } ||
    die "could not make the demo repo"
cat >"$DEMO/src/main.rs" <<'EOF'
use apollo_demo::greet;

fn main() {
    let verbose = std::env::args().any(|arg| arg == "--verbose");
    let name = std::env::args().skip(1).find(|arg| !arg.starts_with('-'));
    let name = name.unwrap_or_else(|| "world".into());
    if verbose {
        eprintln!("greeting {name}");
    }
    println!("{}", greet(&name));
}
EOF
printf '/// Flags the demo CLI reads.\npub const VERBOSE: &str = "--verbose";\n' >"$DEMO/src/flags.rs"
# The image the demo agent shows inline: the Apollo icon as one Kitty graphics
# transmit-and-display at the cursor, 17 by 8 cells (238 by 240 host pixels).
guard_path "$T/pane-image.png"
guard_path "$T/pane-image.kitty"
"$RSVG" -w 240 -h 240 "$REPO/assets/logo.svg" -o "$T/pane-image.png" || die "could not render the pane image"
"$PYTHON_BIN" -I - "$T/pane-image.png" "$T/pane-image.kitty" <<'PYIMAGE' || die "could not encode the pane image"
import base64, sys
data = base64.b64encode(open(sys.argv[1], "rb").read()).decode()
chunks = [data[i:i + 4096] for i in range(0, len(data), 4096)]
out = []
for n, chunk in enumerate(chunks):
    more = int(n + 1 < len(chunks))
    control = f"a=T,f=100,t=d,i=7,c=17,r=8,C=1,q=2,m={more}" if n == 0 else f"m={more}"
    out.append(f"\x1b_G{control};{chunk}\x1b\\")
open(sys.argv[2], "w").write("".join(out))
PYIMAGE
printf '# web-api\n' >"$RHOME/web-api/README.md"
printf 'fn main() {}\n' >"$RHOME/web-api/src/main.rs"
printf '[package]\nname = "web-api"\n' >"$RHOME/web-api/Cargo.toml"

# Demo programs report their status through the same OSC channel as real agents.
printf '#!/bin/sh\nimage=%q\n' "$T/pane-image.kitty" >"$T/bin/claude"
cat >>"$T/bin/claude" <<'EOF'
o='\033[38;2;215;119;87m' g='\033[38;2;184;187;38m' d='\033[38;2;146;131;116m'
b='\033[1m' r='\033[0m'
# Idle under its own title until a line arrives, then works on the task.
printf '\033]0;Claude Code\007\033]7501;state=idle:app=claude-code\007'
printf 'Demo agent fixture: idle. Waiting for input.\n'
IFS= read -r _ || exit 1
printf '\033]0;Adding the README icon\007\033]7501;state=working:app=claude-code\007\033[H\033[2J'
printf "$o"' ╭──────────────────────────────────────────────────────────────╮'"$r"'\n'
printf "$o"' │'"$r"' '"$o"'✻'"$r"' Welcome to '"$b"'Claude Code'"$r"'!                                    '"$o"'│'"$r"'\n'
printf "$o"' │'"$r"'                                                              '"$o"'│'"$r"'\n'
printf "$o"' │'"$r$d"'   /help for help, /status for your current setup             '"$r$o"'│'"$r"'\n'
printf "$o"' │'"$r"'                                                              '"$o"'│'"$r"'\n'
printf "$o"' │'"$r$d"'   cwd: ~/apollo-demo                                         '"$r$o"'│'"$r"'\n'
printf "$o"' ╰──────────────────────────────────────────────────────────────╯'"$r"'\n\n'
printf "$d"' > '"$r"'Put this icon at the top of README.md '"$b"'[Image #1]'"$r"'\n'
printf "$d"'   ⎿  '"$r"
# The image takes 8 rows; C=1 left the cursor on its first one.
cat "$image"
printf '\n\n\n\n\n\n\n\n\n'
printf "$g"' ●'"$r"' '"$b"'Read'"$r"'(README.md)\n'
printf "$d"'   ⎿  Read 3 lines'"$r"'\n\n'
printf "$g"' ●'"$r"' '"$b"'Write'"$r"'(assets/icon.png)\n'
printf "$d"'   ⎿  Saved [Image #1] as assets/icon.png'"$r"'\n\n'
printf "$g"' ●'"$r"' '"$b"'Update'"$r"'(README.md)\n'
printf "$d"'   ⎿  Updated README.md with 2 additions'"$r"'\n\n'
printf ' ● Added the icon above the title in README.md.\n'
printf '   Checking the header against [Image #1]...\n\n'
printf "$d"' ╭────────────────────────────────────────────────────────────────────────────────────────╮'"$r"'\n'
printf "$d"' │'"$r"' > '"$d"'                                                                                     │'"$r"'\n'
printf "$d"' ╰────────────────────────────────────────────────────────────────────────────────────────╯'"$r"'\n'
printf "$d"'   ? for shortcuts'"$r"'\n'
while :; do sleep 60; done
EOF
cat >"$T/bin/review-demo" <<'EOF'
#!/bin/sh
printf '\033]0;Review changes\007\033]7501;state=idle:app=pi\007Review is idle.\n'
IFS= read -r _ || exit 1
printf '\033]7501;state=blocked:app=pi\007Review ready. Waiting for approval.\n'
exec sleep 600
EOF
chmod 755 "$T/bin/claude" "$T/bin/review-demo"

# `isolated CMD...` runs CMD under exactly the isolated env, with the fake
# user, the resolved HOME and the prompt file.
{
    echo '#!/bin/sh'
    printf 'cd %q || exit 2\n' "$T/work"
    printf 'exec /usr/bin/env -i'
    while IFS= read -r line; do printf ' %q' "$line"; done < <(apollo_env_vars)
    printf ' %q' "HOME=$HOME_REAL" USER=demo LOGNAME=demo "ENV=$HOME_REAL/.shrc" \
        GIT_CONFIG_NOSYSTEM=1
    printf ' "$@"\n'
} >"$T/bin/isolated"
chmod 755 "$T/bin/isolated"

# The fake ssh (as in apollo-accept.sh): runs the remote command in the fake
# remote HOME with its own XDG dirs and PATH=$T/rbin first.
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
if [ "\$host" = offline-host ]; then echo 'ssh: connection refused' >&2; exit 255; fi
[ "\$host" = demo-host ] || { echo "fake ssh: unknown host \$host" >&2; exit 255; }
[ -z "\$query" ] || exit 0
[ \$# -gt 0 ] || { echo "fake ssh: no remote command" >&2; exit 255; }
cd '$RHOME_REAL' || exit 255
exec /usr/bin/env -i HOME='$RHOME_REAL' USER=demo LOGNAME=demo \\
    PATH='$T/rbin':/usr/bin:/bin:/usr/sbin:/sbin ENV='$RHOME_REAL/.shrc' \\
    XDG_CONFIG_HOME='$RHOME/.config' XDG_STATE_HOME='$RHOME/.local/state' \\
    XDG_DATA_HOME='$RHOME/.local/share' XDG_CACHE_HOME='$RHOME/.cache' \\
    XDG_RUNTIME_DIR='$RHOME/run' TMPDIR='$RHOME/tmp' SHELL=/bin/sh \\
    SSH_CONNECTION='$FAKE_SSH_CONNECTION' \\
    TERM=xterm-256color LANG=en_US.UTF-8 /bin/sh -c "\$*"
EOF
chmod 755 "$T/fakebin/ssh"

# shellcheck disable=SC2329 # used by stop_servers, the EXIT hook
remote_env_run() {
    /usr/bin/env -i HOME="$RHOME_REAL" PATH="$T/rbin:/usr/bin:/bin" \
        XDG_CONFIG_HOME="$RHOME/.config" XDG_STATE_HOME="$RHOME/.local/state" \
        XDG_DATA_HOME="$RHOME/.local/share" XDG_CACHE_HOME="$RHOME/.cache" \
        XDG_RUNTIME_DIR="$RHOME/run" TMPDIR="$RHOME/tmp" \
        SSH_CONNECTION="$FAKE_SSH_CONNECTION" "$@"
}

# Stops both servers with their own `server stop`; the EXIT trap then
# signals only the pids recorded at spawn time.
# shellcheck disable=SC2329 # run by apollo_env_cleanup via APOLLO_ENV_STOP_HOOK
stop_servers() {
    if [ -S "$RHOME/.config/apollo/apollo.sock" ] || [ -S "$RHOME/.config/apollo-dev/apollo.sock" ]; then
        remote_env_run "$STOCK_REAL" server stop >/dev/null 2>&1
    fi
    [ -S "$AE_SOCKET" ] && apollo_env_run "$STOCK_REAL" server stop >/dev/null 2>&1
}
APOLLO_ENV_STOP_HOOK=stop_servers

# --- helpers --------------------------------------------------------------------
SESSION=shots
hcli() { "$T/bin/isolated" "$STOCK_REAL" "$@"; }
# jget KEY.PATH: one field of the JSON on stdin.
jget() {
    "$PYTHON_BIN" -I -c '
import json, sys
v = json.load(sys.stdin)
for k in sys.argv[1].split("."):
    v = v[int(k)] if k.isdigit() else v[k]
print(v)
' "$1"
}
# Plain text of a window: SGR and OSC 8 removed.
cap() {
    tm capture-pane -p -e -t "$SESSION:$1" 2>/dev/null |
        sed -e $'s/\e\\[[0-9;:]*m//g' -e $'s/\e\\]8;[^\e]*\e\\\\//g'
}
wait_for() {
    local deadline=$(($(date +%s) + $3))
    while [ "$(date +%s)" -le "$deadline" ]; do
        cap "$1" | LC_ALL=C grep -Eq -- "$2" && return 0
        sleep 0.2
    done
    return 1
}
wait_absent() {
    local deadline=$(($(date +%s) + $3))
    while [ "$(date +%s)" -le "$deadline" ]; do
        cap "$1" | LC_ALL=C grep -Eq -- "$2" || return 0
        sleep 0.2
    done
    return 1
}
# Wait until a matching sidebar row has a highlight background distinct from sidebar_bg.
wait_highlighted() {
    local deadline=$(($(date +%s) + $3)) raw
    while [ "$(date +%s)" -le "$deadline" ]; do
        raw=$(tm capture-pane -p -e -t "$SESSION:$1" 2>/dev/null)
        if "$PYTHON_BIN" -I -c '
import re, sys
pat = re.compile(sys.argv[1])
sgr = re.compile(r"\x1b\[[0-9;:]*m|\x1b\]8;[^\x1b]*\x1b\\")
bg_re = re.compile(r"\x1b\[[0-9;:]*?(48;(?:2;\d+;\d+;\d+|5;\d+))")
lines = sys.stdin.read().splitlines()
sidebar_bg = None
for line in lines:
    plain = sgr.sub("", line)
    if "│ Agents" in plain and "│" in line:
        m = bg_re.search(line.rsplit("│", 1)[1])
        if m:
            sidebar_bg = m.group(1)
        break
for line in lines:
    plain = sgr.sub("", line).rstrip()
    if pat.search(plain) and "│" in line:
        bgs = bg_re.findall(line.rsplit("│", 1)[1])
        if any(bg != sidebar_bg for bg in bgs):
            sys.exit(0)
sys.exit(1)
' "$2" <<<"$raw"; then
            return 0
        fi
        sleep 0.2
    done
    return 1
}
# Select a rendered tree row without assuming how many terminal siblings precede it.
select_tree_row() {
    local step
    for step in $(seq 1 40); do
        cap "$1" | LC_ALL=C grep -Eq -- "$2" && return 0
        tm send-keys -t "$SESSION:$1" Down
        wait_for "$1" "$2" 1 && return 0
    done
    return 1
}
wait_agent() {
    local deadline=$(($(date +%s) + 10))
    while [ "$(date +%s)" -le "$deadline" ]; do
        [ "$(hcli agent get "$1" 2>/dev/null | jget result.agent.agent_status 2>/dev/null)" = "$2" ] && return 0
        sleep 0.2
    done
    return 1
}
window() {
    local name=$1 cmd="$T/bin/isolated" a pid
    shift
    for a in "$@"; do cmd="$cmd $(printf '%q' "$a")"; done
    tm new-window -d -t "$SESSION" -n "$name" "$cmd" || return 1
    pid=$(tm display-message -p -t "$SESSION:$name" '#{pane_pid}' 2>/dev/null)
    [ -n "$pid" ] && apollo_record_pid "$pid"
}
# prefix WINDOW [KEY]: ctrl+q, then KEY. tmux reads a lone `;` argument as
# a command separator, so it goes as `\;`.
prefix() {
    local key=${2:-}
    tm send-keys -t "$SESSION:$1" C-q
    sleep 0.3
    [ "$key" = ";" ] && key='\;'
    [ -z "$key" ] || { tm send-keys -t "$SESSION:$1" "$key"; sleep 0.8; }
}
# Leaves control mode, which stays on after a command.
typing() {
    cap "$1" | grep -q 'Control Mode' || return 0
    tm send-keys -t "$SESSION:$1" Escape
    wait_absent "$1" 'Control Mode' 5 || scene_failed "$1" "Escape did not leave control mode"
}
# Dies naming the scene, with the last screen lines (sanitized).
scene_failed() {
    die "$2: $(cap "$1" | grep -v '^ *$' | tail -n 4 | tr '\n' '|' | cut -c1-400)"
}
# Local scenes also keep the image placements the client drew with that screen.
shoot() {
    if [ "$1" = ui ]; then
        sleep 0.3
        cp "$OUT/graphics/state.json" "$OUT/graphics/$2.json" || die "no image record for $2"
    fi
    tm capture-pane -p -e -N -t "$SESSION:$1" >"$OUT/$2.ansi" || die "capture $2 failed"
    echo "captured $2"
}
note() { printf 'note: %s\n' "$*" | sanitize; }

tm new-session -d -s "$SESSION" -n idle -x 160 -y 40 "/bin/sh -c 'while :; do sleep 60; done'" ||
    die "isolated tmux would not start"
apollo_record_pid "$(tm display-message -p -t "$SESSION:idle" '#{pid}' 2>/dev/null)"
tm set-option -g status off >/dev/null 2>&1

# --- companion server, apollo window ----------------------------------------------
(cd "$T/work" && exec "$T/bin/isolated" "$COMPANION" server) \
    </dev/null >"$T/server.out" 2>&1 &
apollo_record_pid "$!"
for _ in $(seq 1 100); do
    [ -S "$AE_RUNTIME_DIR/apollo-client.sock" ] && break
    sleep 0.1
done
[ -S "$AE_RUNTIME_DIR/apollo-client.sock" ] || die "companion server did not come up"
window ui "$PYTHON_BIN" -I "$GRAPHICS_HOST" "$OUT/graphics" "$CELL_PX_W" "$CELL_PX_H" -- "$APOLLO"
wait_for ui ' #1 ' 20 || die "apollo drew no tab row"

# --- workspace apollo-demo: claude, git + ls, shell -----------------------------
OLD_WS=$(hcli workspace list | jget result.workspaces.0.workspace_id) || die "workspace list failed"
created=$(hcli workspace create --cwd "$DEMO_REAL" --focus) || die "workspace create failed"
WS=$(printf '%s' "$created" | jget result.workspace.workspace_id)
P1=$(printf '%s' "$created" | jget result.root_pane.pane_id)
T1=$(printf '%s' "$created" | jget result.tab.tab_id)
hcli workspace close "$OLD_WS" >/dev/null || die "could not close the first workspace"
created=$(hcli tab create --workspace "$WS" --cwd "$DEMO_REAL") || die "tab create failed"
T2=$(printf '%s' "$created" | jget result.tab.tab_id)
P2=$(printf '%s' "$created" | jget result.root_pane.pane_id)
created=$(hcli tab create --workspace "$WS" --cwd "$DEMO_REAL") || die "tab create failed"
T3=$(printf '%s' "$created" | jget result.tab.tab_id)
P3=$(printf '%s' "$created" | jget result.root_pane.pane_id)

hcli pane wait-output "$P1" --match 'demo@apollo' --timeout 10000 >/dev/null
hcli pane run "$P1" claude >/dev/null
wait_agent "$P1" idle || die "first agent did not report idle"
hcli agent rename "$P1" test >/dev/null || die "could not name idle agent"
hcli tab focus "$T1" >/dev/null || die "could not focus idle agent"
prefix ui b
typing ui
wait_for ui '│ Agents +1 live *$' 8 || scene_failed ui "agent section did not open"
wait_for ui '│.* test +○ idle *$' 8 || scene_failed ui "focused idle agent missing"
wait_for ui '│┃ ┃ +Claude Code +[^ ]* *$' 5 || scene_failed ui "idle pane title missing"
wait_for ui '│┃( |>) apollo-demo +main *$' 5 || scene_failed ui "single agent workspace missing"
shoot ui focus-single
hcli pane send-keys "$P1" enter >/dev/null || die "could not start demo work"
hcli pane wait-output "$P1" --match '? for shortcuts' --timeout 10000 >/dev/null ||
    die "fake claude drew nothing"
wait_agent "$P1" working || die "demo agent did not report working"
hcli agent rename "$P1" builder >/dev/null || die "could not name builder"
review=$(hcli workspace create --label release-review --cwd "$DEMO_REAL" --no-focus) || die "could not create review workspace"
REVIEW_WS=$(printf '%s' "$review" | jget result.workspace.workspace_id) || die "missing review workspace"
review_pane=$(printf '%s' "$review" | jget result.root_pane.pane_id) || die "no review pane"
hcli pane wait-output "$review_pane" --match 'demo@apollo' --timeout 10000 >/dev/null || die "review shell not ready"
hcli pane run "$review_pane" review-demo >/dev/null || die "could not start review fixture"
wait_agent "$review_pane" idle || die "review fixture did not report idle"
hcli agent rename "$review_pane" reviewer >/dev/null || die "could not name reviewer"
hcli tab rename "$T2" changes >/dev/null || die "could not name changes tab"

hcli pane wait-output "$P2" --match 'demo@apollo' --timeout 10000 >/dev/null
hcli pane run "$P2" "echo 'Docs: https://github.com/ForYouzi/apollo-tui'" >/dev/null
sleep 0.3
hcli pane run "$P2" ls >/dev/null
sleep 0.3
hcli pane run "$P2" "git status" >/dev/null
hcli pane wait-output "$P2" --match 'no changes added' --timeout 10000 >/dev/null ||
    die "git status drew nothing"

# --- 1 hero, 2 prefix -----------------------------------------------------------
hcli tab focus "$T1" >/dev/null
sleep 1.5
wait_for ui 'builder #1' 10 || die "no focused agent name on tab 1"
wait_for ui '│ Agents +2 live *$' 5 || scene_failed ui "index count does not match"
wait_for ui '│.* builder +● working *$' 5 || scene_failed ui "working builder is not pinned"
wait_for ui '│.* reviewer +○ idle *$' 5 || scene_failed ui "idle reviewer missing"
wait_for ui '│ Terminals +2 *$' 5 || scene_failed ui "mixed roster is missing its two ordinary terminals"
shoot ui ledger-overview
hcli pane send-keys "$review_pane" enter >/dev/null || die "could not advance reviewer"
wait_agent "$review_pane" blocked || die "review fixture did not report blocked"
wait_for ui '│.* reviewer +! blocked *$' 5 || scene_failed ui "missing blocked reviewer"
shoot ui hero
"$PYTHON_BIN" -I - "$OUT/graphics/hero.json" <<'PYHERO' || die "hero shows no inline image from the agent pane"
import json, sys
state = json.load(open(sys.argv[1]))
if not any(p["cols"] == 17 and p["rows"] == 8 for p in state["placements"]):
    raise SystemExit(1)
PYHERO
# Both palette actions affect presentation only. The prior focused fixture remains the input target.
for scope in 'Focus workspace' 'All workspaces'; do
    prefix ui p
    tm send-keys -t "$SESSION:ui" -l "$scope"
    wait_for ui "$scope" 5 || scene_failed ui "scope action not displayed"
    tm send-keys -t "$SESSION:ui" Enter
    if [ "$scope" = 'Focus workspace' ]; then
        wait_for ui '│ Agents +All workspaces *$' 5 || scene_failed ui "workspace was not pinned"
        cap ui | grep -Eq '│.*reviewer +! blocked' && scene_failed ui "hidden reviewer still visible"
    else
        wait_for ui '│ Agents +2 live *$' 5 || scene_failed ui "all-workspaces scope not restored"
    fi
    typing ui
    wait_for ui '│┃ ┃  builder +● working *$' 5 || scene_failed ui "scope action redirected input"
done
# Check the first-create prompt against the isolated stock API, not just its pixels.
workspace_ids() {
    hcli workspace list | "$PYTHON_BIN" -I -c 'import json,sys;print(sorted(w["workspace_id"] for w in json.load(sys.stdin)["result"]["workspaces"]))'
}
before_names=$(workspace_ids) || die "cannot read fixture workspaces"
prefix ui N
wait_for ui 'esc cancel' 5 || scene_failed ui "create opened no name prompt"
tm send-keys -t "$SESSION:ui" C-c Enter
wait_for ui 'esc cancel' 5 && [ "$(workspace_ids)" = "$before_names" ] || die "blank name created a workspace"
tm send-keys -t "$SESSION:ui" Escape
wait_absent ui 'esc cancel' 5 || die "cancel did not close new workspace prompt"
wait_for ui '│┃ ┃  builder +● working *$' 5 && wait_highlighted ui '│┃ ┃  builder +● working *$' 5 && [ "$(workspace_ids)" = "$before_names" ] || die "cancel changed the original workspace"
prefix ui N
wait_for ui 'esc cancel' 5 || scene_failed ui "cannot enter a workspace name"
tm send-keys -t "$SESSION:ui" -l 'named-demo'
tm send-keys -t "$SESSION:ui" Enter
wait_for ui '│┃( |>) named-demo( +.*)?$' 8 || scene_failed ui "named workspace did not open"
NAMED_WS=$(hcli workspace list | "$PYTHON_BIN" -I -c 'import json,sys; w, = [w for w in json.load(sys.stdin)["result"]["workspaces"] if w["label"]=="named-demo" and w["focused"]]; print(w["workspace_id"])') || die "expected exactly one named focused workspace"
hcli workspace focus "$WS" >/dev/null || die "cannot refocus fixture workspace"
hcli workspace close "$NAMED_WS" >/dev/null || die "cannot close named fixture workspace"
wait_for ui '│┃ ┃  builder +● working *$' 5 && wait_highlighted ui '│┃ ┃  builder +● working *$' 5 && [ "$(workspace_ids)" = "$before_names" ] || die "fixture workspaces did not round-trip"
prefix ui M-Down
wait_for ui '│┃>┃ 󰏿 reviewer +! blocked *$' 5 || scene_failed ui "reviewer not previewed in index"
wait_for ui '│┃ ┃  builder +● working *$' 5 && wait_highlighted ui '│┃ ┃  builder +● working *$' 5 || scene_failed ui "preview moved input focus"
shoot ui focus-preview
typing ui
hcli workspace focus "$REVIEW_WS" >/dev/null || die "cannot focus blocked reviewer"
wait_for ui '│┃ ┃ 󰏿 reviewer +! blocked *$' 5 && wait_highlighted ui '│┃ ┃ 󰏿 reviewer +! blocked *$' 5 || scene_failed ui "blocked reviewer is not pinned"
shoot ui focus-blocked
hcli workspace focus "$WS" >/dev/null || die "could not return to builder"
wait_for ui '│┃ ┃  builder +● working *$' 5 && wait_highlighted ui '│┃ ┃  builder +● working *$' 5 || scene_failed ui "builder not focused"
# Only the real hostname pill turns into Control Mode, so this scene swaps it in
# for the fixed label. The hostname is on screen only between captures.
demo_label='type = "text", text = "apollo"'
sed "s/$demo_label/type = \"session\"/" "$AE_CONFIG" >"$T/prefix-config" && cat "$T/prefix-config" >"$AE_CONFIG" ||
    die "could not show the hostname pill"
prefix ui r
typing ui
sleep 5 # The reload notice clears.
prefix ui
wait_for ui 'Control Mode.*builder #1' 3 || scene_failed ui "the prefix drew no Control Mode label on the tab bar"
shoot ui prefix
typing ui
sed "s/type = \"session\"/$demo_label/" "$AE_CONFIG" >"$T/prefix-config" && cat "$T/prefix-config" >"$AE_CONFIG" ||
    die "could not restore the demo label"
prefix ui r
typing ui
wait_for ui ' apollo .*builder #1' 5 || scene_failed ui "the demo label did not return"
sleep 5

# --- 3 links ----------------------------------------------------------------------
hcli tab focus "$T2" >/dev/null
sleep 2
shoot ui links
links=$(grep -o $'\e]8;[^;\e]*;[^\e]' "$OUT/links.ansi" | wc -l | tr -d ' ')
note "links capture holds $links OSC 8 link(s)"
[ "$links" -gt 0 ] || die "links capture holds no OSC 8 link"

hcli tab focus "$T1" >/dev/null || die "could not focus builder before browsing"
wait_for ui '│┃ ┃  builder +● working *$' 5 && wait_highlighted ui '│┃ ┃  builder +● working *$' 5 || scene_failed ui "builder is not the input pane"
prefix ui w
wait_for ui '│┃> apollo-demo( +.*)?$' 5 || scene_failed ui "workspace selection is not visible"
tm send-keys -t "$SESSION:ui" Down
wait_for ui '│┃>┃  builder +● working *$' 5 || scene_failed ui "builder is not selected"
shoot ui workspace-tree
select_tree_row ui '│┃>(|) release-review( +.*)?$' || scene_failed ui "review workspace not selected"
tm send-keys -t "$SESSION:ui" Left
wait_for ui '│┃( |>) release-review +1·blocked *$' 5 || scene_failed ui "folded review lost its urgency"
prefix ui
wait_for ui '│ Agents +2 live *$' 5 || scene_failed ui "folded index lost a live agent"
wait_for ui '│┃( |>) release-review +1·blocked *$' 5 || scene_failed ui "folded index lost hidden urgency"
shoot ui ledger-folded
prefix ui w
wait_for ui '│┃> apollo-demo( +.*)?$' 5 || scene_failed ui "workspace picker did not return"
select_tree_row ui '│┃>(|) release-review( +.*)?$' || scene_failed ui "folded workspace not selected"
tm send-keys -t "$SESSION:ui" Right
wait_for ui '│┃[ >]┃ 󰏿 reviewer +! blocked *$' 5 || scene_failed ui "unfold did not restore the reviewer"
prefix ui
wait_for ui '│ Agents +2 live *$' 5 || scene_failed ui "tree selection did not close"

prefix ui p
wait_for ui 'Command palette' 5 || scene_failed ui "command palette did not open"
tm send-keys -t "$SESSION:ui" -l rename
wait_for ui '[Rr]ename workspace' 5 || scene_failed ui "workspace rename action not visible"
wait_for ui '[Rr]ename tab' 5 || scene_failed ui "tab rename action not visible"
shoot ui command-palette
tm send-keys -t "$SESSION:ui" Escape
sleep 0.3
tm send-keys -t "$SESSION:ui" Escape
sleep 0.3

prefix ui '?'
wait_for ui 'then press any key' 5 || scene_failed ui "keybinding help did not open"
wait_for ui 'press / to filter' 5 || scene_failed ui "keybinding search hint not visible"
shoot ui shortcut-help
tm send-keys -t "$SESSION:ui" Escape
sleep 0.3

prefix ui g
wait_for ui ' Go to ' 5 || scene_failed ui "navigator did not open"
tm send-keys -t "$SESSION:ui" -l '/changes'
wait_for ui " / changes / $P2([[:space:]]|│|$)" 5 || scene_failed ui "changes pane detail not visible"
shoot ui navigator
tm send-keys -t "$SESSION:ui" Enter
wait_for ui 'no changes added' 5 || scene_failed ui "navigator did not return to the changes tab"
typing ui

# --- 4 split, 5 zoom ---------------------------------------------------------------
hcli tab focus "$T3" >/dev/null
sleep 1
prefix ui '|'
typing ui
hcli pane run "$P3" "git log --oneline; git diff --stat" >/dev/null
sleep 0.5
tm send-keys -t "$SESSION:ui" 'cat src/lib.rs' Enter
sleep 1.5
shoot ui split
prefix ui ';'
prefix ui z
typing ui
wait_for ui ' ZOOM' 5 || scene_failed ui "zoom drew no ZOOM"
sleep 0.5
shoot ui zoom

# --- 6 remote ---------------------------------------------------------------------
window remote "$APOLLO" --remote demo-host
wait_for remote ' #1 ' 40 || scene_failed remote "apollo --remote drew no tab row"
wait_for remote 'demo@demo-host' 20 || scene_failed remote "remote pane shows no prompt"
tm send-keys -t "$SESSION:remote" "cd web-api && ls && echo 'Remote panes link URLs: https://github.com/ForYouzi/apollo-tui'" Enter
sleep 2.5
shoot remote remote

hcli workspace rename "$WS" "Command line tooling / release validation workspace" >/dev/null || die "could not set long workspace name"
hcli agent rename "$P1" integration-builder-release-abc >/dev/null || die "could not set long agent name"
hcli tab focus "$T1" >/dev/null || die "could not focus long agent"
wait_for ui '│┃ ┃  integration-.*… +● working *$' 5 && wait_highlighted ui '│┃ ┃  integration-.*… +● working *$' 5 || scene_failed ui "long label did not preserve state"
shoot ui ledger-long-names
hcli workspace rename "$WS" apollo-demo >/dev/null || die "could not restore workspace label"
hcli agent rename "$P1" builder >/dev/null || die "could not restore builder name"

for appdir in apollo apollo-dev; do
    catalog="$AE_STATE_HOME/$appdir/client/endpoints.json"
    guard_path "$catalog"
    [ ! -e "$catalog" ] || die "unexpected fixture catalog"
    printf '%s\n' '{"version":1,"ssh":[{"id":"0123456789abcdef0123456789abcdef","label":"Build host","target":"offline-host","session":"default","enabled":true}]}' >"$catalog"
done
wait_for ui 'Build host.*reconnecting' 16 || scene_failed ui "fixture did not enter reconnecting state"
wait_for ui 'no live agent data' 5 || scene_failed ui "missing unavailable data indicator"
shoot ui ledger-reconnecting

# --- render, gate, write PNGs -------------------------------------------------------
for name in hero prefix links workspace-tree command-palette shortcut-help navigator split zoom remote ledger-overview ledger-folded ledger-long-names ledger-reconnecting focus-single focus-preview focus-blocked; do
    flags=()
    [ "$name" = links ] && flags+=(--underline-links)
    [ -f "$OUT/graphics/$name.json" ] && flags+=("--graphics=$OUT/graphics/$name.json")
    "$PYTHON_BIN" -I "$RENDER" "$OUT/$name.ansi" "$OUT/$name.svg" ${flags[@]+"${flags[@]}"} || die "render $name failed"
done
"$PYTHON_BIN" -I "$RENDER" "$OUT/links.ansi" "$OUT/links-plain.svg" "--graphics=$OUT/graphics/links.json" ||
    die "render links-plain failed"
privacy_check "$OUT" || exit 1
"$PYTHON_BIN" -I - "$OUT" "$RENDER" <<'PYCOLORS' || die "focus gallery failed ANSI style verification"
import colorsys, pathlib, re, runpy, sys
renderer = runpy.run_path(sys.argv[2])
parse, width = renderer["parse_line"], renderer["char_width"]
item = re.compile(r"^│(?P<outer>[┃│▏ ])(?P<select>[ >▎·])(?P<inner>[┃│▏ ])(?P<gap>[ ▎·┃│▏])(?P<icon>|󰏿|>_) (?P<name>.+?) +[○●!▶·] (?P<status>idle|working|blocked|running|unknown|done)$")
header = re.compile(r"^│┃[ >][] (?P<name>\S+)")

def same_ink(a, b):
    if not a.fg or not b.fg:
        return False
    if a.bg == b.bg or a.fg == b.fg:
        return a.fg == b.fg
    rgb = [tuple(int(c.fg[i:i + 2], 16) / 255 for i in (1, 3, 5)) for c in (a, b)]
    # Contrast adjustment preserves hue; allow three degrees for channel rounding.
    # Gray has no hue, so it may only match another gray across backdrops.
    gray = [max(c) == min(c) for c in rgb]
    if any(gray):
        return all(gray)
    hues = [colorsys.rgb_to_hsv(*c)[0] for c in rgb]
    delta = abs(hues[0] - hues[1])
    return min(delta, 1 - delta) <= 3 / 360

# The SVG parser intentionally ignores SGR underline; inspect only this modifier
# here, using its cells/widths and skipping colour operands (which can be 4/21).
def sidebar_underlined(line):
    column, underlined = 0, False
    for part in re.split(r"(\x1b\[[0-9;:]*m)", line):
        if part.startswith("\x1b[") and part.endswith("m"):
            params = part[2:-1].split(";")
            i = 0
            while i < len(params):
                sub = params[i].split(":")
                code = int(sub[0] or 0)
                if code in (38, 48, 58) and len(sub) == 1 and i + 1 < len(params):
                    i += 4 if params[i + 1] == "2" else 2
                elif code in (0, 24):
                    underlined = False
                elif code in (4, 21):
                    underlined = sub != ["4", "0"]
                i += 1
        else:
            cells = parse(part)
            if underlined and any(120 <= column + c.col < 160 for c in cells):
                return True
            if cells:
                column += cells[-1].col + width(cells[-1].char)
    return False
for scene, marker, name, word in [("focus-single", " ", "test", "idle"), ("ledger-overview", " ", "builder", "working"), ("focus-preview", ">", "reviewer", "blocked"), ("focus-blocked", " ", "reviewer", "blocked"), ("ledger-long-names", " ", "integration-", "working"), ("workspace-tree", ">", "builder", "working")]:
    lines = pathlib.Path(sys.argv[1], scene + ".ansi").read_text(encoding="utf-8").splitlines()
    rows = [[c for c in parse(line) if 120 <= c.col < 160] for line in lines]
    texts = ["".join(c.char for c in cells).rstrip() for cells in rows]
    for y, text in enumerate(texts):
        if re.match(r"^│ Terminals(?: +\d+)?$", text):
            if y < 2 or texts[y - 1] != "│" or texts[y - 2] == "│":
                raise SystemExit(scene + ": Terminals separator must be exactly one plain blank row")
            heading_bg = next((c.bg for c in rows[y] if c.char == "T"), None)
            if any(c.bg != heading_bg for c in rows[y - 1] if c.col > 120):
                raise SystemExit(scene + ": separator background must match sidebar")
            if y + 1 < len(texts) and texts[y + 1] == "│":
                raise SystemExit(scene + ": unexpected blank below Terminals")
    found = terminal_found = False
    item_inks = {}
    active = 0
    for y, (cells, text) in enumerate(zip(rows, texts)):
        match = item.match(text)
        if not match:
            continue
        expected = (match["name"].startswith(name) and match["status"] == word
                    and match["select"] == marker)
        if match["outer"] != "┃" or match["inner"] != "┃" or match["gap"] != " " or match["select"] not in (" ", ">"):
            raise SystemExit(scene + ": item row must use workspace and item scope edges without active glyph")
        identity, state = cells[match.start("name")], cells[match.start("status")]
        # A workspace may share a status color; the active name then shares it too.
        if not (identity.fg and state.fg and (identity.fg != state.fg or identity.fg == cells[1].fg)
                and all(c.bold and c.fg == identity.fg for c in cells[slice(*match.span("name"))])
                and all(c.bold and c.fg == state.fg for c in cells[match.start("status") - 2:len(text)] if c.char.strip())
                and (not expected or identity.bg)):
            raise SystemExit(scene + ": focus name or status styling missing")
        if expected and match["icon"] != ("󰏿" if name == "reviewer" else ""):
            raise SystemExit(scene + ": missing CLI icon or incorrect spacing")
        above = next((h for h in range(y - 1, -1, -1) if header.match(texts[h])), None)
        if above is None:
            raise SystemExit(scene + ": workspace header missing above item")
        if scene != "ledger-long-names" and not texts[above].endswith(" main"):
            raise SystemExit(scene + ": workspace header lost branch metadata")
        start = header.match(texts[above]).start("name")
        label = texts[above][start:].removesuffix(" main").rstrip()
        workspace = rows[above][start]
        if not (all(c.bold and not c.dim and not c.italic and c.fg == workspace.fg
                                       for c in rows[above][start:start + len(label)])):
            raise SystemExit(scene + ": workspace header must be bold in one color")
        expected_workspace = "release-review" if name == "reviewer" else "apollo-demo"
        if scene == "ledger-long-names":
            expected_workspace = "Command line tooling"
        if expected and not label.startswith(expected_workspace):
            raise SystemExit(scene + ": workspace header identity does not match item")
        if not same_ink(rows[above][1], cells[1]):
            raise SystemExit(scene + ": workspace edge must match its header")
        if not cells[3].fg or cells[3].fg in (cells[1].fg, state.fg):
            raise SystemExit(scene + ": item edge must differ from workspace and status")
        if y + 1 >= len(rows) or not texts[y + 1].startswith("│┃ ┃ "):
            raise SystemExit(scene + ": task row must use workspace and item scope edges")
        task = [c for c in rows[y + 1] if c.col > cells[3].col and c.char.strip()]
        if not task or task[0].col != identity.col:
            raise SystemExit(scene + ": task does not align with name")
        if not all(c.dim and c.italic for c in task):
            raise SystemExit(scene + ": task and age must be dim italic")
        if not task[0].fg or task[0].fg == cells[1].fg:
            raise SystemExit(scene + ": workspace color is missing")
        if workspace.fg != rows[above][1].fg and not same_ink(workspace, task[0]):
            raise SystemExit(scene + ": workspace name must be plain or match its edge")
        # Only the active names carry the workspace color; the others are plain text.
        if identity.fg == cells[1].fg:
            active += 1
            if workspace.fg != rows[above][1].fg:
                raise SystemExit(scene + ": the active item's workspace must be colored")
        elif identity.fg != task[0].fg:
            raise SystemExit(scene + ": an inactive name must use the text color")
        if any(not same_ink(cells[edge], rows[y + 1][edge]) for edge in (1, 3)):
            raise SystemExit(scene + ": task edge inks do not match workspace/item")
        if y + 2 < len(rows):
            if texts[y + 2] == "│┃":
                raise SystemExit(scene + ": unexpected sibling gap")
            if texts[y + 2] == "│" and y + 3 < len(rows) and item.match(texts[y + 3]):
                raise SystemExit(scene + ": unexpected sibling gap")
            if re.match(r"^│┃ +", texts[y + 2]) and not (header.match(texts[y + 2]) or item.match(texts[y + 2])):
                raise SystemExit(scene + ": grouped notes must have only two lines")
        if any(sidebar_underlined(lines[row]) for row in (above, y, y + 1)):
            raise SystemExit(scene + ": sidebar hover must not underline text")
        # Agents and Terminals can repeat a workspace header. Compare the same
        # identity hue even when focus or selection adjusts it for another backdrop.
        inks = item_inks.setdefault(label, [])
        if any(same_ink(cells[3], previous) for previous in inks):
            raise SystemExit(scene + ": items in a workspace must have distinct item inks")
        inks.append(cells[3])
        terminal_found |= match["icon"] == ">_"
        if expected:
            print(f"{scene}: {name} {identity.fg}, {word} {state.fg}, background {state.bg}")
            found = True
    if active > 1:
        raise SystemExit(scene + ": only one item can be active")
    if not found:
        raise SystemExit(scene + ": expected styled row missing at 40 columns")
    if scene == "workspace-tree" and not terminal_found:
        raise SystemExit(scene + ": grouped terminal missing")
PYCOLORS
apollo_sentinel_check >/dev/null || die "screenshot session modified the outer sentinel"
mkdir -p "$SHOTS_DIR"
for svg in "$OUT"/*.svg; do
    name=$(basename "$svg" .svg)
    FONTCONFIG_FILE="$T/render-fonts.conf" "$RSVG" -w 1600 "$svg" -o "$OUT/$name.png" || die "rsvg-convert $name failed"
    cp "$OUT/$name.png" "$SHOTS_DIR/$name.png"
    echo "wrote assets/screenshots/$name.png"
done
