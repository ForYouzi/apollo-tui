# Install

[简体中文](Install-zh-CN)

## Requirements

apollo needs herdr 0.9.5 on your `PATH`. When no server is running, apollo starts `herdr server` from the first `herdr` on `PATH` that reports itself as herdr; it never runs a server of its own. With no herdr there, it stops with `apollo is a herdr client; install herdr (https://herdr.dev) to start a server`.

apollo runs on macOS (Apple silicon and Intel) and Linux (x86_64 and arm64).

## Download

Download the zip for your platform from [GitHub Releases](https://github.com/ForYouzi/apollo-tui/releases), unzip it and put `apollo` on your `PATH`:

- `apollo-<version>-macos-aarch64.zip`
- `apollo-<version>-macos-x86_64.zip`
- `apollo-<version>-linux-x86_64.zip`
- `apollo-<version>-linux-aarch64.zip`

Each zip holds only the `apollo` binary. There is no Windows build. Tags named `apollo-v<version>-preview.<n>` are published as pre-releases.

## Verify

Each release has a `SHA256SUMS` file. Check your download with:

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
```

`apollo --version` prints apollo's version, the herdr version it is built on and the build commit, for example `apollo 0.1.0 (herdr 0.9.5 <commit>)`.

## Updates

apollo never updates itself. `apollo update` and `apollo channel set` change nothing and print `apollo updates come from GitHub Releases`. Download a new release to update apollo; update herdr the way you installed it.
