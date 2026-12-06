<div align="center">

<img src="assets/logo.png" alt="Apollo 图标：黄色圆角方块上的黑色 A" width="128" height="128"/>

# Apollo TUI

**herdr 的 tmux 风格外观：可点击的链接、智能体标签页、一份共享配置。**

[![Release](https://img.shields.io/github/v/release/ForYouzi/apollo-tui?include_prereleases&label=release&color=f5b82e)](https://github.com/ForYouzi/apollo-tui/releases) [![CI](https://github.com/ForYouzi/apollo-tui/actions/workflows/ci.yml/badge.svg)](https://github.com/ForYouzi/apollo-tui/actions/workflows/ci.yml) [![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-5ab8ff.svg)](LICENSE)

**[下载](https://github.com/ForYouzi/apollo-tui/releases)** · **[文档](https://github.com/ForYouzi/apollo-tui/wiki/Home-zh-CN)**

<sub>macOS（Apple 芯片与 Intel）· Linux x86_64 与 arm64</sub>

[English](README.md) · 简体中文

</div>

<p align="center">
  <a href="assets/screenshots/hero.png">
    <img src="assets/screenshots/hero.png" alt="Apollo v0.1.3 的演示窗格；右侧侧栏显示 builder 及等待批准的 reviewer" width="100%"/>
  </a>
  <br/>
  <sub><b>两个工作区，一个视图。</b>在当前标签页工作时，也能看到另一边哪个智能体在等待批准。</sub>
</p>

## 快速开始

在可信的源码仓库中，**macOS 或 Linux**（x86_64 或 arm64）运行 `sh ./install.sh`，即可下载最新已发布的稳定版并校验 `SHA256SUMS`。**Windows x64** 在 PowerShell 中运行 `.\install.ps1`；由于没有 Windows 发行包，脚本会在本机编译。编译需要 Rust 1.96.1、Zig 0.16.0、MSVC C++ 生成工具和 Windows SDK。两个脚本都会打印启动命令，不会修改 PATH 或重启服务。

如需手动安装，从 [v0.1.3 发行页](https://github.com/ForYouzi/apollo-tui/releases/tag/apollo-v0.1.3)下载 `SHA256SUMS` 和**一个**适合本机的 zip，放进新的空目录。Apple 芯片选 `macos-aarch64`，Intel Mac 选 `macos-x86_64`，Linux 选 `linux-aarch64` 或 `linux-x86_64`。在该目录打开终端：

```sh
dest="$HOME/.local/opt/apollo-0.1.3"
shasum -a 256 -c SHA256SUMS --ignore-missing &&
  mkdir -p "$HOME/.local/opt" && mkdir "$dest" &&
  unzip apollo-0.1.3-*.zip -d "$dest" &&
  "$dest/apollo" --version && "$dest/apollo-server" --version
```

只有所选 zip 显示 `OK`，且两个程序均显示 `0.1.3` 和相同的提交号时才继续。Linux 如未安装 `shasum`，可改用 `sha256sum --ignore-missing -c SHA256SUMS`。然后启动 Apollo：

```sh
export PATH="$HOME/.local/opt/apollo-0.1.3:$PATH"
apollo
```

将 `export` 行加入 shell 配置文件，以便新终端也能找到 Apollo。已有兼容服务器时会直接连接，不会替换它；否则启动同目录的配套服务器。要使用尚未运行的新会话，先运行 `apollo-server --session NAME server`，再在另一终端运行 `apollo --session NAME`。仅安装客户端或回滚请见[安装指南](https://github.com/ForYouzi/apollo-tui/wiki/Install-zh-CN)。

## 为什么选择 Apollo TUI

- **还是你的 herdr，换上 tmux 外观。** 可继续使用原版 herdr 0.9.5，也可选择本机的 `apollo-server`，在重启后按条件恢复智能体名称。客户端兼容两者。
- **看到什么就点什么。** URL、`ls` 列出的名字和 `git status` 里的路径都会变成链接，开着鼠标捕获也能用。
- **焦点与索引。** 40 列侧栏置顶显示正在接收输入的窗格。粗体名称与单独着色的状态便于辨认焦点和需要处理的智能体。其他智能体列在下方；按 `prefix+w` 可打开工作区树。
- **智能体标签页。** 每个标签页显示智能体图标、项目名和 `#n`；在标签模板里加上 `{status}` 即可显示标记（`!` 被阻塞，`*` 工作中）。
- **tmux 的习惯。** Powerline 标签栏，前缀键等待下一个键时显示 `PREFIX` 标签，放大的标签页显示 ` ZOOM`。
- **一份配置文件。** apollo 读取 `~/.config/herdr/config.toml`，只多加一个 `[apollo.ui]` 表。
- **本地或远程。** `apollo --remote <host>` 通过 SSH 连接另一台机器上的 herdr。

## 细节一览

以下截图来自独立的 Apollo 演示会话。示例程序通过 OSC 7501 向本机配套服务器报告状态；`builder` 在工作，`reviewer` 等待批准。演示前缀键为 `Ctrl+Q`，默认是 `Ctrl+B`。点击图片可放大。

**40 列侧栏的七种状态：** [单个空闲智能体](assets/screenshots/focus-single.png) · [总览](assets/screenshots/ledger-overview.png) · [键盘预览](assets/screenshots/focus-preview.png) · [焦点智能体受阻](assets/screenshots/focus-blocked.png) · [折叠工作区](assets/screenshots/ledger-folded.png) · [长名称](assets/screenshots/ledger-long-names.png) · [机器重连](assets/screenshots/ledger-reconnecting.png).

<table>
  <tr>
    <td width="50%"><a href="assets/screenshots/workspace-tree.png"><img src="assets/screenshots/workspace-tree.png" alt="工作区树中的光标位于 builder；另一个工作区的 reviewer 标为 blocked" width="100%"/></a><br/><sub><b>工作区树</b> — 按 <code>prefix+w</code>，用方向键预览智能体。<code>&gt;</code> 标记预览，<code>▎</code> 标记实际焦点；按 <code>Enter</code> 才会切换焦点。</sub></td>
    <td width="50%"><a href="assets/screenshots/command-palette.png"><img src="assets/screenshots/command-palette.png" alt="输入 rename 后，命令面板列出工作区、标签页、窗格和智能体的重命名操作" width="100%"/></a><br/><sub><b>命令面板</b> — 按 <code>prefix+p</code>，输入 <code>rename</code> 查找重命名操作。面板也会说明当前窗格为何不能执行某个命令。</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/navigator.png"><img src="assets/screenshots/navigator.png" alt="会话导航器中，changes 查询匹配到 apollo-demo 工作区的一个 shell 窗格" width="100%"/></a><br/><sub><b>跳转到窗格</b> — 按 <code>prefix+g</code>，用 <code>/</code> 搜索，再按 <code>Enter</code> 跳转到高亮的窗格。</sub></td>
    <td width="50%"><a href="assets/screenshots/shortcut-help.png"><img src="assets/screenshots/shortcut-help.png" alt="快捷键面板按类别列出当前配置中的组合键，顶部提示可按斜杠筛选" width="100%"/></a><br/><sub><b>查看当前快捷键</b> — 按 <code>prefix+?</code> 查看实际生效的绑定；可用 <code>/</code> 按命令或快捷键筛选。</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/links.png"><img src="assets/screenshots/links.png" alt="一个 shell 标签页，其中的 URL、ls 名字和 git status 路径都带下划线，表示是链接" width="100%"/></a><br/><sub><b>可点击的链接</b> — URL、<code>ls</code> 名字和 <code>git status</code> 路径；下划线标出 apollo 发送链接的位置。</sub></td>
    <td width="50%"><a href="assets/screenshots/prefix.png"><img src="assets/screenshots/prefix.png" alt="同一个工作区，时钟旁显示 PREFIX 标签" width="100%"/></a><br/><sub><b>前缀模式</b> — <code>ctrl+q</code> 等待下一个键时，时钟旁显示 <code>PREFIX</code>。</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/split.png"><img src="assets/screenshots/split.png" alt="一个拆成两个窗格的标签页：左边是 git log，右边是一个 Rust 文件" width="100%"/></a><br/><sub><b>拆分</b> — <code>prefix |</code> 拆分标签页；窗格之间只有一条细分隔线。</sub></td>
    <td width="50%"><a href="assets/screenshots/zoom.png"><img src="assets/screenshots/zoom.png" alt="拆分的标签页中一个窗格被放大，标签页上显示 ZOOM" width="100%"/></a><br/><sub><b>放大</b> — <code>prefix z</code> 让一个窗格占满标签页，并标上 <code>ZOOM</code>。</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/remote.png"><img src="assets/screenshots/remote.png" alt="apollo --remote 连接到远程主机，显示 web-api 标签页" width="100%"/></a><br/><sub><b>远程</b> — <code>apollo --remote demo-host</code> 在同一行标签栏里显示远程服务器的标签页。</sub></td>
    <td width="50%"><a href="assets/screenshots/links-plain.png"><img src="assets/screenshots/links-plain.png" alt="终端实际绘制的链接标签页，没有下划线" width="100%"/></a><br/><sub><b>实际效果</b> — 终端实际绘制的链接标签页；Cmd+点击或 Ctrl+点击即可打开链接。</sub></td>
  </tr>
</table>

## 配置

可选：在 `~/.config/herdr/config.toml` 里加一个 `[apollo.ui]` 表：

```toml
[apollo.ui]
tab_label = " {icon} {name}{zoom} "
link_detect = "urls_and_paths"   # off | urls | urls_and_paths
host_hyperlinks = "always"       # 开着鼠标捕获也发送链接
host_cwd = "osc7"                # 把聚焦窗格的目录告诉终端（macOS、Linux）

[apollo.ui.tab_icons]
claude = ""
copilot = ""
default = ""

[apollo.ui.tab_style.active]
fg = "#141617"
bg = "#83a598"
bold = true
```

截图使用的完整配置见 [tests/fixtures/dot_configs_herdr.toml](tests/fixtures/dot_configs_herdr.toml)。

## 须知

- **打开链接：** macOS 上用 Cmd+点击，其他系统用 Ctrl+点击（例如在 SonicTerm 里）。
- **原版 `herdr config check`** 会把 `[apollo]` 列为未知配置段并以 1 退出。herdr 仍会应用文件的其余部分。
- **配置提示：** 在本地连接中，如果共享配置解析正常，Apollo 不显示仅由 `[apollo]` 引起的提示。其他配置问题和远程端点的诊断仍会显示。
- **路径链接**只在 Cmd/Ctrl+点击时打开，而且只针对本机上存在的文件。远程端点（`apollo --remote`）只链接 URL。有一个缺口：原版 herdr 不报告窗格的前台命令，所以本地普通窗格里没有标题的 `ssh` 会话，仍可能把打印出的路径链接到本机的同名文件。
- **`host_cwd = "osc7"`**（macOS 和 Linux）发送系统报告的聚焦窗格程序所在目录，从不采用程序自己声称的目录。发送前先问 herdr 窗格里在运行哪些程序：只要 `ssh`、`mosh` 或 `et` 在运行，或者 herdr 说不清，就不发送。在 SSH 登录里、远程端点上，或只用 `HERDR_CLIENT_SOCKET_PATH` 连接时（请改用 `HERDR_SOCKET_PATH` 或 `--session`），也不发送。Windows 上不发送：herdr 列不出窗格里普通的 `ssh.exe`。
- **本 fork 的 `herdr` 程序与原版只有一处不同：**无效颜色（例如 `#一二`）会回退为青色，而不是崩溃。
- **手动切换或回滚。** 先保存工作，备份指定会话的 `session.json` 和已有的历史文件，保留旧程序。`apollo --session NAME server stop` **会终止该会话的窗格和正在运行的进程**。确认已停止后，再启动新校验的配套程序、上一对程序或 `herdr --session NAME server`。切换前请阅读[备份和回滚步骤](https://github.com/ForYouzi/apollo-tui/wiki/Install-zh-CN#切换或回滚)：原版能读取 v3，但再次保存时可能丢弃可选的别名匹配信息。
- **名称不等于对话。** 冷重启后，只有同一恢复窗格中有同类型智能体重新报告活动，配套服务器才可恢复非托管智能体的别名；若保存过原生会话引用，还须与之匹配。空 shell 不会变成智能体，恢复名称也不等于恢复对话。

## 感谢 herdr

Apollo TUI 是 [herdrdev/herdr](https://github.com/herdrdev/herdr) 的分支，保留了它的 [LICENSE](LICENSE)。真正干活的是 herdr：服务器、窗格和智能体。apollo 没有改动的部分，请阅读 [herdr 文档](https://herdr.dev/zh-cn/docs/)。

## 许可证

[Apache-2.0](LICENSE)
