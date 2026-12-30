# 安装

[English](Install)

## 选择服务器

Apollo 由客户端 `apollo` 和运行时 `apollo-server` 组成，两者来自同一个发行版，放在同一目录。只要已有服务兼容，就会优先连接，即使其构建早于本机安装的配套程序。没有服务运行时，`apollo` 会启动与自身可执行文件同目录的 `apollo-server`。缺少该文件时会报错，并显示安装命令；文件无效或构建不匹配也会报错。安装新版本不会迁移正在运行的会话，也不会接管不兼容的服务。

Apollo 把配置、套接字和会话放在 `~/.config/apollo`，把状态放在 `~/.local/state/apollo`。同一台机器上的 herdr 可照常使用：Apollo 有自己的目录、套接字名称、`APOLLO_*` 环境变量和智能体钩子文件。[远程连接](Remote-zh-CN)使用对方机器上已安装的 Apollo。Apollo 从不上传自己，并且只有在你确认它显示的命令后，才会[在那里安装自己](Remote-zh-CN#添加机器)。

## 一行安装

在 macOS 或 Linux 上运行：

```sh
curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh
```

需要 Python 3.7 或更高版本和 curl。Linux 还需要 glibc 2.28 或更高版本，例如 Ubuntu 20.04、Debian 10 和 RHEL 8；0.5.7 之前的版本需要 glibc 2.39。安装脚本会在下载前检查。脚本会选择最新的已发布版本，解压前校验本机系统和架构对应的校验和，把两个程序安装到 `~/.local/opt/apollo-<version>-<build>`，并把 `apollo` 和 `apollo-server` 链接到 `~/.local/bin`。只有已指向 Apollo 安装目录的链接才会被替换；其他文件保持不动并会提示。如果 `~/.local/bin` 不在 `PATH` 中，安装脚本会打印需要加入 shell 配置文件的那一行。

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

在可信的 Git 仓库中，用 PowerShell 不带选项运行 `.\install.ps1`，即可编译并安装两个程序。请先安装 x64 MSVC Rust 工具链（仓库固定为 Rust 1.96.1）、带 Windows SDK 的 Visual Studio C++ 生成工具和 Zig 0.16.0。脚本使用 Cargo，安装位置与下载安装相同。

如果编译时出现 `STL1000: Unexpected compiler version, expected Clang 22 or newer`，说明 MSVC 头文件要求的 Clang 版本比 Zig 0.16.0 自带的版本新。请在新的 PowerShell 会话中关闭 libghostty-vt 的 SIMD 支持后再编译。该设置只对当前会话及其子进程生效：

```powershell
$env:LIBGHOSTTY_VT_SIMD = 'false'
.\install.ps1
```

## 从 0.1.x 升级

Apollo 0.2.0 不再与 herdr 共用目录。首次启动 `apollo` 时，会把 `~/.config/herdr/config.toml`（或 `$XDG_CONFIG_HOME/herdr/config.toml`）作为普通文件复制到 `~/.config/apollo/config.toml`，只复制一次，不改动 herdr 的文件。如果该文件是链接，Apollo 会复制它指向的内容；请让生成它的工具改写 Apollo 的路径。会话重新开始，`~/.config/herdr` 下的内容不会被移动或删除。设置了 `APOLLO_CONFIG_PATH` 时，Apollo 跳过迁移。在 Windows 上，如果未设置 `XDG_CONFIG_HOME`，新旧配置目录都在 `%APPDATA%` 下查找；若也未设置 `APPDATA`，则使用 `%USERPROFILE%\AppData\Roaming`。

0.1.x 安装的智能体钩子报告给 Apollo 不再读取的 herdr 名称。请对你使用的每个智能体运行 `apollo integration install <agent>`。它会在 herdr 钩子旁添加 Apollo 自己的钩子文件，绝不编辑或删除 herdr 的钩子。

智能体钩子通过运行 `apollo` 命令向 Apollo 报告。每次升级后，`apollo integration status` 会列出已过期的钩子。请对其中每一个重新运行 `apollo integration install <agent>`。

## 下载

从同一个 [GitHub 发行版本](https://github.com/ForYouzi/apollo-tui/releases)下载 `SHA256SUMS` 和一个对应平台的 zip：

- `apollo-<version>-macos-aarch64.zip`：Apple 芯片的 Mac
- `apollo-<version>-macos-x86_64.zip`：Intel 芯片的 Mac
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

zip 顶层恰好包含两个可执行文件。应看到 `apollo 0.2.0 (<commit>)` 和 `apollo-server 0.2.0 (<commit>)`，且提交号相同。把校验过的目录加入 `PATH`；两个文件放在一起，不要混用不同构建。两个程序都不会自我更新。`apollo update` 只打印一行安装命令，不会执行。旧命令 `apollo channel set stable` 和 `apollo channel set preview` 也只打印这行命令，不修改配置，也不重启服务。保留旧目录以便回滚。

## 启动独立会话

用未使用的会话名替换 `NAME`。在一个终端运行 `apollo-server --session NAME server`，在另一个终端运行 `apollo --session NAME`。这会启动单独的服务，不影响其他会话。没有显式启动时，`apollo --session NAME` 按上面的本机选择规则运行。

## 重启与恢复

### 恢复的内容

服务停止、崩溃或机器重启后，使用相同会话名运行 `apollo --session NAME`。没有兼容服务运行时，Apollo 会启动匹配的本机服务器，恢复该会话保存的工作区、标签页、窗格布局、工作目录、名称和分离的智能体。这是按需恢复，不是开机时启动全部已保存会话的服务。只断开客户端、让服务器继续运行时，已有进程不会停止。

重启的服务器会创建新的 shell 和智能体进程，无法恢复进程内存或未保存的工作。`[session].resume_agents_on_restore` 默认为 `true`。支持的智能体在保存了原生会话引用后，可以重新打开自己的对话，例如 `claude --resume <id>` 和 `copilot --resume=<id>`。这要求对应程序和保存的对话仍可用。将该选项设为 `false` 可关闭智能体自动恢复。

保存的 Apollo 智能体名称和别名不能证明智能体正在运行。只有实时智能体信息确认了匹配的所有者及已有的原生会话引用后，别名才会生效。原生会话标题在当前智能体报告之前仍不可用。工作目录或 shell 缺失时，保留一个带错误信息的不可用窗格；对应程序缺失或恢复命令失败时，错误会显示在该窗格中。Apollo 不会改为打开无关对话。其他已恢复窗格仍可使用。

### 检查点

首次出现未保存的会话改动时，会安排在五秒后开始保存。持续改动不会推迟这个截止时间。这是开始保存的目标时间，不保证此时已写完磁盘；正在进行的保存或 I/O 延迟可能需要更久。正常停止服务器时，会等待正在进行的保存，并在退出前同步保存最新状态；如果最后一次窗格退出检查点之后没有改动，则保留该检查点。保存错误会写入日志。

强制终止进程或断电后，只能恢复最后一次完成的检查点。之后的改动、进程内存和智能体未保存的数据可能丢失。请在窗格内运行的工具中保存重要工作；Apollo 的布局快照不能替代这些工具的备份。

### 损坏的快照

`session.json` 损坏时，Apollo 会在同一会话目录下的 `session-snapshots` 和 `session-backups` 中查找最新的有效且受支持的副本，不会搜索其他指定会话。恢复时先保留损坏的主文件，写入器替换前会另存原文件。如果另存失败，就不会覆盖它。没有可用副本时，Apollo 会显示提示，并在之后替换前保护原文件。

`session.json` 缺失时不会触发备份恢复，因此不会重新带回已主动清空的会话。如果主快照使用较新的格式，或出现文件缺失以外的读取错误，本次服务器运行期间将禁止恢复和会话写入。客户端会显示恢复或保护提示。请保留相关文件，解决版本或访问问题，再在安全时重启同一会话；停止会话会终止其中的活动进程。不要为了消除提示而删除主文件，或用其他会话的文件覆盖它。

## 切换或回滚

- 先保存每个窗格中的工作。在另一个终端用 `apollo session list --json` 确认确切的名称、`running` 标志和 `session_dir`。把该目录中的 `session.json` 和已有的 `session-history.json` 备份到会话外的私有目录。保留当前配置和上一个版本的副本。不要复制套接字。快照不能备份运行中的进程或对话。
- 使用该会话的所有人都准备好后，运行 `apollo --session NAME server stop`。这会终止指定会话的窗格及其活动进程，包括智能体。等会话列表显示 `running: false`；不要删除套接字或覆盖运行中的程序。在其他服务打开它们之前，另行备份最终的快照和历史。
- 把 `PATH` 切换到全新、已校验的程序对，启动 `apollo-server --session NAME server`。在另一个终端用 `apollo --session NAME` 连接。其他会话不必停止。
- 回滚时，先保存工作，再次停止同一个指定服务并保留其最终文件。切回上一对匹配的程序。Apollo 0.1.x 使用 herdr 的目录，因此 0.1.x 看不到 0.2.0 的会话。两者都读取 v3 快照格式。如需恢复之前的状态，请在服务停止时还原配套的快照和历史备份；这会替换备份之后的改动。
