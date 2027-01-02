# Apollo TUI

[简体中文](Home-zh-CN)

## What apollo is

Apollo is a tmux-style terminal workspace for coding agents. Your programs run in [apollo-core](https://github.com/apollo-dev-tools/apollo-core), which keeps them alive when every window closes; `apollo` shows them, and starts core when none runs. `apollo --remote` opens the workspaces of another machine, which needs only apollo-core. See [Install](Install).

apollo reads `~/.config/apollo/config.toml` by default on macOS and Linux and `%APPDATA%\apollo\config.toml` on Windows. `XDG_CONFIG_HOME` changes the folder; `APOLLO_CONFIG_PATH` names another file. Client looks go in its `[apollo.ui]` table.

## Pages

<!-- BEGIN GENERATED: pages -->
- [Configuration](Configuration)
- [Development](Development)
- [Install](Install)
- [Keybindings](Keybindings)
- [Remote](Remote)
- [Several Machines](Several-Machines)
- [Teams](Teams)
- [Usage](Usage)
- [Wiki Publication](Wiki-Publication)
<!-- END GENERATED: pages -->

## Source

These pages are published from the `wiki/` folder of the [apollo-tui repository](https://github.com/apollo-dev-tools/apollo-tui/tree/master/wiki). Edit them there, not in the browser: each publish overwrites the wiki. See [Wiki Publication](Wiki-Publication).
