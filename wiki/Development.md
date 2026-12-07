# Development

[简体中文](Development-zh-CN)

## Contribute to Apollo

AI agents and people use the same process. Search for an existing issue, choose a milestone and labels, then work on a feature branch. A contributor without write access can submit a pull request from their own fork. The target is `ForYouzi/apollo-tui`, not the upstream project.

## Verify a change

Use `just test` for the main test suite and `just check` for the full local gate. On Unix the latter also checks the Windows target and needs an installed SDK. A cross-build is not a native runtime test. For a visible change, use a disposable session and run the real client. Report the exact commit, commands, results and any checks not run.

## Review and merge

Link the pull request to its issue. Wait for successful required checks on the reviewed head before merge. A pending, missing, failed, cancelled or skipped required job is not a pass. Review results on an older head do not apply after another push. After merge, verify the default-branch checks and [Wiki Publication](Wiki-Publication) for the merge commit.

## Agent entry points

[AGENTS.md](https://github.com/ForYouzi/apollo-tui/blob/master/AGENTS.md) is the canonical agent guide. [CLAUDE.md](https://github.com/ForYouzi/apollo-tui/blob/master/CLAUDE.md) loads it for Claude Code. [CONTRIBUTING.md](https://github.com/ForYouzi/apollo-tui/blob/master/CONTRIBUTING.md) explains how to propose a change. These files do not grant GitHub permissions.
