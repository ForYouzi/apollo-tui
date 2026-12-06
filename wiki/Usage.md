# Usage

[简体中文](Usage-zh-CN)

## Start

Run `apollo` where your work lives. It attaches to the existing compatible listener. If none is running, it starts the matching `apollo-server` beside the client; only a missing sibling falls back to stock `herdr server` from `PATH`. For an explicit named start, see [Install](Install#start-a-separate-session).

## Server commands

The `apollo` executable does not serve, replace or hand off a running session. It refuses these commands, names the herdr command to run instead, and exits with status 1:

- `apollo server`, which says to run `herdr server` instead;
- `apollo server live-handoff` when it would run a handoff;
- `apollo server --handoff-import`;
- on Windows, `apollo server --allow-unelevated-clients`.

Other server commands, such as `apollo server stop`, pass through to the running herdr server.

## Workspace tree

The desktop sidebar opens to `Work notes`. Each entry shows the CLI icon, bold agent name and status, followed by the task and its observed age, then the workspace in color. At 40 columns the task and workspace start directly under the name. The CLI icon does not change when you rename an agent. The first pane is pinned: `▎` means typing goes there; `>` marks a preview selected with `prefix+Down` or `prefix+Up` and never redirects typing. A plain pane has no CLI icon or agent status. The live count includes folded agents, but excludes disconnected machines.

Open the command palette and choose `Show agents in this workspace` to filter the notebook to the focused workspace on the active machine. Choose `Show agents in all workspaces` to restore the full view. The workspace picker is not filtered. Folded branches keep an expand control and show only the count and most urgent state for this workspace. If the active machine reconnects, its connection status remains visible. When creating a workspace in Apollo, confirm a nonblank name or press `Esc` to cancel.

Press `prefix+w` or click `workspaces` to open the management tree. Here, `├─` joins an agent to its workspace and `└─` marks the last child. Agent states line up on the right so you can scan for `blocked` without moving focus. With several machines, each machine has its own branch. Priority order affects siblings, not the order of workspaces. Workspace rows show the reported branch and ahead/behind counts on the right when there is room. A folded machine or workspace shows the total number of agents and the most urgent state. A summary such as `2 agents · blocked` (or `2·blocked` on a workspace row) means at least one of the two needs attention, not necessarily both. An offline machine stays visible, but its workspace and agent rows are hidden. An agent whose reported workspace is missing appears under its machine with a warning and cannot receive focus.

In the management tree at 25 columns or wider, a second line shows the terminal title or tab label and the observed age. At narrower widths the name and urgency take precedence; an ellipsis marks a clipped name. `blocked` means the agent needs attention. Elapsed minutes are measured by this client: `≥3m` means the client first saw that state three minutes ago; `3m` means it observed the transition. A reconnect starts a new observation.

## Agent names

Press `prefix+a` or run `Rename agent` from the palette to name the focused agent. To name a different agent without changing focus, open the tree with `prefix+w`, highlight the agent, and press `r`. Enter a name matching `[a-z][a-z0-9_-]{0,31}`, or clear the field and save to restore the agent’s usual label. On rejection the editor keeps your text. Keyboard and palette renaming require a verified active Local connection on macOS or Linux. They cannot rename over `--remote`, on a saved SSH endpoint, with client-only or conflicting socket overrides, or on Windows.

On a local stock herdr 0.9.5 server, use `apollo agent list` to find an agent’s pane ID. Run `apollo agent rename <pane-id> reviewer` to name it or `apollo agent rename <pane-id> --clear` to remove its name. Other clients connected to the same server see the change. Do not rely on the name surviving a cold server restart: an unmanaged agent that reports again in its restored pane can lose its name.

With `apollo-server`, a saved unmanaged alias stays hidden until a live agent of the same kind reports in the same restored pane. If the saved evidence includes a native session reference, that reference must match too. An empty shell is not an agent. This restores a name, not a process or conversation. Stock herdr can read the v3 snapshot, but saving it with stock may discard that optional evidence.

## Tabs

`tab_label` in `[apollo.ui]` is a template for each tab's label. Its tokens:

- `{number}`: the tab's number;
- `{icon}`: the `tab_icons` entry for the tab's agent, else the `default` entry, else nothing;
- `{name}`: a renamed tab's name, else its workspace's name (a renamed workspace keeps its name, else the folder of its active tab's focused pane), then ` #n`, the tab's position in its workspace;
- `{zoom}`: `tab_zoom_text` on a zoomed tab, else nothing. A template without `{zoom}` gets it appended at the end;
- `{status}`: `!` when the tab's agent is blocked, `*` while it works, a space otherwise.

Without `tab_label`, tabs keep the stock herdr label. See [Configuration](Configuration) for every tab key.

## Links

`link_detect` makes plain text in panes clickable:

- `off` (the default): no detected links;
- `urls`: URLs;
- `urls_and_paths`: URLs, and file paths that exist on this machine.

Remote endpoints link URLs only, and so do local panes labelled or titled like `ssh`, `mosh`, `et` or `sshpass`. herdr does not report a plain pane's foreground command, so an untitled ssh session inside a local pane can still link a printed path to a local file with the same name.

`host_hyperlinks` decides when links reach your terminal: `without_mouse_capture` (the default, as in stock herdr) sends them only while mouse capture is off; `always` sends them with mouse capture on too.

Starting with Apollo 0.1.1, you can open a web link without the mouse in [copy mode](Keybindings#copy-mode). As with Ctrl-click, the server can handle the link through an installed plugin. Otherwise Apollo hands only HTTP or HTTPS links to the local browser; it does not open file paths this way.

With `apollo-server` 0.1.2, agents that send OSC 7501 can report their status directly; clearing the report returns control to existing hooks and screen detection. A status report alone does not recover an agent name after a restart. The companion also includes the updated Copilot CLI working and permission-prompt rules.

## Folder reporting

With `host_cwd = "osc7"`, apollo reports the focused local pane's folder to your terminal as OSC 7 (`ESC ] 7 ; file://...`) when the folder changes or focus moves, so new terminal tabs and splits start there. The folder is the pane's foreground process folder as the operating system reports it.

Before sending, apollo asks the server which programs run in the pane. Nothing is sent while a remote shell runs there, inside an SSH login, for remote endpoints, or for panes labelled as a remote shell. It works on macOS and Linux only. The default is `off`.

## Config banner

Stock herdr reports the `[apollo]` table as an unknown section. A local Apollo client hides the matching endpoint banner when a stock parse of the shared config reports only `[apollo]` and Apollo’s own parse is clean. Mixed warnings, different summaries, and remote diagnostics remain visible. This does not change `herdr config check`.

A bad `[apollo]` value affects only apollo's settings, with an `invalid apollo config` warning: at startup apollo uses its defaults, on a live reload it keeps its current settings. Every stock setting is kept.
