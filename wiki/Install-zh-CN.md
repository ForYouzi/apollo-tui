# 安装

[English](Install)

## 选择服务器

`apollo` 客户端可连接原版 herdr 0.9.5，也可连接可选的本地 `apollo-server`。只要已有服务兼容，就会优先连接，即使其构建早于本机安装的配套程序。安装不会迁移正在运行的会话，也不会接管不兼容的服务。

要让本机自动启动配套服务器，请把匹配的 `apollo-server` 放在实际的客户端可执行文件旁。只有该文件不存在时才会尝试 `PATH` 上的 `herdr server`；如果文件无效或构建不匹配，会报错。若只安装客户端，把 `apollo` 单独放到另一个目录；需要自动启动时，在 `PATH` 上保留原版 herdr 0.9.5。[远程连接](Remote-zh-CN)仍使用原版 herdr，不会部署配套服务器。

## 本机安装脚本

在可信的源码仓库中，macOS 或 Linux 用户可运行 `sh ./install.sh`。脚本需要 Python 3.7 及以上版本和 curl。它选择最新已发布的稳定版，解压前验证对应系统和架构的校验和，并将两个程序安装到 `~/.local/opt/apollo-<版本>-<构建号>`。可用 `--version 0.1.3` 指定已发布的稳定版。如已下载 zip 和可信的校验和文件，可运行 `sh ./install.sh --version 0.1.3 --from-dir /path/to/downloads`。用 `--install-root <目录>` 更改安装父目录。

在 Windows x64 上，从可信的 Git 源码仓库中运行 PowerShell 命令 `.\install.ps1`。请先安装 x64 MSVC Rust 工具链（仓库指定 Rust 1.96.1）、带 Windows SDK 的 Visual Studio C++ 生成工具，以及 Zig 0.16.0。由于没有 Windows 发行包，脚本会用 Cargo 编译两个程序，安装到 `%LOCALAPPDATA%\Apollo\releases`。如已有可信的本地构建，可运行 `.\install.ps1 -BinaryDir C:\path\to\trusted-build` 跳过编译。用 `-InstallRoot <目录>` 更改安装父目录。此安装使用系统 ConPTY，不安装可选的 ConPTY 包，也不提供依赖该包的通知点击功能。

运行脚本打印的命令即可启动 Apollo，也可将打印的目录加到 PATH 开头。脚本不修改 shell 配置文件或永久 PATH，不启动或停止服务。重复安装相同文件不会改动它们；遇到冲突不会覆盖已有安装。要切回原版本，启动原有的整对程序即可。

## 下载

从同一个 [GitHub 发行版本](https://github.com/ForYouzi/apollo-tui/releases)下载 `SHA256SUMS` 和一个对应平台的 zip：

- `apollo-<version>-macos-aarch64.zip`：Apple 芯片的 Mac
- `apollo-<version>-macos-x86_64.zip`：Intel 芯片的 Mac
- `apollo-<version>-linux-x86_64.zip`：x86_64 Linux
- `apollo-<version>-linux-aarch64.zip`：arm64 Linux

不提供 Windows 发行包。新版本只使用 `vX.Y.Z` 格式的标签，例如 `v0.2.0`。每段数字只能是零，或以非零数字开头。不要添加其他前缀、预览版后缀或构建元数据。历史版本保留原有标签和下载地址。手动运行工作流只会构建并检查文件，不会发布。

GitHub 发行说明由 CI 自动生成，不作为文件保存在仓库或下载包中。比较起点为第一父提交链上最近发布的 Apollo 稳定版，且该版本须包含匹配的 Apollo 压缩包和校验和文件。上游标签和历史预览版不作为起点。说明列出已合入的 fork PR，以及由这些 PR 处理或归入确切版本里程碑（如 `apollo v0.2.0` 或 `v0.2.0`）且已完成的议题。在 PR 描述中可单独写一行 `Refs #28`，关联本次发布期间已完成的议题。未关闭或标记为不计划的议题不会列为已解决。

## 校验并安装

解压前先在下载目录中校验：

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
```

只有命令成功且所选 zip 的结果为 `OK` 才继续。使用新目录，不要解压到旧安装目录。例如，在 Apple 芯片的 Mac 上：

```sh
mkdir apollo-0.1.3 && unzip apollo-0.1.3-macos-aarch64.zip -d apollo-0.1.3
./apollo-0.1.3/apollo --version
./apollo-0.1.3/apollo-server --version
```

zip 顶层只有两个可执行文件。应分别显示 `apollo 0.1.3 (herdr 0.9.5 <commit>)` 和 `apollo-server 0.1.3 (herdr 0.9.5 <commit>)`，提交号相同。将校验后的目录加入 `PATH`，保留两个文件的相对位置，不要混用不同构建。两个程序都不会自行更新；保留旧目录以便回滚。

## 启动独立会话

将 `NAME` 换为尚未使用的会话名。在一个终端运行 `apollo-server --session NAME server`，另开终端运行 `apollo --session NAME` 即可连接。新会话单独监听，不影响正在运行的原版会话。若不显式启动，`apollo --session NAME` 按上述本地规则选择服务器。

## 切换或回滚

- 在每个窗格内保存工作。在另一个终端运行 `apollo session list --json`，确认目标名称、`running` 状态和 `session_dir`。将此目录中已有的 `session.json` 和 `session-history.json` 备份到会话外的私有目录。保留当前配置和上一版本，不要复制套接字。快照不能备份活动进程或对话。
- 等所有使用者都准备好后，运行 `apollo --session NAME server stop`。它会终止指定会话的窗格及其活动进程，包括智能体。等会话列表显示 `running: false`；不要删除套接字或覆盖运行中的程序。在其他服务器打开文件前，另存一份最终快照和历史。
- 将 `PATH` 切到新解压并校验的整对程序，运行 `apollo-server --session NAME server`。另开终端，用 `apollo --session NAME` 连接。无需停止其他会话。
- 回滚时，再次保存工作，停止同一会话并备份最终文件。切回上一对匹配的程序，或用 `herdr --session NAME server` 显式启动原版 0.9.5。原版能读取 v3 快照，但再次保存时可能丢弃可选的别名匹配信息。如需较早的状态，应在服务停止时还原配套的快照和历史备份；这将替换自该备份以来的变更。
