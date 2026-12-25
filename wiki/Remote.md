# Remote

[简体中文](Remote-zh-CN)

## Attach

`apollo --remote <host>` (or `apollo --remote=<host>`) attaches over SSH to Apollo on another machine. Give `--remote` once; the host must not start with `-`. It works only with the default launch command: with any other command apollo prints `error: --remote can only be used with the default launch command` and exits with status 2.

## Keybindings

`--remote-keybindings local` (the default) keeps the keybindings from your local config. `--remote-keybindings server` uses the remote server's keybindings instead. Give it at most once, and only with `--remote`.

## What differs

- Links: remote panes link URLs only; their paths name another machine's files. See [Links](Usage#links).
- Folder reporting: `host_cwd = "osc7"` sends nothing for a remote endpoint. See [Folder reporting](Usage#folder-reporting).
- `APOLLO_REMOTE_BINARY` is not supported: Apollo never uploads or installs itself on another machine, and setting it stops with an error that shows the install command.
- Remote config diagnostics stay visible; Apollo filters the expected `[apollo]`-only warning only on a local connection.

## Remote Apollo

The remote machine runs Apollo. Install the same release there first, with the one-line installer from [Install](Install), so `apollo` and `apollo-server` sit in `~/.local/bin` (or on `PATH`). apollo looks for that `apollo` and uses it; the remote `apollo` starts its own `apollo-server` the same way it does locally.

If no matching Apollo is found, apollo stops with `no matching Apollo <version> on <host> (looked for ...); install it there with: curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh`. For a Windows host it shows the PowerShell command from [Install](Install#install-on-windows) instead. It never uploads, downloads or installs anything on the remote machine, and it never replaces a running remote server.
