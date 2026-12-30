#!/bin/sh
# Fail when the upstream name "herdr" appears outside the allowed places.
# Apollo is a renamed fork of herdr; only attribution, vendored upstream code
# and the checks that look for the name may still name it.
set -eu
cd "$(dirname "$0")/.."

# Whole files that may name herdr.
allowed_files='^(LICENSE|NOTICE|THIRD-PARTY-NOTICES|vendor/.*|scripts/check-no-herdr\.sh|scripts/check-apollo-docs\.sh|scripts/test_check_apollo_docs\.py|scripts/test_vendor_portable_pty\.py)$'

# Exact lines that may name herdr anywhere else (fixed strings).
allowed_lines_file=$(mktemp "${TMPDIR:-/tmp}/check-no-herdr.XXXXXX")
trap 'rm -f "$allowed_lines_file"' EXIT HUP INT TERM
cat <<'LINES' >"$allowed_lines_file"
        run: sh scripts/check-no-herdr.sh
    sh scripts/check-no-herdr.sh
    expect(runs).toContain("sh scripts/check-no-herdr.sh");
## Thanks, herdr
Apollo is a fork of [herdr](https://github.com/herdrdev/herdr). It keeps herdr's [LICENSE](LICENSE); see [NOTICE](NOTICE) for what changed.
## 感谢 herdr
Apollo 是 [herdr](https://github.com/herdrdev/herdr) 的分支。它保留了 herdr 的 [LICENSE](LICENSE)；改动见 [NOTICE](NOTICE)。
LINES

status=0
for file in $(git ls-files -co --exclude-standard); do
    [ -f "$file" ] || continue
    printf '%s\n' "$file" | grep -Eq "$allowed_files" && continue
    grep -Iqi 'herdr' "$file" 2>/dev/null || continue
    hits=$(grep -ni 'herdr' "$file" | while IFS= read -r hit; do
        line=${hit#*:}
        grep -Fxq -e "$line" -- "$allowed_lines_file" || printf '%s\n' "$hit"
    done)
    if [ -n "$hits" ]; then
        printf '%s\n' "$hits" | sed "s#^#$file:#" >&2
        status=1
    fi
done
if [ "$status" -ne 0 ]; then
    echo 'check-no-herdr: the name "herdr" appears outside the allowlist (see scripts/check-no-herdr.sh)' >&2
fi
exit "$status"
