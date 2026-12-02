## What's in apollo 0.1.0-preview.1

apollo is a tmux-style client for a stock herdr server. Your panes, agents and sessions stay in herdr; only the screen changes.

- **Clickable links:** URLs, `ls` names and `git status` paths become links, even with mouse capture on.
- **Agent tabs:** each tab shows the agent's icon, the project name and `#n`.
- **tmux habits:** a Powerline tab bar, a `PREFIX` pill while the prefix waits for a key, and ` ZOOM` on a zoomed tab.
- **One config file:** apollo reads `~/.config/herdr/config.toml` and adds only an `[apollo.ui]` table.
- **Local or remote:** `apollo --remote <host>` attaches to herdr on another machine over SSH.
- **Host folder (opt-in):** `host_cwd = "osc7"` in `[apollo.ui]` tells your terminal the focused pane's folder, so new host tabs start there (macOS and Linux).

## Install

1. Install herdr 0.9.5 and put it on your `PATH`. apollo needs it: `brew install herdr`, or see [herdr.dev](https://herdr.dev).
2. Download the zip for your platform: `apollo-0.1.0-preview.1-<platform>.zip` (`macos-aarch64`, `macos-x86_64`, `linux-x86_64` or `linux-aarch64`).
3. Verify it: `shasum -a 256 -c SHA256SUMS --ignore-missing`.
4. Unzip it and put `apollo` on your `PATH`.

## Known limits

- **Path links** open only on Cmd/Ctrl+click, and only for files that exist on this machine. Remote endpoints (`apollo --remote`) link URLs only. One gap: stock herdr does not report a pane's foreground command, so an untitled `ssh` session inside a local plain pane can still link a printed path to a same-named local file.
- **`host_cwd`** sends nothing while `ssh`, `mosh` or `et` runs in the pane, inside an SSH login, for remote endpoints, or on Windows (herdr cannot list a plain `ssh.exe` in a pane).
- **The fork's `herdr` binary differs from stock in one place:** an invalid colour such as `#一二` falls back to cyan instead of crashing.

## Acceptance (real build)

`scripts/apollo-accept.sh target/release/apollo /opt/homebrew/bin/herdr` on the release build (`apollo 0.1.0 (herdr 0.9.5 bec89f12)`, the tree this release merges) against Homebrew stock herdr 0.9.5, macOS arm64. Everything ran under one isolated temp root (`$T`): its own HOME, XDG dirs, sockets and `tmux -S`; `--remote` used a fake ssh with its own remote HOME. Step 4 recorded the host bytes with `script`.

```text
ok 0 sentinel HOME=$T/outer-home config.toml=6b11737bc40c mtime=946713600; launchd herdr jobs=2
ok 1 stock herdr 0.9.5 server pid=1757 socket=$T/run/herdr-client.sock
ok 2 round-trip: rt-ok
ok 2 label: 'X home #1'
latency apollo=253 stock=252 (median of 3; apollo 106/253/277, stock 279/115/252)
ok 3 remote tab row ' default apollo X rhome #1 '; rt-ok $T/rhome
ok 4 screen shows: linked plain.example/x notes.txt src/a.rs
ok 4 host bytes (24927) have ESC]8;<params>;<uri>ST for: https://linked.example https://plain.example/x file://$T/demo/notes.txt file://$T/repo/src/a.rs
ok 5 stock config check exit=1: config: issues found|unknown config section [apollo]; ignoring section|
ok 5 stock applies [ui] with [apollo] present: tab row on line 40/40 (bottom)
ok 6 outer sentinel config.toml sha+mtime unchanged; no herdr.sock, tmux socket or new file in it
ok 6 launchd dev.herdr.server jobs unchanged (2)
```

| Step | Checks |
|---|---|
| 1–2 | apollo attaches to a running stock herdr 0.9.5 server; the styled tab label shows; input round-trips. |
| 3 | `apollo --remote demo-host` attaches to stock herdr over (fake) ssh. |
| 4 | OSC 8 links reach the terminal: a pane link, a plain URL, an `ls` name and a `git status` path. |
| 5 | Stock `herdr config check` flags only `[apollo]` and still applies `[ui]`. |
| 6 | Nothing outside `$T` changed: no real config, socket, tmux server or launchd job touched. |
