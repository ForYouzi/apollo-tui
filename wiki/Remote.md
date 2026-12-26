# Remote

[简体中文](Remote-zh-CN)

## Attach

`apollo --remote <host>` (or `apollo --remote=<host>`) attaches over SSH to Apollo on another machine. Give `--remote` once; the host must not start with `-`. It works only with the default launch command: with any other command apollo prints `error: --remote can only be used with the default launch command` and exits with status 2.

## Saved machines

A saved machine shows its agents in the same window as your local ones. One tab always belongs to one machine.

### Add a machine

1. Press `prefix+p` and type or paste an address: `you@devbox`, `you@devbox:2222` or `ssh -p 2222 you@devbox`. Choose `connect to ...` and press `Enter`.
2. Answer SSH's questions in the box: whether to trust the machine, and a password, key passphrase or code if SSH asks for one. `Esc` cancels, and then nothing is saved.
3. If Apollo is not on that machine, the box shows the install command. `Enter` runs exactly that command there. `c` copies it.
4. When the machine is connected, start Claude Code, Codex or a terminal there, or press `Esc`.

`Add machine` in the palette lists known machines. Part of a name also finds them, for example `devb`. Apollo reads the names from `~/.ssh/config`, the files it includes, and `~/.ssh/known_hosts`. It skips patterns, hashed names and code hosting sites. It never changes these files; `ssh` adds a machine to `known_hosts` after you trust it.

Only `-p` and `-l` work in a pasted command. Put other SSH options in `~/.ssh/config` and add the machine by its name there.

### Use, sign in again, remove

The palette also has `go to <machine>`, `sign in to <machine>` when SSH needs you again, `reconnect <machine>` after another problem, and `remove machine <machine>`. Removing asks first and leaves the agents there running.

In a shell, use `apollo machine add <ssh-target>`, `apollo machine list` and `apollo machine --help`. A window started with `--remote` cannot add machines.

### Passwords and keys

- Apollo does not save passwords. The box masks every answer, sends it to `ssh`, and then erases it.
- SSH keeps a login open for 10 minutes after its last use. After that, a machine that takes only a password needs a new sign-in. An SSH key in your agent avoids this.
- Apollo always asks before trusting a new machine, even if your SSH settings accept new keys silently. If a known machine's key has changed, Apollo stops.
- The questions need OpenSSH 8.4 or newer on your computer. On Windows, or with `manage_ssh_config = false` under `[remote]`, the box cannot ask questions. Run `ssh you@devbox` once in a terminal to trust the machine, and use a key from your SSH agent.

## Keybindings

`--remote-keybindings local` (the default) keeps the keybindings from your local config. `--remote-keybindings server` uses the remote server's keybindings instead. Give it at most once, and only with `--remote`.

## What differs

- Links: remote panes link URLs only; their paths name another machine's files. See [Links](Usage#links).
- Folder reporting: `host_cwd = "osc7"` sends nothing for a remote endpoint. See [Folder reporting](Usage#folder-reporting).
- `APOLLO_REMOTE_BINARY` is not supported: Apollo never uploads itself to another machine, and setting it stops with an error that shows the install command.
- Remote config diagnostics stay visible; Apollo filters the expected `[apollo]`-only warning only on a local connection.

## Remote Apollo

The remote machine runs Apollo. Install the same release there first, with the one-line installer from [Install](Install), so `apollo` and `apollo-server` sit in `~/.local/bin` (or on `PATH`). apollo looks for that `apollo` and uses it; the remote `apollo` starts its own `apollo-server` the same way it does locally.

If no matching Apollo is found, apollo stops with `no matching Apollo <version> on <host> (looked for ...); install it there with: curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh`. For a Windows host it shows the PowerShell command from [Install](Install#install-on-windows) instead. `apollo --remote` never installs anything on the remote machine. Only the command palette can, and only after you confirm the command it shows. Apollo never uploads itself, and it never replaces a running remote server.
