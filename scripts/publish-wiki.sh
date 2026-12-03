#!/usr/bin/env bash
# Mirror SOURCE_DIR/*.md into the wiki clone WIKI_REPO and commit when changed. Every check runs
# before anything is written. Pages must be regular files; destination .md symlinks are removed as
# links, never followed. Attributes and filters are neutralised, and a destination with its own
# .git/info/attributes is refused; every committed page must equal its source bytes and the
# committed *.md set must equal the source set, on both the changed and the no-op path.
set -euo pipefail
if [[ $# -ne 3 ]]; then printf 'usage: %s SOURCE_DIR WIKI_REPO SOURCE_SHA\n' "$0" >&2; exit 2; fi
source_dir="$1" wiki_repo="$2" source_sha="$3"
fail() { printf '%s\n' "$1" >&2; exit 1; }
[[ -d "$source_dir" ]] || fail "wiki source directory does not exist: $source_dir"
[[ -d "$wiki_repo/.git" ]] || fail "wiki destination is not a Git worktree: $wiki_repo"
# The mirror deletes destination pages, so neither directory may be the other or an ancestor of it.
# Compared by device and inode, so a symlink or a case-insensitive alias is the same directory.
source_abs="$(cd -P -- "$source_dir" && pwd -P)"
wiki_abs="$(cd -P -- "$wiki_repo" && pwd -P)"
if ! python3 -I -c '
import os, sys
def chain(path):
    ids = []
    while True:
        st = os.stat(path)
        ids.append((st.st_dev, st.st_ino))
        parent = os.path.dirname(path)
        if parent == path:
            return ids
        path = parent
source, wiki = chain(sys.argv[1]), chain(sys.argv[2])
sys.exit(1 if source[0] in wiki or wiki[0] in source else 0)
' "$source_abs" "$wiki_abs"; then
  fail "wiki source and destination must be separate directories"
fi
[[ "$(git -C "$wiki_repo" branch --show-current)" == "master" ]] || fail "wiki destination must be on master"
shopt -s nullglob
pages=("$source_dir"/*.md)
(( ${#pages[@]} > 0 )) || fail "wiki source contains no Markdown pages"
for page in "${pages[@]}"; do [[ -f "$page" && ! -L "$page" ]] || fail "wiki source page is not a regular file: $page"; done
for old in "$wiki_repo"/*.md; do [[ -L "$old" || -f "$old" ]] || fail "wiki destination page is not a regular file: $old"; done
attributes="$wiki_repo/.git/info/attributes" neutral='* -text -ident -filter -working-tree-encoding'
if [[ -e "$attributes" || -L "$attributes" ]] \
  && ! { [[ -f "$attributes" && ! -L "$attributes" ]] && cmp -s -- "$attributes" <(printf '%s\n' "$neutral"); }; then
  fail "wiki destination has its own .git/info/attributes; refusing to overwrite"
fi
for old in "$wiki_repo"/*.md; do rm -f -- "$old"; done  # rm removes a symlink itself, never its target
cp -- "${pages[@]}" "$wiki_repo"/
names=(); for page in "${pages[@]}"; do names+=("${page##*/}"); done
mkdir -p "$wiki_repo/.git/info"
printf '%s\n' "$neutral" > "$attributes"  # outranks .gitattributes
stage() { git -C "$wiki_repo" -c core.attributesFile=/dev/null -c core.autocrlf=false add "$@"; }
stage --all
stage --force -- "${names[@]}"  # a destination .gitignore cannot drop a page
changed=true
if git -C "$wiki_repo" diff --cached --quiet; then
  changed=false
  printf 'wiki already matches %s\n' "$source_sha"
else
  git -C "$wiki_repo" -c user.name='github-actions[bot]' -c user.email='41898282+github-actions[bot]@users.noreply.github.com' \
    commit -q -m "Publish wiki from ${source_sha:0:7}"
fi
tracked="$(git -C "$wiki_repo" -c core.quotePath=false ls-files -- '*.md' | LC_ALL=C sort)"
[[ "$tracked" == "$(printf '%s\n' "${names[@]}" | LC_ALL=C sort)" ]] || fail "wiki pages differ from the source set: $tracked"
for page in "${pages[@]}"; do
  cmp -s -- "$page" <(git -C "$wiki_repo" cat-file blob "HEAD:${page##*/}") || fail "published page differs from its source bytes: ${page##*/}"
done
[[ -z "${GITHUB_OUTPUT:-}" ]] || printf 'changed=%s\n' "$changed" >> "$GITHUB_OUTPUT"
