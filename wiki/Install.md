# Install

[简体中文](Install-zh-CN)

## Choose a runtime

Apollo is a client, `apollo`, and its runtime, `apollo-server`. Both come from the same release and live in the same directory. `apollo` attaches to a compatible listener first, even if its build is older than the installed pair. If no listener runs, it starts the `apollo-server` next to its own executable. A missing sibling is an error that shows the install command; an invalid or mismatched sibling is an error too. Installing a new pair does not migrate a running session, and an incompatible listener is not taken over.

Apollo keeps its config, sockets and sessions in `~/.config/apollo` and its state in `~/.local/state/apollo`. A herdr install on the same machine keeps working: Apollo uses its own folders, socket names, `APOLLO_*` environment variables and agent hook files. [Remote](Remote) uses the Apollo that is installed on the other machine. Apollo never uploads itself, and [installs itself there](Remote#add-a-machine) only after you confirm the command it shows.

## One-line install

On macOS or Linux, run:

```sh
curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh
```

It requires Python 3.7 or newer and curl. Linux also needs glibc 2.28 or newer, as in Ubuntu 20.04, Debian 10 and RHEL 8; releases before 0.5.7 need glibc 2.39. The installer checks this before it downloads. It selects the latest published release, verifies the checksum for this OS and architecture before extraction, installs both binaries under `~/.local/opt/apollo-<version>-<build>`, and links `apollo` and `apollo-server` into `~/.local/bin`. A link is replaced only when it already points into an Apollo install; any other file there is left alone and reported. If `~/.local/bin` is not on `PATH`, the installer prints the line to add to your shell profile.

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

If the build fails with `STL1000: Unexpected compiler version, expected Clang 22 or newer`, the MSVC headers require a newer Clang than Zig 0.16.0 provides. In a new PowerShell session, build without libghostty-vt SIMD support. The setting applies only to that session and its child processes:

```powershell
$env:LIBGHOSTTY_VT_SIMD = 'false'
.\install.ps1
```

## Upgrade from 0.1.x

Apollo 0.2.0 no longer shares herdr's folder. On the first `apollo` start, it copies `~/.config/herdr/config.toml` (or `$XDG_CONFIG_HOME/herdr/config.toml`) to `~/.config/apollo/config.toml` once, as a regular file, and leaves the herdr file untouched. If that file is a link, Apollo copies what it points to; update tools that generate it to write the Apollo path instead. Sessions start fresh, and nothing under `~/.config/herdr` is moved or deleted. When `APOLLO_CONFIG_PATH` is set, Apollo skips migration. On Windows without `XDG_CONFIG_HOME`, Apollo looks under `%APPDATA%`, or `%USERPROFILE%\AppData\Roaming` if `APPDATA` is unset, for both the old and new config directories.

Agent hooks installed by 0.1.x report to herdr names Apollo no longer reads. Run `apollo integration install <agent>` for each agent you use. This adds Apollo's own hook files next to any herdr hooks and never edits or removes herdr's.

Agent hooks run the `apollo` command to report to Apollo. After any upgrade, `apollo integration status` lists the hooks that are out of date. Run `apollo integration install <agent>` again for each of them.

## Download

Download `SHA256SUMS` and one zip from the same [GitHub release](https://github.com/ForYouzi/apollo-tui/releases):

- `apollo-<version>-macos-aarch64.zip` for Apple silicon
- `apollo-<version>-macos-x86_64.zip` for Intel Macs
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

The zip contains exactly two top-level executables. Expect `apollo 0.2.0 (<commit>)` and `apollo-server 0.2.0 (<commit>)` with the same commit. Put the verified directory on `PATH`; keep the files together and do not mix builds. Neither program updates itself. `apollo update` prints the one-line installer without running it. The legacy `apollo channel set stable` and `apollo channel set preview` commands print the same installer and do not change the config or restart the server. Keep the old directory for rollback.

## Start a separate session

Choose an unused session name in place of `NAME`. Run `apollo-server --session NAME server` in one terminal and `apollo --session NAME` in another. This starts a separate listener without disturbing other sessions. Without an explicit start, `apollo --session NAME` follows the local selection rules above.

## Restart and recovery

### What returns

After a server stop, crash, or machine restart, run `apollo --session NAME` with the same session name. If no compatible listener is running, Apollo starts its matching local server and restores that session's saved workspaces, tabs, pane layout, working directories, labels, and detached agents. This is on-demand restore, not a boot service that starts every saved session. Detaching a client while its server stays alive leaves the existing processes running.

A restarted server creates fresh shell and agent processes; it cannot restore process memory or unsaved work. `[session].resume_agents_on_restore` defaults to `true`. Supported agents with saved native session references can reopen their own conversations, including `claude --resume <id>` and `copilot --resume=<id>`. This requires the provider's executable and saved conversation to remain available. Set the option to `false` to disable automatic agent resume.

Saved Apollo agent names and aliases are not proof that an agent is running. Aliases become active only after matching live agent evidence confirms their owner and any saved native session reference. Native session titles remain unavailable until the current agent reports them. A missing working directory or shell leaves an unavailable pane with an error; a missing provider or failed resume command reports its error in that pane. Apollo does not substitute an unrelated conversation. Other restored panes remain usable.

### Checkpoints

The first unsaved session change schedules a save to begin after five seconds. Continuous changes do not push that deadline back. This is a save-start target, not a disk-completion guarantee; an in-progress save or I/O delay can take longer. A clean server stop waits for an in-progress save and synchronously saves the latest state before exit, or keeps the final pane-exit checkpoint if nothing changed afterward. Save errors are logged.

A forced kill or power loss can recover only the last completed checkpoint. Changes since that checkpoint, process memory, and unsaved provider data can be lost. Save important work in the tools running inside the panes; Apollo's layout snapshot does not replace their backups.

### Damaged snapshots

When `session.json` is corrupt, Apollo looks for the newest valid supported copy in `session-snapshots` and `session-backups` under that same session directory. It does not search other named sessions. Recovery leaves the corrupt primary in place until the writer preserves it before replacement. If preservation fails, the writer does not overwrite it. Without a usable copy, Apollo shows a notice and protects the original before any later replacement.

A missing `session.json` does not trigger backup recovery, so an intentionally cleared session is not brought back. A primary snapshot from a newer format, or a read error other than a missing file, blocks both recovery and session writes for that server run. The client shows a recovery or protection notice. Keep the affected files, resolve the version or access problem, and restart the same session when safe; stopping it ends its live processes. Do not delete the primary or copy another session's files over it to dismiss the notice.

## Switch or roll back

- Save work inside every pane. From a separate terminal, use `apollo session list --json` to check the exact name, `running` flag and `session_dir`. Back up `session.json` and `session-history.json` if present from that directory to a private directory outside the session. Keep a copy of the active config and the previous release. Do not copy sockets. A snapshot is not a backup of live processes or conversations.
- When everyone using that session is ready, run `apollo --session NAME server stop`. This ends the named session’s panes and live processes, including agents. Wait for `running: false` in the session list; don’t remove sockets or overwrite running executables. Back up the final snapshot and history separately before another server opens them.
- Switch `PATH` to the pristine, verified pair and start `apollo-server --session NAME server`. In another terminal, attach with `apollo --session NAME`. Other sessions need not be stopped.
- To roll back, save work, stop the same named listener again and keep its final files. Start the previous matching pair. Apollo 0.1.x used herdr's folder, so a 0.1.x pair does not see 0.2.0 sessions. Both read the v3 snapshot format. If you need the earlier state, restore the matching backed-up snapshot and history while the listener is stopped; doing so replaces changes made since the backup.
