---
name: apollo
description: "Control Apollo, a terminal multiplexer for coding agents. Use only when the user explicitly mentions Apollo or asks to use Apollo to inspect or control panes, tabs, workspaces, commands, or another agent. Do not use merely because a task could benefit from a background terminal, delegation, or parallel work. Requires APOLLO_ENV=1."
---

# Apollo

Apollo organizes terminals into workspaces, tabs, and panes, recognizes coding agents running inside panes, and exposes the current session through the `apollo` CLI.

Before issuing any control command, verify that this agent is running inside an Apollo-managed pane:

```bash
test "${APOLLO_ENV:-}" = 1
```

If the check fails, say that you are not running inside Apollo and stop. Do not inspect or control the focused Apollo session from outside Apollo.

The check also fails in a pane on another machine that Apollo shows: programs there get no `APOLLO_*` variables.

When the check passes, the `apollo` binary in `PATH` talks to the current session. Programs run in `apollo-core` and go on when every window closes, so most commands need no open window. Use it to inspect neighboring work, create terminal layout, start agents and commands, read output, and wait for state changes.

## Learn the current CLI

The installed binary is the authority for command syntax. Start with:

```bash
apollo --help
```

Then print the relevant command group by running the group without a subcommand:

```bash
apollo agent
apollo pane
apollo workspace
apollo tab
apollo worktree
apollo terminal
apollo notification
apollo integration
apollo session
apollo machine
apollo plugin
apollo team
apollo api
```

Do not run bare `apollo` for discovery; it launches or attaches the TUI. Do not probe a mutating nested command by omitting arguments. Commands such as `apollo workspace create` are valid with defaults and will execute.

Most control commands return JSON. Read identifiers and state from those responses instead of predicting them.

## Understand layout, panes, and agents

Choose the primitive that matches the job:

- Workspace, tab, and pane topology organize terminal locations.
- Pane commands control raw terminals, shells, tests, servers, input, and output.
- Agent commands control the recognized coding agent currently occupying a pane.

A pane exists whether or not it contains an agent. `agent start` requires an existing available shell pane and never creates, splits, or moves layout. Use pane commands for ordinary processes. Use agent commands when Apollo must validate agent identity or interpret `idle`, `working`, `blocked`, `done`, and `unknown` lifecycle states.

Agent commands accept either a unique live agent name or the pane ID currently hosting that agent. They do not accept bare agent-kind labels. An agent without a pane has only a terminal ID, such as `t7`: `agent list` shows background agents under `detached_agents`, and agents that other agents started with `apc run` under `children`. `agent rename`, `interrupt`, `reattach`, and `stop` take that ID. `agent get`, `read`, `prompt`, and `wait` need a pane; use `apc read <id>` and `apc send <id> <text>` instead. Apollo custom names are exact, case-sensitive, nonblank single lines of at most 1024 UTF-8 bytes; spaces, punctuation and Unicode are allowed, but control characters and pane IDs are not. Names must be unique among live named agents. A name stays with the pane's terminal. It is hidden when that agent exits or another kind of agent takes over, and comes back when the same kind of agent runs there again, with the same conversation if it is known. Another agent can take a hidden name meanwhile. Suspending an agent with Ctrl+Z and running a non-agent command preserves its identity while the exact process remains alive. This does not preserve the original identity across another recognized agent taking over. A retained identity does not mean the agent is in the foreground; inspect the pane before sending input.

`idle` and `done` normally indicate the agent is ready for input; neither guarantees that an unfamiliar approval dialog was recognized or that a retained agent is in the foreground. `done` means that nobody saw the finished work yet; it becomes `idle` as soon as one window with the focus shows its tab. All windows and commands agree on that. Explicit focus commands mark the target seen, while reads do not. Antigravity and Grok can be idle while background tasks or subagents keep running, so a settled-state wait is not proof those jobs have finished. `blocked` means Apollo recognized an approval or question UI, or that the agent reported an error. `unknown` means an agent is present but Apollo cannot classify it confidently; it does not prove completion.

## Use IDs and caller context

Public IDs are opaque stable handles:

- workspace: `w1`
- tab: `w1:t1`
- pane: `w1:p1`

Closed tab and pane IDs are not reused. Closing a pane or tab ends its programs; `apollo tab close <tab-id> --keep-agents` or `apollo agent detach <target>` keeps an agent running in the background. A pane moved into another workspace receives a new workspace-qualified pane ID. After `pane move`, continue with `.result.move_result.pane.pane_id` or the live agent name. The old value is reported as `.result.move_result.previous_pane_id`; only the moved process's inherited caller context keeps resolving that old ID, so do not use it as a general agent target.

Apollo injects the caller's context into each managed pane:

```bash
printf '%s\n' "$APOLLO_WORKSPACE_ID" "$APOLLO_TAB_ID" "$APOLLO_PANE_ID"
```

Prefer `--current` when a pane command should target the calling pane. An omitted `pane split` target uses the calling pane when `APOLLO_PANE_ID` is available, otherwise the focused pane. Other commands may use the UI-focused pane, which can belong to the user or another client.

Discover live state with:

```bash
apollo workspace list
apollo tab list --workspace "$APOLLO_WORKSPACE_ID"
apollo pane current --current
apollo pane list --workspace "$APOLLO_WORKSPACE_ID"
apollo agent list --current
```

For “list agents in this workspace,” always use `agent list --current`, or `agent list --workspace <verified-workspace-id>` for an explicit scope. Never substitute a global native harness session list. A missing caller context is an error, not permission to fall back to all agents. With no scope flags, `agent list` intentionally lists the whole session. Apollo custom names are the primary agent names; native session names are separate optional metadata.

Creation responses expose the IDs to use next. `workspace create` returns `.result.workspace`, `.result.tab`, and `.result.root_pane`. `tab create` returns `.result.tab` and `.result.root_pane`. `pane split` returns the new pane as `.result.pane`.

IDs and live agent names are scoped to one session. Two saved SSH machines can both have `w1:p1` or an agent named `reviewer`. Selecting a machine in the TUI does not retarget commands running in your pane: without `--machine`, they still use the session of your pane.

To control a saved SSH machine, use the same global prefix for discovery and every later command:

```bash
apollo --machine <name-or-id> agent list
apollo --machine <name-or-id> pane list
apollo --machine <name-or-id> agent prompt <remote-agent-name> "Reply with your current status." --wait --timeout 120000
```

The selector must be the name or ID of an enabled saved machine, as `apollo machine list` shows them, not an arbitrary SSH hostname. Commands use that machine's session without an open window. Do not combine `--machine` with `--session` or `--remote`. Discover IDs on that machine; inherited local IDs and `--current` do not identify remote panes.

The remote machine needs only `apollo-core`, not Apollo. A command starts core there if it does not run yet. It never installs anything and never falls back to Local. Local configuration, session management, installation commands, and `agent attach` are not forwarded. Remote worktree paths must be absolute, `~`, or start with `~/`; plugin link paths must be absolute. A connection failure does not prove a mutation was not applied: inspect remote state before retrying.

`apollo machine list` lists saved machines, not a cross-machine pane inventory; add `--json` for scripts. Only add, edit, rename, remove, enable, disable, or update machines when the user asks. Removing, disabling, or updating a machine does not stop what runs there. Interactive `machine add` may ask the user to pick one of the sessions that run there; non-interactive setup uses the default session unless `--remote-session` is explicitly supplied. Use `apollo machine status [<name-or-id>] --json` to diagnose a failing machine. `apollo machine reconnect` needs the user to complete SSH authentication in their terminal; do not run it for them. `--progress json` on `machine add`, `machine edit` and `machine reconnect` serves programs that pass SSH's questions to a person: never use it to answer a password, trust a host key, or approve an install yourself. When `apollo-core` is missing or too old there, setup names the install command and saves nothing; do not run it without the user's consent.

## Start and coordinate an agent

Default to a sibling pane in the current tab and the current working directory. Do not create a workspace, tab, worktree, or different cwd unless the user explicitly requests that topology or location.

Honor a direction requested by the user. Otherwise inspect the caller pane:

```bash
apollo pane layout --pane "$APOLLO_PANE_ID"
```

Split a wide pane to the right and a narrow or tall pane down. Avoid repeated same-direction splits that create unusably narrow columns or short rows. Keep the user's focus in the calling pane and explicitly preserve the caller's working directory:

```bash
apollo pane split --current --direction right --cwd "$PWD" --no-focus
```

Replace `right` with `down` when appropriate. Read the new pane ID from `.result.pane.pane_id`.

An available shell pane must be at its interactive prompt, with the shell itself in the foreground and no foreground command, editor, or agent running. Start a supported agent in that pane with a useful unique name:

```bash
apollo agent start reviewer --kind codex --pane <returned-pane-id>
```

Use the kind requested by the user. Run `apollo agent` to inspect the installed kind list and options. Pass native agent arguments only after `--`:

```bash
apollo agent start reviewer --kind codex --pane <returned-pane-id> -- <agent-args...>
```

A successful `agent start` returns only after Apollo detects the expected agent in the same pane and considers it ready for interactive input. If the agent is blocked during startup, the command returns `agent_not_ready` immediately. The agent still runs in the pane, but the name is free again, also when the start fails or takes too long. Use the pane ID for `agent read` and `agent send-keys` then, and wait until the agent becomes idle before prompting it; `agent rename <pane-id> <name>` names it. Startup defaults to a 30-second timeout.

Submit work through the agent surface:

```bash
apollo agent prompt reviewer "Review the current diff and report only actionable findings." --wait --timeout 120000
```

`agent prompt` honors the pane's live bracketed-paste mode and sends text followed by encoded Enter as one ordered submission. It reports successful submission only after both have been written; that alone does not prove the agent started a turn. For Codex on Windows, Apollo sends a paste boundary before Enter so submission does not depend on prompt size. It rejects an agent already waiting at an approval or question dialog with `agent_blocked` before sending any input. An agent that is `blocked` because it reported an error still takes a prompt. Inspect the blocked UI and ask the user before answering it. For normal agent work, `--wait` is enough: it waits for the first settled `idle`, `done`, or `blocked` state. Do not repeat those defaults with `--until`.

With `--wait`, a prompt sent from a non-working state must produce observed `working` or `blocked` activity. After submission, Apollo waits up to five seconds for that activity; unrelated `idle`, `done`, or session changes do not satisfy this gate. It returns `agent_prompt_stalled` if no activity is observed, or `timeout` if the caller's timeout expires first. The caller timeout includes submission time. Without a timeout, the settled-state wait is indefinite after activity is observed. This wait tracks lifecycle state, not an individual turn; if the agent is already working, completion of the active turn may satisfy it.

Use `--until` only for a state-specific workflow, such as waiting for an already-running agent to request input:

```bash
apollo agent wait reviewer --until blocked --timeout 120000
```

Without `--until`, standalone `agent wait` uses the same settled-state defaults as `agent prompt --wait`.

To stop an agent's work without closing it, run `apollo agent interrupt reviewer`. It does not wait until the agent has stopped.

Use logical keys for interactive agent UI controls:

```bash
apollo agent send-keys reviewer esc
apollo agent send-keys reviewer ctrl+c
```

Apollo validates all keys before writing any bytes. Read the result through the resolved agent:

```bash
apollo agent get reviewer
apollo agent read reviewer --source recent-unwrapped --lines 120
```

If a wait fails or returns `blocked`, inspect `agent get` and `agent read` before deciding what input to send. A timeout or stalled response does not prove the prompt was never delivered; do not blindly submit it again. Use the pane surface only when raw terminal control is intentional.

## Run an ordinary command in another pane

Create a sibling pane with the same geometry rule, preserve the caller's working directory, and keep user focus unchanged:

```bash
apollo pane split --current --direction right --cwd "$PWD" --no-focus
```

Read the new pane ID from `.result.pane.pane_id`, then run and inspect the command:

```bash
apollo pane run <returned-pane-id> "just test"
apollo pane wait-output <returned-pane-id> --match "test result" --timeout 120000
apollo pane read <returned-pane-id> --source recent-unwrapped --lines 120
```

`pane run` queues command text and Enter together; success acknowledges admission, not command execution. A program that reads whole lines, such as `cat`, `read` or a plain `sh`, gets at most 1023 bytes of a line on macOS and 4095 on Linux. `pane run`, `pane send-text` and `agent start` refuse a longer line for it with an error and type nothing. Shells with line editing and agents have no such limit. Wait for the interactive shell prompt before you try again. `pane wait-output` searches the selected snapshot immediately, so output that already exists can match. Use `--match <text>` for a literal substring or `--regex <pattern>` for a Rust regular expression. Omitting `--timeout` allows an indefinite wait.

Use the read source that matches the task:

- `visible`: the currently rendered viewport.
- `recent`: recent rendered output, including soft wraps.
- `recent-unwrapped`: recent output with soft wraps joined; prefer it for logs and transcripts.
- `detection`: the plain-text bottom-buffer snapshot used for agent detection.

Use `--format ansi` when colors and terminal styling are evidence. Otherwise use text.

`--lines` asks Apollo for more rows from the pane's available screen and host scrollback. Alternate-screen rows do not enter ordinary host scrollback. For supported idle agents, Apollo can collect application-owned history and restore the viewport afterward, but not every application or response can be recovered this way.

If a larger recent read still does not reveal the completed response, ask the agent to write it as Markdown in a temporary directory and reply only with the file path, then read that file on the same machine. Use this only as a fallback; do not request file output in the initial prompt.

## Safety and coordination rules

- Use `--no-focus` for background work unless the user asked to switch context.
- Use `--current`, an explicit pane ID, or a unique agent name. Do not rely on another client's focused pane.
- Parse IDs from JSON responses. Do not derive them from sidebar order or examples.
- Do not close workspaces, tabs, panes, or sessions you did not create unless the user explicitly asked. Ordinary CLI/API closes do not inherit the TUI's last-pane confirmation. `workspace close --group` closes the primary workspace and its linked worktree workspaces; never add it merely to bypass `workspace_group_close_required`.
- Use `--trust-repository` only after the user has verified the repository. It grants per-request Git trust; it is not a routine retry for a failed worktree command.
- Apollo and apollo-core have versions of their own. `apollo status` shows both. A missing method is not permission to stop or update core.
- Never run `apollo server stop` from an active session unless the user explicitly intends to end every pane of the session, including yours.
- Never kill Apollo or apollo-core. Use a named session, `apollo --session <name>`, for experiments that need a core of their own.
- API errors are JSON on stderr with exit status 1. CLI syntax errors exit with status 2.
