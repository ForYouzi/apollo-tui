<div align="center">

<img src="assets/logo.png" alt="Apollo 图标：黄色圆角方块上的黑色 A" width="128" height="128"/>

# Apollo TUI

**面向编码智能体的 tmux 风格终端工作区：可点击的链接、智能体标签页、一份配置。**

[![Release](https://img.shields.io/github/v/release/apollo-dev-tools/apollo-tui?include_prereleases&label=release&color=f5b82e)](https://github.com/apollo-dev-tools/apollo-tui/releases) [![CI](https://github.com/apollo-dev-tools/apollo-tui/actions/workflows/ci.yml/badge.svg)](https://github.com/apollo-dev-tools/apollo-tui/actions/workflows/ci.yml) [![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-5ab8ff.svg)](LICENSE)

**[下载](https://github.com/apollo-dev-tools/apollo-tui/releases)** · **[文档](https://github.com/apollo-dev-tools/apollo-tui/wiki/Home-zh-CN)**

<sub>Apple 芯片的 macOS · Linux x86_64 与 arm64 · Windows x86_64</sub>

[English](README.md) · 简体中文

</div>

<p align="center">
  <a href="assets/screenshots/hero.png">
    <img src="assets/screenshots/hero.png" alt="演示智能体窗格内嵌显示一张图片；右侧侧栏先显示工作中的 builder 及其下方的智能体 tests、需要你处理的 Fix the login 和新智能体 storefront #2，再显示两个普通终端" width="100%"/>
  </a>
  <br/>
  <sub><b>两个工作区，一个视图。</b>在当前标签页工作时，也能看到另一边哪个智能体在等待批准。智能体绘制的图片直接显示在窗格中。</sub>
</p>

<p align="center">
  <a href="assets/screenshots/several-machines.png">
    <img src="assets/screenshots/several-machines.png" alt="一个标签页中，本机的智能体 Run the tests 与机器 devbox 上的 Orders API 并排显示；侧栏在工作区 storefront 中列出两者，Orders API 带有 devbox 标签" width="100%"/>
  </a>
  <br/>
  <sub><b>一个工作区，多台机器。</b><code>Run the tests</code> 在本机运行，<code>Orders API</code> 在 <code>devbox</code> 上运行，两者并排显示在同一个标签页中。侧栏按工作区分组，每个智能体仍在自己的机器上运行。</sub>
</p>

## 快速开始

在 **Apple 芯片的 Mac**（macOS 11 或更新版本）或 **Linux**（x86_64 或 arm64）上，一行命令即可安装：

```sh
curl -fsSL https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/install.sh | sh
```

它会下载最新的 Apollo 发行版，校验 `SHA256SUMS`，把 `apollo` 安装到 `~/.local/opt`，并链接到 `~/.local/bin`。传入 `-s -- --no-link` 可跳过链接。如果 `~/.local/bin` 不在 `PATH` 中，安装脚本会打印需要添加的那一行。0.5.8 是支持 Intel Mac 的最后一个版本；在 Intel Mac 上，安装脚本会说明这一点，并且不做任何改动。

你的程序运行在 [apollo-core](https://github.com/apollo-dev-tools/apollo-core) 中，所有窗口关闭后它们仍会继续运行。只需安装一次：

```sh
curl -fsSL https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.sh | sh
```

然后运行：

```sh
apollo
```

在 **Windows x64**（Windows 10 2018 年 10 月版或更新版本）上，请改用这条命令：

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/install.ps1 | iex"
```

它以同样的方式校验下载内容，把 `apollo.exe` 安装到 `%LOCALAPPDATA%\Apollo\releases`，并打印运行命令和加入 `PATH` 的命令。在 Windows 上用这条命令安装 apollo-core：

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.ps1 | iex"
```

没有 apollo-core 在运行时，Apollo 会启动它。要使用有自己工作区的单独会话，请运行 `apollo --session NAME`。手动安装、在 Windows 上编译和智能体钩子请见[安装指南](https://github.com/apollo-dev-tools/apollo-tui/wiki/Install-zh-CN)。

手动安装时，请把同一发行版的 zip 和 `SHA256SUMS` 放在新的目录中。在该目录运行 `shasum -a 256 -c SHA256SUMS --ignore-missing`，确认所选 zip 显示 `OK` 后再解压。

## 为什么选择 Apollo TUI

- **关掉窗口，工作继续。** apollo-core 运行你的窗格和智能体。所有窗口关闭后它们继续运行，计算机重启后也会回来。
- **看到什么就点什么。** URL、`ls` 列出的名字和 `git status` 里的路径都会变成链接，开着鼠标捕获也能用。
- **任务笔记。** 侧栏先列出智能体，再列出普通终端。智能体分两行显示：名称，然后是状态和持续时间。左侧细边使用所属工作区的颜色，浅色调标出焦点条目。选择 `Focus workspace` 只筛选当前窗口，或按 `Ctrl+Q`，再按 `w` 打开完整工作区树。
- **由智能体启动的智能体。** 它们列在启动它们的智能体下方。你可以在标签页上方的卡片中查看它、给它发消息或回答它，也可以把它保留为标签页。
- **智能体标签页。** 每个标签页显示自己的位置和其中智能体的名称，例如 `2 Fix the login`。你起的名称优先。Apollo 应用和 `apc ls` 使用相同的名称。会话胶囊标签显示所连主机，不再显示 `default`；在标签模板里加上 `{status}` 即可显示标记（`!` 被阻塞，`*` 工作中）。
- **tmux 的习惯。** Powerline 标签栏，类似 vim 的控制模式，标签栏会变红，按 `Esc` 退出，放大的标签页显示 ` ZOOM`。
- **一份配置文件。** 所有设置都在 `~/.config/apollo/config.toml`；客户端外观写在其中的 `[apollo.ui]` 表里。
- **本地和远程。** 按 `prefix+p` 并选择 `Connect to remote`，即可添加另一台机器、更改用户名或转到那台机器。它的智能体会显示在本机智能体旁边。Apollo 在窗口中显示 SSH 的问题，并且只有在你确认后才会在那里安装 apollo-core。`apollo --remote <host>` 连接一台机器，但不保存它。[多台机器](https://github.com/apollo-dev-tools/apollo-tui/wiki/Several-Machines-zh-CN)的智能体可以在同一个工作区中，也可以在同一个标签页中。

## 细节一览

以下截图来自独立的 Apollo 演示会话。示例程序通过 OSC 7501 报告状态；`builder` 在工作，`Fix the login` 需要你处理。`builder` 是用户起的名称；`Fix the login` 是会话标题；`storefront #2` 是新智能体。演示和 Apollo 的默认前缀键都是 `Ctrl+Q`。点击图片可放大。

**40 列侧栏的八种状态：** [单个空闲智能体](assets/screenshots/focus-single.png) · [总览](assets/screenshots/ledger-overview.png) · [键盘预览](assets/screenshots/focus-preview.png) · [焦点智能体受阻](assets/screenshots/focus-blocked.png) · [折叠工作区](assets/screenshots/ledger-folded.png) · [长名称](assets/screenshots/ledger-long-names.png) · [机器重连](assets/screenshots/ledger-reconnecting.png) · [后台智能体](assets/screenshots/background-agents.png)。

<table>
  <tr>
    <td width="50%"><a href="assets/screenshots/agent-children.png"><img src="assets/screenshots/agent-children.png" alt="智能体 tests 和 docs 位于 builder 下方，向右缩进并带箭头；notes 是拥有自己标签页的智能体" width="100%"/></a><br/><sub><b>由智能体启动的智能体</b> — <code>builder</code> 启动了 <code>tests</code> 和 <code>docs</code>，因此它们带着 <code>↳</code> 列在其下方。它还启动了 <code>notes</code>，后者已保留为标签页。</sub></td>
    <td width="50%"><a href="assets/screenshots/agent-card.png"><img src="assets/screenshots/agent-card.png" alt="变暗的标签页上方是显示智能体 tests 屏幕的卡片；横条显示其名称、状态和时间" width="100%"/></a><br/><sub><b>给它发消息</b> — 点击 <code>tests</code>，在标签页上方的卡片中打开它，直接在它自己的输入框中输入。</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/agent-question.png"><img src="assets/screenshots/agent-question.png" alt="智能体 tests 在运行命令前提问，卡片的横条显示 Needs you" width="100%"/></a><br/><sub><b>回答它的问题</b> — 所有按键都交给程序，包括 <code>Esc</code>。按 <code>Ctrl+Q</code> 再按 <code>x</code>，或点击 ✕，可关闭卡片。</sub></td>
    <td width="50%"><a href="assets/screenshots/start-agent.png"><img src="assets/screenshots/start-agent.png" alt="列表中先是三个已安装的智能体，再以灰色显示其余的" width="100%"/></a><br/><sub><b>启动智能体</b> — 按 <code>Ctrl+Q</code>，再按 <code>C</code>，选择一个已安装的智能体。它会在新标签页或新工作区中启动。</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/workspace-tree.png"><img src="assets/screenshots/workspace-tree.png" alt="工作区树中的光标位于 builder；另一个工作区的 Fix the login 需要你处理" width="100%"/></a><br/><sub><b>工作区树</b> — 按 <code>Ctrl+Q</code>，再按 <code>w</code>，用方向键预览智能体。<code>&gt;</code> 标记预览，活动行保留较宽的边；按 <code>Enter</code> 才会切换焦点。</sub></td>
    <td width="50%"><a href="assets/screenshots/command-palette.png"><img src="assets/screenshots/command-palette.png" alt="输入 rename 后，命令面板列出工作区、标签页、窗格和智能体的重命名操作" width="100%"/></a><br/><sub><b>命令面板</b> — 按 <code>Ctrl+Q</code>，再按 <code>p</code>，输入 <code>rename</code> 查找重命名操作。面板也会说明当前窗格为何不能执行某个命令。</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/navigator.png"><img src="assets/screenshots/navigator.png" alt="会话导航器中，changes 查询匹配到 apollo-demo 工作区的一个 shell 窗格" width="100%"/></a><br/><sub><b>跳转到窗格</b> — 按 <code>Ctrl+Q</code>，再按 <code>g</code>，用 <code>/</code> 搜索，再按 <code>Enter</code> 跳转到高亮的窗格。</sub></td>
    <td width="50%"><a href="assets/screenshots/shortcut-help.png"><img src="assets/screenshots/shortcut-help.png" alt="快捷键面板按类别列出当前配置中的组合键，顶部提示可按斜杠筛选" width="100%"/></a><br/><sub><b>查看当前快捷键</b> — 按 <code>Ctrl+Q</code>，再按 <code>?</code> 查看实际生效的绑定；可用 <code>/</code> 按命令或快捷键筛选。</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/links.png"><img src="assets/screenshots/links.png" alt="一个 shell 标签页，其中的 URL、ls 名字和 git status 路径都带下划线，表示是链接" width="100%"/></a><br/><sub><b>可点击的链接</b> — URL、<code>ls</code> 名字和 <code>git status</code> 路径；下划线标出 apollo 发送链接的位置。</sub></td>
    <td width="50%"><a href="assets/screenshots/prefix.png"><img src="assets/screenshots/prefix.png" alt="同一个工作区，标签栏变为红色，主机名处显示 Control Mode" width="100%"/></a><br/><sub><b>控制模式</b> — 按 <code>ctrl+q</code> 后，整个标签栏变为红色，并显示 <code>Control Mode</code>。按键会执行命令，直到按 <code>Esc</code>。</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/split.png"><img src="assets/screenshots/split.png" alt="一个拆成两个窗格的标签页：左边是 git log，右边是一个 Rust 文件" width="100%"/></a><br/><sub><b>拆分</b> — <code>Ctrl+Q</code>，再按 <code>|</code> 拆分标签页；窗格之间只有一条细分隔线。</sub></td>
    <td width="50%"><a href="assets/screenshots/zoom.png"><img src="assets/screenshots/zoom.png" alt="拆分的标签页中一个窗格被放大，标签页上显示 ZOOM" width="100%"/></a><br/><sub><b>放大</b> — <code>Ctrl+Q</code>，再按 <code>z</code> 让一个窗格占满标签页，并标上 <code>ZOOM</code>。</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/remote.png"><img src="assets/screenshots/remote.png" alt="apollo --remote 连接到远程主机，显示 web-api 标签页" width="100%"/></a><br/><sub><b>远程</b> — <code>apollo --remote demo-host</code> 在同一行标签栏里显示另一台机器的标签页。</sub></td>
    <td width="50%"><a href="assets/screenshots/links-plain.png"><img src="assets/screenshots/links-plain.png" alt="终端实际绘制的链接标签页，没有下划线" width="100%"/></a><br/><sub><b>实际效果</b> — 终端实际绘制的链接标签页；Ctrl+点击即可打开链接。</sub></td>
  </tr>
</table>

## 配置

可选：在 `~/.config/apollo/config.toml` 里加一个 `[apollo.ui]` 表：

```toml
[apollo.ui]
tab_label = " {icon} {name}{zoom} "
link_detect = "urls_and_paths"   # off | urls | urls_and_paths
host_hyperlinks = "always"       # 开着鼠标捕获也发送链接
host_cwd = "osc7"                # 把聚焦窗格的目录告诉终端（macOS、Linux）

[apollo.ui.tab_style.active]
fg = "#141617"
bg = "#83a598"
bold = true
```

图标自带默认值。在 `[apollo.ui.tab_icons]` 或 `[apollo.ui.sidebar_icons]` 中只填写要覆盖的键；未填写的键保留默认值。详见[配置](https://github.com/apollo-dev-tools/apollo-tui/wiki/Configuration-zh-CN)。

截图以 [crates/apollo-app/tests/fixtures/dot_configs_apollo.toml](crates/apollo-app/tests/fixtures/dot_configs_apollo.toml) 为基础配置。截图脚本明确设置 `sidebar_width = 40`；Apollo 的内置默认宽度为 40 列。截图使用当前外观设置的安全图标副本和 Rec Mono St.Helens 字体。脚本不读取实时配置。脚本还用固定的 `apollo` 标签替代主机名。

## 须知

- **打开链接：** 在 Apollo 中用 Ctrl+点击打开。终端也可以用自己的手势打开它收到的链接，例如 macOS 上的 Cmd+点击。
- **检查配置：** 运行 `apollo config check`。
- **路径链接**只在这样点击时打开，而且只针对本机上存在的文件。远程端点（`apollo --remote`）只链接 URL。本地普通窗格里没有标题的 `ssh` 会话，仍可能把打印出的路径链接到本机的同名文件。
- **`host_cwd = "osc7"`**（macOS 和 Linux）发送系统报告的聚焦窗格程序所在目录。窗格里运行 `ssh`、`mosh` 或 `et` 时、在 SSH 登录里或远程端点上都不发送。Windows 上不发送。
- **停止会话会结束其窗格。** `apollo --session NAME server stop` **会终止该会话的窗格和正在运行的进程**。请先保存工作。
- **名称不等于对话。** 重启后，智能体的名称会保持隐藏，直到同类智能体再次在该窗格中运行；如果已知对话，还必须是同一个对话。名称回来并不表示对话在继续。

## 感谢 herdr

Apollo 是 [herdr](https://github.com/herdrdev/herdr) 的分支。它保留了 herdr 的 [LICENSE](LICENSE)；改动见 [NOTICE](NOTICE)。

## 许可证

[Apache-2.0](LICENSE)
