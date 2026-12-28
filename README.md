<div align="center">

<img src="assets/logo.png" alt="Apollo icon: a black A on a yellow rounded square" width="128" height="128"/>

# Apollo TUI

**A tmux-style terminal workspace for coding agents: clickable links, agent tabs, one config.**

[![Release](https://img.shields.io/github/v/release/ForYouzi/apollo-tui?include_prereleases&label=release&color=f5b82e)](https://github.com/ForYouzi/apollo-tui/releases) [![CI](https://github.com/ForYouzi/apollo-tui/actions/workflows/ci.yml/badge.svg)](https://github.com/ForYouzi/apollo-tui/actions/workflows/ci.yml) [![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-5ab8ff.svg)](LICENSE)

**[Download](https://github.com/ForYouzi/apollo-tui/releases)** · **[Wiki](https://github.com/ForYouzi/apollo-tui/wiki)**

<sub>macOS (Apple silicon and Intel) · Linux x86_64 and arm64</sub>

English · [简体中文](README.zh-CN.md)

</div>

<p align="center">
  <a href="assets/screenshots/hero.png">
    <img src="assets/screenshots/hero.png" alt="Demo agent pane showing an image inline; the right-hand sidebar lists builder working and reviewer blocked above two ordinary terminals" width="100%"/>
  </a>
  <br/>
  <sub><b>Two workspaces, one view.</b> Keep working in the current tab while the sidebar shows which agent needs your attention elsewhere. Images that agents draw show inline.</sub>
</p>

## Quick start

Install on **macOS or Linux** (Intel/x86_64 or arm64) with one line:

```sh
curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh
```

It downloads the latest Apollo release, verifies `SHA256SUMS`, installs `apollo` and `apollo-server` under `~/.local/opt`, and links both into `~/.local/bin`. Pass `-s -- --no-link` to skip the links. If `~/.local/bin` is not on your `PATH`, the installer prints the line to add. Then run:

```sh
apollo
```

On **Windows x64** (Windows 10 October 2018 or newer), run this instead:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.ps1 | iex"
```

It verifies the download the same way, installs the pair under `%LOCALAPPDATA%\Apollo\releases`, and prints the commands to run it and add it to `PATH`.

Apollo starts its own `apollo-server` the first time. For a separate session, run `apollo-server --session NAME server`, then `apollo --session NAME` in another terminal. See [Install](https://github.com/ForYouzi/apollo-tui/wiki/Install) for a manual install, building on Windows, upgrading from 0.1.x, and agent hooks.

For a manual install, place the zip and `SHA256SUMS` from the same release in a new directory. Run `shasum -a 256 -c SHA256SUMS --ignore-missing` there and check that your zip is listed as `OK` before extracting it.

**Upgrading from 0.1.x:** Apollo now keeps its config, sockets and sessions in `~/.config/apollo`, apart from herdr. The first start copies `~/.config/herdr/config.toml` there once and leaves herdr untouched. Sessions start fresh. Run `apollo integration install <agent>` again for each agent you use, so its hooks report to Apollo.

## Why Apollo TUI

- **Its own runtime.** `apollo-server` runs your panes and agents and recovers agent names after a restart.
- **Click what you see.** URLs, `ls` names and `git status` paths become links. They work even with mouse capture on.
- **Task notebook.** The sidebar lists agents first, then ordinary terminals. Two-line entries show a bold name and status, then session or command details, under a workspace name in its own color. The active one is a solid block. Use `Focus workspace` to filter just this window, or press `Ctrl+Q`, then `w` to open the full tree.
- **Agent tabs.** Each tab shows its own focused agent’s name or folder and `#n`. A manual label wins. The session pill shows the connected host, not `default`; add `{status}` to the label for a mark (`!` blocked, `*` working).
- **tmux habits.** A Powerline tab bar, a vim-style control mode that turns the tab bar red until `Esc`, and ` ZOOM` on a zoomed tab.
- **One config file.** Everything lives in `~/.config/apollo/config.toml`; client looks go in its `[apollo.ui]` table.
- **Local and remote.** Press `prefix+p` and choose `Connect to remote` to add another machine, change its username, or go there. Its agents appear next to your local ones. Apollo shows SSH's questions in the window, and installs itself there only after you confirm. `apollo --remote <host>` attaches to one machine without saving it.

## A closer look

These captures come from an isolated Apollo demo session. Demo programs report status to the local companion over OSC 7501: `builder` is working and `reviewer` is waiting for approval. The demo and Apollo's default prefix are both `Ctrl+Q`. Click an image for the full-size view.

**Seven views at 40 columns:** [Single idle agent](assets/screenshots/focus-single.png) · [Overview](assets/screenshots/ledger-overview.png) · [Keyboard preview](assets/screenshots/focus-preview.png) · [Focused and blocked](assets/screenshots/focus-blocked.png) · [Folded workspace](assets/screenshots/ledger-folded.png) · [Long names](assets/screenshots/ledger-long-names.png) · [Reconnecting machine](assets/screenshots/ledger-reconnecting.png).

<table>
  <tr>
    <td width="50%"><a href="assets/screenshots/workspace-tree.png"><img src="assets/screenshots/workspace-tree.png" alt="Workspace tree with builder selected and reviewer marked blocked in another workspace" width="100%"/></a><br/><sub><b>Workspace tree</b> — Press <code>Ctrl+Q</code>, then <code>w</code>, and use the arrows to preview an agent. <code>&gt;</code> marks the preview while the active row uses its highlight; <code>Enter</code> moves focus.</sub></td>
    <td width="50%"><a href="assets/screenshots/command-palette.png"><img src="assets/screenshots/command-palette.png" alt="Command palette filtered to rename actions for workspaces, tabs, panes and agents" width="100%"/></a><br/><sub><b>Command palette</b> — Press <code>Ctrl+Q</code>, then <code>p</code>, and type <code>rename</code> to find related actions. Unavailable actions explain why they cannot run in this pane.</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/navigator.png"><img src="assets/screenshots/navigator.png" alt="Session navigator showing the changes shell pane in apollo-demo as the matching result" width="100%"/></a><br/><sub><b>Jump to a pane</b> — Press <code>Ctrl+Q</code>, then <code>g</code>, search with <code>/</code>, then press <code>Enter</code> to focus the highlighted pane.</sub></td>
    <td width="50%"><a href="assets/screenshots/shortcut-help.png"><img src="assets/screenshots/shortcut-help.png" alt="Keybindings grouped by action, with the current prefix and a hint for filtering" width="100%"/></a><br/><sub><b>Look up your shortcuts</b> — Press <code>Ctrl+Q</code>, then <code>?</code> to see the bindings in effect. Filter by command or shortcut with <code>/</code>.</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/links.png"><img src="assets/screenshots/links.png" alt="A shell tab where a URL, the ls names and the git status paths are underlined as links" width="100%"/></a><br/><sub><b>Clickable links</b> — a URL, <code>ls</code> names and <code>git status</code> paths, underlined here where apollo sends a link.</sub></td>
    <td width="50%"><a href="assets/screenshots/prefix.png"><img src="assets/screenshots/prefix.png" alt="The same workspace with a red tab bar and a Control Mode label in place of the hostname" width="100%"/></a><br/><sub><b>Control mode</b> — <code>ctrl+q</code> turns the whole tab bar red and shows <code>Control Mode</code>. Keys run commands until <code>Esc</code>.</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/split.png"><img src="assets/screenshots/split.png" alt="A tab split into two panes: git log on the left, a Rust file on the right" width="100%"/></a><br/><sub><b>Splits</b> — <code>Ctrl+Q</code>, then <code>|</code> splits a tab; panes share one thin divider.</sub></td>
    <td width="50%"><a href="assets/screenshots/zoom.png"><img src="assets/screenshots/zoom.png" alt="The split tab with one pane zoomed and ZOOM on its tab" width="100%"/></a><br/><sub><b>Zoom</b> — <code>Ctrl+Q</code>, then <code>z</code> fills the tab with one pane and marks it <code>ZOOM</code>.</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/remote.png"><img src="assets/screenshots/remote.png" alt="apollo --remote attached to a remote host, with a web-api tab" width="100%"/></a><br/><sub><b>Remote</b> — <code>apollo --remote demo-host</code> shows the remote server's tabs in the same tab row.</sub></td>
    <td width="50%"><a href="assets/screenshots/links-plain.png"><img src="assets/screenshots/links-plain.png" alt="The links tab as the terminal draws it, with no underlines" width="100%"/></a><br/><sub><b>As drawn</b> — the links tab as your terminal draws it; Cmd+click or Ctrl+click opens a link.</sub></td>
  </tr>
</table>

## Configuration

Optional: add an `[apollo.ui]` table to `~/.config/apollo/config.toml`:

```toml
[apollo.ui]
tab_label = " {icon} {name}{zoom} "
link_detect = "urls_and_paths"   # off | urls | urls_and_paths
host_hyperlinks = "always"       # links even with mouse capture on
host_cwd = "osc7"                # tell the terminal the focused pane's folder (macOS, Linux)

[apollo.ui.tab_style.active]
fg = "#141617"
bg = "#83a598"
bold = true
```

Icons have built-in defaults. Add only the keys you want to override in `[apollo.ui.tab_icons]` or `[apollo.ui.sidebar_icons]`; omitted keys keep their defaults. See [Configuration](https://github.com/ForYouzi/apollo-tui/wiki/Configuration).

The screenshots start from [crates/apollo-app/tests/fixtures/dot_configs_apollo.toml](crates/apollo-app/tests/fixtures/dot_configs_apollo.toml). The capture script sets `sidebar_width = 40` for the gallery; Apollo's built-in default is 40 columns. Captures use a safe icon-only copy of current appearance settings and Rec Mono St.Helens. The script does not read live configuration. It also uses a fixed `apollo` label instead of the host name and disables managed SSH config inside the disposable demo.

## Good to know

- **Open a link:** Cmd+click on macOS, Ctrl+click elsewhere (for example in SonicTerm).
- **Check your config** with `apollo config check`.
- **Path links** open only on Cmd/Ctrl+click, and only for files that exist on this machine. Remote endpoints (`apollo --remote`) link URLs only. An untitled `ssh` session inside a local plain pane can still link a printed path to a same-named local file.
- **`host_cwd = "osc7"`** (macOS and Linux) sends the folder of the focused pane's program as the OS reports it. It sends nothing while `ssh`, `mosh` or `et` runs in the pane, inside an SSH login, or for remote endpoints. On Windows it sends nothing.
- **Side by side with herdr.** Apollo uses its own folder, sockets, environment variables (`APOLLO_*`) and hook files, so a herdr install keeps working next to it.
- **Stopping a session ends its panes.** `apollo --session NAME server stop` **ends that session’s panes and live processes**. Save your work first.
- **Agent names aren’t conversations.** After a cold restart, the server recovers an unmanaged alias only once a live agent of the same kind reports in the same restored pane, with a matching native session reference if one was saved. Recovering a name does not resume a conversation.

## Thanks, herdr

Apollo is a fork of [herdr](https://github.com/herdrdev/herdr). Read the [herdr docs](https://herdr.dev/docs/) for everything apollo does not change. It keeps herdr's [LICENSE](LICENSE); see [NOTICE](NOTICE) for what changed.

## License

[Apache-2.0](LICENSE)
