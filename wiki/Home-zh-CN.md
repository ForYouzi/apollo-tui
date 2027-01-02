# Apollo TUI

[English](Home)

## apollo 是什么

Apollo 是面向编码智能体的 tmux 风格终端工作区。你的程序运行在 [apollo-core](https://github.com/apollo-dev-tools/apollo-core) 中，所有窗口关闭后它们仍会继续运行；`apollo` 负责显示它们，并在没有 core 运行时启动它。`apollo --remote` 打开另一台机器上的工作区，那台机器只需要 apollo-core。参见[安装](Install-zh-CN)。

apollo 默认读取 `~/.config/apollo/config.toml`（macOS 和 Linux）或 `%APPDATA%\apollo\config.toml`（Windows）。`XDG_CONFIG_HOME` 更改目录；`APOLLO_CONFIG_PATH` 指定另一个文件。客户端外观写在其中的 `[apollo.ui]` 表里。

## 页面

<!-- BEGIN GENERATED: pages -->
- [配置](Configuration-zh-CN)
- [开发指南](Development-zh-CN)
- [安装](Install-zh-CN)
- [快捷键](Keybindings-zh-CN)
- [远程](Remote-zh-CN)
- [多台机器](Several-Machines-zh-CN)
- [团队](Teams-zh-CN)
- [用法](Usage-zh-CN)
- [Wiki 发布](Wiki-Publication-zh-CN)
<!-- END GENERATED: pages -->

## 来源

这些页面发布自 [apollo-tui 仓库](https://github.com/apollo-dev-tools/apollo-tui/tree/master/wiki)的 `wiki/` 目录。请在那里编辑，不要在浏览器里改：每次发布都会覆盖 wiki。参见 [Wiki 发布](Wiki-Publication-zh-CN)。
