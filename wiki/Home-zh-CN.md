# Apollo TUI

[English](Home)

## apollo 是什么

apollo 是 herdr 0.9.5 的 tmux 风格客户端。可继续连接原版服务器，也可在客户端同目录安装匹配的 `apollo-server`，用于本地自动启动和在冷重启后恢复智能体名称。已有的兼容服务不会被替换。仅当同目录没有配套程序时才回退到 `PATH` 上的原版 `herdr`；SSH 仍使用原版 herdr。参见[安装](Install-zh-CN)。

apollo 读取 herdr 的配置文件，在 macOS 和 Linux 上默认是 `~/.config/herdr/config.toml`（`HERDR_CONFIG_PATH` 可以覆盖它），并且只增加一个 `[apollo.ui]` 表。原版 herdr 会忽略 `[apollo]` 表，并把它报告为未知配置段。

## 页面

<!-- BEGIN GENERATED: pages -->
- [配置](Configuration-zh-CN)
- [开发指南](Development-zh-CN)
- [安装](Install-zh-CN)
- [快捷键](Keybindings-zh-CN)
- [远程](Remote-zh-CN)
- [用法](Usage-zh-CN)
- [Wiki 发布](Wiki-Publication-zh-CN)
<!-- END GENERATED: pages -->

## 来源

这些页面发布自 [apollo-tui 仓库](https://github.com/ForYouzi/apollo-tui/tree/master/wiki)的 `wiki/` 目录。请在那里编辑，不要在浏览器里改：每次发布都会覆盖 wiki。参见 [Wiki 发布](Wiki-Publication-zh-CN)。
