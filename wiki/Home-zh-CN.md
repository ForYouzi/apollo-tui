# Apollo TUI

[English](Home)

## apollo 是什么

Apollo 是面向编码智能体的 tmux 风格终端工作区：由 `apollo` 客户端和 `apollo-server` 运行时组成，两者一起安装。`apollo` 会连接兼容的服务，或启动同目录下匹配的 `apollo-server`；缺少配套程序时会报错。已有的兼容服务不会被替换。`apollo --remote` 连接另一台机器上已安装的 Apollo。参见[安装](Install-zh-CN)。

apollo 默认读取 `~/.config/apollo/config.toml`（macOS 和 Linux）或 `%APPDATA%\apollo\config.toml`（Windows）。`XDG_CONFIG_HOME` 更改目录；`APOLLO_CONFIG_PATH` 指定另一个文件。客户端外观写在其中的 `[apollo.ui]` 表里。

## 页面

<!-- BEGIN GENERATED: pages -->
- [智能体](Agents-zh-CN)
- [配置](Configuration-zh-CN)
- [开发指南](Development-zh-CN)
- [安装](Install-zh-CN)
- [快捷键](Keybindings-zh-CN)
- [布局](Layout-zh-CN)
- [远程](Remote-zh-CN)
- [团队](Teams-zh-CN)
- [用法](Usage-zh-CN)
- [Wiki 发布](Wiki-Publication-zh-CN)
<!-- END GENERATED: pages -->

## 来源

这些页面发布自 [apollo-tui 仓库](https://github.com/ForYouzi/apollo-tui/tree/master/wiki)的 `wiki/` 目录。请在那里编辑，不要在浏览器里改：每次发布都会覆盖 wiki。参见 [Wiki 发布](Wiki-Publication-zh-CN)。
