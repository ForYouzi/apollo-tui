#!/usr/bin/env bash
# Tests publish-wiki.sh in throwaway repos, then the workflow's shape.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
publisher="$root/scripts/publish-wiki.sh" workflow="$root/.github/workflows/publish-wiki.yml"
fail() { printf 'publish-wiki test: %s\n' "$1" >&2; exit 1; }
[[ -x "$publisher" && -f "$workflow" ]] || fail "publisher or workflow is missing"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
# Like the workflow, the clone is a sibling whose name starts with the source's name.
src="$tmp/wiki" wiki="$tmp/wiki-repo"
commits() { git -C "$wiki" rev-list --count HEAD; }
mkdir -p "$src" "$tmp/empty" "$tmp/nogit"
git init -q -b master "$wiki"; git -C "$wiki" config user.name t; git -C "$wiki" config user.email t@example.invalid
printf '# stale\n' > "$wiki/Stale.md"; printf '# old\n' > "$wiki/Keep.md"; git -C "$wiki" add --all; git -C "$wiki" commit -q -m seed
printf '# home\n' > "$src/Home.md"; printf '# 首页\n' > "$src/Home-zh-CN.md"; printf '# current\n' > "$src/Keep.md"
printf -- '- [Home](Home)\n' > "$src/_Sidebar.md"; printf 'not a page\n' > "$src/ignored.txt"
GITHUB_OUTPUT="$tmp/out" "$publisher" "$src" "$wiki" 0123456789abcdef >/dev/null
[[ "$(<"$tmp/out")" == "changed=true" ]] || fail "changed publish did not request a push"
for page in Home Home-zh-CN _Sidebar; do [[ -f "$wiki/$page.md" ]] || fail "omitted $page"; done
[[ "$(<"$wiki/Keep.md")" == "# current" && ! -e "$wiki/Stale.md" && ! -e "$wiki/ignored.txt" ]] || fail "mirror is not exactly the source pages"
[[ "$(commits)" == 2 && "$(git -C "$wiki" log -1 --pretty=%s)" == "Publish wiki from 0123456" ]] || fail "first publish is not one commit naming the SHA"
GITHUB_OUTPUT="$tmp/out2" "$publisher" "$src" "$wiki" 0123456789abcdef >/dev/null
[[ "$(<"$tmp/out2")" == "changed=false" && "$(commits)" == 2 ]] || fail "unchanged publish was not a no-op"
mv "$src/Keep.md" "$src/Renamed.md"; "$publisher" "$src" "$wiki" fedcba9876543210 >/dev/null
[[ ! -e "$wiki/Keep.md" && -f "$wiki/Renamed.md" && "$(commits)" == 3 ]] || fail "rename did not propagate in one commit"
# A destination .gitignore cannot drop a page.
printf 'New.md\n' > "$wiki/.gitignore"; git -C "$wiki" add .gitignore; git -C "$wiki" commit -q -m ignore
printf '# new\n' > "$src/New.md"; "$publisher" "$src" "$wiki" 2222222222222222 >/dev/null
git -C "$wiki" ls-files --error-unmatch New.md >/dev/null 2>&1 || fail "an ignored page was not published"
# Attributes cannot rewrite a page: a destination `*.md ident` must leave the keyword's bytes alone.
printf '*.md ident\n' > "$wiki/.gitattributes"; git -C "$wiki" add .gitattributes; git -C "$wiki" commit -q -m attrs
# shellcheck disable=SC2016 # a literal ident keyword, not an expansion
printf '# id\n$Id: x $\n' > "$src/Id.md"
"$publisher" "$src" "$wiki" 4444444444444444 >/dev/null || fail "publishing past a destination ident attribute failed"
cmp -s "$src/Id.md" <(git -C "$wiki" cat-file blob HEAD:Id.md) || fail "an attribute rewrote a page"
# A destination with its own .git/info/attributes is refused before anything changes, uncommitted pages included.
custom="$tmp/custom"
git init -q -b master "$custom"; mkdir -p "$custom/.git/info"
printf '*.md diff\n' > "$custom/.git/info/attributes"; printf '# local edit\n' > "$custom/Home.md"
state() { (cd "$1" && { find . -print; find . -type f -exec cksum {} +; } | LC_ALL=C sort); }
before="$(state "$custom")"
if "$publisher" "$src" "$custom" abc 2>"$tmp/err"; then fail "overwrote a destination's own .git/info/attributes"; fi
grep -Fq 'wiki destination has its own .git/info/attributes; refusing to overwrite' "$tmp/err" || fail "the refusal does not name .git/info/attributes"
[[ "$(state "$custom")" == "$before" ]] || fail "a refused publish changed the destination"
# Source and destination must be separate: the same directory, also through a symlink alias, or one
# inside the other is refused before anything changes, uncommitted pages included.
outer="$tmp/outer"; mkdir -p "$outer"; printf '# page\n' > "$outer/Page.md"
git init -q -b master "$outer/repo"; printf '# local edit\n' > "$outer/repo/Home.md"
mkdir "$outer/repo/pages"; printf '# page\n' > "$outer/repo/pages/Page.md"; ln -s "$outer/repo" "$tmp/alias"
pairs=("$outer/repo|$outer/repo" "$tmp/alias|$outer/repo" "$outer/repo|$tmp/alias" "$outer/repo/pages|$outer/repo" "$outer|$outer/repo")
# On a case-insensitive filesystem (macOS by default) REPO is another name for repo.
if [[ -d "$outer/REPO" ]]; then pairs+=("$outer/REPO|$outer/repo"); fi
before="$(state "$outer")"
for pair in "${pairs[@]}"; do
  if "$publisher" "${pair%|*}" "${pair#*|}" abc 2>"$tmp/err"; then fail "published from ${pair%|*} into ${pair#*|}"; fi
  grep -Fq 'wiki source and destination must be separate directories' "$tmp/err" || fail "did not refuse overlapping ${pair%|*} and ${pair#*|}"
done
[[ "$(state "$outer")" == "$before" ]] || fail "a refused overlapping publish changed the destination"
# Symlinks: a source link is rejected before anything changes; destination links are removed, never followed.
printf 'outside\n' > "$tmp/outside.md"; ln -s "$tmp/outside.md" "$src/Link.md"
if "$publisher" "$src" "$wiki" abc 2>/dev/null; then fail "published a symlinked source page"; fi
[[ -z "$(git -C "$wiki" status --porcelain)" ]] || fail "a rejected publish changed the wiki"
rm "$src/Link.md" "$wiki/Home.md"; ln -s "$tmp/outside.md" "$wiki/Home.md"; ln -s "$tmp/outside.md" "$wiki/Gone.md"
git -C "$wiki" add --all; git -C "$wiki" commit -q -m links
"$publisher" "$src" "$wiki" 1111111111111111 >/dev/null
[[ "$(<"$tmp/outside.md")" == "outside" ]] || fail "wrote through a destination symlink"
[[ ! -L "$wiki/Home.md" && "$(<"$wiki/Home.md")" == "# home" && ! -e "$wiki/Gone.md" && ! -L "$wiki/Gone.md" ]] || fail "destination symlinks were not removed as links"
mkdir "$wiki/Dir.md"
if "$publisher" "$src" "$wiki" abc 2>/dev/null; then fail "published over a non-regular destination page"; fi
rmdir "$wiki/Dir.md"
# Completeness: a tracked page the mirror cannot replace (nested) fails the publish.
mkdir "$wiki/sub"; printf '# x\n' > "$wiki/sub/Old.md"; git -C "$wiki" add --all; git -C "$wiki" commit -q -m nested
if "$publisher" "$src" "$wiki" 3333333333333333 >/dev/null 2>&1; then fail "published with pages outside the source set"; fi
if "$publisher" "$tmp/empty" "$wiki" abc 2>/dev/null; then fail "published an empty source"; fi
if "$publisher" "$src" "$tmp/nogit" abc 2>/dev/null; then fail "published into a non-Git directory"; fi
git -C "$wiki" checkout -q -b other
if "$publisher" "$src" "$wiki" abc 2>/dev/null; then fail "published off master"; fi
# shellcheck disable=SC2016 # these are literal workflow text, not expansions
for required in 'branches: [master]' 'workflow_dispatch:' 'cancel-in-progress: false' \
  "group: publish-wiki-\${{ github.ref == 'refs/heads/master' && 'master' || github.run_id }}" \
  "if: github.ref == 'refs/heads/master'" 'contents: write' 'ref: master' 'persist-credentials: false' '::add-mask::' \
  'actions/checkout@df4cb1c069e1874edd31b4311f1884172cec0e10' 'python3 scripts/check-wiki.py' 'create the Home page once' \
  'echo "publishing $(git rev-parse HEAD)"' 'scripts/publish-wiki.sh wiki wiki-repo "$(git rev-parse HEAD)"' \
  "if: steps.mirror.outputs.changed == 'true'" 'git -C wiki-repo push origin HEAD:master'; do
  grep -Fq -- "$required" "$workflow" || fail "workflow is missing: $required"
done
if grep -Fq 'GITHUB_SHA' "$workflow"; then fail "workflow publishes the event SHA instead of master's tip"; fi
[[ "$(grep -c 'GIT_CONFIG_KEY_0=http.https://github.com/.extraheader' "$workflow")" == 2 ]] || fail "clone and push must each pass the token as a per-process header"
if grep -Eq 'https://[^/"[:space:]]*@|--config|^[[:space:]]*paths' "$workflow"; then fail "workflow persists a credential or filters master pushes"; fi
[[ "$(grep -o 'secrets\.[A-Za-z_]*' "$workflow" | sort -u)" == "secrets.GITHUB_TOKEN" ]] || fail "workflow uses a long-lived secret"
(( $(grep -n 'check-wiki.py' "$workflow" | cut -d: -f1) < $(grep -n 'git clone' "$workflow" | cut -d: -f1) )) || fail "workflow mirrors before checking"
printf 'publish-wiki test: ok\n'
