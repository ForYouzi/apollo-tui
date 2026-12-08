# Install

[简体中文](Install-zh-CN)

## Choose a runtime

Apollo is a client, `apollo`, and its runtime, `apollo-server`. Both come from the same release and live in the same directory. `apollo` attaches to a compatible listener first, even if its build is older than the installed pair. If no listener runs, it starts the `apollo-server` next to its own executable. A missing sibling is an error that shows the install command; an invalid or mismatched sibling is an error too. Installing a new pair does not migrate a running session, and an incompatible listener is not taken over.

Apollo keeps its config, sockets and sessions in `~/.config/apollo` and its state in `~/.local/state/apollo`. A herdr install on the same machine keeps working: Apollo uses its own folders, socket names, `APOLLO_*` environment variables and agent hook files. [Remote](Remote) attaches to an Apollo already installed on the other machine and never uploads or installs Apollo there.

## One-line install

On macOS or Linux, run:

```sh
curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh
```

It requires Python 3.7 or newer and curl. It selects the latest published release, verifies the checksum for this OS and architecture before extraction, installs both binaries under `~/.local/opt/apollo-<version>-<build>`, and links `apollo` and `apollo-server` into `~/.local/bin`. A link is replaced only when it already points into an Apollo install; any other file there is left alone and reported. If `~/.local/bin` is not on `PATH`, the installer prints the line to add to your shell profile.

Pass options after `-s --`, for example `curl -fsSL … | sh -s -- --version 0.2.0`:

- `--version <x.y.z>` selects a published version.
- `--no-link` skips the `~/.local/bin` links; run the printed command instead.
- `--install-root <directory>` changes the parent of the versioned directory.
- `--from-dir <directory>` uses an already downloaded zip and its trusted `SHA256SUMS`; it requires `--version`.

The same script runs from a checkout as `sh ./install.sh`. Reinstalling identical files leaves them untouched; a conflicting installation is never overwritten. Neither the script nor Apollo starts or stops a service.

On Windows x64, run `.\install.ps1` in PowerShell from a trusted Git checkout. Install the x64 MSVC Rust toolchain (the repository pins Rust 1.96.1), Visual Studio C++ Build Tools with the Windows SDK, and Zig 0.16.0 first. There is no Windows release archive: the script builds both executables with Cargo and installs them under `%LOCALAPPDATA%\Apollo\releases`. To skip compilation, use `.\install.ps1 -BinaryDir C:\path\to\trusted-build` with a matching local pair. Use `-InstallRoot <directory>` to change the parent.

## Upgrade from 0.1.x

Apollo 0.2.0 no longer shares herdr's folder. On the first `apollo` start, it copies `~/.config/herdr/config.toml` (or `$XDG_CONFIG_HOME/herdr/config.toml`) to `~/.config/apollo/config.toml` once, as a regular file, and leaves the herdr file untouched. If that file is a link, Apollo copies what it points to; update tools that generate it to write the Apollo path instead. Sessions start fresh, and nothing under `~/.config/herdr` is moved or deleted. When `APOLLO_CONFIG_PATH` is set, Apollo skips migration. On Windows without `XDG_CONFIG_HOME`, Apollo looks under `%APPDATA%`, or `%USERPROFILE%\AppData\Roaming` if `APPDATA` is unset, for both the old and new config directories.

Agent hooks installed by 0.1.x report to herdr names Apollo no longer reads. Run `apollo integration install <agent>` for each agent you use. This adds Apollo's own hook files next to any herdr hooks and never edits or removes herdr's.

## Download

Download `SHA256SUMS` and one zip from the same [GitHub release](https://github.com/ForYouzi/apollo-tui/releases):

- `apollo-<version>-macos-aarch64.zip` for Apple silicon
- `apollo-<version>-macos-x86_64.zip` for Intel Macs
- `apollo-<version>-linux-x86_64.zip` for x86_64 Linux
- `apollo-<version>-linux-aarch64.zip` for arm64 Linux

There is no Windows release zip. New Apollo releases use only `vX.Y.Z`, for example `v0.2.0`. Each number is zero or starts with a nonzero digit. Do not add a prefix, a preview suffix or build metadata. Historical releases keep their original tags and download URLs. A manual workflow run only builds and checks the files; it does not publish.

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

The zip contains exactly two top-level executables. Expect `apollo 0.2.0 (<commit>)` and `apollo-server 0.2.0 (<commit>)` with the same commit. Put the verified directory on `PATH`; keep the files together and do not mix builds. Neither program updates itself. `apollo update` prints the one-line installer without running it. The legacy `apollo channel set stable` and `apollo channel set preview` commands print the same installer and do not change the config or restart the server. Keep the old directory for rollback.

## Start a separate session

Choose an unused session name in place of `NAME`. Run `apollo-server --session NAME server` in one terminal and `apollo --session NAME` in another. This starts a separate listener without disturbing other sessions. Without an explicit start, `apollo --session NAME` follows the local selection rules above.

## Switch or roll back

- Save work inside every pane. From a separate terminal, use `apollo session list --json` to check the exact name, `running` flag and `session_dir`. Back up `session.json` and `session-history.json` if present from that directory to a private directory outside the session. Keep a copy of the active config and the previous release. Do not copy sockets. A snapshot is not a backup of live processes or conversations.
- When everyone using that session is ready, run `apollo --session NAME server stop`. This ends the named session’s panes and live processes, including agents. Wait for `running: false` in the session list; don’t remove sockets or overwrite running executables. Back up the final snapshot and history separately before another server opens them.
- Switch `PATH` to the pristine, verified pair and start `apollo-server --session NAME server`. In another terminal, attach with `apollo --session NAME`. Other sessions need not be stopped.
- To roll back, save work, stop the same named listener again and keep its final files. Start the previous matching pair. Apollo 0.1.x used herdr's folder, so a 0.1.x pair does not see 0.2.0 sessions. Both read the v3 snapshot format. If you need the earlier state, restore the matching backed-up snapshot and history while the listener is stopped; doing so replaces changes made since the backup.
