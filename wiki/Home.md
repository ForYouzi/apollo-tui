# Apollo TUI

[简体中文](Home-zh-CN)

## What apollo is

apollo is a tmux-style client for herdr 0.9.5. Keep using an existing stock server, or install the matching `apollo-server` beside the client for local autostart and cold recovery of agent names. Existing compatible listeners are never replaced. Only an absent sibling falls back to stock `herdr` on `PATH`; SSH still uses stock herdr. See [Install](Install).

apollo reads herdr's config file, `~/.config/herdr/config.toml` by default on macOS and Linux (`HERDR_CONFIG_PATH` overrides it), and adds only an `[apollo.ui]` table. Stock herdr ignores the `[apollo]` table and reports it as an unknown section.

## Pages

<!-- BEGIN GENERATED: pages -->
- [Configuration](Configuration)
- [Development](Development)
- [Install](Install)
- [Keybindings](Keybindings)
- [Remote](Remote)
- [Usage](Usage)
- [Wiki Publication](Wiki-Publication)
<!-- END GENERATED: pages -->

## Source

These pages are published from the `wiki/` folder of the [apollo-tui repository](https://github.com/ForYouzi/apollo-tui/tree/master/wiki). Edit them there, not in the browser: each publish overwrites the wiki. See [Wiki Publication](Wiki-Publication).
