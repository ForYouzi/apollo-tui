#!/bin/bash
# Real screenshots of Apollo on apollo-core, here and over SSH.
#
#   scripts/apollo-screenshots.sh <apollo> [folder-of-apollo-core]
#   scripts/apollo-screenshots.sh --privacy-check <dir>
#
# The default folder is $APOLLO_TEST_CORE, then PATH.
#
# Everything runs under one fresh root $T (see apollo-env.sh): a local
# core, an isolated tmux server at $T/tmux.sock with one 160x40 pane per
# client, a demo git project in the isolated HOME ($T/home/apollo-demo), a
# fake `claude` on PATH, a fake `ssh` and a fake remote HOME ($T/rhome) with a
# core of its own. The
# user and host on every screen are `demo` and `apollo`/`demo-host`.
#
# Scenes, each a `capture-pane -p -e` to $T/out/<name>.ansi: hero, prefix,
# workspace-tree, command-palette, shortcut-help, navigator, links, split, zoom,
# start-agent, agent-children, agent-card, agent-question, background-agents,
# remote, several-machines, and the ledger-* and focus-* views of the sidebar. Each is rendered to SVG by apollo-ansi-to-svg.py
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
    echo "usage: $(basename "$0") <apollo> [folder-of-apollo-core] | --privacy-check <dir>" >&2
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
[ -x "$APOLLO" ] || die "not executable: $APOLLO"
find_core "${2:-}" || die "no apollo-core in ${2:-${TEST_CORE_DIR:-PATH}}"
[ -n "$PYTHON_BIN" ] || die "python3 not found"
APOLLO=$("$PYTHON_BIN" -I -c 'from pathlib import Path; import sys; print(Path(sys.argv[1]).resolve(strict=True))' "$APOLLO") || die "cannot resolve apollo"
version=$("$APOLLO" --version) && [[ "$version" == apollo\ * ]] || die "not Apollo: $APOLLO"
printf 'capturing %s on %s\n' "$version" "$("$CORE" --version)"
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
FC_LIST=$(command -v fc-list) || die "fontconfig is required for the capture fonts"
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
# St.Helens has no filled or empty circle and no arrow of a child agent.
sign_face='Menlo'
[ "$("$FC_MATCH" -f '%{family}' "$sign_face:charset=25cf 25cb 21b3")" = "$sign_face" ] || die "install $sign_face for the signs $text_face lacks"
sign_font=$("$FC_MATCH" -f '%{file}' "$sign_face:charset=25cf 25cb 21b3") || die "cannot resolve sign font"
# The mark before what a tool of Claude Code answered is in neither of them.
mark_face='Apple Symbols'
[ "$("$FC_MATCH" -f '%{family}' "$mark_face:charset=23bf")" = "$mark_face" ] || die "install $mark_face for the mark of an answer"
mark_font=$("$FC_MATCH" -f '%{file}' "$mark_face:charset=23bf") || die "cannot resolve mark font"

# --- isolated world under $T --------------------------------------------------
apollo_env_init
# Stage the faces for Fontconfig, the only ones the rasterizer gets. Never expose
# source font paths in distributable SVGs or write a user font cache.
guard_dir "$T/render-fonts"
guard_dir "$T/render-font-cache"
cp "$icon_font" "$T/render-fonts/icons.ttf" || die "cannot stage capture icons"
cp "$text_font" "$T/render-fonts/text.ttf" || die "cannot stage capture text face"
cp "$bold_font" "$T/render-fonts/bold.ttf" || die "cannot stage capture bold face"
cp "$italic_font" "$T/render-fonts/italic.ttf" || die "cannot stage capture italic face"
cp "$bold_italic_font" "$T/render-fonts/bold-italic.ttf" || die "cannot stage capture bold italic face"
cp "$sign_font" "$T/render-fonts/signs.ttc" || die "cannot stage capture signs"
cp "$mark_font" "$T/render-fonts/marks.ttf" || die "cannot stage capture marks"
cat >"$T/render-fonts.conf" <<FONTS
<?xml version="1.0"?><fontconfig><dir>$T/render-fonts</dir><cachedir>$T/render-font-cache</cachedir>
<alias><family>monospace</family><prefer><family>$sign_face</family><family>$mark_face</family></prefer></alias></fontconfig>
FONTS
# HOME resolved (/private/tmp on macOS) so the prompt's \w shortens to ~.
HOME_REAL=$TC/home
DEMO=$AE_HOME/apollo-demo
DEMO_REAL=$HOME_REAL/apollo-demo
SHOP=$AE_HOME/storefront
SHOP_REAL=$HOME_REAL/storefront
RHOME=$T/rhome
RHOME_REAL=$TC/rhome
OUT=$T/out
for d in "$DEMO/src" "$SHOP" "$T/fakebin" "$T/rbin" "$T/work" "$OUT" \
    "$RHOME/.config/apollo" "$RHOME/.local/state" "$RHOME/.local/share" \
    "$RHOME/.cache" "$RHOME/run" "$RHOME/tmp" "$RHOME/web-api/src"; do
    guard_dir "$d"
done
chmod 700 "$RHOME/run"
for f in "$AE_CONFIG" "$AE_HOME/.shrc" "$AE_HOME/.gitconfig" "$RHOME/.shrc" "$RHOME/.profile" \
    "$RHOME/.config/apollo/config.toml" "$T/bin/isolated" "$T/bin/claude" "$T/bin/review-demo" \
    "$T/bin/codex" "$T/bin/pi" "$T/bin/docs-demo" "$T/bin/notes-demo" "$T/bin/bench-demo" "$T/bin/orders-demo" \
    "$T/ask" "$T/kept" "$AE_HOME/.profile" \
    "$T/fakebin/ssh" "$T/bin/apollo" "$T/bin/apollo-core" "$T/rbin/apollo-core" "$T/offline"; do
    guard_path "$f"
done
export PATH="$T/fakebin:$T/bin:/usr/bin:/bin:/usr/sbin:/sbin"
ln -s "$APOLLO" "$T/bin/apollo"
ln -s "$CORE" "$T/bin/apollo-core"
# Nothing of Apollo is there.
ln -s "$CORE" "$T/rbin/apollo-core"

{
    # This demo runs both endpoints on the capture machine. Never publish its real hostname.
    # Keep the documented narrow-layout gallery at 40 columns, independent of defaults.
    awk '$0 == "[apollo.ui.tab_icons]" { icons = 1; next } /^\[/ { icons = 0 } !icons { print }' "$FIXTURE" |
    sed -e 's/type = "session"/type = "text", text = "apollo"/' -e '/^[[]ui[]]$/a\
sidebar_width = 40
'
    # Safe glyph-only copy of current appearance; never read the live config here.
    cat "$HERE/fixtures/apollo-capture-icons.toml"
} >"$AE_CONFIG"
echo "onboarding = false" >"$RHOME/.config/apollo/config.toml"
# A login shell of macOS puts the programs of this computer in front. Take them out again, or the
# list of agents to start would show them.
printf 'PATH=%q\n' "$PATH" >"$AE_HOME/.profile"
# sh reads $ENV in interactive shells; fixed, fake user and host names.
# shellcheck disable=SC2016 # \w and \$ are prompt escapes, not expansions
printf '%s\n' "PS1='demo@apollo:\\w\\$ '" >"$AE_HOME/.shrc"
# shellcheck disable=SC2016
printf '%s\n' "PS1='demo@demo-host:\\w\\$ '" >"$RHOME/.shrc"
# A core that Apollo starts there gives its programs the variables of a login.
printf 'export ENV=%q\n' "$RHOME_REAL/.shrc" >"$RHOME/.profile"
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
# demo_git FOLDER ARGS...
demo_git() {
    (cd "$1" && shift && /usr/bin/env -i HOME="$HOME_REAL" PATH=/usr/bin:/bin \
        GIT_CONFIG_NOSYSTEM=1 LANG=C \
        GIT_AUTHOR_DATE=2026-11-30T10:00:00Z GIT_COMMITTER_DATE=2026-11-30T10:00:00Z \
        git "$@")
}
printf '# storefront\n\nThe shop that the demo agents work on.\n' >"$SHOP/README.md"
for repo in "$DEMO" "$SHOP"; do
    { demo_git "$repo" init -q . && demo_git "$repo" add -A && demo_git "$repo" commit -q -m "Greet by name"; } ||
        die "could not make the demo repo"
done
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
printf '\033]0;Fix the login\007\033]7501;state=idle:app=pi\007Waiting for a task.\n'
IFS= read -r _ || exit 1
printf '\033]7501;state=blocked:app=pi\007The fix is ready. Waiting for approval.\n'
exec sleep 600
EOF
ln -s review-demo "$T/bin/pi"
# The agents that builder starts. Each changes its state once, or the window could not say how old
# that is: the first one asks something as soon as $T/ask is there, and the one that is kept as a
# tab works as soon as $T/kept is there.
printf '#!/bin/sh\nask=%q\n' "$T/ask" >"$T/bin/codex"
cat >>"$T/bin/codex" <<'EOF'
g='\033[38;2;184;187;38m' c='\033[38;2;131;165;152m' d='\033[38;2;146;131;116m'
e='\033[38;2;251;73;52m' b='\033[1m' r='\033[0m'
stty -echo
printf '\033]0;Run the tests\007\033]7501;state=idle:app=codex\007'
sleep 2
printf '\033]7501;state=working:app=codex\007'
printf "$d"'╭──────────────────────────────────────────╮'"$r"'\n'
printf "$d"'│'"$r"' >_ '"$b"'OpenAI Codex'"$r"'                          '"$d"'│'"$r"'\n'
printf "$d"'│                                          │'"$r"'\n'
printf "$d"'│'"$r"' directory: ~/apollo-demo                 '"$d"'│'"$r"'\n'
printf "$d"'╰──────────────────────────────────────────╯'"$r"'\n\n'
printf "$c"'› '"$r"'Run the tests and fix what fails.\n\n'
printf '• '"$b"'Ran'"$r"' cargo test\n'
printf "$d"'  └ '"$r"'running 2 tests\n'
printf '    test tests::greets_by_name ... '"$g"'ok'"$r"'\n'
printf '    test flags::names_verbose ... '"$e"'FAILED'"$r"'\n\n'
printf '• '"$b"'Edited'"$r"' src/flags.rs ('"$g"'+2'"$r"' '"$e"'-1'"$r"')\n\n'
if [ -n "$ask" ]; then
    printf "$b"'›'"$r$d"' Ask Codex to do anything'"$r"'\n\n'"$d"'  ? for shortcuts'"$r"'\033[2A\r\033[2C'
    while [ ! -e "$ask" ]; do sleep 0.2; done
    printf '\r\033[J'
    printf '\033]7501;state=blocked:app=codex\007'
    printf "$b"'  Would you like to run the following command?'"$r"'\n\n'
    printf '  $ cargo test --workspace\n\n'
    printf "$c"'› 1. Yes, proceed'"$r"'\n'
    printf '  2. No, and tell Codex what to do differently\n\n'
    printf "$d"'  Press enter to confirm or esc to cancel'"$r"'\n'
fi
while :; do sleep 60; done
EOF
cat >"$T/bin/docs-demo" <<'EOF'
#!/bin/sh
stty -echo
printf '\033]0;Describe --verbose\007\033]7501;state=working:app=claude-code\007'
sleep 2
printf ' ● Described --verbose in README.md.\n\033]7501;state=idle:app=claude-code\007'
while :; do sleep 60; done
EOF
printf '#!/bin/sh\nkept=%q\n' "$T/kept" >"$T/bin/notes-demo"
cat >>"$T/bin/notes-demo" <<'EOF'
stty -echo
printf '\033]0;Draft the release notes\007\033]7501;state=idle:app=claude-code\007'
while [ ! -e "$kept" ]; do sleep 0.2; done
printf '\033]7501;state=working:app=claude-code\007'
printf ' ● Reading the commits since the last release.\n'
while :; do sleep 60; done
EOF
cat >"$T/bin/bench-demo" <<'EOF'
#!/bin/sh
stty -echo
printf '\033]0;Measure the start time\007\033]7501;state=working:app=codex\007'
printf '• Ran cargo build --release\n'
while :; do sleep 60; done
EOF
# This one runs on the other machine.
cat >"$T/bin/orders-demo" <<'EOF'
#!/bin/sh
stty -echo
printf '\033]0;Orders API\007\033]7501;state=working:app=claude-code\007\033[H\033[2J'
printf ' ● Added GET /orders to src/main.rs.\n\n'
printf ' ● The migration drops a column. May I run it?\n\n   1. Yes\n   2. No, show it to me first\n'
sleep 2
printf '\033]7501;state=blocked:app=claude-code\007'
while :; do sleep 60; done
EOF
chmod 755 "$T/bin/claude" "$T/bin/review-demo" "$T/bin/codex" "$T/bin/docs-demo" "$T/bin/notes-demo" "$T/bin/bench-demo" "$T/bin/orders-demo"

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
# It answers until the file is there.
if [ "\$host" = offline-host ]; then
    [ ! -e '$T/offline' ] || { echo 'ssh: connection refused' >&2; exit 255; }
    host=demo-host
fi
[ "\$host" = demo-host ] || { echo "fake ssh: unknown host \$host" >&2; exit 255; }
[ -z "\$query" ] || exit 0
[ \$# -gt 0 ] || { echo "fake ssh: no remote command" >&2; exit 255; }
cd '$RHOME_REAL' || exit 255
/usr/bin/env -i HOME='$RHOME_REAL' USER=demo LOGNAME=demo \\
    PATH='$T/rbin':/usr/bin:/bin:/usr/sbin:/sbin \\
    XDG_CONFIG_HOME='$RHOME/.config' XDG_STATE_HOME='$RHOME/.local/state' \\
    XDG_DATA_HOME='$RHOME/.local/share' XDG_CACHE_HOME='$RHOME/.cache' \\
    XDG_RUNTIME_DIR='$RHOME/run' TMPDIR='$RHOME/tmp' SHELL=/bin/sh \\
    SSH_CONNECTION='$FAKE_SSH_CONNECTION' APOLLO_TEST_DESKTOP='$T/rbin' \\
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

# Stops both cores and their programs; the EXIT trap then signals only the
# pids recorded at spawn time.
# shellcheck disable=SC2329 # run by apollo_env_cleanup via APOLLO_ENV_STOP_HOOK
stop_servers() {
    # A window with --remote has a line of its own, and starts the other core again too.
    tm kill-server >/dev/null 2>&1
    # The core here first: it dials the other one again when that is gone, and so starts it.
    apollo_env_run "$CORE" server stop >/dev/null 2>&1
    remote_env_run "$CORE" server stop >/dev/null 2>&1
    remote_env_run env APC_SESSION=lab "$CORE" server stop >/dev/null 2>&1
}
APOLLO_ENV_STOP_HOOK=stop_servers

# --- helpers --------------------------------------------------------------------
SESSION=shots
hcli() { "$T/bin/isolated" "$APOLLO" "$@"; }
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

# --- core, apollo window ------------------------------------------------------------
core_pid=$("$T/bin/isolated" "$CORE" --json server start </dev/null | jget pid) || die "core did not come up"
apollo_record_pid "$core_pid"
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
wait_for ui '│  Agents .* Local .* 1 *$' 8 || scene_failed ui "agent section did not open"
wait_agent_row ui "$HERE_EDGE" test Idle 8 || scene_failed ui "focused idle agent missing"
wait_for ui ' 1 test ' 5 || scene_failed ui "the tab does not have the name of its agent"
wait_for ui '│( |>) apollo-demo  +main *$' 5 || scene_failed ui "single agent workspace missing"
shoot ui focus-single
hcli pane send-keys "$P1" enter >/dev/null || die "could not start demo work"
hcli pane wait-output "$P1" --match '? for shortcuts' --timeout 10000 >/dev/null ||
    die "fake claude drew nothing"
wait_agent "$P1" working || die "demo agent did not report working"
hcli agent rename "$P1" builder >/dev/null || die "could not name builder"
review=$(hcli workspace create --cwd "$SHOP_REAL" --no-focus) || die "could not create review workspace"
REVIEW_WS=$(printf '%s' "$review" | jget result.workspace.workspace_id) || die "missing review workspace"
review_pane=$(printf '%s' "$review" | jget result.root_pane.pane_id) || die "no review pane"
hcli pane wait-output "$review_pane" --match 'demo@apollo' --timeout 10000 >/dev/null || die "review shell not ready"
hcli pane run "$review_pane" review-demo >/dev/null || die "could not start review fixture"
wait_agent "$review_pane" idle || die "review fixture did not report idle"
# Nobody names the other two: one has the title of its session, a new one the name of its pane.
created=$(hcli tab create --workspace "$REVIEW_WS" --cwd "$SHOP_REAL" --no-focus) || die "no tab for a new agent"
new_pane=$(printf '%s' "$created" | jget result.root_pane.pane_id)
hcli pane wait-output "$new_pane" --match 'demo@apollo' --timeout 10000 >/dev/null || die "shell of the new agent not ready"
hcli pane run "$new_pane" claude >/dev/null || die "could not start a new agent"
wait_agent "$new_pane" idle || die "new agent did not report idle"
# One that builder started.
starter=$(hcli pane get "$P1" | jget result.pane.terminal_id) || die "builder has no terminal"
# starts NAME PROGRAM: another agent, as builder would start it. Prints its terminal.
starts() {
    "$T/bin/isolated" "$CORE" --json run --bg --no-notify --parent "$starter" --name "$1" \
        --cwd "$DEMO_REAL" "$2" </dev/null | jget address
}
tests=$(starts tests "$T/bin/codex") || die "could not start tests"
wait_agent_row ui "$OTHER_EDGE ↳" tests Working 10 || scene_failed ui "tests is not below builder"
hcli tab rename "$T2" changes >/dev/null || die "could not name changes tab"

hcli pane wait-output "$P2" --match 'demo@apollo' --timeout 10000 >/dev/null
# Apollo sees only commands that run for a moment: one that is over, and one that goes on.
hcli pane run "$P2" "less README.md" >/dev/null
wait_for ui 'Running: less' 15 || scene_failed ui "the first terminal does not say what runs in it"
hcli pane send-keys "$P2" q >/dev/null || die "could not end less"
wait_for ui 'Last: less' 15 || scene_failed ui "the first terminal does not say what ran in it"
hcli pane run "$P2" clear >/dev/null
hcli pane run "$P3" "tail -f notes.txt" >/dev/null
wait_for ui 'Running: tail' 15 || scene_failed ui "the second terminal does not say what runs in it"
hcli pane run "$P2" "echo 'Docs: https://github.com/apollo-dev-tools/apollo-tui'" >/dev/null
sleep 0.3
hcli pane run "$P2" ls >/dev/null
sleep 0.3
hcli pane run "$P2" "git status" >/dev/null
hcli pane wait-output "$P2" --match 'no changes added' --timeout 10000 >/dev/null ||
    die "git status drew nothing"

# --- 1 hero, 2 prefix -----------------------------------------------------------
hcli tab focus "$T1" >/dev/null
sleep 1.5
wait_for ui ' 1 builder ' 10 || die "no focused agent name on tab 1"
wait_for ui '│  Agents .* Local .* 4 *$' 5 || scene_failed ui "index count does not match"
wait_agent_row ui "$HERE_EDGE" builder Working 5 || scene_failed ui "working builder is not pinned"
wait_agent_row ui "$OTHER_EDGE" 'Fix the login' Idle 5 || scene_failed ui "agent with a title missing"
wait_agent_row ui "$OTHER_EDGE" 'storefront #2' Idle 5 || scene_failed ui "a new agent has no name of its pane"
wait_for ui '│  Terminals .* Local .* 2 *$' 5 || scene_failed ui "mixed roster is missing its two ordinary terminals"
shoot ui ledger-overview
hcli pane send-keys "$review_pane" enter >/dev/null || die "could not advance reviewer"
wait_agent "$review_pane" blocked || die "review fixture did not report blocked"
wait_agent_row ui "$OTHER_EDGE" 'Fix the login' 'Needs you' 5 || scene_failed ui "missing blocked reviewer"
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
        wait_for ui '│  Agents .*All workspaces *$' 5 || scene_failed ui "workspace was not pinned"
        cap ui | grep -q 'Fix the login' && scene_failed ui "hidden reviewer still visible"
    else
        wait_for ui '│  Agents .* Local .* 4 *$' 5 || scene_failed ui "all-workspaces scope not restored"
    fi
    typing ui
    wait_agent_row ui "$HERE_EDGE" builder Working 5 || scene_failed ui "scope action redirected input"
done
# Check the first-create prompt against the API, not just its pixels.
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
wait_agent_row ui "$HERE_EDGE" builder Working 5 && [ "$(workspace_ids)" = "$before_names" ] || die "cancel changed the original workspace"
prefix ui N
wait_for ui 'esc cancel' 5 || scene_failed ui "cannot enter a workspace name"
tm send-keys -t "$SESSION:ui" -l 'named-demo'
tm send-keys -t "$SESSION:ui" Enter
wait_for ui '│( |>) named-demo ( +.*)?$' 8 || scene_failed ui "named workspace did not open"
NAMED_WS=$(hcli workspace list | "$PYTHON_BIN" -I -c 'import json,sys; w, = [w for w in json.load(sys.stdin)["result"]["workspaces"] if w["label"]=="named-demo" and w["focused"]]; print(w["workspace_id"])') || die "expected exactly one named focused workspace"
hcli workspace focus "$WS" >/dev/null || die "cannot refocus fixture workspace"
hcli workspace close "$NAMED_WS" >/dev/null || die "cannot close named fixture workspace"
wait_agent_row ui "$HERE_EDGE" builder Working 5 && [ "$(workspace_ids)" = "$before_names" ] || die "fixture workspaces did not round-trip"
prefix ui M-Down
wait_agent_row ui "$SELECTED ↳" tests Working 5 || scene_failed ui "tests not previewed in index"
tm send-keys -t "$SESSION:ui" M-Down
wait_agent_row ui "$SELECTED" 'Fix the login' 'Needs you' 5 || scene_failed ui "reviewer not previewed in index"
wait_agent_row ui "$HERE_EDGE" builder Working 5 || scene_failed ui "preview moved input focus"
shoot ui focus-preview
typing ui
hcli workspace focus "$REVIEW_WS" >/dev/null || die "cannot focus blocked reviewer"
wait_agent_row ui "$HERE_EDGE" 'Fix the login' 'Needs you' 5 || scene_failed ui "blocked reviewer is not pinned"
shoot ui focus-blocked
hcli workspace focus "$WS" >/dev/null || die "could not return to builder"
wait_agent_row ui "$HERE_EDGE" builder Working 5 || scene_failed ui "builder not focused"
# Only the real hostname pill turns into Control Mode, so this scene swaps it in
# for the fixed label. The hostname is on screen only between captures.
demo_label='type = "text", text = "apollo"'
sed "s/$demo_label/type = \"session\"/" "$AE_CONFIG" >"$T/prefix-config" && cat "$T/prefix-config" >"$AE_CONFIG" ||
    die "could not show the hostname pill"
prefix ui r
typing ui
sleep 5 # The reload notice clears.
prefix ui
wait_for ui 'Control Mode.* 1 builder ' 3 || scene_failed ui "the prefix drew no Control Mode label on the tab bar"
shoot ui prefix
typing ui
sed "s/type = \"session\"/$demo_label/" "$AE_CONFIG" >"$T/prefix-config" && cat "$T/prefix-config" >"$AE_CONFIG" ||
    die "could not restore the demo label"
prefix ui r
typing ui
wait_for ui ' apollo .* 1 builder ' 5 || scene_failed ui "the demo label did not return"
sleep 5

# --- 3 links ----------------------------------------------------------------------
hcli tab focus "$T2" >/dev/null
sleep 2
shoot ui links
links=$(grep -o $'\e]8;[^;\e]*;[^\e]' "$OUT/links.ansi" | wc -l | tr -d ' ')
note "links capture holds $links OSC 8 link(s)"
[ "$links" -gt 0 ] || die "links capture holds no OSC 8 link"

hcli tab focus "$T1" >/dev/null || die "could not focus builder before browsing"
wait_agent_row ui "$HERE_EDGE" builder Working 5 || scene_failed ui "builder is not the input pane"
prefix ui w
wait_for ui '│> apollo-demo ( +.*)?$' 5 || scene_failed ui "workspace selection is not visible"
tm send-keys -t "$SESSION:ui" Down
wait_agent_row ui "$SELECTED" builder Working 5 || scene_failed ui "builder is not selected"
shoot ui workspace-tree
select_tree_row ui '│>(|) storefront ( +.*)?$' || scene_failed ui "review workspace not selected"
tm send-keys -t "$SESSION:ui" Left
wait_for ui '│( |>) storefront  +2·Needs you *$' 5 || scene_failed ui "folded review lost its urgency"
prefix ui
wait_for ui '│  Agents .* Local .* 4 *$' 5 || scene_failed ui "folded index lost a live agent"
wait_for ui '│( |>) storefront  +2·Needs you *$' 5 || scene_failed ui "folded index lost hidden urgency"
shoot ui ledger-folded
prefix ui w
wait_for ui '│> apollo-demo ( +.*)?$' 5 || scene_failed ui "workspace picker did not return"
select_tree_row ui '│>(|) storefront ( +.*)?$' || scene_failed ui "folded workspace not selected"
tm send-keys -t "$SESSION:ui" Right
wait_agent_row ui "$ANY_EDGE" 'Fix the login' 'Needs you' 5 || scene_failed ui "unfold did not restore the reviewer"
prefix ui
wait_for ui '│  Agents .* Local .* 4 *$' 5 || scene_failed ui "tree selection did not close"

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
hcli pane send-keys "$P3" ctrl+c >/dev/null || die "could not end tail"
hcli pane run "$P3" clear >/dev/null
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

# --- 6 agents that agents started, background, the list of agents -------------------
hcli tab focus "$T1" >/dev/null || die "could not focus builder for its agents"
wait_agent_row ui "$HERE_EDGE" builder Working 5 || scene_failed ui "builder is not the pane of its agents"
prefix ui C
agents_list='Start an agent +3 installed'
wait_for ui "$agents_list" 10 || scene_failed ui "the list of agents did not open with the three of the demo"
shoot ui start-agent
tm send-keys -t "$SESSION:ui" Escape
wait_absent ui "$agents_list" 5 || scene_failed ui "the list of agents did not close"
typing ui

docs=$(starts docs "$T/bin/docs-demo") || die "could not start docs"
wait_agent_row ui "$OTHER_EDGE ↳" docs Idle 10 || scene_failed ui "docs is not below builder"
notes=$(starts notes "$T/bin/notes-demo") || die "could not start notes"
wait_agent_row ui "$OTHER_EDGE ↳" notes Idle 10 || scene_failed ui "notes is not below builder"
hcli agent focus "$notes" >/dev/null || die "could not look at notes"
wait_for ui ' notes .* close ' 5 || scene_failed ui "no card for notes"
prefix ui t
typing ui
wait_for ui ' 4 notes ' 8 || scene_failed ui "notes was not kept as a tab"
wait_absent ui '↳ +[^ ]+ +notes' 5 || scene_failed ui "the kept agent is still below builder"
: >"$T/kept"
hcli tab focus "$T1" >/dev/null || die "could not go back to builder"
wait_agent_row ui "$OTHER_EDGE" notes Working 8 || scene_failed ui "the kept agent does not work"
wait_agent_row ui "$HERE_EDGE" builder Working 5 || scene_failed ui "builder lost the focus"
sleep 1
shoot ui agent-children
hcli agent focus "$tests" >/dev/null || die "could not look at tests"
wait_for ui ' tests .*Working · .* close ' 5 || scene_failed ui "no card for tests"
wait_for ui 'Ask Codex to do anything' 5 || scene_failed ui "the card does not show the input of the program"
sleep 0.5
shoot ui agent-card
: >"$T/ask"
wait_for ui ' tests .*Needs you · .* close ' 8 || scene_failed ui "tests asked nothing"
sleep 0.5
shoot ui agent-question
prefix ui x
typing ui
wait_absent ui ' ✕ ' 5 || scene_failed ui "the card did not close"
hcli agent stop "$tests" >/dev/null || die "could not end tests"
hcli agent stop "$docs" >/dev/null || die "could not end docs"
notes_tab=$(hcli agent list | "$PYTHON_BIN" -I -c 'import json,sys; print(*(a["tab_id"] for a in json.load(sys.stdin)["result"]["agents"] if a["terminal_id"]==sys.argv[1]))' "$notes") ||
    die "notes has no tab"
hcli tab close "$notes_tab" >/dev/null || die "could not close notes"
wait_absent ui '↳| notes ' 8 || scene_failed ui "an agent of builder stayed"

created=$(hcli tab create --workspace "$WS" --cwd "$DEMO_REAL" --no-focus) || die "no tab for the background"
bench_pane=$(printf '%s' "$created" | jget result.root_pane.pane_id)
hcli pane wait-output "$bench_pane" --match 'demo@apollo' --timeout 10000 >/dev/null || die "background shell not ready"
hcli pane run "$bench_pane" bench-demo >/dev/null || die "could not start the background agent"
wait_agent "$bench_pane" working || die "background agent did not report working"
hcli agent rename "$bench_pane" benchmark >/dev/null || die "could not name the background agent"
bench=$(hcli agent get "$bench_pane" | jget result.agent.terminal_id) || die "background agent has no terminal"
hcli agent detach "$bench_pane" >/dev/null || die "could not detach the background agent"
wait_for ui 'BACKGROUND' 8 || scene_failed ui "no background section"
wait_for ui 'benchmark' 5 || scene_failed ui "the detached agent is not listed"
sleep 1
shoot ui background-agents
hcli agent stop "$bench" >/dev/null || die "could not end the background agent"
wait_absent ui 'BACKGROUND' 8 || scene_failed ui "the background section stayed"

# --- 7 remote ---------------------------------------------------------------------
window remote "$APOLLO" --remote demo-host
wait_for remote ' #1 ' 40 || scene_failed remote "apollo --remote drew no tab row"
wait_for remote 'demo@demo-host' 20 || scene_failed remote "remote pane shows no prompt"
tm send-keys -t "$SESSION:remote" "cd web-api && ls && echo 'Remote panes link URLs: https://github.com/apollo-dev-tools/apollo-tui'" Enter
sleep 2.5
shoot remote remote

hcli workspace rename "$WS" "Command line tooling / release validation workspace" >/dev/null || die "could not set long workspace name"
hcli agent rename "$P1" integration-builder-release-candidate >/dev/null || die "could not set long agent name"
hcli tab focus "$T1" >/dev/null || die "could not focus long agent"
wait_agent_row ui "$HERE_EDGE" 'integration-.*…' Working 5 || scene_failed ui "long label did not preserve state"
wait_for ui ' 1 integration-' 5 || scene_failed ui "the tab does not follow the name of its agent"
shoot ui ledger-long-names
hcli workspace rename "$WS" apollo-demo >/dev/null || die "could not restore workspace label"
hcli agent rename "$P1" builder >/dev/null || die "could not restore builder name"

hcli machine add offline-host --label build-host --remote-session lab >/dev/null </dev/null || die "could not add the machine"
build_host=$(hcli machine list --json | jget 0.id) || die "could not find the machine"
hcli machine disable "$build_host" >/dev/null || die "could not turn the machine off"
: >"$T/offline"
hcli machine enable "$build_host" >/dev/null || true
wait_for ui 'build-host ◐ reconnecting' 16 || scene_failed ui "fixture did not enter reconnecting state"
shoot ui ledger-reconnecting

# --- 8 one workspace on two machines ------------------------------------------------
tm kill-window -t "$SESSION:remote" || die "could not close the remote window"
hcli machine remove "$build_host" >/dev/null || die "could not remove the machine"
hcli machine add demo-host --label devbox >/dev/null </dev/null || die "could not add devbox"
wait_for ui ' devbox ' 20 || scene_failed ui "devbox is not in the list"
wait_absent ui 'build-host|reconnecting' 10 || scene_failed ui "the other machine stayed"
# Codex works on the tests there, without a question.
rm -f "$T/ask"
created=$(hcli tab create --workspace "$REVIEW_WS" --cwd "$SHOP_REAL" --focus) || die "no tab for the tests"
shop_pane=$(printf '%s' "$created" | jget result.root_pane.pane_id)
hcli pane wait-output "$shop_pane" --match 'demo@apollo' --timeout 10000 >/dev/null || die "shell for the tests not ready"
hcli pane run "$shop_pane" codex >/dev/null || die "could not start the tests"
wait_agent "$shop_pane" working || die "the tests do not run"
prefix ui m
wait_for ui 'Workspaces ▾' 5 || scene_failed ui "the list is not by workspace"
prefix ui p
tm send-keys -t "$SESSION:ui" -l 'New terminal on devbox'
wait_for ui 'New terminal on devbox +' 5 || scene_failed ui "no start on devbox"
sleep 0.5
tm send-keys -t "$SESSION:ui" Enter
wait_for ui 'Folder' 8 || scene_failed ui "no question for the folder"
tm send-keys -t "$SESSION:ui" C-u
# shellcheck disable=SC2088 # the other machine resolves it
tm send-keys -t "$SESSION:ui" -l '~/web-api'
tm send-keys -t "$SESSION:ui" Enter
wait_for ui 'demo@demo-host:~/web-api' 20 || scene_failed ui "no terminal on devbox"
typing ui
tm send-keys -t "$SESSION:ui" -l "$T/bin/orders-demo"
tm send-keys -t "$SESSION:ui" Enter
wait_for ui 'Orders API' 15 || scene_failed ui "the agent on devbox is not listed"
prefix ui T
tm send-keys -t "$SESSION:ui" -l 'Run the tests'
sleep 0.5
tm send-keys -t "$SESSION:ui" Enter
sleep 0.5
tm send-keys -t "$SESSION:ui" Enter
wait_for ui 'Run the tests · Working.*Orders API · Needs you' 15 || scene_failed ui "no tab with both"
typing ui
sleep 1
shoot ui several-machines

# --- render, gate, write PNGs -------------------------------------------------------
for name in hero prefix links workspace-tree command-palette shortcut-help navigator split zoom start-agent agent-children agent-card agent-question background-agents remote several-machines ledger-overview ledger-folded ledger-long-names ledger-reconnecting focus-single focus-preview focus-blocked; do
    flags=()
    [ "$name" = links ] && flags+=(--underline-links)
    [ -f "$OUT/graphics/$name.json" ] && flags+=("--graphics=$OUT/graphics/$name.json")
    "$PYTHON_BIN" -I "$RENDER" "$OUT/$name.ansi" "$OUT/$name.svg" ${flags[@]+"${flags[@]}"} || die "render $name failed"
done
"$PYTHON_BIN" -I "$RENDER" "$OUT/links.ansi" "$OUT/links-plain.svg" "--graphics=$OUT/graphics/links.json" ||
    die "render links-plain failed"
privacy_check "$OUT" || exit 1
"$PYTHON_BIN" -I - "$OUT" "$RENDER" <<'PYCOLORS' || die "focus gallery failed ANSI style verification"
import pathlib, re, runpy, sys
renderer = runpy.run_path(sys.argv[2])
parse, width = renderer["parse_line"], renderer["char_width"]
# An entry is an edge, the sign of the selection, an icon and a name. The status of an agent is
# below its name, that of a terminal at the right.
item = re.compile(r"^│(?P<edge>[▌▎])(?P<mark>[ >]) (?:↳ )?(?P<icon>\S+) (?P<name>\S.*?)(?: +[▶·○] (?P<runs>running|idle|unknown|done))? *$")
second = re.compile(r"^│[▌▎] +(?P<status>Needs you|Working|Done|Idle)(?: · \S+)* *$")
header = re.compile(r"^│[ >][\uf114] (?P<name>[^]+) ")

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
for scene, marker, name, word in [("focus-single", "", "test", "Idle"), ("ledger-overview", "", "builder", "Working"), ("focus-preview", ">", "Fix the login", "Needs you"), ("focus-blocked", "", "Fix the login", "Needs you"), ("ledger-long-names", "", "integration-", "Working"), ("workspace-tree", ">", "builder", "Working")]:
    lines = pathlib.Path(sys.argv[1], scene + ".ansi").read_text(encoding="utf-8").splitlines()
    rows = [[c for c in parse(line) if 120 <= c.col < 160] for line in lines]
    texts = ["".join(c.char for c in cells).rstrip() for cells in rows]
    for y, text in enumerate(texts):
        if re.match(r"^│  Terminals(?: .*\d)?$", text):
            if y < 2 or texts[y - 1] != "│" or texts[y - 2] == "│":
                raise SystemExit(scene + ": Terminals separator must be exactly one plain blank row")
            heading_bg = next((c.bg for c in rows[y] if c.char == "T"), None)
            if any(c.bg != heading_bg for c in rows[y - 1] if c.col > 120):
                raise SystemExit(scene + ": separator background must match sidebar")
            if y + 1 < len(texts) and texts[y + 1] == "│":
                raise SystemExit(scene + ": unexpected blank below Terminals")
    found = terminal_found = False
    active = 0
    for y, (cells, text) in enumerate(zip(rows, texts)):
        if re.search(r"^│.*[┃│]", text):
            raise SystemExit(scene + ": the sidebar must have no lines between its entries")
        match = item.match(text)
        # The focused pane is also pinned above the tree, without a header.
        if not match or texts[y - 1].startswith("│  Focused pane"):
            continue
        below, status = rows[y + 1], second.match(texts[y + 1])
        terminal = match["icon"] == ">_"
        terminal_found |= terminal
        if not terminal and not status:
            raise SystemExit(scene + ": the status is not below the name of an agent")
        identity, here = cells[match.start("name")], match["edge"] == "▌"
        active += here
        if not all(c.bold and c.fg == identity.fg for c in cells[slice(*match.span("name"))]):
            raise SystemExit(scene + ": a name must be bold in one color")
        if not identity.bg or any(c.bg != identity.bg for c in [*cells[1:], *below[1:]]):
            raise SystemExit(scene + ": an entry must have one background on both lines")
        if any((c.char, c.fg) != (match["edge"], cells[1].fg) for c in (cells[1], below[1])):
            raise SystemExit(scene + ": an entry must have one edge on both lines")
        above = next((h for h in range(y - 1, -1, -1) if header.match(texts[h])), None)
        if above is None:
            raise SystemExit(scene + ": workspace header missing above item")
        if scene != "ledger-long-names" and not texts[above].endswith(" main"):
            raise SystemExit(scene + ": workspace header lost branch metadata")
        title = header.match(texts[above])
        label = rows[above][slice(*title.span("name"))]
        if not all(c.bold and not c.dim and not c.italic and c.fg == label[0].fg for c in label):
            raise SystemExit(scene + ": workspace header must be bold in one color")
        pill = rows[above][2:title.end() - 1]
        ends = (rows[above][1], rows[above][title.end() - 1])
        strip = rows[above][-1].bg
        if not (pill[0].bg and all(c.bg == pill[0].bg for c in pill)
                and all(c.fg == pill[0].bg and c.bg == strip for c in ends) and strip != pill[0].bg):
            raise SystemExit(scene + ": workspace name must be a pill on its header row")
        if any(sidebar_underlined(lines[row]) for row in (above, y, y + 1)):
            raise SystemExit(scene + ": sidebar hover must not underline text")
        if y + 3 < len(rows) and texts[y + 2] == "│" and item.match(texts[y + 3]):
            raise SystemExit(scene + ": unexpected sibling gap")
        if terminal:
            continue
        state = below[status.start("status")]
        if state.col != identity.col:
            raise SystemExit(scene + ": the status does not align with the name")
        if state.fg == identity.fg and status["status"] in ("Working", "Needs you"):
            raise SystemExit(scene + ": a status that matters needs a color of its own")
        if not (match["name"].startswith(name) and status["status"] == word
                and here == (scene != "focus-preview") and (match["mark"] == ">") == (marker == ">")):
            continue
        if match["icon"] != ("󰏿" if name == "Fix the login" else ""):
            raise SystemExit(scene + ": missing CLI icon or incorrect spacing")
        expected_workspace = "storefront" if name == "Fix the login" else "apollo-demo"
        if scene == "ledger-long-names":
            expected_workspace = "Command line tooling"
        if not title["name"].startswith(expected_workspace):
            raise SystemExit(scene + ": workspace header identity does not match item")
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
# A sign that no staged face has would be drawn as a box.
signs=$("$PYTHON_BIN" -I - "$OUT"/*.svg <<'PYSIGNS'
import html, pathlib, re, sys
signs = set()
for name in sys.argv[1:]:
    text = pathlib.Path(name).read_text(encoding="utf-8")
    signs.update(html.unescape(re.sub(r"<[^>]*>", "", text)))
print("\n".join(f"{ord(sign):x}" for sign in sorted(signs) if not sign.isspace()))
PYSIGNS
) || die "cannot list the signs"
for sign in $signs; do
    [ -n "$(FONTCONFIG_FILE="$T/render-fonts.conf" "$FC_LIST" ":charset=$sign" family)" ] || die "no capture face has U+$sign"
done
mkdir -p "$SHOTS_DIR"
for svg in "$OUT"/*.svg; do
    name=$(basename "$svg" .svg)
    # Pango on macOS asks CoreText by default, which misses the upright faces of St.Helens
    # and takes another font without a word.
    PANGOCAIRO_BACKEND=fc FONTCONFIG_FILE="$T/render-fonts.conf" "$RSVG" -w 1600 "$svg" -o "$OUT/$name.png" || die "rsvg-convert $name failed"
    cp "$OUT/$name.png" "$SHOTS_DIR/$name.png"
    echo "wrote assets/screenshots/$name.png"
done
