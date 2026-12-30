# Wiki Publication

[简体中文](Wiki-Publication-zh-CN)

## Source of truth

The `wiki/` folder in the repository is the only documentation source for apollo. Each page is an English `<Page>.md` and a Simplified Chinese `<Page>-zh-CN.md` with the same heading-depth outline. Update both files together and check every fact against the code. Browser edits to the GitHub wiki are overwritten by the next publish.

Keep the English sidebar section expanded and the Simplified Chinese section collapsed. Both have a user guide and a contributor section. Each page appears once under its own language. Every page links to its translation; other wiki links stay in the current language and omit `.md`. Read the English source for routine work and compare both languages before publishing.

Navigation is generated, not written by hand: all of `_Sidebar.md`, and the list between the `GENERATED: pages` markers on each Home page. After adding, renaming or retitling a page, run `python3 scripts/check-wiki.py --write`.

Pages use the strict Markdown subset that `scripts/check-wiki.py` accepts:

- links are `[text](Page)`, `[text](Page#anchor)`, `[text](#anchor)`, or an `https://`, `http://` or `mailto:` URL, with no title;
- images are `![alt](https://...)` only;
- no reference-style links or definitions, escaped brackets, blockquotes, multi-backtick code spans, or raw HTML outside code. Only `_Sidebar.md` uses the `details`, `summary` and `b` tags.

## Local checks

Run these before opening a pull request:

```sh
python3 scripts/check-wiki.py --write
python3 scripts/check-wiki.py
python3 -m unittest scripts.test_check_wiki
bash scripts/test-publish-wiki.sh
```

To regenerate the default `[keys]` tables in both Keybindings pages, run the following from the repository root. Without `APOLLO_WRITE_WIKI`, the test only checks the pages.

```sh
APOLLO_WRITE_WIKI=1 cargo test --locked --bin apollo default_keybinding_wiki_matches_config
```

`just maintenance-test`, which CI runs, includes the checker's tests and a run of the checker on this wiki.

## Publishing

`.github/workflows/publish-wiki.yml` runs on every push to `master` and on a manual dispatch; a dispatch from any other ref is skipped. Every run checks out `ref: master`, logs `publishing <sha>` and publishes that tip, so a later run or a rerun repairs a failed one. Only master runs share one concurrency queue, and runs never cancel each other.

```mermaid
flowchart TD
  merge["push to master, or dispatch at master"] --> co["checkout ref: master; log publishing SHA"]
  other["dispatch from another ref"] --> skipped["own concurrency group; job skipped by its if"]
  co --> chk["check-wiki.py"]
  chk -->|errors| f1["job fails; wiki untouched"]
  chk --> clone["git clone the wiki repository; token only in a per-process header"]
  clone -->|no wiki page yet| f2["error: create the Home page once in the web UI, then rerun"]
  clone --> pre["publish-wiki.sh preflight: regular files; no own .git/info/attributes"]
  pre -->|refused| f5["job fails before any write"]
  pre --> mirror["mirror: attributes neutralised; force-add"]
  mirror -->|bytes, set or file type differ| f3["job fails before push"]
  mirror -->|changed=false| noop["success, no push"]
  mirror -->|changed=true| push["push HEAD:master"]
  push -->|wiki moved since clone| f4["non-fast-forward fails; any rerun reconciles"]
```

- The job runs `python3 scripts/check-wiki.py` first; a failure leaves the wiki untouched.
- It clones `apollo-dev-tools/apollo-tui.wiki.git` with the short-lived `GITHUB_TOKEN`. The token travels only in a per-process HTTP header, never in a URL or `.git/config`; no long-lived credential is used.
- `scripts/publish-wiki.sh` mirrors the flat set of `wiki/*.md` pages, so renames and deletions propagate. Before writing anything it checks that every page is a regular file and refuses a clone that has its own `.git/info/attributes`.
- Git attributes and filters are neutralised, every committed page must be byte-identical to its source, and the committed page set must equal the source set.
- It commits `Publish wiki from <sha>` only when something changed, and only then pushes to the wiki's `master`. Browser edits are overwritten by the next publish.

## First-time setup

A GitHub wiki has no Git repository until its first page exists, and no API creates one. A repository admin does this once:

1. In Settings, General, Features, enable Wikis and tick *Restrict editing to collaborators only*.
2. In the Wiki tab, save a `Home` page.

For `apollo-dev-tools/apollo-tui` this was done on 2026-12-03: the wiki's `master` exists and the publish workflow can clone it.

Until then the clone step fails with that instruction. Afterwards rerun the failed run, or run `gh workflow run publish-wiki.yml --ref master`; any run publishes master's current tip.

## Verify a publication

After each merge, check the live wiki against the merge. Run this script in an up-to-date clone of the repository and pass it the merge commit's SHA, from `gh pr view <number> --json mergeCommit --jq .mergeCommit.oid`. It takes the publish run that the push of that merge started, not a later dispatch, and exits 1 unless that run succeeded and the live wiki's Git tree holds exactly the `*.md` entries of `wiki/` at the merge, with the same paths, modes and blob ids. It compares Git trees, not checked-out files, so attributes and line endings cannot hide a difference:

```bash
set -euo pipefail
merge_sha="$1"
runs="$(gh run list --workflow=publish-wiki.yml --event push --commit "$merge_sha" --limit 1 \
  --json databaseId,conclusion --jq '.[] | "\(.databaseId) \(.conclusion)"')"
if [ -z "$runs" ]; then echo "no push run of publish-wiki.yml for $merge_sha"; exit 1; fi
read -r run conclusion <<<"$runs"
if [ "$conclusion" != success ]; then echo "run $run concluded '$conclusion'"; exit 1; fi
want="$(git -c core.quotePath=false ls-tree -r "$merge_sha:wiki" | grep -E '\.md"?$' | LC_ALL=C sort || true)"
if [ -z "$want" ]; then echo "no wiki pages at $merge_sha; fetch it first"; exit 1; fi
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
git clone -q https://github.com/apollo-dev-tools/apollo-tui.wiki.git "$tmp/wiki"
live="$(git -c core.quotePath=false -C "$tmp/wiki" ls-tree -r HEAD | grep -E '\.md"?$' | LC_ALL=C sort || true)"
if ! diff <(printf '%s\n' "$want") <(printf '%s\n' "$live"); then
  echo "the live wiki's pages differ from wiki/ at $merge_sha (mode, blob or path)"; exit 1
fi
echo "the live wiki matches wiki/ at $merge_sha"
```

Run it before a later push changes `wiki/`, because the wiki then shows that later tip. A run that changed nothing logs `wiki already matches <sha>` and makes no wiki commit; the comparison still holds. Finally open the live wiki and click representative English and Chinese links and anchors.
