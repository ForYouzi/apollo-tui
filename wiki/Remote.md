# Remote

[简体中文](Remote-zh-CN)

## Attach

`apollo --remote <host>` (or `apollo --remote=<host>`) shows the workspaces of another machine over SSH. Give `--remote` once; the host must not start with `-`. It works only with the default launch command: with any other command apollo prints `error: --remote can only be used with the default launch command` and exits with status 2.

## Saved machines

A saved machine shows its agents in the same window as your local ones. A workspace and a tab can have programs of several machines: see [Several Machines](Several-Machines).

### Add a machine

1. Press `prefix+p`, choose `Connect to remote`, then `Add new remote machine`.
2. Fill in the form. Only `Host` is needed. `User` shows the name SSH would use; type another one to change it. You can also paste `you@devbox:2222` or `ssh -p 2222 you@devbox` into `Host`. The last line shows the `ssh` command for what you typed. `Tab` goes to the next field, and `Enter` connects.
3. Answer SSH's questions in the box: whether to trust the machine, and a password, key passphrase or code if SSH asks for one. `Esc` cancels, and then nothing is saved.
4. If apollo-core is missing on that machine or too old, the box shows the command that installs it. `Enter` runs it. `c` copies it. Without `Enter`, nothing is installed.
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
| `Ctrl+r` | Update apollo-core there to the version on your computer. Apollo asks first. The agents there keep running, and connections to it drop for a moment. You can close the box meanwhile; a notice says how it ended. |
| `Esc` | Clear the search, then go back one level. |

With the mouse, click a row to select it and click it again to open it. The keys at the bottom are buttons too.

To change only the name, right-click the machine in the sidebar and choose `Rename machine`, or choose `Rename machine` in the palette. The palette renames the machine on screen, or your only saved one; otherwise it asks which. `Local`, this computer, keeps its name.

The palette also has `Add machine`, `Disconnect machine` and `Remove machine`. `Update apollo-core` asks which computer: this one gets the newest release, another one the version of this one. In a shell that is `apollo machine update local` or `apollo machine update <machine>`.

A new name is saved at once. A new host, user or port is saved only after Apollo has connected with it. If that fails or you cancel, the machine keeps its old address. Changing the address does not stop the agents that run on the old one.

A name has at most 32 characters: small letters, digits, `-`, `_` and `.`. Apollo writes capitals small and a space as `-`.

The list belongs to apollo-core on your computer, one for each session. The Apollo app shows the same machines, and a change in one shows in the other. Machines that Apollo 0.5.8 saved go into the list when you open a window, as soon as each of them answers.

In a shell, use `apollo machine add <ssh-target>`, `apollo machine edit <machine> --target <ssh-target>`, `apollo machine list` and `apollo machine --help`. A window started with `--remote` cannot add or change machines.

### Commands for a machine

`apollo --machine <machine> <command>` runs a command on a saved machine, for example `apollo --machine office agent list`. It works for `workspace`, `worktree`, `tab`, `pane`, `agent` (not `agent attach`), `notification`, `api call`, `api subscribe`, `api snapshot`, `status server` and `server`. It can't be used together with `--session` or `--remote`.

### Passwords and keys

- Apollo does not save passwords. The box masks every answer, sends it to `ssh`, and then erases it.
- SSH keeps a login open for 10 minutes after its last use. After that, a machine that takes only a password needs a new sign-in. An SSH key in your agent avoids this.
- Programs on the other machine can use the keys of your SSH agent if you turn on `ForwardAgent yes` for that machine in `~/.ssh/config`. After a reconnect, they work again in programs that ran on. Apollo never turns this on.
- Apollo always asks before trusting a new machine, even if your SSH settings accept new keys silently. If a known machine's key has changed, Apollo stops.
- The questions need OpenSSH 8.4 or newer on your computer. On Windows the box cannot ask questions. Run `ssh you@devbox` once in a terminal to trust the machine, and use a key from your SSH agent.

### Files and pictures

Drop files on a pane of another machine, or paste their full paths and nothing else. Apollo copies the files there and types their new paths. One line says what went where, such as `copied report.pdf to devbox`. `Ctrl+v` (`remote_image_paste`) does the same with a picture in the clipboard.

- A file can have at most 16 MiB. A notice names each one that was not copied.
- The copies are for the program in that pane. They are in `~/.local/state/apollo-core/<session>/files/<terminal>/` there. apollo-core deletes them when you close the pane, or a day after its program has ended by itself, so nothing stays for good. Copy a file elsewhere to keep it.
- These paths stay text and copy nothing: a path that the other machine has too, a folder, a path with a hidden part such as `.ssh` or `.env`, and a path of the system such as `/etc/hosts`.
- What you type during a copy waits behind the paths. After 10 seconds Apollo gives the paste up, says so, and types what waited, unless [the connection is away](#what-runs-there) too.

## Keybindings

`--remote-keybindings local` (the default) keeps the keybindings from your local config. `--remote-keybindings server` uses those of the Apollo config on the remote machine, if it has one. Give it at most once, and only with `--remote`.

## What differs

- Links: `Ctrl`-click on a path opens a new tab in its folder on that machine, and your terminal gets only URLs as links. See [Links](Usage#links).
- Folder reporting: `host_cwd = "osc7"` sends nothing for a remote endpoint. See [Folder reporting](Usage#folder-reporting).
- `APOLLO_REMOTE_BINARY` is not supported: Apollo never uploads itself to another machine, and setting it stops with an error.

## What runs there

The other machine needs only `apollo-core`, which keeps the programs there running. This installs it on Linux and macOS:

```sh
curl -fsSL https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.sh | sh
```

Apollo itself is not needed there. If it is installed, a window on your computer does not start it.

Workspaces, tabs and names of a machine are kept in its own core. Every window on that machine shows the same, wherever it runs. Shells, start folders, scrollback, worktree folders and key commands there follow the Apollo config of that machine: `[terminal]`, `[session]`, `[worktrees]`, `[advanced]` and `[keys]`. Without one, they have the defaults, such as the login shell there. When one of these sections has a mistake, the window says so, and a reload keeps what it had. Colors, sounds and the sidebar are those of your computer.

When the connection is lost, or core there restarts, the window stays and connects again by itself. The programs there run on meanwhile.

- What you type reaches them if the connection is back within 10 seconds after you typed it. A wait behind a [copy](#files-and-pictures) counts too. Otherwise it is dropped, up to the end of its line.
- After you go to another machine you can type at once. What you type waits until that machine is in front, for 10 seconds at most. If it does not come, all of it is dropped up to the end of its line, and the window says so.
- After those 10 seconds, a machine is shown as `reconnecting`.
- A window started with `--remote` stays open as long as it takes. It ends only when the connection is lost and the machine asks for a login, or when someone stopped the session on your computer meanwhile.

If something is missing, Apollo says so and shows what to do:

- Core is too old there: `apollo-core on <machine> is too old; update it with: apollo machine update <machine>`
- SSH needs you: `<machine> needs a login: ...`
- No answer: `<machine> is unreachable: ...`

The window and the commands for a machine use the same session: the one you name, or the default one, also when a login there sets `APC_SESSION`.

## Changes since 0.5.8

### On another machine

- Only `apollo-core` is needed there. Apollo is never looked for, started or installed on it.
- The layout of a machine is in the core of that machine. A layout that Apollo 0.5.8 kept there stays with Apollo 0.5.8.
- Names of machines follow the rules of core, as above. There is one list for each session, shared with the Apollo app.
- Programs in a pane there get no `APOLLO_*` variables, and there is no `apollo` command for them unless you install it. They can use `apc`.
- The core there finds out which agents run and how they are, also while nobody is connected. This needs core 0.1.4 or newer there. With an older one everything else works, and a window says once `agents on <machine> show no state`, with the command that updates it.
- A pane whose program ended while no window was connected closes when the next one comes. Hooks of plugins run also with no window.
- An agent that started while no window was connected comes back as a shell. One that changed its conversation meanwhile comes back with the conversation before. If its hook told core the new conversation, it comes back with that one.
- Plugins there use `apc`: `APOLLO_BIN_PATH` leads to a program that only says that Apollo is not there. See [Plugins on another machine](Usage#plugins-on-another-machine).
- `apollo --machine <name> plugin install`, `update` and `uninstall` work, as nobody can run Apollo there for it.
- While nobody is connected, hooks run for the start of a session, for agents and for `pane.exited`. Those for the closed pane, tab and workspace run when the next window comes.
- `apollo --machine <name> server stop` ends the terminals of Apollo there. Core there runs on.
- `manage_ssh_config` under `[remote]` has no effect. Core runs `ssh`, and connections share one login.

### Everywhere

- Closing a pane ends its program. What you put in the background with `nohup` goes on.
- Core brings panes and agents back by itself, also without an open window. A pane comes back with the shell that the settings had when it was made.
- An agent comes back only with the options it was started with. If Apollo doesn't know one of them, the pane gets a shell.
- Only Claude Code and Codex come back with their options. Another agent comes back when it was started without options, or when it reported its command itself. Else its pane gets a shell.
- The setting `startup_per_agent_delay_ms` is gone. A change of `resume_agents_on_restore` counts soon after you save the file, without a restart.
