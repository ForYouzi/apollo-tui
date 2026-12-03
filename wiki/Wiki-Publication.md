# Wiki Publication

[简体中文](Wiki-Publication-zh-CN)

## Source of truth

The `wiki/` folder in the repository is the only documentation source for apollo. Each page is an English `<Page>.md` and a Simplified Chinese `<Page>-zh-CN.md` with the same heading-depth outline. Update both files together and check every fact against the code. Browser edits to the GitHub wiki are overwritten by the next publish.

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
- It clones `ForYouzi/apollo-tui.wiki.git` with the short-lived `GITHUB_TOKEN`. The token travels only in a per-process HTTP header, never in a URL or `.git/config`; no long-lived credential is used.
- `scripts/publish-wiki.sh` mirrors the flat set of `wiki/*.md` pages, so renames and deletions propagate. Before writing anything it checks that every page is a regular file and refuses a clone that has its own `.git/info/attributes`.
- Git attributes and filters are neutralised, every committed page must be byte-identical to its source, and the committed page set must equal the source set.
- It commits `Publish wiki from <sha>` only when something changed, and only then pushes to the wiki's `master`. Browser edits are overwritten by the next publish.

## First-time setup

A GitHub wiki has no Git repository until its first page exists, and no API creates one. A repository admin does this once:

1. In Settings, General, Features, enable Wikis and tick *Restrict editing to collaborators only*.
2. In the Wiki tab, save a `Home` page.

Until then the clone step fails with that instruction. Afterwards rerun the failed run, or run `gh workflow run publish-wiki.yml --ref master`; any run publishes master's current tip.

## Verify a publication

After each merge, check that the wiki commit names the SHA the run published. Save this script and pass it the merge commit's SHA, from `gh pr view <number> --json mergeCommit --jq .mergeCommit.oid`. It exits 1 unless exactly one publish run exists for that merge, it succeeded, and the wiki matches what it logged:

```bash
set -euo pipefail
merge_sha="$1"
runs="$(gh run list --workflow=publish-wiki.yml --branch master --commit "$merge_sha" --limit 1 \
  --json databaseId,conclusion --jq '.[] | "\(.databaseId) \(.conclusion)"')"
if [ "$(printf '%s' "$runs" | grep -c .)" != 1 ]; then echo "no publish run for $merge_sha"; exit 1; fi
read -r run conclusion <<<"$runs"
if [ "$conclusion" != success ]; then echo "run $run concluded '$conclusion'"; exit 1; fi
log="$(gh run view "$run" --log)"
sha="$(grep -oE 'publishing [0-9a-f]{40}' <<<"$log" | tail -1 | cut -d' ' -f2 || true)"
if [ -z "$sha" ]; then echo "run $run logged no publishing line"; exit 1; fi
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
git clone -q https://github.com/ForYouzi/apollo-tui.wiki.git "$tmp/wiki"
subject="$(git -C "$tmp/wiki" log -1 --format=%s)"
if [ "$subject" = "Publish wiki from ${sha:0:7}" ] || grep -qF "wiki already matches $sha" <<<"$log"; then
  echo "wiki publishes $sha"
else
  echo "check: the wiki is at '$subject', but run $run published $sha"; exit 1
fi
```

A run that changed nothing logs `wiki already matches <sha>` and makes no wiki commit. Finally open the live wiki and click representative English and Chinese links and anchors.
