#!/bin/sh
# Docs gate for the apollo READMEs.
#
#   sh scripts/check-apollo-docs.sh [root=the repo]
#
# Fails, naming each problem, when a README (README.md, README.zh-CN.md and
# their docs/next copies):
# - is missing, or lacks link_detect, [apollo.ui.tab_style.active],
#   host_hyperlinks or `apollo --remote`;
# - names a local image (`src="..."` or `![...](...)`) that does not exist
#   (from the root: docs/next READMEs are promoted to the root at release);
# - holds a video or animation: user-attachments/assets, <video, or a
#   .mp4/.webm/.mov/.gif path.
# Also fails when assets/logo.png is not the Apollo icon (the SHA-256 of
# apollo-app's assets/icons/apollo-ui-icon.png, kept here since CI cannot
# see that repo). Prints `docs gate ok` when clean.
set -u

LOGO_SHA256=4a269394bc21a1da3e626f94727ec953f9a1a6c5f99a2c5e33f39529bf5335de
READMES="README.md README.zh-CN.md docs/next/README.md docs/next/README.zh-CN.md"

ROOT=${1:-$(cd "$(dirname "$0")/.." && pwd -P)}
cd "$ROOT" || { echo "docs gate: no such root: $ROOT" >&2; exit 2; }

failed=0
problem() {
    printf 'docs gate: %s\n' "$*"
    failed=1
}

sha256() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d' ' -f1
    elif command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        openssl dgst -sha256 -r "$1" | cut -d' ' -f1
    fi
}

# Local image paths in README $1, one per line.
images() {
    {
        grep -o 'src="[^"]*"' "$1" | sed 's/^src="//; s/"$//'
        grep -o '!\[[^]]*\]([^)]*)' "$1" | sed 's/^.*](//; s/)$//; s/ .*//'
    } | grep -Ev '^(https?:|data:|mailto:|#|$)' | sort -u
}

for readme in $READMES; do
    if [ ! -f "$readme" ]; then
        problem "$readme: missing"
        continue
    fi
    for term in link_detect '[apollo.ui.tab_style.active]' host_hyperlinks 'apollo --remote'; do
        grep -qF -- "$term" "$readme" || problem "$readme: README lacks $term"
    done
    # Root-relative for all four: release CI copies docs/next/README*.md
    # over the root READMEs (scripts/docs/versions.mjs).
    for image in $(images "$readme"); do
        [ -f "$image" ] || problem "$readme: missing image $image"
    done
    # Preview builds are pre-releases, which /releases/latest never shows.
    if grep -qF 'releases/latest' "$readme"; then
        problem "$readme: links releases/latest (pre-releases are not listed there)"
    fi
    if grep -Eiq -e 'user-attachments/assets' -e '<video' \
        -e '\.(mp4|webm|mov|gif)([^A-Za-z0-9]|$)' "$readme"; then
        problem "$readme: video or animation (user-attachments/assets, <video, .mp4/.webm/.mov/.gif)"
    fi
done

if [ ! -f assets/logo.png ]; then
    problem "assets/logo.png: missing"
elif [ "$(sha256 assets/logo.png)" != "$LOGO_SHA256" ]; then
    problem "assets/logo.png is not the Apollo icon (sha256 $(sha256 assets/logo.png), want $LOGO_SHA256)"
fi

if [ "$failed" = 0 ]; then
    echo "docs gate ok"
fi
exit "$failed"
