# Development

[简体中文](Development-zh-CN)

## Contribute to Apollo

AI agents and people use the same process. Search for an existing issue, choose a `vX.Y.Z` milestone and labels, then work on a feature branch. A contributor without write access can submit a pull request from their own fork. The target is `apollo-dev-tools/apollo-tui`, not the upstream project. Upstream history and licenses do not define Apollo’s contributor policy.

Maintainers own routine decisions and carry authorized work through verification, delivery and cleanup. Ask the user only for decisions that genuinely need them. This responsibility does not grant GitHub permissions or authorize actions outside the task.

## Verify a change

Reproduce bugs, add a failing regression, and replay the action after fixing. Define observable outcomes for features. Check code, defaults and workflows at the commit being changed; releases and branches may differ. Report the exact host, commit, commands, results and checks not run.

Use the recipes in `justfile`:

```sh
just test
just lint
just check
cargo build --release --locked --features apollo --bin apollo
```

These recipes turn on the `apollo` feature. It only adds the Apollo CLI tests, so one run covers the default build too.

Tests that start `apollo` need apollo-core. Set `APOLLO_TEST_CORE` to its folder. `crates/apollo-app/tests/support/own_folders.rs` gives every program of a test its own folders and session. It also gives it stand-ins for the clipboard, sound, notifications, browser and launchd. Code that reaches the desktop asks `platform::desktop` which program to run.

These build jobs run on GitHub. `mac-tests` is a run of its own, `Mac tests`; the others are in `CI`:

| Job | Runner | What it does |
|---|---|---|
| `check` | Linux, Windows | Lint, the full test suite once, the script suites, and the version of the program. |
| `mac-tests` | macOS on Apple silicon | The steps of `check` without lint, and the acceptance here and over SSH. |
| `macos lint` | Linux | Lints the macOS code for Apple silicon. |
| `windows installer` | Windows | Tests the installer, with a full release build. |

Every job runs on the newest system that GitHub has: `ubuntu-latest`, `macos-latest` (Apple silicon) and `windows-latest`. Linux on arm64 has no such name, so the release uses `ubuntu-26.04-arm`. GitHub has few Macs, so the Mac tests and the release use only one each. No job needs an Intel Mac; v0.5.8 was the last release for Intel Macs.

The files of a release still run on older systems. The release stops if a Mac program needs more than macOS 11.0, or a Linux program more than glibc 2.28.

The `check` job has 45 minutes. The budget includes smoke tests and cache uploads. All test and failure gates still apply. After the test suite, the version, installer and smoke steps still report when an earlier step failed. Both Windows jobs install pinned Chocolatey `unzip` version `6.0.0.20250209` and verify it from Bash before they build or test.

`mac-tests` reports when GitHub has a machine. It gives up after 15 minutes without one. No job, gate or release waits for it, and it leaves the result of `CI` alone, so look at it itself. It downloads the official tmux 3.8a, checks its pinned SHA-256, tries it on a private socket, and removes it at the end. Without that tmux the acceptance does not run and the job fails.

The proof for a pull request comes from a Mac of the maintainer. `just mac-proof` checks the commit that is checked out, and refuses when a file is changed or new. It runs the lint, the full test suite with the script suites, the version check, the installer test, and the acceptance here and over SSH. A check that fails hides no later one. At the end it prints the commit and the numbers for the pull request. A new commit needs a new proof.

`mac-proof` needs `just`, `cargo-nextest`, Zig 0.16.0 and tmux, and `APOLLO_TEST_CORE` with the folder of the apollo-core commit that `checks.yml` names; `scripts/build-test-core.sh` builds it. It uses the installed tmux only on a private socket, never your tmux server. The output of all checks is in `target/mac-proof.log`.

On Unix, `just check` includes the Windows cross-check. Use an existing SDK through `LIBGHOSTTY_VT_WINDOWS_LIBC`, or run `just setup-windows-cross` with the license holder’s approval. Do not silently accept licenses or install shared toolchains. A cross-build is not a native runtime test. Run only one heavy Cargo gate per machine, and do not let simultaneous worktrees overwrite the same target binaries.

For user-visible changes, run the real CLI or TUI in a disposable session and the Apollo-feature tests. `scripts/apollo-accept.sh` and `scripts/apollo-screenshots.sh` use `scripts/apollo-env.sh`. They need a folder with `apollo-core` (`--core DIR` for the first, the second argument for the other), else they take it from `APOLLO_TEST_CORE` or `PATH`, and they start a core of their own here and on the fake SSH host. Every tmux call goes through `tm` on its private socket. Never touch the operator’s config, sockets, SSH files, tmux server or launchd jobs. Generate tracked screenshots with the capture script and pass its privacy gate before copying images. tmux keeps no images, so the script runs the client under `scripts/apollo-graphics-host.py`. That host answers the Kitty graphics query, records the images the client places, and the renderer draws them over the captured text. Demo text uses Rec Mono St.Helens in regular, bold, italic and bold-italic faces, with a 0.6-em cell width. Private-use icons use Symbols Nerd Font Mono. Menlo and Apple Symbols give the few signs that St.Helens lacks. The script requires these installed faces and stages copies in its temporary directory. The rasterizer takes them through Fontconfig and sees no other font; on macOS its default, CoreText, would take another font for the upright faces without a word. The script stops when no staged face has a sign. Normal text in a picture, such as the title of `assets/og-card.png`, uses Rec Sans Mt.Baker. Look at the final PNGs.

## Review and merge

Every pull request must link to an issue. Use `Fixes #123` or `Closes #123` when it fully resolves that issue; use `Refs #123` for partial or related work. Close completed issues when the fixing PR merges, without waiting for a release. Keep unfinished issues open. Track release publication separately; a closed issue does not mean a published version.

Start from current `origin/master`; use a separate worktree for concurrent work. Keep unrelated changes out and state dependencies. Use lowercase conventional commit subjects, no emoji or AI co-author trailer. Propose the subject before committing and include `refs #123` in its body. Push only the task branch, after checking the diff for scope and secrets.

When push and PR creation are authorized, check the diff for scope and secrets, then push a coherent task commit and open an issue-linked draft PR early. Hosted CI can run alongside local verification and review. List pending checks and keep the PR draft until local verification and review finish. Do not claim unfinished work is done. All final review, exact-head CI, merge and release gates still apply.

PRs include scope, issue, commands run, outcomes and remaining limits, plus milestone and labels. Keep issues updated and distinguish local tests from hosted CI. A draft can request review; it is not release approval. Guide changes also go through a PR.

Before remote writes, verify the fetch and push URLs, `gh auth status`, the target repo and live account permission. A local Git author name is not proof of permission. Never push to the upstream repository. Merge or release only when the task requests it and the account has permission. Opening a PR does not authorize releases, tag moves or permission changes.

Wait for successful required checks on the exact reviewed head. Missing, pending, failed, cancelled or skipped required jobs block merge; an older head’s results do not carry over. Never bypass branch protection, disable a gate or use an admin override. After merge, verify default-branch CI and [Wiki Publication](Wiki-Publication) for the merge SHA, including its logged source SHA. An unchanged Wiki may be a successful no-op.

## Engineering contracts

- Keep `AppState` and `PaneState` testable without a PTY. Terminal handles, async tasks and processes belong to runtime objects. Compute geometry and mutations before rendering; rendering only draws.
- Every `apollo` process runs the shared state itself, in `src/server/` and `src/app/`; `src/engine.rs` starts it. What all windows and commands must agree on is in apollo-core. Put shared session facts there and in the public API when practical. Keep selection, sidebar layout, mouse state, overlays and paint in the client. Never use a preview or pending focus request as a keyboard-input target.
- Never upload a program over SSH. Install apollo-core over SSH only in the guided setup, after the person confirmed the exact command.
- Keep generation-1 codecs, enum tags, fixture digests and method shapes immutable. New JSON fields must be optional or have field-specific defaults. Negotiate a new method or codec for incompatible changes. Test old readers and servers; do not rewrite fixtures to bless breakage. An optional action’s failure affects only the requesting client.
- Keep OS-specific implementation in `crates/apollo-app/src/platform/` behind compile-time gates. Log with `error!`, `info!` or `debug!` of `tracing` and one text of your own; `src/logging.rs` has the rules, and a test fails when code goes around them. Avoid production `unwrap()`, and prefer existing dependencies, helpers and UI patterns.
- Take out code that nothing uses. `just lint` fails for it, also for what is public in `ghostty-vt`, and for a dependency without use. `scripts/dead_code.py` looks at both crates as one program. When only one system or only tests need the code, write `expect(dead_code, reason = "...")`, or list the name in `FOR_TESTS` of that script. `allow(dead_code)` is only for the helpers in `tests/support/`.
- On render, layout, detection, PTY and fanout paths, count work per event, pane and attached client. Avoid I/O and terminal locks for presentation work; preserve hidden-pane early exits. For a changed hot path, run `just bench-render-scale` at fixed geometry with one and at least 15 populated panes. `APOLLO_RENDER_PROF=<file>` writes counts and times of drawing to a file each second. Keep deterministic correctness tests alongside measurements.
- A popup or an overlay belongs to one window. Its terminal has the labels `tui.popup` and `tui.window`, and is not in the layout. The window ends it when it closes. After a killed window, the next Apollo process on that core ends it. Never start such a program, or any other command that must run once, inside `App::change_layout`: a change runs again when somebody else changed the layout meanwhile.
- Each open window tells about itself in the document `apollo.window.<id>`, in the memory of the core that it works for: `shows` (terminals), `focused`, `used_ms`, `rings`, `off_for` and `expires_ms`. The Apollo app writes the same fields. `off_for` has the kinds of agents, such as `claude`, for which the window makes no sound and shows no notification of the system or terminal. A window never gives a size to a pane that another client made or sized, until it shows that pane. One window rings for all: of those with `rings` and without the kind of the agent in `off_for`, the one with the focus, or else the one used last. After a new connection to core, a window decides about alerts 2 seconds after its own document is there again, so that the other windows are back too.
- For restore or identity changes, exercise adversarial workspace/tab/pane state and existing invariant helpers. A saved alias is not a process or resume command: restore only when the agent kind and any saved native session reference match live evidence in that pane.
- apollo-core finds agents and reads their screens, with the rules of the crate `apollo-agents`. Apollo takes the agent and its state from the record of the terminal. One window at a time, the holder of the lease `windows`, keeps the documents `tui.agent.<terminal>`, names, and how agents start again (`src/app/leading.rs`). Change a rule in apollo-core. Here, test real idle, working and blocked transitions in a disposable session.
- What is known about agents is in the crate `apollo-agents`: the list, how to find them, the rules for their screens, their hooks, and how they come back. It reads no file and calls nobody. `src/integration` writes the hooks on this computer, `src/detect` gives it processes. Hooks need only apollo-core, no program of Apollo. See [Agents](https://github.com/apollo-dev-tools/apollo-core/wiki/Agents).
- Commands and hooks of plugins run through the crate `apollo-hooks` of apollo-core. Its script runs them on the computer that the plugins are on, for Apollo TUI and the Apollo app. `src/plugin_hooks.rs` gives it the hooks of the installed plugins, and `src/app/plugins_on_core.rs` notes what this process did. A process that changes the layout notes its events before the change and settles them after it. When core told that no hook is for them, it notes nothing. After the change it makes sure that this was still so, by news of core that come anyway, and otherwise notes them then. A window does the rest for hooks in `src/app/hooks_beside.rs`, beside the main loop and in order. See [Hooks](https://github.com/apollo-dev-tools/apollo-core/wiki/Hooks).
- The conversation of an agent and how it starts again are only on the labels of its terminal, and core decides who keeps a conversation. The document `tui.agent.<terminal>` has only what Apollo TUI alone needs: the kind and process of the agent, how often it began another conversation, its own title, its hook and its launch.
- Preserve vendor history, licenses and notices. Record each libghostty-vt patch, reason, base, verification and removal condition in `vendor/libghostty-vt.patches.md`. Verify retained patches still reverse-apply after a vendor update.
- `THIRD-PARTY-NOTICES` has the license text of everything built into `apollo`. After a change of `Cargo.lock`, run `just notices` and commit the file. CI fails when it is not current. For Ghostty, Zig, Rust and cargo-zigbuild, see `packaging/notices/README.md`.

## Repository and crate layout

Apollo uses a virtual Cargo workspace at the repository root with shared metadata and dependencies in `Cargo.toml`, matching SonicTerm’s folder and crate conventions:

- `crates/apollo-app/` — the `apollo` package (the program `apollo`, `src/`, `tests/`, `build.rs`). Keep OS-specific code under `crates/apollo-app/src/platform/` and unit/integration tests alongside the owning crate.
- `apollo-layout`, `apollo-agents` and `apollo-hooks` come from crates.io, in the versions that `Cargo.toml` names. Their code is in the repository of apollo-core. They are the layout, the knowledge about agents and the hooks of plugins that Apollo TUI and the Apollo app share: see [Layout](https://github.com/apollo-dev-tools/apollo-core/wiki/Layout), [Agents](https://github.com/apollo-dev-tools/apollo-core/wiki/Agents) and [Hooks](https://github.com/apollo-dev-tools/apollo-core/wiki/Hooks). Change them there first, then the version here.
- `crates/ghostty-vt/` — the `ghostty-vt` binding crate for the vendored `libghostty-vt` runtime.
- `assets/`, `packaging/`, `schema/`, `skills/`, `scripts/`, `vendor/`, `wiki/` — repository-level assets, license texts of what is built in, public API schema, bundled skill, maintenance/acceptance scripts, vendored sources/patches, and documentation. `schema/apollo-methods.tsv` names the command and a test for every method of the API; a new method needs a line there.
- Add a new crate under `crates/` only when it owns a distinct responsibility or dependency boundary; do not invent empty wrapper crates. Keep root `install.sh` and `install.ps1` as the user-facing installers.

## Documentation contracts

`wiki/` is the only documentation source. Root READMEs introduce Apollo; `AGENTS.md` is the short working guide. Keep plans, specs, reviews and experiments in ignored local files, not a second tracked docs tree.

- Change flat English `Page.md` and Simplified Chinese `Page-zh-CN.md` pages together, with matching heading depths, examples and facts. Begin with reciprocal language links. Other Wiki links stay in the reader’s language and use bare page names, not `.md` paths. Use short sentences and equivalent Mermaid diagrams.
- Generate `_Sidebar.md`, Home navigation and keybinding tables; do not hand-edit them. List every page once per language, English expanded and 简体中文 collapsed, grouped by reader task. Each Home lists its language’s other pages.
- After page-set or title changes run `python3 scripts/check-wiki.py --write`, then `python3 scripts/check-wiki.py`. For navigation or publishing changes also run `python3 -m unittest scripts.test_check_wiki` and `bash scripts/test-publish-wiki.sh`.
- Check READMEs with `sh scripts/check-apollo-docs.sh`; preserve locale links, root-relative image paths and the closing upstream credit.
- The published Wiki mirrors `wiki/` on `master`. Never edit it directly or store a publishing token. Verify the resulting revision and representative links in both sidebar language sections as described in [Wiki Publication](Wiki-Publication).

## Release verification

Use only new canonical `vX.Y.Z` tags, for example `v0.2.0`: three decimal numbers without leading zeroes, extra prefixes or suffixes. Confirm [Install](Install) and the release workflow at the candidate commit support this format; otherwise stop. Never retag or alter historical tags, releases, checksums or download links. A workflow dry run is not a release.

Release only a reviewed commit on `origin/master` with all required checks successful on that SHA. Use Apollo’s workflow, never upstream channels. The release gate and the builds run side by side; nothing is published until all of them pass. The rules for agents are tested in the repository of apollo-core.

Verify tag, version and embedded identity of the binary. Each archive contains exactly `apollo` for its platform (`apollo.exe` on Windows), `LICENSE`, `NOTICE` and `THIRD-PARTY-NOTICES`, and appears in `SHA256SUMS`. CI generates the release description; do not track or upload separate release notes. It has `What's new`, `Downloads`, `Resolved issues`, `Changes since vX.Y.Z` and `Verification`. `What's new` is the description of the milestone with the name of the tag: write it before the tag, in plain sentences and without headings, and name the apollo-core that is needed. A lookup that fails stops the release. Report publication only after verifying the GitHub Release and assets.

## Cleanup

Remove task-owned temporary files, build outputs, caches and stopped processes when the task ends. Preserve tracked files, user files, shared caches and uncertain ownership; never use broad cleanup to make the tree look clean.

After merge, fetch the base and inspect Git status, worktrees and active sessions. Confirm squash/rebase merges through PR metadata, not ancestry alone. Remove only clean, inactive merged task worktrees and branches, then prune stale worktree and remote-tracking references. Return to the updated base when safe. Preserve uncommitted or unmerged work, stashes, active sessions and locks, unrelated files and shared processes. Report what was removed and why anything remains; ask if ownership or safety is unclear.

## Agent entry points

[AGENTS.md](https://github.com/apollo-dev-tools/apollo-tui/blob/master/AGENTS.md) is the concise agent guide and links these detailed contracts. [CLAUDE.md](https://github.com/apollo-dev-tools/apollo-tui/blob/master/CLAUDE.md) loads it for Claude Code. [CONTRIBUTING.md](https://github.com/apollo-dev-tools/apollo-tui/blob/master/CONTRIBUTING.md) explains how to propose a change. These files do not grant GitHub permissions.
