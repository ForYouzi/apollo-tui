# Usage

[简体中文](Usage-zh-CN)

## Start

Run `apollo` where your work lives. Your programs run in [apollo-core](https://github.com/apollo-dev-tools/apollo-core), a program that keeps terminals alive when every window closes. `apollo` looks for `apollo-core`, then for `apc`, in your `PATH` and in `~/.local/bin` (Windows: `%LOCALAPPDATA%\Programs\apollo-core`), and starts it when none runs. Another program that is called `apc` is never used. When core is missing or too old, Apollo says so in one line with the command that helps. For several separate sets of workspaces, see [Sessions](#sessions). The Apollo app shows the same workspaces and tabs; the page [Layout](https://github.com/apollo-dev-tools/apollo-core/wiki/Layout) of apollo-core says how they are kept.

Apollo TUI does not open in a terminal of the Apollo app, because both would give the same panes different sizes. It prints `Can't open Apollo TUI in the Apollo app. Open it in another terminal.` and ends with exit code 1. Commands such as `apollo agent list` work there.

## About Apollo

Press `prefix+p` and choose `About Apollo` for a snapshot of the active connection. Press `c` to copy the full report, including rows outside the window. Review it before sharing. `Copy sent` means Apollo sent the clipboard request. A terminal can block it. Press `Esc` to close.

Run `apollo about` for the local session or `apollo about --json` for scripts. Neither starts core. A missing or slow core does not prevent local diagnostics. Missing values appear as `Unavailable` or JSON `null`, not zero. Terminal size is unavailable when stdout is not a terminal.

The report shows the client version, build, channel, the version of core as `Server`, protocol compatibility and config health. Core has versions of its own. `version mismatch` means that the installed core is another one than the core that runs. System details describe the client OS, architecture, recognized shell and terminal, size and color support. Runtime counts cover workspaces, tabs, panes, attached agents (`Active agents`) and detached agents (`Background`). The report omits names of users, hosts and sessions, paths, raw environment values, configuration text and terminal contents.

## List agents and panes

`apollo agent list`, `apollo workspace list`, `apollo tab list`, and `apollo pane list` print tables when stdout is a terminal. The first column is the ID you can use in another command. A missing label or folder is shown as `-`. `workspace list` also shows the group of a workspace that [several machines](Several-Machines) have: it is the same on each of them.

Use `--json` on any of these lists for the full response. Piping or redirecting stdout also keeps the original JSON. `tab list` and `pane list` still accept `--workspace`. `apollo session list` is unchanged.

## Server commands

- `apollo server` starts core without a window, for example on a computer that you reach only by SSH. On Windows, `apollo server --allow-unelevated-clients` from an elevated terminal starts a core that ordinary programs of your account can use too; it gives them the rights of that core. It replaces the setting `[server].allow_unelevated_clients` of 0.5.8.
- `apollo server stop` ends what Apollo runs in core, without a question. Open windows close. Panes that belong to the layout come back at the next start, with new shells in the same folders.
- Core stops too, unless other programs have terminals in it, such as the Apollo desktop app. Then it goes on, and the command says so.
- `apollo server stop --all` stops core with everything in it. It lists the terminals of other programs first. In a terminal it asks before it ends them. In a script it doesn't ask.
- `apollo server reload-config` reads `config.toml` again in every open window. The command prints the mistakes in the file; a part with a mistake keeps its old settings.
- `apollo status` shows this program and core. It does not start core. `apollo status --json` prints the same for scripts: `protocol` is the protocol generation of core, and `server_binary_stale` means that core was updated on disk and the old one still runs. The fields `detached_server_daemon`, `surface_interest` and `capabilities.live_handoff` of 0.5.8 are gone.

Programs keep running while core restarts or updates.

## Sessions

A session is a core of its own, with its own terminals and workspaces. Two sessions share only the installed [plugins](#plugins). A name has 1 to 32 of `a-z 0-9 - _ .`; any other name is refused. Apollo uses the session in `APC_SESSION` when you name none.

- `apollo --session NAME` or `apollo session attach NAME` opens a window on a session. `--session NAME` also works with other commands.
- `apollo session list` shows every session of core as `running`, `stopped` or `unknown`. With `unknown`, the next line says why core can't tell. Add `--json` for scripts.
- `apollo session stop NAME` does the same as `apollo --session NAME server stop`.
- `apollo session delete NAME` deletes a stopped session with all that is in it: workspaces, terminals that wait to come back, documents and machines. The Apollo app shows the same workspaces, so they are gone there too. A session that runs is not deleted. A name that no session has is an error.

## Call the API from a script

Every method of the API works from the command line, also those without a command of their own:

```sh
apollo api call pane.edges '{"pane_id":"w1:p1"}'
apollo api subscribe '{"subscriptions":[{"type":"workspace.created"}]}'
```

`apollo api call <method> [json]` prints the answer as one line of JSON. An error goes to standard error with exit code 1. Wrong usage, or text that isn't JSON, gives exit code 2. `apollo api schema --json` prints all methods with their parameters.

`apollo api subscribe [json]` prints one line for each event. The first line says that the subscription began. Without parameters you get every kind of event that needs no pane. It runs until its output closes, or until the session stops.

It doesn't matter which window or command made a change: every subscriber hears it once. If a subscriber loses its connection to core, it compares the layout with the one it knew, and prints what changed. A pane that was opened and closed in between is not reported. `workspace.focused`, `tab.focused` and `pane.focused` come from each window for itself. `pane.scroll_changed` needs an open window that shows the pane.

No window has to be open. Methods about what a person sees, such as `pane.focus`, go to an open window. Without a window, `pane.scroll` and `pane.edit_scrollback` answer `no_window`. `pane.list` leaves out `scroll` for a pane whose history it did not read; `pane.get` always has it. `api call` answers `unknown_method` for any other method.

## Plugins

A plugin is a folder with an `apollo-plugin.toml`. `apollo plugin install OWNER/REPO` gets one from GitHub, and `apollo plugin link FOLDER` uses a folder of yours. All sessions share the installed plugins. `plugin link`, `list`, `install`, `update` and `uninstall` also work while no core runs, and start none. Apollo keeps the list in `plugins/registry.json` in its settings folder; core has a copy.

- **Actions** run at once, in the background. An action goes on when its window closes.
- **Event hooks** run once for each event, also when no window is open: `apollo workspace create` runs the `workspace.created` hooks.
- **Start hooks** run once when a session begins. A session begins when core starts and no terminal has a program that ran before: after the computer started, or after `server stop`. When core restarts or crashes and the programs live on, start hooks do not run again. The rule is the same on another machine.

A script runs the hooks, in a terminal of core named `apollo-hooks`. No window shows that terminal. It is there while some plugin has a hook, and core starts it again when it dies. The Apollo app uses the same script for its mods. The page [Hooks](https://github.com/apollo-dev-tools/apollo-core/wiki/Hooks) of apollo-core has the events, the variables of a hook, and what happens when a window or the script dies in between: a hook that waits runs later, and one that began does not run again. Hooks that wait can be lost only when core itself ends.

`apollo plugin log list` shows the last runs with their output and exit code. Each session has its own runs, in the folder `apollo.hooks` beside the state folder of Apollo. The last 200 runs of each plugin stay for 30 days, with 64 KiB each of output and errors. Older runs go from time to time. At most 32 commands of plugins run at the same time in a session. A run ends when its command ends. A program that the command leaves in the background goes on, but what it prints later is not in the log.

A command of a plugin runs in the plugin's folder and gets these variables:

| Variable | What it holds |
| --- | --- |
| `APOLLO_BIN_PATH` | The path of `apollo`. Use it to call Apollo: `"$APOLLO_BIN_PATH" workspace list` |
| `APOLLO_ENV` | `1` |
| `APOLLO_PLUGIN_ID`, `APOLLO_PLUGIN_ROOT` | The plugin and its folder |
| `APOLLO_PLUGIN_CONFIG_DIR`, `APOLLO_PLUGIN_STATE_DIR` | Folders for its settings and data |
| `APOLLO_PLUGIN_CONTEXT_JSON` | Where it was started: workspace, tab, pane, folder, selected text |
| `APOLLO_WORKSPACE_ID`, `APOLLO_TAB_ID`, `APOLLO_PANE_ID` | The place it is about, if there is one |
| `APOLLO_PLUGIN_ACTION_ID` | For an action |
| `APOLLO_PLUGIN_ENTRYPOINT_ID` | For a pane of the plugin |
| `APOLLO_PLUGIN_EVENT`, `APOLLO_PLUGIN_EVENT_JSON` | For a hook: the name of the event, and the event as `apollo api subscribe` prints it |
| `APOLLO_PLUGIN_CLICKED_URL`, `APOLLO_PLUGIN_LINK_HANDLER_ID` | For a link |
| `APC_SESSION`, `APC_TERMINAL_ID` | The session of core, and the terminal of the pane |

`APOLLO_SOCKET_PATH` is gone. A script that wrote to the socket itself uses `apollo api call` instead.

### Plugins on another machine

A plugin works on the machine where it is installed. Put `--machine <name>` before the command: `apollo --machine office plugin install OWNER/REPO`, `plugin link /full/path`, `plugin list`, `plugin log list`. The files, the list and the runs are on that machine, and commands and panes of the plugin run there. Git has to be there to install from GitHub. 

Actions and hooks go on when the connection ends. The same script runs the hooks there, so they also run while no computer is connected. It needs only `apollo-core`. The core there also sees what an agent does that reports nothing itself, so its hooks run too. What it needs is in the folder `apollo.hooks` in the state folder there. A newer Apollo puts its newer script there, and an older one leaves that alone.

`apollo` is not on that machine, so plugins there use `apc`. Another program can have that name too, so `apollo-core` is safer: it is the same program. `APC_TERMINAL_ID` names the terminal of the pane. `APOLLO_BIN_PATH` leads to a program that only says this and ends with code 127.

| Here | There |
| --- | --- |
| `pane list`, `agent list` | `apc ls` |
| `pane read <pane>` | `apc read "$APC_TERMINAL_ID"` |
| `pane run <pane> <text>` | `apc send "$APC_TERMINAL_ID" <text>` |
| `pane send-keys <pane> <keys>` | `apc keys "$APC_TERMINAL_ID" <keys>` |
| `pane process-info` | `apc ps "$APC_TERMINAL_ID"` |
| `pane report-agent <pane> --state working` | `apc report working --terminal "$APC_TERMINAL_ID"` |
| `pane report-metadata` | `apc label "$APC_TERMINAL_ID" key=value` |
| `agent wait <agent>` | `apc wait "$APC_TERMINAL_ID"` |

There is nothing for workspaces, tabs, splits, focus and notifications.

## Workspace tree

Right-click an agent or terminal name in the sidebar to open its pane menu without changing focus. Choose `Rename pane` to change the terminal name. On an attached agent, choose `Rename agent` to change its Apollo name instead. The two names are independent. `Swap with focused pane` is available only for another pane in the same tab. Press `Esc` to cancel. For a row on another machine, switch to that machine first.

The desktop sidebar lists **Agents**, then **Terminals**. Each workspace group starts with a header row: a folder icon, then the workspace name in bold, with its original casing. An open folder means the group is expanded; a closed folder means it is folded. Click the folder to fold or unfold the group. A workspace with nothing to fold shows the open folder and has no fold target. The header is a lighter row, and the workspace name sits on it in a pill in the workspace color. The pill is bright for the workspace that holds the focused agent or terminal, dimmed for the others, and gray for a folded group without the focus. When the workspace is listed under both Agents and Terminals, only the pill above the focused entry is bright. The pills have slanted ends like the tabs. The ends are straight when `tab_caps` is off or the sidebar is narrow.

Agents and terminals are on a card below their header. Each has a thin edge at its left in the color of its workspace. The focused one has a wide edge and a light tint of the theme's accent color. An agent has two lines, as in the Apollo app: its name, then its status and for how long, such as `Working · 12m`. The status is `Needs you`, `Working`, `Done` or `Idle`. An idle agent is quieter than the others. [Names](#names) says what an agent is called. The title of a session that a person's name hides is in the [inspection](#inspect-an-entry).

When agents are sorted by priority, they are one list without workspace headers. An agent then has its workspace in front of its name, such as `Shop · Fix the login`. With a name that a person gave, the workspace is in the second line: `Working · Shop · 12m`. An agent in the background has two lines too, with its workspace in the second one.

A plain terminal has two lines: name and status, then command and duration. An agent never appears again as a plain terminal. Agent icons use their product's own color, for example orange for Claude Code. Products with a black or white logo, or without a known color, use the text color. Apollo adjusts a color only when it would be hard to read. Adjacent entries have no blank row between them. One plain blank row separates the Agents section from the Terminals heading. There are four workspace colors; more workspaces repeat them. Workspace colors and workspace folds are saved for each machine and stay the same after a restart.

Workspace colors match across both views. `>` and the selection highlight mark keyboard preview without redirecting input. Hover changes the row background only; the focused entry keeps its tint. The tint is gone while a menu or dialog takes your keys. The title of each section names the machine in a pill and counts its entries, for example `Agents`, `Local`, `2`. `Local` is this computer. With more than one machine, both sections start again for each of them. The title above the list follows the scroll position. Click the icon in the pill to fold the machine; it then keeps one title with `▸`, its agent count, and its most urgent state. Click the name to go to the machine. Right-click the name of another machine to [rename it](Remote#manage-machines); `Local` keeps its name. Machines without entries share the last row with their state, for example `lab ◐`. Words such as `reconnecting` show when all of them fit, and `+2` means two more machines; the `workspaces` view lists every machine. In the spaces list, a repository parent with worktrees shows the same folder before its name; click it to fold its worktree group.

### Group by machine or workspace

The sidebar lists what runs by machine or by workspace. Click its first heading, the one with `▾`, and choose `Machine` or `Workspace` below `Group by`. `prefix+m` switches directly, and the command palette has `Group by machine` and `Group by workspace`. Only the list changes: what is in front stays, and so do the tabs and all programs. Each window keeps its choice. Each list keeps its own scroll position and its own folds.

**By machine** is the default. Each machine has its own **Agents** and **Terminals**. The pill of the machine that is in front is the bright one.

**By workspace**, each workspace has its agents and then its terminals. What runs on another machine has the name of that machine at the right of its second line. The last row names the other machines.

When another machine is out of reach, its name has `◐`. After three seconds its entries are dim and say what they did last: `Was working · 5m`, `Needed you` or `Was running`. The time says for how long it is away. They stay where they are, and go only when a person disconnects that machine.

The same menu has the order of the agents: `In order` or `Priority`. By priority, the agents of all workspaces are one list with the most urgent one first.

### Inspect an entry

Terminal commands come from existing process observations and show only a safe executable name, never arguments or shell history. `Running:` is currently observed; `Last:` is the most recently observed completed command, with its frozen duration. `Command unavailable` means no reliable observation. Failed probes never imply completion. Short commands and shell builtins may finish between probes and are not a complete command history. Press `prefix+i`, select `Inspect sidebar entry` in the palette, or press `i` on a management-tree row to inspect full safe values without changing input focus. For an agent they include its native session name and, when that is missing, the reported title as `· reported: <name>`. `Session name unavailable` means that nobody reported one, and `Unnamed session` that the agent said it has none.

### Focus workspace

To show just one workspace in a window, right-click its workspace label and choose `Focus workspace`, or choose `Focus workspace` from the command palette for the current workspace. The filter applies to both sections. Tabs follow that window's active workspace. Click `All workspaces` in the header or choose it from the palette to remove the filter. If the workspace closes, the window shows a notice and returns to all workspaces. The choice is local to this window, not a saved session setting. Previous/next agent-or-terminal shortcuts (`prefix+Up` / `prefix+Down`) wrap among agents and terminals in this workspace (skipping folded workspaces); indexed agent bindings and the agent-only palette commands count only agents in this workspace.

While focus is pending, Apollo does not send typing or paste to the previous pane. Press `Esc` to cancel, or use your detach binding (default `prefix+d`). If focus cannot be confirmed, the window shows a notice instead of staying locked. Select `All workspaces` before following a notification outside this workspace or opening a worktree that changes focus.

To open two windows on the same session, run one command in each terminal, using existing workspace IDs or exact, unique names:

```sh
apollo --workspace 'Build team'
apollo --workspace w2
```

Apollo looks for the name on this computer first. When nothing has it there, it asks the other machines and waits up to 8 seconds until all have answered. When two different workspaces there have the name, Apollo says so and opens none. An ID is always one of this computer. A workspace with parts on several machines is shown with all of them, and you can go to each part.

Press `prefix+w` or click `workspaces` to open the management view of the same sidebar. Each machine has a row with its name in the same pill and its state on the right. A folded machine shows `▸` in place of its icon. This computer has a row too, also when it is the only one. Machines contain workspace bands; agents and plain terminals use the same two-line entries as the everyday view. Workspace pills, cards, edges and the tint of the focused entry match the everyday view. The selected row has `>` and the selection highlight. Priority order affects siblings, not workspace order. In the everyday view, a custom view keeps its order: each run of agents from one workspace gets a header. Workspace headers fold without redirecting input. When space permits, headers show reported branch and ahead/behind counts. Folded groups summarize agent count and urgency. Offline machines remain visible without stale children; an agent with a missing workspace has a warning and cannot receive focus.

Both views retain every identity line when height permits. Names are clipped by terminal cells; the status and its time stay whole. An ellipsis marks clipped text; inspection shows the full safe value. Core knows how long an agent has its status, so the time is right in a new window too. It is `<1m`, then minutes, hours or days: `12m`, `3h`, `2d`. Where core does not tell the time, the window counts from when it first saw the status and writes `≥3m`.

## Names

apollo-core says what an agent, its tab and its workspace are called. The Apollo app, `apc ls` and the messages between agents have the same names.

| In the workspace "Shop" | The agent is called |
| --- | --- |
| A new agent in `~/code/api`, in pane 2 | `Shop · api #2` |
| Its session has the title "Fix the login" | `Shop · Fix the login` |
| A person calls it "Backend" | `Backend` |

- **Agent:** the name a person gave it, its pane, or its tab when no other agent is in that tab. Else the workspace with the title of its session. Else the workspace with its folder and the number of its pane.
- **Tab:** the name a person gave it, else that of its first agent, without the workspace. With no agent in it, that of its first terminal, such as `api #2`.
- **Workspace:** the name a person gave it, else the folder of its first terminal. A worktree is called by its folder; the header shows its branch.
- **An agent without a pane** is called by its `--name`, else by the title of its session, else by its program.

Below a header or in a tab, Apollo leaves out the workspace: `api #2`. In the palette, in `apollo agent list` and in questions it shows the whole name. Until core tells a name, Apollo shows the name of the program. Commands take the names that a person gave, or IDs. They do not take a name that core worked out, since that can change and two agents can have the same.

## Agent names

Press `prefix+a` or run `Rename agent` from the palette to name the focused agent. To name a different agent without changing focus, open the tree with `prefix+w`, highlight the agent, and press `r`. Enter a name such as `Agent Hello`, or clear the field and save to get the [name that core works out](#names) again. On rejection the editor keeps your text. This works the same on another machine and on Windows. The machine of the agent must be on screen.

Names are case-sensitive and keep spaces, punctuation and Unicode exactly as entered. Use one nonblank line of at most 1024 UTF-8 bytes. Control characters, line separators and pane IDs such as `w1:p2` are not names. Names must be unique among live explicitly named agents. Quote a name with spaces in the shell:

```sh
apollo agent rename w1:p2 'Agent Hello'
apollo agent get 'Agent Hello'
```

If a target or new name looks like an option, put `--` **before the target**. For example, `apollo agent rename -- w1:p2 --clear` names the agent `--clear`; `apollo agent rename -- --clear New` renames that same agent to `New`. To remove its name instead, use `apollo agent rename w1:p2 --clear` (no separator). A target that looks like the ID of a pane or terminal, such as `w1:p2` or `t7`, always means that one, never an agent with such a name. For a terminal command where a name overlaps a terminal ID or agent kind, use the pane ID to select the intended agent.

Use `apollo agent list --workspace <id>` to list only one workspace, or `apollo agent list --current` from an Apollo pane to use that pane's live workspace. `--current` rejects missing caller context, remote targets and explicit session overrides. It follows moved panes instead of trusting an inherited workspace ID. A valid empty workspace returns no agents. Without either flag, the list remains global. JSON and table output use the same filter. Detached agents match their recorded origin workspace.

Run `apollo agent rename <pane-id> reviewer` to name an agent or `apollo agent rename <pane-id> --clear` to remove its name. Every window sees the change, and so do the desktop app and `apc ls`: the name is on the terminal in core. When another client gives an agent a name that is taken here, the agent gets it with a number, such as `reviewer 2`. The Apollo alias and native session name are separate; neither overwrites the other.

`apollo agent resolve 'reviewer'` returns the core, the terminal, incarnation and native session identity. Missing live evidence fails instead of trusting a restored reference. Renaming an alias preserves this identity; process or native-session replacement invalidates it. Resolution is not message delivery.

A trusted integration can report a known native title with `apollo agent session-name reviewer 'Native title' --seq 1`, or mark it unavailable with `--unavailable --seq 2`. The sequence must increase for that identity. Empty text means an unnamed native session. This reports metadata only; it does not rename Claude Code or Copilot, read private transcripts, or make a message arrive. The [inspection](#inspect-an-entry) shows it. The names in the sidebar come from core and do not follow it.

A name you assign to a live agent stays unchanged when you switch workspaces or that agent starts, clears, resumes or compacts a native conversation in the same terminal. Accepted session updates also update the saved name's session reference. Explicit rename or clear still works. When the agent ends, or another kind of agent runs in its terminal, the name is hidden. It is back when the same kind of agent runs there again, with the same conversation if one is known. Meanwhile another agent can take the name. Then both can show it, and commands find only the one that took it.

The same holds after core or the computer restarts. An empty shell is not an agent. This restores a name, not a process or conversation.

## Tabs

`tab_label` in `[apollo.ui]` is a template for each tab's label. Its tokens:

- `{number}`: the tab's number, which it keeps when an earlier tab closes;
- `{icon}`: the `tab_icons` entry for the focused pane’s agent, otherwise the `default` entry or nothing;
- `{name}`: the tab's position in its workspace, then its [name](#names), such as `2 docs #2`. `prefix+1` to `prefix+9` go to that position. A template with `{number}` gets the name alone;
- `{zoom}`: `tab_zoom_text` on a zoomed tab, else nothing. A template without `{zoom}` gets it appended at the end;
- `{status}`: `!` when the tab's agent is blocked, `*` while it works, a space otherwise.

The default template is `" {icon} {name}{zoom} "`, with Powerline caps and no `+` new-tab button. Until core tells the name of a tab, Apollo shows the name of its agent, else `Tab`. See [Configuration](Configuration) for every tab key.

## Move tabs and panes

The programs run on while you move them. Tabs and panes of [several machines](Several-Machines#panes-of-several-machines-in-one-tab) move the same way.

**One step.** `prefix+alt+h`, `j`, `k` and `l` move the focused pane one step left, down, up or right. It goes past the pane beside it, into the column or row beside it, or out of its own one. So two panes side by side can become one above the other. At the edge Apollo says so, such as `Already at the left`. A zoomed tab ends its zoom first.

**A tab into another tab.** The whole tab goes there with all its splits. Its name goes away. A tab with one pane gives the name that you gave it to that pane. A workspace closes with its last tab, and the yellow field says so before.

- With the keys: press `prefix+shift+t`, choose the tab, and press `Enter`. Apollo shows that tab with a yellow field where yours goes. The arrows choose the side and `Tab` chooses another pane, or all of the tab. `Enter` puts it there. `Esc` goes back to where you were.
- With the mouse: drag the tab onto a pane. The field marks the side nearest to the pointer. Hold the tab for half a second over another one to bring that to the front. `Esc`, or a drop on no pane, leaves all as it was. A drag along the tab bar sorts the tabs.

**A pane beside another pane.** Drag its row in the sidebar onto a side of the other pane. Or choose `Move pane...` in its menu or in the palette, then a tab and a side. `Move pane to new tab` gives it a tab of its own.

In a script:

```sh
apollo tab join <tab-id> --into <tab-id> [--target-pane <pane-id>] [--side left|right|up|down]
apollo pane move <pane-id> --direction left|right|up|down [--beside <pane-id>]
```

Without `--beside` the pane goes one step. When it can't, the answer has `"changed": false`.

## Start an agent

Type the name of an agent in a shell, or choose it from a list. The list opens with `Start an agent...` in the menu of a tab, with the same command in the palette, or with `prefix+shift+c`. It shows the agents that the shell of this machine finds, then the others in gray, which you can't choose. Type to search and select with `Up` / `Down`. `Enter` starts the agent in a new tab, and `Ctrl+w` in a new workspace with the folder of the current one. `Esc` closes the list. With other machines, `Left` and `Right` choose [where it starts](Several-Machines#start-something-on-a-machine).

![The list of agents to start: three installed ones, then the others in gray](https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/assets/screenshots/start-agent.png)

Apollo asks the shell of your settings each time the list opens, so it knows the programs that your shell knows. On another machine it asks the shell there. On Windows it looks in the `PATH` that new panes start with, whatever the shell, and not in what a PowerShell profile adds. Apollo starts the agent as soon as the new shell waits for a command. When something else runs there for 15 seconds, it types nothing and says so.

## Interrupt an agent

Right-click an agent that works and choose `Interrupt`, or press `prefix+shift+i` for the focused one. The agent stops what it does and waits for you, as if you had pressed its own key for this. There is no question first. The entry is only there while the agent works.

In a script, run `apollo agent interrupt <target>`. Every agent gets `Esc`. The answer says as `outcome` what came of it: `stopped`, `exited`, `still_working`, or `unknown` when the agent was not seen working.

## Background agents

Closing a tab normally stops every terminal in it. To close a tab while keeping its running agents alive in the background, use `--keep-agents`:

```sh
apollo tab close <tab-id> --keep-agents
```

Plain shell panes in the closed tab shut down as usual, while each agent terminal keeps running in core. Apollo looks for agents again before it closes anything. A terminal that it can't check in time goes to the background too. A program of this tab that is shown in a tab of another machine runs on, and a program of another machine that was shown here does too. A workspace that closes ends all that belongs to it, also what is shown elsewhere. `notes` in the answer says which ones these were.

A request to the API can limit what ends: with `"named": ["t5", "t7"]` in its `params`, nothing closes when another terminal would end too. `pane.close`, `tab.close`, `tab.detach_close`, `workspace.close` and `worktree.remove` take it.

You can also detach a single agent directly:

```sh
apollo agent detach <target>
```

A background agent rings and notifies like one in a tab that is not in front.

`apollo agent list` lists running background agents in a `BACKGROUND AGENTS` table (or under `detached_agents` in JSON output). Bring a background agent back into a tab or stop it at any time using its terminal ID, agent name, or original pane ID:

```sh
apollo agent reattach <target> [--workspace <id>] [--tab <id> --split right|down] [--label <label>] [--no-focus]
apollo agent stop <target>
```

In the TUI, right-click a tab with a running agent and choose `Close tab (keep agents)`, or run `Close tab (keep agents)` from the command palette. `Send agent to background`, `Bring back agent` and `Stop background agent` are [in the palette](Keybindings#command-palette) too. Detached agents appear in a `BACKGROUND` section at the bottom of the sidebar; click an entry or press `Enter` to reattach it, or right-click it to choose `Reattach`, `Rename agent`, `Interrupt` or `Stop`.

![A detached agent named benchmark in the BACKGROUND section below the terminals](https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/assets/screenshots/background-agents.png)

Saved sessions preserve detached agents alongside open workspaces, including when every tab has been closed. Live hooks and status updates continue reaching detached agents until they are reattached or stopped.

### Agents that agents started

An agent can start another one with `apc run`. That one has no pane. The sidebar shows it directly below the agent that started it, one step to the right and with `↳` before its icon. The same goes for the `workspaces` view, the palette and the other lists of agents. It stays there in every order, and moves along with the agent above it. When it needs you, both go up in the priority order. It never says `Done`. When it asks you something, Apollo tells you once, like any other agent: `<name> needs you`, with the workspace and tab where it was started.

![The agents tests and docs below builder, which started them; notes is kept as a tab](https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/assets/screenshots/agent-children.png)

Click it, press `Enter` on it or go to it with the keys for agents to look at it in a card over your tab. The bar of the card shows its name, its state and for how long. The panes behind it are dimmed and keep their size.

- All your keys, pasted text and the mouse in the card go to the program, so you type into its own input. `Esc` and `Tab` go there too.
- `prefix+x`, a click on `✕` or a click on the dimmed part closes the card. The agent goes on, and what you typed stays in its input.
- When the agent ends, the card says so and stays until you close it. Then `Esc` closes it too.
- Copy mode and resize mode are for panes. Close the card first, or keep the agent as a tab.

![The card over the tab with the screen of the agent tests, its state in the bar, and its own input](https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/assets/screenshots/agent-card.png)

![The agent asks something, the bar says Needs you, and the keys go to the program](https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/assets/screenshots/agent-question.png)

Right-click the entry or the bar of the card for more:

- `Keep as a tab` gives the agent its own tab in the workspace of the agent that started it. It then is an agent like any other, and lives on when that one ends. The key is `prefix+t` while the card is open. Right-click it and choose `Send back to ...` to undo this.
- `Interrupt` stops what it does now.
- `End` ends the agent, after a question. The key is `prefix+shift+e` while the card is open.
- `Rename agent` changes its name.

`apollo agent list` shows these agents in a `STARTED BY AGENTS` table with their terminal IDs and who started them (under `children` in JSON output). `apollo agent focus`, `rename`, `reattach` and `stop` take their ID or the name in the list.

When you close the agent that started them, the agents below it end as well, unless you kept them. While some of them work or wait for you, Apollo asks first, also before it closes their pane, tab or workspace. Commands don't ask, and neither does Apollo with `confirm_close = false`. One that lives on without the agent that started it is in the `BACKGROUND` section, and so are the agents below one that you keep there.

### Agents without a window

Agents run on, and commands about them work, when no window is open. The page [Agents](https://github.com/apollo-dev-tools/apollo-core/wiki/Agents) of apollo-core lists the agents that Apollo knows. `apollo agent list`, `get`, `read`, `prompt`, `wait`, `start`, `rename`, `detach`, `reattach` and `stop` need no window, and neither do the reports of hooks. Without a window, `apollo agent focus` changes where the next window opens, and the agent counts as seen.

Core 0.1.4 or newer finds out which agents run, and reads the screen of those that do not report their state. Nothing of Apollo has to run for that. An older core on this computer has to be updated first: Apollo says so and names the command. `agents = false` in the config of core turns it off, and `agents/<agent>.toml` beside that file changes the rules for the screen of an agent. See [Agents](https://github.com/apollo-dev-tools/apollo-core/wiki/Agents).

`apollo agent explain <agent>` says how an agent is and who says so: the agent itself, its hook, or core, which reads its screen.

Until 1.0.2 a program without a window, `apollo helper` in the terminal `tui-helper`, did this work. Apollo ends one that still runs when a window opens or a command about panes or agents runs.

Some work waits for a window. When several are open, one of them does it for all:

- A pane whose program ended while no window was open closes when the next one opens. Its hooks for the closed pane run then.
- An agent whose starter ended while no window was open gets its place in `BACKGROUND` when the next one opens. If core or the computer restarts before that, it does not come back.
- An agent that starts while no window is open comes back as a shell after a restart of core or the computer. Once a window opened while it runs, it comes back with its conversation.

An agent is `done` when it finished work that nobody saw yet, in any window. It is `idle` as soon as one window with the focus shows its tab. While no window is open, the tab that the next one opens with counts as seen. All windows, commands and the desktop app agree on that. An agent that reports an error is `blocked`, as it needs you, but it still takes a prompt.

When several windows are open, the one with the focus rings the bell, plays sounds, sends notifications and writes to the clipboard. When none has the focus, it is the one that was used last. Without a window nothing of that happens, and `apollo notification show` answers `no_foreground_client`, or `disabled` while notifications are off, which is the default. On Windows a click on a system notification goes to its pane when `OpenConsole.exe` is there, as `conpty\x64\OpenConsole.exe` in the folder of Apollo or of apollo-core; the installer of apollo-core brings it. Without it the notification comes, a click does nothing, and the log says so.

When the connection to core or a machine was lost and is back, a window waits 2 seconds before it tells you what agents did meanwhile. You hear it once, and only if the agent is still in that state and you are not looking at it.

When the program of a new pane ends with an error within two seconds, the pane is gone at once. A notice then shows its exit code and its last lines. It names the machine when another one is in front.

`apollo agent start` types its command into a pane whose shell waits for a command. A shell that still starts has 10 seconds, or `--timeout` when that is shorter. It is refused while `sh`, `bash`, `zsh`, `ksh`, `tcsh`, `fish` or `nu` runs a script. On macOS and Linux it is also refused while `bash`, `zsh` or `tcsh` itself asks you something. In other shells Apollo can't tell such a question from the prompt. If the shell marks its prompt (OSC 133) and something is typed there already, it refuses. When it fails, takes too long or ends in a question for you, the name is free again.

`apollo agent read <agent> --lines 200` also reads what an agent on the full screen, such as Claude Code, has above its screen. Core scrolls the agent for that and puts its view back; two readers take turns. The agent must be idle, else the command fails with `agent_not_idle`. While somebody is attached to it with `apollo agent attach`, it is not scrolled: a script gets only the lines on the screen, and no error. When core can't scroll as far as you asked, you get what it found, and the API says `truncated: true`.

## Links

`link_detect` makes plain text in panes clickable:

- `off`: no detected links;
- `urls`: URLs;
- `urls_and_paths` (the default): URLs, and file paths that exist on the machine of the pane.

On another machine, hold `Ctrl` over a path to see whether it is there: then it is underlined. `Ctrl`-click opens a new tab on that machine, in the folder or in the folder of the file. A path with spaces is not found.

Local panes link URLs only when they are labelled or titled like `ssh`, `mosh`, `et` or `sshpass`. Link detection does not use the sidebar's best-effort command summary, so an untitled ssh session inside a local pane can still link a printed path to a local file with the same name.

`host_hyperlinks` decides when links reach your terminal: `without_mouse_capture` sends them only while mouse capture is off; `always` (the default) sends them with mouse capture on too.

`Ctrl`-click a link to open it. A plain click does not open links in Apollo; a program that reads the mouse gets it instead. Your terminal can open the links it receives with its own gesture, such as `Cmd`-click on macOS.

Starting with Apollo 0.1.1, you can open a web link without the mouse in [copy mode](Keybindings#copy-mode). As with Ctrl-click, an installed plugin can handle the link. Otherwise Apollo hands only HTTP or HTTPS links to the local browser; it does not open file paths this way.

Agents that send OSC 7501 can report their status directly. A `state=clear` report or a return to the idle shell ends that status. Repeated identical reports do not wake detection. On macOS and Linux, a recognized agent that is still running or suspended in the pane's background keeps its identity and matching name until its process exits or is replaced. Matching hooks can still supply its state; the foreground screen does not describe a background job. Copilot CLI detection pairs selection prompts with their footer controls and checks the bottom 14 lines for background-agent working status.

## Images

Programs in a pane can show images with the Kitty graphics protocol. Apollo draws them in your terminal, so your terminal must draw Kitty graphics too. When the client starts, it asks your terminal whether it draws Kitty graphics. If the terminal answers without accepting, Apollo sends it no images. An answer that arrives together with the terminal's device attributes reply still counts, even after it. At the level `debug`, the [log](#logs) says whether images are on, and whether they go as data or as files. This is on by default. Set `kitty_graphics = false` under `[terminal]` to turn it off; the change needs an Apollo restart.

While it is on, a pane answers the XTVERSION query (`CSI > q`) with `kitty apollo <version>`. Claude Code shows image thumbnails only when this name starts with `ghostty` or `kitty`, and with `ghostty` it also opens links on a plain click. Claude Code draws thumbnails only in its fullscreen renderer (`/tui fullscreen`). From 2.1.353 they are on by default, except with a third-party provider or a gateway. Set `CLAUDE_CODE_IMAGE_THUMBNAILS=1` to turn them on there, or in 2.1.346 to 2.1.352. Apollo sends each thumbnail as one cropped placement per row; SonicTerm before 1.6.1 ignores the crop and draws every row as the whole image, squashed. Without thumbnails a pasted image shows as the text `[Image #1]`. With images off, a new pane answers `apollo <version>`. A pane keeps the name it started with.

A pane also sets `TERM_PROGRAM=kitty` and `TERM_PROGRAM_VERSION=apollo <version>`, because some programs read only these variables. With images off, they are `apollo` and `<version>`, so that no program sends images that are not drawn. To find out whether a program runs in Apollo, look for `APOLLO_PANE_ID`, not for `TERM_PROGRAM`.

These agents decide from environment variables only:

- pi: while images are on, Apollo sets `PI_IMAGE_PROTOCOL=kitty` in new panes, unless it is already set. Set it to `none` to turn off pi's images.
- Copilot CLI: shows images, because it supports `TERM_PROGRAM=kitty`.
- Codex CLI: shows its pets as images, because it supports `TERM_PROGRAM=kitty`.

Apollo does not show iTerm2 (OSC 1337) or Sixel images from panes.

## Folder reporting

With `host_cwd = "osc7"`, apollo reports the focused local pane's folder to your terminal as OSC 7 (`ESC ] 7 ; file://...`) when the folder changes or focus moves, so new terminal tabs and splits start there. The folder is the pane's foreground process folder as the operating system reports it.

Before sending, Apollo asks core which programs run in the pane. Nothing is sent while a remote shell runs there, inside an SSH login, for remote endpoints, or for panes labelled as a remote shell. It works on macOS and Linux only. The default is `osc7`; set `host_cwd = "off"` to disable it.

## Messages

Apollo shows short messages in the top left corner of the panes. Each one is a solid block with an icon, and its color tells the kind: green for `copied to clipboard`, red for errors and agents that need you, blue for finished agents, yellow for warnings and lost connections, and the accent color for updates and messages from plugins or the API. Several messages stack below each other. They never cover the tabs or the sidebar.

Click a message about an agent to go to its pane. Click an error to close it. The block has slanted ends like the tabs. Without `tab_caps`, or when the space is too small, the ends are straight; without `tab_caps` the icons are plain characters. On a narrow screen, agent messages and errors take the last row.

To use another corner, set `position` under `[ui.toast.apollo]` for agent messages and under `[ui.toast.clipboard]` for `copied to clipboard`. Agent messages show inside Apollo only with `delivery = "apollo"` under `[ui.toast]`; the default is `"off"`.

## Config banner

When `config.toml` has a mistake, a banner in the window says so. `apollo config check` prints every mistake, also when no core runs.

A bad `[apollo]` value affects only apollo's settings, with an `invalid apollo config` warning: at startup apollo uses its defaults, on a live reload it keeps its current settings. Every other setting is kept.

## Logs

When something goes wrong, look into `apollo.log` in the state folder, `~/.local/state/apollo/`, or `%LOCALAPPDATA%\apollo` on Windows. `apollo --help` prints its path. All windows, commands and sessions write to this one file:

```text
2026-12-29T17:30:12.123Z info  tui[4242]: started, apollo 1.0.1, session default
2026-12-29T17:31:40.007Z error tui[4242]: cannot show a notification: No such file or directory (os error 2)
2026-12-29T17:32:08.310Z info  tui[4242]: machine "office" is out of reach
2026-12-29T18:02:51.660Z info  cmd[5151]: stops session default
2026-12-29T18:02:51.671Z info  tui[4242]: cmd[5151] stopped the session
2026-12-29T18:02:51.734Z info  tui[4242]: ended: the session was stopped
```

Each event is one line: the time in UTC, the level, who wrote it with its process ID, and what happened. A window writes as `tui` and a command as `cmd`.

| Level | What it is for |
| --- | --- |
| `error` | Something failed, and you lost something or may have to act |
| `info` | Rare events: a window started, or ended and why; Apollo-core is connected or lost; who stopped a session; a machine is there or away; an update; a plugin that failed. This is the default |
| `debug` | What helps to find a fault |

Set the level with `log` in the [settings](Configuration#log), or for one start with `APOLLO_LOG=debug apollo`. Programs in panes don't get that variable.

What fails again and again is one line when it begins. Each further try is `debug`, and one more line says when it is over. A line about a terminal has the names you know it by: `t7 (agent "Fix login", pane "server", space "storefront")`.

The log never holds what you type, what programs print, their arguments, prompts, messages, the clipboard, or tokens. It also doesn't quote your settings, ssh, or a server. It says what kind of error it was. It does hold the names of terminals and machines, and paths.

Over 1 MB, the file moves to `apollo.log.1`, in place of an older one. [Apollo-core has logs of its own](https://github.com/apollo-dev-tools/apollo-core/wiki/Usage#logs), which say when a program started and ended.
