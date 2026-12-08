# Apollo TUI — agent guide

Apollo is a terminal workspace for coding agents and the people running them. AI agents are first-class contributors. This file is the canonical working agreement for `ForYouzi/apollo-tui`; [CLAUDE.md](CLAUDE.md) imports it for Claude Code. Upstream code and its license are part of Apollo’s history, not its contributor policy.

## Start here

| Question | Read |
| --- | --- |
| What can a user do today? | [Usage](wiki/Usage.md), [Configuration](wiki/Configuration.md), [Keybindings](wiki/Keybindings.md) |
| Which executable, socket or session is involved? | [Install](wiki/Install.md), [Remote](wiki/Remote.md), `src/brand.rs`, `src/session.rs` |
| How do I propose and verify a change? | [Contributing](CONTRIBUTING.md), [Development](wiki/Development.md), `justfile`, `.github/workflows/ci.yml` |
| How are pages and releases published? | [Wiki Publication](wiki/Wiki-Publication.md), `.github/workflows/publish-wiki.yml`, `.github/workflows/apollo-release.yml` |

Read English pages for routine work; read both locales when changing docs. Check behavior against the code, tests and workflow at the commit you are editing. A release, the default branch and a feature worktree may behave differently. Use `git ls-files` or `git grep` when a normal search may have omitted hidden or vendored files.

## Authority and contributions

- Work on Apollo, not on its upstream repository. Before a remote write, check the fetch **and push** URLs, `gh auth status`, the target repository and the authenticated account’s live GitHub permission. Never push to `herdrdev/herdr`. A local Git author name is not proof of permission.
- Human and AI-authored changes use the same issue and PR process. An agent acting for an authorized human may file issues, push task branches and open PRs when requested. A contributor without write access may use their own fork and submit a PR for review. Upstream maintainer and contributor lists do not gate Apollo PRs.
- Opening PRs does not authorize merging them, moving tags, publishing a release, changing permissions or weakening checks. Merge or release only when the task requests that action, the acting account has the required access, and all gates pass. Changes to this guide are reviewed through a PR; the guide never grants a GitHub role or token.

## From issue to PR

1. Search open and closed issues. Use or create one Apollo issue for the problem, with the shipping milestone and relevant labels. Keep unreleased issues open; use `Refs #123` in a linked PR, not closing keywords in ordinary feature commits.
2. Start a task branch from the current `origin/master`. Use a separate worktree for concurrent work; do not edit another task’s files. Keep unrelated changes out of the PR and list any dependency on an earlier PR.
3. For a bug, reproduce the failure, identify its cause, add a regression and replay the same action. For a feature, write down the observable result first. Test a real CLI or TUI interaction when behavior is user-visible. Validate on native platforms for platform-specific claims; a cross-build is not a runtime test.
4. Use lowercase conventional commit subjects, no emoji or AI co-author trailer. Propose the subject before committing. For issue work, include `refs #123` in the commit body. Push only the reviewed task branch.
5. Put the issue reference, scope, commands actually run, outcomes and remaining limits in the PR. Set its milestone and labels. Do not mix local build results with hosted CI results. A draft can request review; it is not release approval.
6. Match checks and reviews to the exact head SHA. A required check that is missing, queued, running, skipped, cancelled or failed blocks merge. A new head invalidates the previous result. Never use an admin override or disable a gate to finish a task.
7. After merge, check the default-branch run and the wiki publication for the merge SHA. Verify the published source SHA in the workflow log; an unchanged wiki can be a successful no-op. Clean only task-owned scratch, stopped processes and clean, inactive merged worktrees. Retain anything owned by someone else or not safely identified.

## Build and verification

Use the recipes in `justfile`. Record the host, commit and exact result, including unavailable SDKs and skipped checks.

```sh
just test
just lint
just check
cargo build --release --locked --features apollo --bin apollo --bin apollo-server
```

On Unix, `just check` includes the Windows cross-check. Use the existing SDK through `LIBGHOSTTY_VT_WINDOWS_LIBC`, or follow `just setup-windows-cross` with the license holder’s approval. Do not accept licenses or install shared toolchains silently. Run at most one heavy Cargo gate per machine at a time; do not let simultaneous worktrees overwrite the same target binaries.

For user-visible changes, also run the Apollo-feature tests, produce the matching executable pair and use disposable fixtures. `scripts/apollo-accept.sh` and `scripts/apollo-screenshots.sh` source `scripts/apollo-env.sh`; every tmux call goes through `tm` on its private socket. Never touch the operator’s config, sockets, SSH files, tmux server or launchd jobs. Generate tracked screenshots with the real capture script and pass its privacy gate before copying images.

## Engineering contracts

- Keep `AppState` and `PaneState` testable without a PTY. Terminal handles, async tasks and processes belong to runtime objects. Compute geometry and mutations before rendering; rendering only draws.
- Put shared session facts in server state and the public API when practical. Keep selection, sidebar layout, mouse state, overlays and paint in the client. Never use a preview or a pending focus request as a keyboard-input target.
- Use `crate::brand::IS_APOLLO` for client presentation and `crate::brand::IS_APOLLO_SERVER` for companion-only persistence. Attach to a compatible listener first; do not replace it to change roles or upgrade. Validate the sibling executable. Never seed or install either role over SSH. Follow the [Install guide](wiki/Install.md) for the current version’s fallback and migration rules.
- Keep generation-1 codecs, enum tags, fixture digests and method shapes immutable. New JSON fields must be optional or have field-specific defaults. Negotiate a new method or codec for incompatible changes. Test old readers and servers; do not rewrite fixtures to bless breakage. A failed optional action affects only the requesting client.
- Keep OS-specific implementation in `src/platform/`, use compile-time platform gates, and use `tracing` for diagnostics. Avoid `unwrap()` in production. Prefer existing dependencies, helpers and UI patterns.
- On render, layout, detection, PTY and fanout paths, count the work per event, pane and attached client. Avoid I/O and avoid holding a terminal lock for presentation work. Preserve hidden-pane early exits. For a changed hot path, run `just bench-render-scale` at fixed geometry with one and at least 15 populated panes. Keep deterministic correctness tests alongside measurements.
- For restore or identity changes, exercise adversarial workspace/tab/pane state and the existing invariant helpers. A saved alias is not a process or a resume command: restore only when the agent kind and any saved native session reference match live evidence in that pane.
- For agent detection, capture the detection buffer, not the scrolled viewport. Exercise real idle, working and blocked transitions in a disposable session; test the engine with synthetic rules. Do not overwrite an existing manifest override. Apollo ships bundled manifests, not a hosted catalog. Before release, run `cargo nextest run --locked -E 'test(all_bundled_manifests_parse_and_validate)'` to validate the manifests included in the binaries.
- Preserve vendor history, licenses and notices. Record each libghostty-vt patch, reason, base, verification and removal condition in `vendor/libghostty-vt.patches.md`. Check that every retained patch still reverse-applies after a vendor update.

## Wiki and sidebar

`wiki/` is the only documentation source. The root READMEs introduce Apollo; this guide tells contributors how to work. Put enduring behavior, architecture, verification and packaging facts in the wiki, not a second docs tree. Keep plans, review notes and experiments in ignored local files.

- Write a flat English `Page.md` and Simplified Chinese `Page-zh-CN.md` in the same commit, with matching heading depths, examples and facts. Begin with a reciprocal language switch. Other wiki links stay in the reader’s language and use bare page names (`[Usage](Usage)`), not `.md` paths. Use short sentences and equivalent Mermaid diagrams when a diagram helps.
- The sidebar lists every page exactly once per language: English expanded, 简体中文 collapsed. Group by reader task. Each Home lists the other pages of its own language. Regenerate rather than hand-edit `_Sidebar.md`, Home navigation or generated keybinding tables.
- Run `python3 scripts/check-wiki.py --write` after changing the page set or titles, then `python3 scripts/check-wiki.py`. For navigation or publishing changes run `python3 -m unittest scripts.test_check_wiki` and `bash scripts/test-publish-wiki.sh`. Check the READMEs with `sh scripts/check-apollo-docs.sh`; keep their locale links, root-relative image paths and the closing upstream credit intact.
- The GitHub wiki is a mirror of `wiki/` on `master`. Never edit it directly or store a publishing token. After publication check representative links in both sidebar sections and verify the resulting revision as described in [Wiki Publication](wiki/Wiki-Publication.md).

## Release boundary

Name every new release tag `vX.Y.Z` (for example, `v0.2.0`): three decimal numbers without leading zeroes, no other prefix or suffix. Before tagging, confirm that [Install](wiki/Install.md) and the release workflow **at the candidate commit** support that format. If they do not, stop; do not use an older spelling. Preserve historical tags, releases, checksums and download links. Never retag an existing version. A workflow dry run is not a tag or a release.

Release only a reviewed commit on `origin/master`, after all required checks succeed on that SHA. Verify the tag, version and embedded identity of **both** binaries; each Unix archive must contain exactly `apollo` and `apollo-server` for its platform and be listed in `SHA256SUMS`. Use Apollo’s release workflow, never upstream release channels. CI generates the release description from repository metadata; do not track or upload a separate release-notes document. Report publication only after verifying the GitHub Release and its assets.
