<div align="center">

<img src="assets/logo.png" alt="Apollo icon: a black A on a yellow rounded square" width="128" height="128"/>

# Apollo TUI

**A tmux-style face for herdr: clickable links, agent tabs, one shared config.**

[![Release](https://img.shields.io/github/v/release/ForYouzi/apollo-tui?include_prereleases&label=release&color=f5b82e)](https://github.com/ForYouzi/apollo-tui/releases) [![CI](https://github.com/ForYouzi/apollo-tui/actions/workflows/ci.yml/badge.svg)](https://github.com/ForYouzi/apollo-tui/actions/workflows/ci.yml) [![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-5ab8ff.svg)](LICENSE)

**[Download](https://github.com/ForYouzi/apollo-tui/releases)** · **[Wiki](https://github.com/ForYouzi/apollo-tui/wiki)**

<sub>macOS (Apple silicon and Intel) · Linux x86_64 and arm64</sub>

English · [简体中文](README.zh-CN.md)

</div>

<p align="center">
  <a href="assets/screenshots/hero.png">
    <img src="assets/screenshots/hero.png" alt="Apollo TUI with an apollo-demo workspace: a Claude Code session in tab 1, two shell tabs, a session pill on the left and a clock on the right" width="100%"/>
  </a>
  <br/>
  <sub><b>One tab row, tmux style.</b> The session pill on the left, an agent icon and <code>#n</code> on each tab, the clock on the right.</sub>
</p>

## Quick start

From the [v0.1.2 release](https://github.com/ForYouzi/apollo-tui/releases/tag/v0.1.2), download `SHA256SUMS` and **one** zip into a new, empty folder. Choose `macos-aarch64` for Apple silicon, `macos-x86_64` for Intel Macs, or `linux-aarch64` / `linux-x86_64` for Linux. Open a terminal in that folder:

```sh
dest="$HOME/.local/opt/apollo-0.1.2"
shasum -a 256 -c SHA256SUMS --ignore-missing &&
  mkdir -p "$HOME/.local/opt" && mkdir "$dest" &&
  unzip apollo-0.1.2-*.zip -d "$dest" &&
  "$dest/apollo" --version && "$dest/apollo-server" --version
```

Continue only if your chosen zip reports `OK` and both programs print `0.1.2` with the same commit. On Linux without `shasum`, use `sha256sum --ignore-missing -c SHA256SUMS` instead. Then launch Apollo:

```sh
export PATH="$HOME/.local/opt/apollo-0.1.2:$PATH"
apollo
```

Add the `export` line to your shell profile to keep it on `PATH`. An existing compatible server is left running. Otherwise Apollo starts its matching sibling. For an unused session, run `apollo-server --session NAME server`, then `apollo --session NAME` in another terminal. See [Install](https://github.com/ForYouzi/apollo-tui/wiki/Install) for client-only setup or rollback.

## Why Apollo TUI

- **Your herdr, a tmux look.** Keep your stock herdr 0.9.5 server, or use the optional local `apollo-server` to recover agent names after a restart. The client attaches to either.
- **Click what you see.** URLs, `ls` names and `git status` paths become links. They work even with mouse capture on.
- **Agent tabs.** Each tab shows the agent's icon, the project name and `#n`; add `{status}` to the label for a mark (`!` blocked, `*` working).
- **tmux habits.** A Powerline tab bar, a `PREFIX` pill while the prefix waits for a key, and ` ZOOM` on a zoomed tab.
- **One config file.** apollo reads `~/.config/herdr/config.toml` and adds only an `[apollo.ui]` table.
- **Local or remote.** `apollo --remote <host>` attaches to herdr on another machine over SSH.

## A closer look

<table>
  <tr>
    <td width="50%"><a href="assets/screenshots/links.png"><img src="assets/screenshots/links.png" alt="A shell tab where a URL, the ls names and the git status paths are underlined as links" width="100%"/></a><br/><sub><b>Clickable links</b> — a URL, <code>ls</code> names and <code>git status</code> paths, underlined here where apollo sends a link.</sub></td>
    <td width="50%"><a href="assets/screenshots/prefix.png"><img src="assets/screenshots/prefix.png" alt="The same workspace with a PREFIX pill next to the clock" width="100%"/></a><br/><sub><b>Prefix mode</b> — <code>PREFIX</code> shows next to the clock while <code>ctrl+q</code> waits for a key.</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/split.png"><img src="assets/screenshots/split.png" alt="A tab split into two panes: git log on the left, a Rust file on the right" width="100%"/></a><br/><sub><b>Splits</b> — <code>prefix |</code> splits a tab; panes share one thin divider.</sub></td>
    <td width="50%"><a href="assets/screenshots/zoom.png"><img src="assets/screenshots/zoom.png" alt="The split tab with one pane zoomed and ZOOM on its tab" width="100%"/></a><br/><sub><b>Zoom</b> — <code>prefix z</code> fills the tab with one pane and marks it <code>ZOOM</code>.</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/remote.png"><img src="assets/screenshots/remote.png" alt="apollo --remote attached to a remote host, with a web-api tab" width="100%"/></a><br/><sub><b>Remote</b> — <code>apollo --remote demo-host</code> shows the remote server's tabs in the same tab row.</sub></td>
    <td width="50%"><a href="assets/screenshots/links-plain.png"><img src="assets/screenshots/links-plain.png" alt="The links tab as the terminal draws it, with no underlines" width="100%"/></a><br/><sub><b>As drawn</b> — the links tab as your terminal draws it; Cmd+click or Ctrl+click opens a link.</sub></td>
  </tr>
</table>

## Configuration

Optional: add an `[apollo.ui]` table to `~/.config/herdr/config.toml`:

```toml
[apollo.ui]
tab_label = " {icon} {name}{zoom} "
link_detect = "urls_and_paths"   # off | urls | urls_and_paths
host_hyperlinks = "always"       # links even with mouse capture on
host_cwd = "osc7"                # tell the terminal the focused pane's folder (macOS, Linux)

[apollo.ui.tab_icons]
claude = ""
copilot = ""
default = ""

[apollo.ui.tab_style.active]
fg = "#141617"
bg = "#83a598"
bold = true
```

The screenshots use this full config: [tests/fixtures/dot_configs_herdr.toml](tests/fixtures/dot_configs_herdr.toml).

## Good to know

- **Open a link:** Cmd+click on macOS, Ctrl+click elsewhere (for example in SonicTerm).
- **Stock `herdr config check`** lists `[apollo]` as unknown and exits 1. herdr still applies the rest of the file.
- **A stock herdr TUI** shows a config banner for `[apollo]`. apollo shows the same banner and notes that the section is apollo's.
- **Path links** open only on Cmd/Ctrl+click, and only for files that exist on this machine. Remote endpoints (`apollo --remote`) link URLs only. One gap: stock herdr does not report a pane's foreground command, so an untitled `ssh` session inside a local plain pane can still link a printed path to a same-named local file.
- **`host_cwd = "osc7"`** (macOS and Linux) sends the folder of the focused pane's program as the OS reports it, never a folder a program claims for itself. It first asks herdr which programs run in the pane, and sends nothing while `ssh`, `mosh` or `et` runs there, or when herdr cannot tell. Nothing is sent inside an SSH login, for remote endpoints, or when apollo attaches with `HERDR_CLIENT_SOCKET_PATH` alone (use `HERDR_SOCKET_PATH` or `--session`). On Windows it sends nothing: herdr cannot list a plain `ssh.exe` in a pane.
- **The fork's `herdr` binary differs from stock in one place:** an invalid colour such as `#一二` falls back to cyan instead of crashing.
- **Switch or roll back deliberately.** Save your work, back up the named session’s `session.json` and optional history, and keep the previous binaries. `apollo --session NAME server stop` **ends that session’s panes and live processes**. Wait for it to stop before starting a fresh verified pair, the previous pair or `herdr --session NAME server`. Follow the [backup and rollback instructions](https://github.com/ForYouzi/apollo-tui/wiki/Install#switch-or-roll-back) before changing runtimes: stock can read v3 but saving may discard optional alias evidence.
- **Agent names aren’t conversations.** After a cold restart, the companion can recover an unmanaged alias only once a live agent of the same kind reports in the same restored pane, with a matching native session reference if one was saved. An empty shell has no agent; recovery of a name does not resume a conversation.

## Thanks, herdr

Apollo TUI is a fork of [herdrdev/herdr](https://github.com/herdrdev/herdr) and keeps its [LICENSE](LICENSE). herdr does the real work: the server, the panes and the agents. Read the [herdr docs](https://herdr.dev/docs/) for everything apollo does not change.

## License

[Apache-2.0](LICENSE)
