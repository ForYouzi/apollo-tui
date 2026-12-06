# Remote

[简体中文](Remote-zh-CN)

## Attach

`apollo --remote <host>` (or `apollo --remote=<host>`) attaches over SSH to herdr on another machine. Give `--remote` once; the host must not start with `-`. It works only with the default launch command: with any other command apollo prints `error: --remote can only be used with the default launch command` and exits with status 2.

## Keybindings

`--remote-keybindings local` (the default) keeps the keybindings from your local config. `--remote-keybindings server` uses the remote server's keybindings instead. Give it at most once, and only with `--remote`.

## What differs

- Links: remote panes link URLs only; their paths name another machine's files. See [Links](Usage#links).
- Folder reporting: `host_cwd = "osc7"` sends nothing for a remote endpoint. See [Folder reporting](Usage#folder-reporting).
- `HERDR_REMOTE_BINARY`: the remote helper must be stock herdr. Neither `apollo` nor `apollo-server` may be used as an override or seed, even if renamed. Installing the local pair never deploys the companion to another machine.
- Remote config diagnostics stay visible; Apollo filters the expected `[apollo]`-only warning only on a local connection.

## Remote herdr

The remote machine runs herdr, never apollo. apollo looks for herdr 0.9.5 there, the version it is built on, from herdr's stable channel. If it is missing, apollo asks before installing it; without an interactive terminal it stops with an error instead.

If the running remote server would have to be replaced, for example because it runs a different herdr version, apollo leaves it alone and stops with `the remote herdr server on <host> is a different version (v<version>); update it with herdr on that host`.
