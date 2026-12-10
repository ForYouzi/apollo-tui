# Apollo TUI

[简体中文](Home-zh-CN)

## What apollo is

Apollo is a tmux-style terminal workspace for coding agents: the `apollo` client and its `apollo-server` runtime, installed together. `apollo` attaches to a compatible listener, or starts the matching `apollo-server` beside it; a missing companion is an error. Existing compatible listeners are never replaced. `apollo --remote` attaches to Apollo installed on another machine. See [Install](Install).

apollo reads `~/.config/apollo/config.toml` by default on macOS and Linux (`APOLLO_CONFIG_PATH` overrides it). Client looks go in its `[apollo.ui]` table. Apollo uses its own folders, sockets and environment variables, so a herdr install on the same machine keeps working.

## Pages

<!-- BEGIN GENERATED: pages -->
- [Configuration](Configuration)
- [Development](Development)
- [Install](Install)
- [Keybindings](Keybindings)
- [Remote](Remote)
- [Teams](Teams)
- [Usage](Usage)
- [Wiki Publication](Wiki-Publication)
<!-- END GENERATED: pages -->

## Source

These pages are published from the `wiki/` folder of the [apollo-tui repository](https://github.com/ForYouzi/apollo-tui/tree/master/wiki). Edit them there, not in the browser: each publish overwrites the wiki. See [Wiki Publication](Wiki-Publication).
