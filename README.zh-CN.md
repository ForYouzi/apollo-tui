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
    <img src="assets/screenshots/hero.png" alt="Apollo TUI 打开 apollo-demo 工作区：标签页 1 运行 Claude Code，另有两个 shell 标签页，左侧是会话标签，右侧是时钟" width="100%"/>
  </a>
  <br/>
  <sub><b>一行 tmux 风格的标签栏。</b>左侧是会话标签，每个标签页带智能体图标和 <code>#n</code>，右侧是时钟。</sub>
</p>

## 为什么选择 Apollo TUI

- **还是你的 herdr，换上 tmux 外观。** apollo 是原版 herdr 服务器的客户端。窗格、智能体和会话都留在 herdr 里，只有界面变了。
- **看到什么就点什么。** URL、`ls` 列出的名字和 `git status` 里的路径都会变成链接，开着鼠标捕获也能用。
- **智能体标签页。** 每个标签页显示智能体图标、项目名和 `#n`；在标签模板里加上 `{status}` 即可显示标记（`!` 被阻塞，`*` 工作中）。
- **tmux 的习惯。** Powerline 标签栏，前缀键等待下一个键时显示 `PREFIX` 标签，放大的标签页显示 ` ZOOM`。
- **一份配置文件。** apollo 读取 `~/.config/herdr/config.toml`，只多加一个 `[apollo.ui]` 表。
- **本地或远程。** `apollo --remote <host>` 通过 SSH 连接另一台机器上的 herdr。

## 细节一览

<table>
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

## 开始使用

1. 安装 herdr 0.9.5，apollo 需要它在 `PATH` 上：`brew install herdr`，或参见 [herdr.dev](https://herdr.dev)。
2. 从 [Releases](https://github.com/ForYouzi/apollo-tui/releases) 下载适合你平台的 zip，把 `apollo` 放到 `PATH` 上。
3. 在工作目录里运行 `apollo`。运行 `apollo --remote <host>` 连接另一台机器上的 herdr。

然后在 `~/.config/herdr/config.toml` 里加一个 `[apollo.ui]` 表：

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
- **原版 herdr TUI** 会为 `[apollo]` 显示配置提示条。apollo 显示同样的提示条，并注明这一段属于 apollo。
- **路径链接**只在 Cmd/Ctrl+点击时打开，而且只针对本机上存在的文件。远程端点（`apollo --remote`）只链接 URL。有一个缺口：原版 herdr 不报告窗格的前台命令，所以本地普通窗格里没有标题的 `ssh` 会话，仍可能把打印出的路径链接到本机的同名文件。
- **`host_cwd = "osc7"`**（macOS 和 Linux）发送系统报告的聚焦窗格程序所在目录，从不采用程序自己声称的目录。发送前先问 herdr 窗格里在运行哪些程序：只要 `ssh`、`mosh` 或 `et` 在运行，或者 herdr 说不清，就不发送。在 SSH 登录里、远程端点上，或只用 `HERDR_CLIENT_SOCKET_PATH` 连接时（请改用 `HERDR_SOCKET_PATH` 或 `--session`），也不发送。Windows 上不发送：herdr 列不出窗格里普通的 `ssh.exe`。
- **本 fork 的 `herdr` 程序与原版只有一处不同：**无效颜色（例如 `#一二`）会回退为青色，而不是崩溃。
- **apollo 从不启动或更新服务器。** 没有服务器在运行时，它运行 `PATH` 上的 `herdr server`。herdr 按你安装的方式更新；新的 apollo 版本从 Releases 获取。

## 感谢 herdr

Apollo TUI 是 [herdrdev/herdr](https://github.com/herdrdev/herdr) 的分支，保留了它的 [LICENSE](LICENSE)。真正干活的是 herdr：服务器、窗格和智能体。apollo 没有改动的部分，请阅读 [herdr 文档](https://herdr.dev/zh-cn/docs/)。

## 许可证

[Apache-2.0](LICENSE)
