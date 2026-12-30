# Install

[简体中文](Install-zh-CN)

## Choose a runtime

Apollo is a client, `apollo`, and its runtime, `apollo-server`. Both come from the same release and live in the same directory. `apollo` attaches to a compatible listener first, even if its build is older than the installed pair. If no listener runs, it starts the `apollo-server` next to its own executable. A missing sibling is an error that shows the install command; an invalid or mismatched sibling is an error too. Installing a new pair does not migrate a running session, and an incompatible listener is not taken over.

Apollo keeps its config, sockets and sessions in `~/.config/apollo` and its state in `~/.local/state/apollo`. [Remote](Remote) uses the Apollo that is installed on the other machine. Apollo never uploads itself, and [installs itself there](Remote#add-a-machine) only after you confirm the command it shows.

## One-line install

On a Mac with Apple silicon or on Linux, run:

```sh
curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh
```

It requires Python 3.7 or newer and curl. A Mac needs macOS 11 or newer. Linux also needs glibc 2.28 or newer, as in Ubuntu 20.04, Debian 10 and RHEL 8; releases before 0.5.7 need glibc 2.39. The installer checks the glibc before it downloads. It selects the latest published release, verifies the checksum for this OS and architecture before extraction, installs both binaries under `~/.local/opt/apollo-<version>-<build>`, and links `apollo` and `apollo-server` into `~/.local/bin`. A link is replaced only when it already points into an Apollo install; any other file there is left alone and reported. If `~/.local/bin` is not on `PATH`, the installer prints the line to add to your shell profile.

Version 0.5.8 is the last one for Intel Macs. On an Intel Mac, the installer says so and changes nothing. It still installs 0.5.8 there with `--version 0.5.8`.

Pass options after `-s --`, for example `curl -fsSL … | sh -s -- --version 0.2.0`:

- `--version <x.y.z>` selects a published version.
- `--no-link` skips the `~/.local/bin` links; run the printed command instead.
- `--install-root <directory>` changes the parent of the versioned directory.
- `--from-dir <directory>` uses an already downloaded zip and its trusted `SHA256SUMS`; it requires `--version`.

The same script runs from a checkout as `sh ./install.sh`. Reinstalling identical files leaves them untouched; a conflicting installation is never overwritten. Neither the script nor Apollo starts or stops a service.

## Install on Windows

On Windows x64 (Windows 10 October 2018 or newer), run this in PowerShell or Command Prompt:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.ps1 | iex"
```

It selects the latest published release, verifies the checksum before extraction, and installs both programs under `%LOCALAPPDATA%\Apollo\releases\apollo-<version>-<build>`. It prints the command to start Apollo and a line that adds it to `PATH` for the current shell. To keep it on `PATH`, add that directory to your user `Path` in Windows Settings. The programs are not code-signed, so Windows may show a warning.

To pass options, run this in PowerShell:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.ps1))) -Version 0.5.0
```

- `-Version <x.y.z>` selects a published version. Windows downloads start with 0.5.0.
- `-InstallRoot <directory>` changes the parent of the versioned directory.
- `-FromDir <directory>` uses an already downloaded zip and its trusted `SHA256SUMS`; it requires `-Version`.
- `-BinaryDir <directory>` installs a trusted matching pair that you built.

### Build on Windows

From a trusted Git checkout, run `.\install.ps1` without options in PowerShell to build and install the pair. Install the x64 MSVC Rust toolchain (the repository pins Rust 1.96.1), Visual Studio C++ Build Tools with the Windows SDK, and Zig 0.16.0 first. The script uses Cargo and installs to the same place as a download.

Agent hooks run the `apollo` command to report to Apollo. After any upgrade, `apollo integration status` lists the hooks that are out of date. Run `apollo integration install <agent>` again for each of them.

## Download

Download `SHA256SUMS` and one zip from the same [GitHub release](https://github.com/ForYouzi/apollo-tui/releases):

- `apollo-<version>-macos-aarch64.zip` for Apple silicon
- `apollo-<version>-macos-x86_64.zip` for Intel Macs, up to 0.5.8
- `apollo-<version>-linux-x86_64.zip` for x86_64 Linux
- `apollo-<version>-linux-aarch64.zip` for arm64 Linux
- `apollo-<version>-windows-x86_64.zip` for x64 Windows, from 0.5.0

New Apollo releases use only `vX.Y.Z`, for example `v0.2.0`. Each number is zero or starts with a nonzero digit. Do not add a prefix, a preview suffix or build metadata. Historical releases keep their original tags and download URLs. A manual workflow run only builds and checks the files; it does not publish.

CI generates the GitHub Release description; there is no release-notes file in the repository or downloads. The comparison starts at the nearest published Apollo stable release on the first-parent history with matching Apollo archives and checksums. Upstream tags and historical previews do not set the boundary. The description links merged fork PRs and completed issues attributed to those PRs or to the exact version milestone (for example, `apollo v0.2.0` or `v0.2.0`). In a PR description, use a line such as `Refs #28` for a completed issue in this release window. Open and not-planned issues are not listed as resolved.

## Verify and install

In the download directory, verify before extracting:

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
```

Continue only if the command succeeds and the zip you chose is listed as `OK`. Use a new directory, never an old installation. For example, on Apple silicon:

```sh
mkdir apollo-0.2.0 && unzip apollo-0.2.0-macos-aarch64.zip -d apollo-0.2.0
./apollo-0.2.0/apollo --version
./apollo-0.2.0/apollo-server --version
```

On Windows, compare the hash with the line for your zip in `SHA256SUMS`, then extract it:

```powershell
(Get-FileHash .\apollo-0.5.0-windows-x86_64.zip).Hash
Expand-Archive .\apollo-0.5.0-windows-x86_64.zip -DestinationPath apollo-0.5.0
.\apollo-0.5.0\apollo.exe --version
.\apollo-0.5.0\apollo-server.exe --version
```

The zip contains exactly two top-level executables. Expect `apollo 0.2.0 (<commit>)` and `apollo-server 0.2.0 (<commit>)` with the same commit. Put the verified directory on `PATH`; keep the files together and do not mix builds. Neither program updates itself. `apollo update` prints the one-line installer without running it. On an Intel Mac, 0.5.8 prints it too, and the installer then says that there is no newer version. The legacy `apollo channel set stable` and `apollo channel set preview` commands print the same installer and do not change the config or restart the server. Keep the old directory for rollback.

## Start a separate session

Choose an unused session name in place of `NAME`. Run `apollo-server --session NAME server` in one terminal and `apollo --session NAME` in another. This starts a separate listener without disturbing other sessions. Without an explicit start, `apollo --session NAME` follows the local selection rules above.

## Restart and recovery

### What returns

Your programs run in apollo-core, not in Apollo. They go on when every window closes. After a stop or crash of apollo-core, or a restart of the computer, run `apollo` again, with `--session NAME` for a named session. The window brings back that session's workspaces, tabs, splits, folders, names and background agents, one pane after the other. Only a window does this: a command such as `apollo pane list` shows everything and starts nothing. A command that types into a pane or reads it brings that one pane back.

Every pane gets a new shell or its agent again. Process memory and unsaved work are gone. `[session].resume_agents_on_restore` is `true` by default: an agent whose conversation is known goes on with it, for example with `claude --resume <id>`. Its program and its saved conversation must still be there. If the folder of a pane is gone, the pane says so and waits; Apollo never starts it in another folder. See [After a restart](Configuration#after-a-restart) for the settings.

The name of an agent stays hidden until the same kind of agent runs in that pane again, with the same conversation if it is known.

### Where the layout is saved

apollo-core saves the layout at every change, with a copy of the state before. The folder of a pane is saved about a second after its shell changes it. After a power loss, the last change can be missing.

### A damaged layout

If the saved layout is damaged, apollo-core takes its copy. The window then says that the last change is missing, or that the layout is lost. While the file can't be read at all, Apollo doesn't start and changes nothing. Solve the problem that it names and try again.

## Move from apollo-server

Before 1.0.0, programs ran in `apollo-server`. A running program can't move to apollo-core, so it stays there until you end it.

If an old server runs when you open the first window, Apollo says once what is in it and how to open it with the old version. Press Enter to go on. Commands and scripts are not told.

`apollo import` makes the workspaces of the old server again on apollo-core: tabs, splits, folders, names, background agents, and the conversations of agents. It reads the old saved files and changes none of them. It never touches a running old server.

- `apollo import --check` changes nothing. It only says what would be made, and what can't come along: the running programs, the text on the screens, and folders that are gone.
- Run the import while the old server still runs, if you can. Then it reads how each agent was started, and prints the command that goes on with the conversation with the same options, such as the permission mode. End the agent in the old server, then start it in its new pane.
- No agent gets more rights by the import. If Apollo can't read how an agent was started, because it has ended or the old server doesn't answer, its pane gets a shell. The import prints the command without the options: check what the agent may do, then start it yourself. Only an agent whose command the old server saved goes on by itself in the next window, and only when the old server has ended.
- You can run the import again. What it made before is not made twice, also when you closed it since. If an import was cut off, run it again after 15 seconds. It ends no program that it didn't start itself. If the one before left terminals that no pane shows, it prints the commands to remove them.
- `apollo --session NAME import` imports a named session. apollo-core allows 1 to 32 of `a-z 0-9 - _ .` in a name. For an old name that doesn't fit, choose a new one: `apollo --session NEW import --from OLD`.

When you need the old server no longer, stop it with its own version and delete the old files in `~/.config/apollo`: `session.json`, `session-history.json`, `session-snapshots`, `session-backups`, and the same ones in `sessions/NAME`. Keep `config.toml` and `plugins.json`.

To go back, install the last version with `apollo-server`; its saved session is as it was:

```sh
curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh -s -- --version 0.5.8
```

## Switch or roll back

- Save work inside every pane. From a separate terminal, use `apollo session list --json` to check the exact name, `running` flag and `session_dir`. Back up `session.json` and `session-history.json` if present from that directory to a private directory outside the session. Keep a copy of the active config and the previous release. Do not copy sockets. A snapshot is not a backup of live processes or conversations.
- When everyone using that session is ready, run `apollo --session NAME server stop`. This ends the named session’s panes and live processes, including agents. Wait for `running: false` in the session list; don’t remove sockets or overwrite running executables. Back up the final snapshot and history separately before another server opens them.
- Switch `PATH` to the pristine, verified pair and start `apollo-server --session NAME server`. In another terminal, attach with `apollo --session NAME`. Other sessions need not be stopped.
- To roll back, save work, stop the same named listener again and keep its final files. Start the previous matching pair. Both pairs read the v3 snapshot format. If you need the earlier state, restore the matching backed-up snapshot and history while the listener is stopped; doing so replaces changes made since the backup.
