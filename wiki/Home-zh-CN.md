# Apollo TUI

[English](Home)

## apollo 是什么

apollo 是原版 herdr 0.9.5 服务器的客户端。窗格、智能体、会话和服务器都还是 herdr 的；apollo 只改变你看到的东西：标签栏、可点击的链接，以及它报告给终端的目录。它从不运行自己的服务器，而是使用 `PATH` 上第一个自报为 herdr 的 `herdr`。

apollo 读取 herdr 的配置文件，在 macOS 和 Linux 上默认是 `~/.config/herdr/config.toml`（`HERDR_CONFIG_PATH` 可以覆盖它），并且只增加一个 `[apollo.ui]` 表。原版 herdr 会忽略 `[apollo]` 表，并把它报告为未知配置段。

## 页面

<!-- BEGIN GENERATED: pages -->
- [配置](Configuration-zh-CN)
- [安装](Install-zh-CN)
- [快捷键](Keybindings-zh-CN)
- [远程](Remote-zh-CN)
- [用法](Usage-zh-CN)
- [Wiki 发布](Wiki-Publication-zh-CN)
<!-- END GENERATED: pages -->

## 来源

这些页面发布自 [apollo-tui 仓库](https://github.com/ForYouzi/apollo-tui/tree/master/wiki)的 `wiki/` 目录。请在那里编辑，不要在浏览器里改：每次发布都会覆盖 wiki。参见 [Wiki 发布](Wiki-Publication-zh-CN)。
