# 安装

[English](Install)

## 要求

apollo 需要 `PATH` 上有 herdr 0.9.5。没有服务器在运行时，apollo 会从 `PATH` 上第一个自报为 herdr 的 `herdr` 启动 `herdr server`；它从不运行自己的服务器。如果那里没有 herdr，它会停下并提示 `apollo is a herdr client; install herdr (https://herdr.dev) to start a server`。

apollo 可在 macOS（Apple 芯片和 Intel）和 Linux（x86_64 和 arm64）上运行。

## 下载

从 [GitHub Releases](https://github.com/ForYouzi/apollo-tui/releases) 下载适合你平台的 zip，解压后把 `apollo` 放到 `PATH` 上：

- `apollo-<version>-macos-aarch64.zip`
- `apollo-<version>-macos-x86_64.zip`
- `apollo-<version>-linux-x86_64.zip`
- `apollo-<version>-linux-aarch64.zip`

每个 zip 里只有 `apollo` 这一个程序。没有 Windows 版本。名为 `apollo-v<version>-preview.<n>` 的标签会作为预发布版本发布。

## 校验

每个版本都附带 `SHA256SUMS` 文件。用下面的命令校验下载的文件：

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
```

`apollo --version` 会打印 apollo 的版本、它所基于的 herdr 版本和构建提交，例如 `apollo 0.1.0 (herdr 0.9.5 <commit>)`。

## 更新

apollo 从不自我更新。`apollo update` 和 `apollo channel set` 不会做任何改动，只打印 `apollo updates come from GitHub Releases`。要更新 apollo，请下载新的版本；herdr 则按你安装它的方式更新。
