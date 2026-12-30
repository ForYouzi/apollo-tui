# 安装

[English](Install)

## 选择服务器

Apollo 由客户端 `apollo` 和运行时 `apollo-server` 组成，两者来自同一个发行版，放在同一目录。只要已有服务兼容，就会优先连接，即使其构建早于本机安装的配套程序。没有服务运行时，`apollo` 会启动与自身可执行文件同目录的 `apollo-server`。缺少该文件时会报错，并显示安装命令；文件无效或构建不匹配也会报错。安装新版本不会迁移正在运行的会话，也不会接管不兼容的服务。

Apollo 把配置、套接字和会话放在 `~/.config/apollo`，把状态放在 `~/.local/state/apollo`。[远程连接](Remote-zh-CN)只需要对方机器上有 `apollo-core`，并且只有在你确认它显示的命令后，才会[在那里安装它](Remote-zh-CN#添加机器)。

## 一行安装

在 Apple 芯片的 Mac 或 Linux 上运行：

```sh
curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh
```

需要 Python 3.7 或更高版本和 curl。Mac 需要 macOS 11 或更高版本。Linux 还需要 glibc 2.28 或更高版本，例如 Ubuntu 20.04、Debian 10 和 RHEL 8；0.5.7 之前的版本需要 glibc 2.39。安装脚本会在下载前检查 glibc。脚本会选择最新的已发布版本，解压前校验本机系统和架构对应的校验和，把两个程序安装到 `~/.local/opt/apollo-<version>-<build>`，并把 `apollo` 和 `apollo-server` 链接到 `~/.local/bin`。只有已指向 Apollo 安装目录的链接才会被替换；其他文件保持不动并会提示。如果 `~/.local/bin` 不在 `PATH` 中，安装脚本会打印需要加入 shell 配置文件的那一行。

0.5.8 是支持 Intel Mac 的最后一个版本。在 Intel Mac 上，安装脚本会说明这一点，并且不做任何改动。用 `--version 0.5.8` 仍可在那里安装 0.5.8。

在 `-s --` 之后传入选项，例如 `curl -fsSL … | sh -s -- --version 0.2.0`：

- `--version <x.y.z>` 选择已发布的版本。
- `--no-link` 不创建 `~/.local/bin` 链接；改用脚本打印的命令启动。
- `--install-root <directory>` 修改版本目录的上级目录。
- `--from-dir <directory>` 使用已下载的 zip 和可信的 `SHA256SUMS`，必须同时指定 `--version`。

在源码仓库中也可运行 `sh ./install.sh`。重复安装相同文件不会改动它们；冲突的安装绝不会被覆盖。脚本和 Apollo 都不会启动或停止服务。

## 在 Windows 上安装

在 Windows x64（Windows 10 2018 年 10 月版或更新版本）上，用 PowerShell 或命令提示符运行：

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.ps1 | iex"
```

它选择最新的已发布版本，先校验再解压，把两个程序安装到 `%LOCALAPPDATA%\Apollo\releases\apollo-<version>-<build>`。它会打印启动 Apollo 的命令，以及把它加入当前终端 `PATH` 的那一行。要长期生效，请在 Windows 设置中把该目录加入用户的 `Path`。程序没有代码签名，因此 Windows 可能会显示警告。

要传入选项，请在 PowerShell 中运行：

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.ps1))) -Version 0.5.0
```

- `-Version <x.y.z>` 选择已发布的版本。Windows 下载从 0.5.0 开始提供。
- `-InstallRoot <directory>` 修改版本目录的上级目录。
- `-FromDir <directory>` 使用已下载的 zip 和可信的 `SHA256SUMS`，必须同时指定 `-Version`。
- `-BinaryDir <directory>` 安装你自己编译的可信且匹配的两个程序。

### 在 Windows 上编译

在可信的 Git 仓库中，用 PowerShell 不带选项运行 `.\install.ps1`，即可编译并安装两个程序。请先安装 x64 MSVC Rust 工具链（仓库固定为 Rust 1.101.0）、带 Windows SDK 的 Visual Studio C++ 生成工具和 Zig 0.16.0。脚本使用 Cargo，安装位置与下载安装相同。

智能体钩子用 `apc` 向 apollo-core 报告，不需要任何 Apollo 程序。每次升级后，`apollo integration status` 会列出已过期的钩子。请对其中每一个重新运行 `apollo integration install <agent>`。

## 下载

从同一个 [GitHub 发行版本](https://github.com/ForYouzi/apollo-tui/releases)下载 `SHA256SUMS` 和一个对应平台的 zip：

- `apollo-<version>-macos-aarch64.zip`：Apple 芯片的 Mac
- `apollo-<version>-macos-x86_64.zip`：Intel 芯片的 Mac，到 0.5.8 为止
- `apollo-<version>-linux-x86_64.zip`：x86_64 Linux
- `apollo-<version>-linux-aarch64.zip`：arm64 Linux
- `apollo-<version>-windows-x86_64.zip`：x64 Windows，从 0.5.0 开始提供

新版本只使用 `vX.Y.Z` 格式的标签，例如 `v0.2.0`。每段数字只能是零，或以非零数字开头。不要添加其他前缀、预览版后缀或构建元数据。历史版本保留原有标签和下载地址。手动运行工作流只会构建并检查文件，不会发布。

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

在 Windows 上，先把哈希值与 `SHA256SUMS` 中对应 zip 的那一行比较，再解压：

```powershell
(Get-FileHash .\apollo-0.5.0-windows-x86_64.zip).Hash
Expand-Archive .\apollo-0.5.0-windows-x86_64.zip -DestinationPath apollo-0.5.0
.\apollo-0.5.0\apollo.exe --version
.\apollo-0.5.0\apollo-server.exe --version
```

zip 顶层恰好包含两个可执行文件。应看到 `apollo 0.2.0 (<commit>)` 和 `apollo-server 0.2.0 (<commit>)`，且提交号相同。把校验过的目录加入 `PATH`；两个文件放在一起，不要混用不同构建。两个程序都不会自我更新。`apollo update` 只打印一行安装命令，不会执行。在 Intel Mac 上，0.5.8 也会打印这行命令，安装脚本随后会说明没有更新的版本。旧命令 `apollo channel set stable` 和 `apollo channel set preview` 也只打印这行命令，不修改配置，也不重启服务。保留旧目录以便回滚。

## 启动独立会话

用未使用的会话名替换 `NAME`。在一个终端运行 `apollo-server --session NAME server`，在另一个终端运行 `apollo --session NAME`。这会启动单独的服务，不影响其他会话。没有显式启动时，`apollo --session NAME` 按上面的本机选择规则运行。

## 重启与恢复

### 恢复的内容

程序在 apollo-core 中运行，而不是在 Apollo 中。关闭所有窗口后，程序继续运行。apollo-core 停止或崩溃，或计算机重启后，再次运行 `apollo`；命名会话加上 `--session NAME`。窗口会逐个窗格恢复该会话的工作区、标签页、分屏、文件夹、名称和后台智能体。只有窗口会这样做：`apollo pane list` 等命令会显示全部内容，但不启动任何程序。向窗格输入或读取窗格的命令，只恢复该窗格。

每个窗格会得到新的 shell，或重新得到它的智能体。进程内存和未保存的工作会丢失。`[session].resume_agents_on_restore` 默认为 `true`：已知对话的智能体会继续该对话，例如用 `claude --resume <id>`。它的程序和保存的对话必须仍然存在。如果窗格的文件夹已不存在，窗格会说明原因并等待；Apollo 不会在其他文件夹中启动它。相关设置见[重启之后](Configuration-zh-CN#重启之后)。

智能体的名称会保持隐藏，直到同类智能体再次在该窗格中运行；如果已知对话，还必须是同一个对话。

### 布局保存在哪里

apollo-core 在每次改动时保存布局，并保留前一个状态的副本。窗格的 shell 更换文件夹后，约一秒内保存新文件夹。断电后，最后一次改动可能丢失。

### 损坏的布局

如果保存的布局已损坏，apollo-core 会使用副本。窗口会说明最后一次改动缺失，或布局已丢失。如果文件完全无法读取，Apollo 不会启动，也不会改动任何内容。请解决它指出的问题，再重试。

## 从 apollo-server 迁移

1.0.0 之前，程序在 `apollo-server` 中运行。正在运行的程序无法移到 apollo-core，因此会留在那里，直到您结束它。

打开第一个窗口时，如果旧服务器正在运行，Apollo 会说明一次其中有什么，以及如何用旧版本打开它。按 Enter 继续。命令和脚本不会看到这段说明。

`apollo import` 会在 apollo-core 上重新建立旧服务器的工作区：标签页、分屏、文件夹、名称、后台智能体，以及智能体的对话。它读取旧的保存文件，不做任何改动，也不会触碰正在运行的旧服务器。

- `apollo import --check` 不做任何改动，只说明会建立什么，以及什么无法带来：正在运行的程序、屏幕上的文字和已不存在的文件夹。
- 如有可能，请在旧服务器仍在运行时导入。这样它可以读取每个智能体的启动方式，并显示用相同选项（例如权限模式）继续对话的命令。请先结束旧服务器中的智能体，再在新窗格中启动它。
- 导入不会让任何智能体得到更多权限。如果 Apollo 无法读取智能体的启动方式，因为它已结束或旧服务器没有应答，它的窗格会得到 shell。导入命令会显示不带选项的命令：请先检查智能体可以做什么，再自己启动它。只有旧服务器保存过命令的智能体，才会在旧服务器结束后，在下一个窗口中自动继续。
- 可以再次运行导入。以前建立的内容不会重复建立，即使之后已被您关闭。如果导入被中断，请在 15 秒后再次运行。它不会结束任何不是由它自己启动的程序。如果之前的导入留下了没有窗格显示的终端，它会显示移除它们的命令。
- `apollo --session NAME import` 导入命名会话。apollo-core 的名称允许 1 到 32 个 `a-z 0-9 - _ .` 字符。旧名称不符合时，请选择新名称：`apollo --session NEW import --from OLD`。

不再需要旧服务器时，请用它自己的版本停止它，然后删除 `~/.config/apollo` 中的旧文件：`session.json`、`session-history.json`、`session-snapshots`、`session-backups`，以及 `sessions/NAME` 中的同名文件。保留 `config.toml` 和 `plugins.json`。

若要退回，请安装最后一个带 `apollo-server` 的版本；它保存的会话保持原样：

```sh
curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh -s -- --version 0.5.8
```

## 切换或回滚

- 先保存每个窗格中的工作。在另一个终端用 `apollo session list --json` 确认确切的名称、`running` 标志和 `session_dir`。把该目录中的 `session.json` 和已有的 `session-history.json` 备份到会话外的私有目录。保留当前配置和上一个版本的副本。不要复制套接字。快照不能备份运行中的进程或对话。
- 使用该会话的所有人都准备好后，运行 `apollo --session NAME server stop`。这会终止指定会话的窗格及其活动进程，包括智能体。等会话列表显示 `running: false`；不要删除套接字或覆盖运行中的程序。在其他服务打开它们之前，另行备份最终的快照和历史。
- 把 `PATH` 切换到全新、已校验的程序对，启动 `apollo-server --session NAME server`。在另一个终端用 `apollo --session NAME` 连接。其他会话不必停止。
- 回滚时，先保存工作，再次停止同一个指定服务并保留其最终文件。切回上一对匹配的程序。两对程序都读取 v3 快照格式。如需恢复之前的状态，请在服务停止时还原配套的快照和历史备份；这会替换备份之后的改动。
