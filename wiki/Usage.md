# Usage

[简体中文](Usage-zh-CN)

## Start

Run `apollo` where your work lives. If no herdr server is running, apollo starts `herdr server` in the background from the herdr on your `PATH`, with the server's socket paths pinned to the ones apollo waits on, then attaches to it.

## Server commands

apollo never runs, replaces or hands off a server. It refuses these commands, names the herdr command to run instead, and exits with status 1:

- `apollo server`, which says to run `herdr server` instead;
- `apollo server live-handoff` when it would run a handoff;
- `apollo server --handoff-import`;
- on Windows, `apollo server --allow-unelevated-clients`.

Other server commands, such as `apollo server stop`, pass through to the running herdr server.

## Agent names

On a local stock herdr 0.9.5 server, use `apollo agent list` to find an agent’s pane ID. Run `apollo agent rename <pane-id> reviewer` to name it or `apollo agent rename <pane-id> --clear` to remove its name. Other clients connected to the same server see the change. Do not rely on the name surviving a cold server restart: an unmanaged agent that reports again in its restored pane can lose its name.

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

On `master` (not in `apollo-v0.1.0-preview.1`), you can open a web link without the mouse in [copy mode](Keybindings#copy-mode). As with Ctrl-click, the server can handle the link through an installed plugin. Otherwise Apollo hands only HTTP or HTTPS links to the local browser; it does not open file paths this way.

## Folder reporting

With `host_cwd = "osc7"`, apollo reports the focused local pane's folder to your terminal as OSC 7 (`ESC ] 7 ; file://...`) when the folder changes or focus moves, so new terminal tabs and splits start there. The folder is the pane's foreground process folder as the operating system reports it.

Before sending, apollo asks the server which programs run in the pane. Nothing is sent while a remote shell runs there, inside an SSH login, for remote endpoints, or for panes labelled as a remote shell. It works on macOS and Linux only. The default is `off`.

## Config banner

Stock herdr reports the `[apollo]` table as an unknown section. When that is its only complaint about `config.toml` and apollo reads the table cleanly, apollo shows the same banner with the note `[apollo] is apollo's section; stock herdr ignores it`. Remote client processes do not add the note.

A bad `[apollo]` value affects only apollo's settings, with an `invalid apollo config` warning: at startup apollo uses its defaults, on a live reload it keeps its current settings. Every stock setting is kept.
