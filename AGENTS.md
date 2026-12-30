# Apollo TUI — agent guide

All rules are here. [CLAUDE.md](CLAUDE.md) only imports this guide.

Maintain `apollo-dev-tools/apollo-tui` on the user’s behalf. Own routine decisions, verification, delivery and cleanup within the authorized task. Ask only for decisions that genuinely need the user. Human and AI contributors follow the same rules; this guide grants no GitHub permissions.

## Read what matters

- Product: [Usage](wiki/Usage.md), [Configuration](wiki/Configuration.md), [Keybindings](wiki/Keybindings.md).
- Runtime: [Install](wiki/Install.md), [Remote](wiki/Remote.md), `crates/apollo-app/src/brand.rs`, `crates/apollo-app/src/session.rs`.
- Required engineering and verification contracts: [Development](wiki/Development.md).
- Publishing: [Wiki Publication](wiki/Wiki-Publication.md), `.github/workflows/apollo-release.yml`.

Check behavior against the commit being changed. Read English pages normally and both locales for doc changes. Use `git ls-files` or `git grep` when hidden or vendored files matter.

## Deliver work

1. Always milestone → issue → pull request. Search existing issues first. Every change has an Apollo issue with relevant labels, and every issue a milestone. Milestones and tags are called `vX.Y.Z` and nothing else, with no `apollo` before it. Open what is missing before the work. A PR without a linked issue is not opened and not merged.
2. Start a task branch from current `origin/master`. Use a separate worktree for concurrent work. Keep unrelated changes out and state dependencies.
3. Reproduce bugs before fixing, add a regression, then replay. For features, define the observable result first. Test visible changes with the real CLI/TUI in disposable fixtures.
4. Use lowercase conventional commit subjects, no emoji or AI co-author trailer. Propose the subject before committing; include `refs #123` in its body. Push only the task branch, after checking the diff for scope and secrets.
5. When authorized, push a coherent task commit and open an issue-linked draft PR early so hosted CI runs alongside local verification and review. Keep one list “Pending” at the top of the PR: open findings, checks not run or red on the newest commit, parts not merged, open decisions, and what the owner still tests. Keep the PR draft until local verification and review finish; do not claim unfinished work is done. PRs state scope, issue, commands run, results and limits; set milestone and labels. Keep issues updated and separate local results from hosted CI.
6. Put `Fixes #123` for each issue that the PR resolves at the top of its text; `Refs #123` for partial or related work. Check the links with `gh pr view --json closingIssuesReferences` when you open it and again right before the merge. **Close completed issues when the fixing PR merges. Do not wait for a release.** Keep unfinished issues open; track publication separately.
7. Merge or release only when requested and authorized, by squash, and only when the list “Pending” is empty. Tag only what is merged, checked and tested by the owner. Required checks must succeed on the exact reviewed head. Missing, pending, skipped, cancelled or failed checks block merge. Never bypass protection, disable gates or use an admin override. The one exception is `mac-tests`: it reports when GitHub has a machine, and nothing waits for it. The proof is `just mac-proof` on the owner’s Mac: it must pass there on exactly the reviewed head, and the PR names the commit and the numbers that it prints. A new commit needs a new proof. Write the squash message by hand: a `[skip ci]` from an old commit in it would stop CI and the Wiki on `master`.
8. After merge, verify default-branch CI and Wiki publication for the merge SHA, then clean up. An unchanged Wiki can be a successful no-op. Report blockers plainly; avoid repeated status-only updates.

A new push cancels the runs of the one before. Put `[skip ci]` in the last commit of a push that needs no result, and let one whole run end on a commit you care about. Every CI and release job uses the latest image: `ubuntu-latest`, `macos-latest`, `windows-latest`, and for ARM Linux, which has no such name, `ubuntu-26.04-arm`. No job needs an Intel Mac.

Before remote writes, verify origin’s fetch/push URLs, `gh auth status`, the target repo and live account permission. Never push to the upstream repository; contributors without write access use their own fork. PR approval does not authorize releases, tag moves or permission changes.

## Verify and protect

Use `justfile`: `just test`, `just lint`, `just check`, and `just mac-proof` for the Mac result of a PR. They include the Apollo-feature tests. For visible changes also build the program with `cargo build --release --locked --features apollo --bin apollo`. Record host, commit, results and checks not run. Cross-builds are not native runtime tests. Run only one heavy Cargo gate per machine; never silently install shared toolchains or accept SDK licenses.

Follow the [Development contracts](wiki/Development.md) for state/runtime separation, immutable generation-1 protocols, agent identity, hot-path measurements and vendor changes. Use `scripts/apollo-env.sh` for isolated acceptance tests. Never alter the operator’s config, sockets, SSH files, tmux server or launchd jobs.

`wiki/` is the only documentation source. Update both languages together; regenerate navigation and run `python3 scripts/check-wiki.py` and `sh scripts/check-apollo-docs.sh`. Never edit the published Wiki. Keep plans, specs and reviews in ignored local files.

## Release and finish

Release only a reviewed, checked commit on `origin/master` through Apollo’s workflow. Use new canonical `vX.Y.Z` tags only. Never retag an existing version or alter historical releases/assets. Verify the binary, archive contents, checksums and the published release before claiming publication. Follow [Install](wiki/Install.md) and [Development](wiki/Development.md).

Remove task-owned temporary files, build outputs and stopped processes. After merge, remove only clean, inactive merged task worktrees/branches and return to updated base when safe. Preserve uncommitted/unmerged work, stashes, unrelated files, shared caches/processes and uncertain ownership. Check active sessions first; report cleanup and retained leftovers.
