# Apollo TUI

[简体中文](Home-zh-CN)

## What apollo is

apollo is a client for a stock herdr 0.9.5 server. Your panes, agents, sessions and the server stay herdr's; apollo changes only what you see: the tab bar, clickable links, and the folder it reports to your terminal. It never runs a server of its own: it uses the first `herdr` on `PATH` that reports itself as herdr.

apollo reads herdr's config file, `~/.config/herdr/config.toml` by default on macOS and Linux (`HERDR_CONFIG_PATH` overrides it), and adds only an `[apollo.ui]` table. Stock herdr ignores the `[apollo]` table and reports it as an unknown section.

## Pages

<!-- BEGIN GENERATED: pages -->
- [Configuration](Configuration)
- [Install](Install)
- [Keybindings](Keybindings)
- [Remote](Remote)
- [Usage](Usage)
- [Wiki Publication](Wiki-Publication)
<!-- END GENERATED: pages -->

## Source

These pages are published from the `wiki/` folder of the [apollo-tui repository](https://github.com/ForYouzi/apollo-tui/tree/master/wiki). Edit them there, not in the browser: each publish overwrites the wiki. See [Wiki Publication](Wiki-Publication).
