# Install

[简体中文](Install-zh-CN)

## What you need

Apollo TUI is one program, `apollo`. Your programs run in [apollo-core](https://github.com/apollo-dev-tools/apollo-core), a program of its own that you install once. When core is missing or too old, Apollo says so in one line with the command that helps. On macOS and Linux, install core with:

```sh
curl -fsSL https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.sh | sh
```

On Windows, run:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.ps1 | iex"
```

Apollo keeps its settings and plugins in `~/.config/apollo`, and its state, such as logs, in `~/.local/state/apollo`. On Windows these are `%APPDATA%\apollo` and `%LOCALAPPDATA%\apollo`. Workspaces and their layout are in apollo-core. [Remote](Remote) needs only `apollo-core` on the other machine, and [installs it there](Remote#add-a-machine) only after you confirm the command it shows.

## One-line install

On a Mac with Apple silicon or on Linux, run:

```sh
curl -fsSL https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/install.sh | sh
```

It requires Python 3.7 or newer and curl. A Mac needs macOS 11 or newer. Linux also needs glibc 2.28 or newer, as in Ubuntu 20.04, Debian 10 and RHEL 8; releases before 0.5.7 need glibc 2.39. The installer checks the glibc before it downloads. It selects the latest published release, verifies the checksum for this OS and architecture before extraction, installs `apollo` under `~/.local/opt/apollo-<version>-<build>`, and links it into `~/.local/bin`. A link is replaced only when it already points into an Apollo install; any other file there is left alone and reported. If `~/.local/bin` is not on `PATH`, the installer prints the line to add to your shell profile.

Version 0.5.8 is the last one for Intel Macs. On an Intel Mac, the installer says so and changes nothing. It still installs 0.5.8 there with `--version 0.5.8`. That version needs no apollo-core.

Pass options after `-s --`, for example `curl -fsSL … | sh -s -- --version 1.0.1`:

- `--version <x.y.z>` selects a published version.
- `--no-link` skips the link in `~/.local/bin`; run the printed command instead.
- `--install-root <directory>` changes the parent of the versioned directory.
- `--from-dir <directory>` uses an already downloaded zip and its trusted `SHA256SUMS`; it requires `--version`.

The same script runs from a checkout as `sh ./install.sh`. Reinstalling identical files leaves them untouched; a conflicting installation is never overwritten. The script starts and stops no program. If apollo-core is missing, it ends with the command that installs it.

## Install on Windows

On Windows x64 (Windows 10 October 2018 or newer), run this in PowerShell or Command Prompt:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/install.ps1 | iex"
```

It selects the latest published release, verifies the checksum before extraction, and installs `apollo.exe` under `%LOCALAPPDATA%\Apollo\releases\apollo-<version>-<build>`. It prints the command to start Apollo and a line that adds it to `PATH` for the current shell. If apollo-core is missing, it also prints the command that installs it. To keep it on `PATH`, add that directory to your user `Path` in Windows Settings. The program is not code-signed, so Windows may show a warning.

To pass options, run this in PowerShell:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/install.ps1))) -Version 1.0.1
```

- `-Version <x.y.z>` selects a published version, from 0.5.0 on.
- `-InstallRoot <directory>` changes the parent of the versioned directory.
- `-FromDir <directory>` uses an already downloaded zip and its trusted `SHA256SUMS`; it requires `-Version`.
- `-BinaryDir <directory>` installs a trusted `apollo.exe` that you built.

### Build on Windows

From a trusted Git checkout, run `.\install.ps1` without options in PowerShell to build and install Apollo. Install the x64 MSVC Rust toolchain (the repository pins Rust 1.101.0), Visual Studio C++ Build Tools with the Windows SDK, and Zig 0.16.0 first. The script uses Cargo and installs to the same place as a download.

## Agent hooks

Apollo sees by itself which agents run. A hook tells more: the conversation, so that the agent can go on with it after a restart, and for some agents the state. It also tells Claude Code, Codex and GitHub Copilot CLI that they run in Apollo, their id and name there, and to use `apc` first. Claude Code takes the name that you gave it as the title of its conversation. The page [Agents](https://github.com/apollo-dev-tools/apollo-core/wiki/Agents) of apollo-core lists the agents.

- `apollo integration install <agent>` adds the hook, for example `apollo integration install claude`.
- `apollo integration uninstall <agent>` removes it.
- `apollo integration status` shows every hook. With `--outdated-only` it shows only those that are out of date.

Agent hooks report to apollo-core and need no program of Apollo. When a window opens, Apollo writes the hooks of an older version on this computer again. It does so only when nothing but its own files changes: your settings stay as they are, a hook of a newer version stays, and nothing is installed that was not there. `apollo integration status` lists the hooks that are still out of date, also on another machine. Run `apollo integration install <agent>` for each of them.

## Download

Download `SHA256SUMS` and one zip from the same [GitHub release](https://github.com/apollo-dev-tools/apollo-tui/releases):

- `apollo-<version>-macos-aarch64.zip` for Apple silicon
- `apollo-<version>-macos-x86_64.zip` for Intel Macs, up to 0.5.8
- `apollo-<version>-linux-x86_64.zip` for x86_64 Linux
- `apollo-<version>-linux-aarch64.zip` for arm64 Linux
- `apollo-<version>-windows-x86_64.zip` for x64 Windows, from 0.5.0

New Apollo releases use only `vX.Y.Z`, for example `v0.2.0`. Each number is zero or starts with a nonzero digit. Do not add a prefix, a preview suffix or build metadata. Historical releases keep their original tags and download URLs. A manual workflow run only builds and checks the files; it does not publish.

CI generates the GitHub Release description; there is no release-notes file in the repository or downloads. It says what is new, what to download, which issues are resolved, which commits came since the last release, and what was checked. The comparison starts at the nearest published Apollo stable release on the first-parent history with matching Apollo archives and checksums. Upstream tags and historical previews do not set the boundary. The description has a line with a link to its PR for each commit on `master`, and the completed issues attributed to those PRs or to the exact version milestone (for example, `apollo v0.2.0` or `v0.2.0`). In a PR description, use a line such as `Refs #28` for a completed issue in this release window. Open and not-planned issues are not listed as resolved.

## Verify and install

In the download directory, verify before extracting:

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
```

Continue only if the command succeeds and the zip you chose is listed as `OK`. Use a new directory, never an old installation. For example, on Apple silicon:

```sh
mkdir apollo-1.0.1 && unzip apollo-1.0.1-macos-aarch64.zip -d apollo-1.0.1
./apollo-1.0.1/apollo --version
```

On Windows, compare the hash with the line for your zip in `SHA256SUMS`, then extract it:

```powershell
(Get-FileHash .\apollo-1.0.1-windows-x86_64.zip).Hash
Expand-Archive .\apollo-1.0.1-windows-x86_64.zip -DestinationPath apollo-1.0.1
.\apollo-1.0.1\apollo.exe --version
```

The zip contains `apollo` (`apollo.exe` on Windows), `LICENSE`, `NOTICE` and `THIRD-PARTY-NOTICES`, the licenses of everything built in. Expect `apollo 1.0.1 (<commit>)`. Put the verified directory on `PATH`. Apollo does not update itself. `apollo update` prints the one-line installer without running it. On an Intel Mac, 0.5.8 prints it too, and the installer then says that there is no newer version. Keep the old directory for rollback.

## Start a separate session

Choose an unused session name in place of `NAME` and run `apollo --session NAME`. This starts a core of its own, with its own workspaces, and disturbs no other session. See [Sessions](Usage#sessions).

## Restart and recovery

### What returns

Your programs run in apollo-core, not in Apollo. They go on when every window closes. After a stop or crash of apollo-core, or a restart of the computer, run `apollo` again, with `--session NAME` for a named session. A command such as `apollo pane list` starts apollo-core too. As soon as it runs, it brings back that session's workspaces, tabs, splits, folders, names and background agents. No window has to be open for that. One case is different: when `apollo server stop` ended your panes but apollo-core went on for other programs, they wait for the next window. A command that types into a pane or reads it brings that one pane back.

Every pane gets a new shell or its agent again. Process memory and unsaved work are gone. `[session].resume_agents_on_restore` is `true` by default: an agent whose conversation is known goes on with it, for example with `claude --resume <id>`. Its program and its saved conversation must still be there. If the folder of a pane is gone, the pane says so and waits, and starts by itself when the folder is there again. It never starts in another folder. See [After a restart](Configuration#after-a-restart) for the settings.

The name of an agent stays hidden until the same kind of agent runs in that pane again, with the same conversation if it is known.

### Where the layout is saved

apollo-core saves the layout at every change, with a copy of the state before. The folder of a pane is saved about a second after its shell changes it. After a power loss, the last change can be missing.

### A damaged layout

If the saved layout is damaged, apollo-core takes its copy. The window then says that the last change is missing, or that the layout is lost. While the file can't be read at all, Apollo doesn't start and changes nothing. Solve the problem that it names and try again.

## Move from apollo-server

Before 1.0.0, programs ran in `apollo-server`. A running program can't move to apollo-core, so it stays there until you end it.

If an old server runs when you open the first window, Apollo says once what is in it and how to open it with the old version. Press Enter to go on. Commands and scripts are not told.

`apollo import` makes the workspaces of the old server again on apollo-core: tabs, splits, folders, names, background agents, and the conversations of agents. It also adds the plugins that you had, for all sessions. It reads the old saved files and changes none of them. It never touches a running old server.

- `apollo import --check` changes nothing. It only says what would be made, and what can't come along: the running programs, the text on the screens, and folders that are gone.
- Run the import while the old server still runs, if you can. Then it reads how each agent was started, and prints the command that goes on with the conversation with the same options, such as the permission mode. End the agent in the old server, then start it in its new pane.
- No agent gets more rights by the import. If Apollo can't read how an agent was started, because it has ended or the old server doesn't answer, its pane gets a shell. The import prints the command without the options: check what the agent may do, then start it yourself. Only an agent whose command the old server saved goes on by itself in the next window, and only when the old server has ended.
- You can run the import again. What it made before is not made twice, also when you closed it since. If an import was cut off, run it again after 15 seconds. It ends no program that it didn't start itself. If the one before left terminals that no pane shows, it prints the commands to remove them.
- `apollo --session NAME import` imports a named session. apollo-core allows 1 to 32 of `a-z 0-9 - _ .` in a name. For an old name that doesn't fit, choose a new one: `apollo --session NEW import --from OLD`.

When you need the old server no longer, stop it with its own version and delete the old files in `~/.config/apollo`: `session.json`, `session-history.json`, `session-snapshots`, `session-backups`, and the same ones in `sessions/NAME`. Keep `config.toml` and the folder `plugins`. `plugins.json` can go too after the import. While it is there, another import adds a plugin again that you uninstalled.

To go back, install the last version with `apollo-server`; its saved session is as it was:

```sh
curl -fsSL https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/install.sh | sh -s -- --version 0.5.8
```

On Windows, run this in PowerShell, then start it with the command that it prints:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/install.ps1))) -Version 0.5.8
```

## Switch or roll back

- Every version has a directory of its own, so an old one stays until you delete it. Don’t overwrite running executables.
- Programs keep running in apollo-core while you change the version of Apollo. An open window keeps its version. To use the new one, close the window and run `apollo` again.
- To go back to an earlier version from 1.0.0 on, run the installer with its `--version`, or put its directory on `PATH` again. If the core you have is too new for it, Apollo says so and changes nothing. To go back to 0.5.8, see [Move from apollo-server](#move-from-apollo-server).
- `apollo-core update` gets the newest apollo-core. `apollo machine update local` does the same. Your programs keep running.
- You need not stop a session for this. `apollo --session NAME server stop` ends the named session’s panes and live processes, including agents, so save your work first.
