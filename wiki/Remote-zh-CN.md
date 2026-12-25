# 远程

[English](Remote)

## 连接

`apollo --remote <host>`（或 `apollo --remote=<host>`）通过 SSH 连接另一台机器上的 Apollo。`--remote` 只能给一次；主机名不能以 `-` 开头。它只能用于默认的启动命令：搭配其他命令时，apollo 会打印 `error: --remote can only be used with the default launch command` 并以状态 2 退出。

## 快捷键

`--remote-keybindings local`（默认）沿用你本地配置里的快捷键。`--remote-keybindings server` 改用远程服务器的快捷键。它最多给一次，而且只能和 `--remote` 一起用。

## 有何不同

- 链接：远程窗格只链接网址；它们的路径指向另一台机器上的文件。参见[链接](Usage-zh-CN#链接)。
- 目录报告：对远程端点，`host_cwd = "osc7"` 不发送任何内容。参见[目录报告](Usage-zh-CN#目录报告)。
- 不支持 `APOLLO_REMOTE_BINARY`：Apollo 从不在其他机器上上传或安装自己，设置该变量会报错并显示安装命令。
- 远程配置诊断始终显示；Apollo 仅在本地连接中过滤只由 `[apollo]` 引起的预期提示。

## 远程 Apollo

远程机器上运行的是 Apollo。请先在那里用[安装](Install-zh-CN)中的一行命令安装同一个发行版，让 `apollo` 和 `apollo-server` 位于 `~/.local/bin`（或 `PATH` 上）。apollo 会查找并使用那里的 `apollo`；远程的 `apollo` 会像在本机一样启动自己的 `apollo-server`。

如果找不到匹配的 Apollo，apollo 会停下并提示 `no matching Apollo <version> on <host> (looked for ...); install it there with: curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh`。远程主机是 Windows 时，则显示[安装指南](Install-zh-CN#在-windows-上安装)中的 PowerShell 命令。它从不在远程机器上上传、下载或安装任何内容，也从不替换正在运行的远程服务器。
