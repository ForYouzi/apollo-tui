# Remote

[简体中文](Remote-zh-CN)

## Attach

`apollo --remote <host>` (or `apollo --remote=<host>`) attaches over SSH to Apollo on another machine. Give `--remote` once; the host must not start with `-`. It works only with the default launch command: with any other command apollo prints `error: --remote can only be used with the default launch command` and exits with status 2.

## Saved machines

A saved machine shows its agents in the same window as your local ones. One tab always belongs to one machine.

### Add a machine

1. Press `prefix+p`, choose `Connect to remote`, then `Add new remote machine`.
2. Fill in the form. Only `Host` is needed. `User` shows the name SSH would use; type another one to change it. You can also paste `you@devbox:2222` or `ssh -p 2222 you@devbox` into `Host`. The last line shows the `ssh` command for what you typed. `Tab` goes to the next field, and `Enter` connects.
3. Answer SSH's questions in the box: whether to trust the machine, and a password, key passphrase or code if SSH asks for one. `Esc` cancels, and then nothing is saved.
4. If Apollo is not on that machine, the box shows the install command. `Enter` runs exactly that command there. `c` copies it.
5. When the machine is connected, start Claude Code, Codex or a terminal there, or press `Esc`.

You can also type or paste an address in the list. `connect to ...` then connects without the form.

Below your saved machines, the list shows hosts from your SSH files. Apollo reads the names from `~/.ssh/config`, the files it includes, and `~/.ssh/known_hosts`. It skips patterns, hashed names and code hosting sites. Choose a host to open the form with its name filled in, for example to set the username. Apollo never changes these files; `ssh` adds a machine to `known_hosts` after you trust it.

Only `-p` and `-l` work in a pasted command. Put other SSH options in `~/.ssh/config` and add the machine by its name there.

### Manage machines

`Connect to remote` does everything below. A machine name or an address typed there finds it too, and opens the list with that search.

The list shows your saved machines with their address, state and number of agents. While another machine is on screen, it also shows this computer, so you can go back. Type to search. These keys work on the selected machine:

| Key | Action |
| --- | --- |
| `Enter` | Go there. If the machine is not connected, sign in, reconnect or turn it on first. The bottom line says which. |
| `Tab` | Edit the host, user, port and name. |
| `Ctrl+t` | Turn it off. Apollo disconnects and stays disconnected until you turn it on. The agents there keep running. |
| `Ctrl+d` | Remove it from the list. Apollo asks first, and the agents there keep running. |
| `Esc` | Clear the search, then go back one level. |

With the mouse, click a row to select it and click it again to open it. The keys at the bottom are buttons too.

To change only the name, right-click the machine in the sidebar and choose `Rename machine`, or choose `Rename machine` in the palette. The palette renames the machine on screen, or your only saved one; otherwise it asks which. `Local`, this computer, keeps its name.

A new name is saved at once. A new host, user or port is saved only after Apollo has connected with it. If that fails or you cancel, the machine keeps its old address. Changing the address does not stop the agents that run on the old one.

In a shell, use `apollo machine add <ssh-target>`, `apollo machine edit <machine> --target <ssh-target>`, `apollo machine list` and `apollo machine --help`. A window started with `--remote` cannot add or change machines.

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
