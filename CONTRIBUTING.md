# Contributing to Apollo TUI

Apollo welcomes AI agents and human contributors. A useful PR explains what changed, why it belongs in Apollo, and how someone else can verify it. AI authorship is not a reason to reject a contribution; it is not a substitute for review either.

1. Search Apollo’s open and closed issues. File a reproducible bug or a feature request with an observable outcome. Pick the appropriate milestone and labels. For a large change, agree on scope before implementation.
2. Work on a feature branch. If you have write access, push the branch to `apollo-dev-tools/apollo-tui`; otherwise work in your own fork and target Apollo’s `master` with your PR. Do not send Apollo changes upstream.
3. Add a failing test or an objective acceptance check. Verify the fix and report the commands you actually ran. For a TUI change, show it in a real, isolated session. A platform you did not run is not a passing platform.
4. Update English and Simplified Chinese wiki pages together when behavior changes. Run `python3 scripts/check-wiki.py`; changes to titles or navigation also need `--write` first. Do not edit the published wiki.
5. Open a focused PR linked to an issue. Use `Fixes #123` or `Closes #123` when the PR fully resolves it; use `Refs #123` for partial or related work. Close completed issues when the fixing PR merges, without waiting for a release. Keep unfinished issues open and track release publication separately. Use a lowercase conventional title, describe the evidence and disclose any failures. Use draft status for work that still needs validation. Never merge around a failing or missing required check.

Read [AGENTS.md](AGENTS.md) for repository permissions, engineering contracts, test commands, release tags and cleanup. Claude Code loads the same guide through [CLAUDE.md](CLAUDE.md). For the publishing procedure see [Wiki Publication](wiki/Wiki-Publication.md).
