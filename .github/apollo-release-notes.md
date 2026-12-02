## What's in apollo 0.1.0-preview.1

apollo is a tmux-style client for a stock herdr server. Your panes, agents and sessions stay in herdr; only the screen changes.

- **Clickable links:** URLs, `ls` names and `git status` paths become links, even with mouse capture on.
- **Agent tabs:** each tab shows the agent's icon, the project name and `#n`.
- **tmux habits:** a Powerline tab bar, a `PREFIX` pill while the prefix waits for a key, and ` ZOOM` on a zoomed tab.
- **One config file:** apollo reads `~/.config/herdr/config.toml` and adds only an `[apollo.ui]` table.
- **Local or remote:** `apollo --remote <host>` attaches to herdr on another machine over SSH.

## Install

1. Install herdr 0.9.5 and put it on your `PATH`. apollo needs it: `brew install herdr`, or see [herdr.dev](https://herdr.dev).
2. Download the zip for your platform: `apollo-0.1.0-preview.1-<platform>.zip` (`macos-aarch64`, `macos-x86_64`, `linux-x86_64` or `linux-aarch64`).
3. Verify it: `shasum -a 256 -c SHA256SUMS --ignore-missing`.
4. Unzip it and put `apollo` on your `PATH`.

## Known limits

- **Path links** open only on Cmd/Ctrl+click, and only for files that exist on this machine. Remote endpoints (`apollo --remote`) link URLs only. One gap: stock herdr does not report a pane's foreground command, so an untitled `ssh` session inside a local plain pane can still link a printed path to a same-named local file.
- **The fork's `herdr` binary differs from stock in one place:** an invalid colour such as `#一二` falls back to cyan instead of crashing.

## Acceptance (real build)

<!-- accept.txt -->
