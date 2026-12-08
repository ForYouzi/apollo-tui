# 安装

[English](Install)

## 选择服务器

Apollo 由客户端 `apollo` 和运行时 `apollo-server` 组成，两者来自同一个发行版，放在同一目录。只要已有服务兼容，就会优先连接，即使其构建早于本机安装的配套程序。没有服务运行时，`apollo` 会启动与自身可执行文件同目录的 `apollo-server`。缺少该文件时会报错，并显示安装命令；文件无效或构建不匹配也会报错。安装新版本不会迁移正在运行的会话，也不会接管不兼容的服务。

Apollo 把配置、套接字和会话放在 `~/.config/apollo`，把状态放在 `~/.local/state/apollo`。同一台机器上的 herdr 可照常使用：Apollo 有自己的目录、套接字名称、`APOLLO_*` 环境变量和智能体钩子文件。[远程连接](Remote-zh-CN)只连接对方机器上已安装的 Apollo，不会上传或安装 Apollo。

## 一行安装

在 macOS 或 Linux 上运行：

```sh
curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh
```

需要 Python 3.7 或更高版本和 curl。脚本会选择最新的已发布版本，解压前校验本机系统和架构对应的校验和，把两个程序安装到 `~/.local/opt/apollo-<version>-<build>`，并把 `apollo` 和 `apollo-server` 链接到 `~/.local/bin`。只有已指向 Apollo 安装目录的链接才会被替换；其他文件保持不动并会提示。如果 `~/.local/bin` 不在 `PATH` 中，安装脚本会打印需要加入 shell 配置文件的那一行。

在 `-s --` 之后传入选项，例如 `curl -fsSL … | sh -s -- --version 0.2.0`：

- `--version <x.y.z>` 选择已发布的版本。
- `--no-link` 不创建 `~/.local/bin` 链接；改用脚本打印的命令启动。
- `--install-root <directory>` 修改版本目录的上级目录。
- `--from-dir <directory>` 使用已下载的 zip 和可信的 `SHA256SUMS`，必须同时指定 `--version`。

在源码仓库中也可运行 `sh ./install.sh`。重复安装相同文件不会改动它们；冲突的安装绝不会被覆盖。脚本和 Apollo 都不会启动或停止服务。

在 Windows x64 上，请在可信的 Git 仓库中用 PowerShell 运行 `.\install.ps1`。先安装 x64 MSVC Rust 工具链（仓库固定为 Rust 1.96.1）、带 Windows SDK 的 Visual Studio C++ 生成工具和 Zig 0.16.0。Windows 没有发行包：脚本用 Cargo 编译两个程序，并安装到 `%LOCALAPPDATA%\Apollo\releases`。要跳过编译，使用 `.\install.ps1 -BinaryDir C:\path\to\trusted-build` 并提供匹配的本机程序对。用 `-InstallRoot <directory>` 修改上级目录。

## 从 0.1.x 升级

Apollo 0.2.0 不再与 herdr 共用目录。首次启动 `apollo` 时，会把 `~/.config/herdr/config.toml`（或 `$XDG_CONFIG_HOME/herdr/config.toml`）作为普通文件复制到 `~/.config/apollo/config.toml`，只复制一次，不改动 herdr 的文件。如果该文件是链接，Apollo 会复制它指向的内容；请让生成它的工具改写 Apollo 的路径。会话重新开始，`~/.config/herdr` 下的内容不会被移动或删除。设置了 `APOLLO_CONFIG_PATH` 时，Apollo 跳过迁移。在 Windows 上，如果未设置 `XDG_CONFIG_HOME`，新旧配置目录都在 `%APPDATA%` 下查找；若也未设置 `APPDATA`，则使用 `%USERPROFILE%\AppData\Roaming`。

0.1.x 安装的智能体钩子报告给 Apollo 不再读取的 herdr 名称。请对你使用的每个智能体运行 `apollo integration install <agent>`。它会在 herdr 钩子旁添加 Apollo 自己的钩子文件，绝不编辑或删除 herdr 的钩子。

## 下载

从同一个 [GitHub 发行版本](https://github.com/ForYouzi/apollo-tui/releases)下载 `SHA256SUMS` 和一个对应平台的 zip：

- `apollo-<version>-macos-aarch64.zip`：Apple 芯片的 Mac
- `apollo-<version>-macos-x86_64.zip`：Intel 芯片的 Mac
- `apollo-<version>-linux-x86_64.zip`：x86_64 Linux
- `apollo-<version>-linux-aarch64.zip`：arm64 Linux

不提供 Windows 发行包。新版本只使用 `vX.Y.Z` 格式的标签，例如 `v0.2.0`。每段数字只能是零，或以非零数字开头。不要添加其他前缀、预览版后缀或构建元数据。历史版本保留原有标签和下载地址。手动运行工作流只会构建并检查文件，不会发布。

GitHub 发行说明由 CI 自动生成，不作为文件保存在仓库或下载包中。比较起点为第一父提交链上最近发布的 Apollo 稳定版，且该版本须包含匹配的 Apollo 压缩包和校验和文件。上游标签和历史预览版不作为起点。说明列出已合入的 fork PR，以及由这些 PR 处理或归入确切版本里程碑（如 `apollo v0.2.0` 或 `v0.2.0`）且已完成的议题。在 PR 描述中可单独写一行 `Refs #28`，关联本次发布期间已完成的议题。未关闭或标记为不计划的议题不会列为已解决。

## 校验并安装

在下载目录中，先校验再解压：

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
```

只有命令成功、且所选 zip 显示 `OK` 时才继续。请使用新目录，不要用旧的安装目录。以 Apple 芯片为例：

```sh
mkdir apollo-0.2.0 && unzip apollo-0.2.0-macos-aarch64.zip -d apollo-0.2.0
./apollo-0.2.0/apollo --version
./apollo-0.2.0/apollo-server --version
```

zip 顶层恰好包含两个可执行文件。应看到 `apollo 0.2.0 (<commit>)` 和 `apollo-server 0.2.0 (<commit>)`，且提交号相同。把校验过的目录加入 `PATH`；两个文件放在一起，不要混用不同构建。两个程序都不会自我更新。`apollo update` 只打印一行安装命令，不会执行。旧命令 `apollo channel set stable` 和 `apollo channel set preview` 也只打印这行命令，不修改配置，也不重启服务。保留旧目录以便回滚。

## 启动独立会话

用未使用的会话名替换 `NAME`。在一个终端运行 `apollo-server --session NAME server`，在另一个终端运行 `apollo --session NAME`。这会启动单独的服务，不影响其他会话。没有显式启动时，`apollo --session NAME` 按上面的本机选择规则运行。

## 切换或回滚

- 先保存每个窗格中的工作。在另一个终端用 `apollo session list --json` 确认确切的名称、`running` 标志和 `session_dir`。把该目录中的 `session.json` 和已有的 `session-history.json` 备份到会话外的私有目录。保留当前配置和上一个版本的副本。不要复制套接字。快照不能备份运行中的进程或对话。
- 使用该会话的所有人都准备好后，运行 `apollo --session NAME server stop`。这会终止指定会话的窗格及其活动进程，包括智能体。等会话列表显示 `running: false`；不要删除套接字或覆盖运行中的程序。在其他服务打开它们之前，另行备份最终的快照和历史。
- 把 `PATH` 切换到全新、已校验的程序对，启动 `apollo-server --session NAME server`。在另一个终端用 `apollo --session NAME` 连接。其他会话不必停止。
- 回滚时，先保存工作，再次停止同一个指定服务并保留其最终文件。切回上一对匹配的程序。Apollo 0.1.x 使用 herdr 的目录，因此 0.1.x 看不到 0.2.0 的会话。两者都读取 v3 快照格式。如需恢复之前的状态，请在服务停止时还原配套的快照和历史备份；这会替换备份之后的改动。
