# Install

[简体中文](Install-zh-CN)

## Choose a runtime

The `apollo` client works with a stock herdr 0.9.5 server or the optional local `apollo-server`. It attaches to a compatible listener first, even if its build is older than the installed pair. Installing the pair does not migrate a running session. An incompatible listener is not taken over.

For local autostart, install the matching `apollo-server` beside the actual client executable. Only a missing sibling falls back to `herdr server` from `PATH`; an invalid or mismatched sibling is an error. For a client-only install, put just `apollo` in a separate directory and keep stock herdr 0.9.5 on `PATH` if you want to autostart. [Remote](Remote) uses stock herdr and never deploys the companion.

## Local installers

From a trusted checkout on macOS or Linux, run `sh ./install.sh`. It requires Python 3.7 or newer and curl. It selects the latest published stable release, verifies the checksum for this OS and architecture before extraction, and installs both binaries under `~/.local/opt/apollo-<version>-<build>`. Use `--version 0.1.3` to select a published stable version. With an already downloaded zip and its trusted checksums, run `sh ./install.sh --version 0.1.3 --from-dir /path/to/downloads`. Use `--install-root <directory>` to change the parent directory.

On Windows x64, run `.\install.ps1` in PowerShell from a trusted Git checkout. Install the x64 MSVC Rust toolchain (the repository pins Rust 1.96.1), Visual Studio C++ Build Tools with the Windows SDK, and Zig 0.16.0 first. There is no Windows release archive: the script builds both executables with Cargo and installs them under `%LOCALAPPDATA%\Apollo\releases`. To skip compilation, use `.\install.ps1 -BinaryDir C:\path\to\trusted-build` with a matching local pair. Use `-InstallRoot <directory>` to change the parent. This installation uses Windows system ConPTY; it does not install an optional ConPTY bundle or its toast-click integration.

Run the printed command to launch Apollo, or prepend the printed directory to PATH. Neither script edits shell profiles, modifies the persistent PATH, or starts or stops a service. Reinstalling identical files leaves them untouched; a conflicting installation is never overwritten. Switch back by launching the old pair.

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
mkdir apollo-0.1.3 && unzip apollo-0.1.3-macos-aarch64.zip -d apollo-0.1.3
./apollo-0.1.3/apollo --version
./apollo-0.1.3/apollo-server --version
```

The zip contains exactly two top-level executables. Expect `apollo 0.1.3 (herdr 0.9.5 <commit>)` and `apollo-server 0.1.3 (herdr 0.9.5 <commit>)` with the same commit. Put the verified directory on `PATH`; keep the files together and do not mix builds. Neither program self-updates. Keep the old directory for rollback.

## Start a separate session

Choose an unused session name in place of `NAME`. Run `apollo-server --session NAME server` in one terminal and `apollo --session NAME` in another. This starts a separate listener without disturbing a stock session. Without an explicit start, `apollo --session NAME` follows the local selection rules above.

## Switch or roll back

- Save work inside every pane. From a separate terminal, use `apollo session list --json` to check the exact name, `running` flag and `session_dir`. Back up `session.json` and `session-history.json` if present from that directory to a private directory outside the session. Keep a copy of the active config and the previous release. Do not copy sockets. A snapshot is not a backup of live processes or conversations.
- When everyone using that session is ready, run `apollo --session NAME server stop`. This ends the named session’s panes and live processes, including agents. Wait for `running: false` in the session list; don’t remove sockets or overwrite running executables. Back up the final snapshot and history separately before another server opens them.
- Switch `PATH` to the pristine, verified pair and start `apollo-server --session NAME server`. In another terminal, attach with `apollo --session NAME`. Other sessions need not be stopped.
- To roll back, save work, stop the same named listener again and keep its final files. Use the previous matching pair or explicitly start stock 0.9.5 with `herdr --session NAME server`. Stock can read the v3 snapshot but a stock save may discard optional alias evidence. If you need the earlier state, restore the matching backed-up snapshot and history while the listener is stopped; doing so replaces changes made since the backup.
