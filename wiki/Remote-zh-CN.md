# 远程

[English](Remote)

## 连接

`apollo --remote <host>`（或 `apollo --remote=<host>`）通过 SSH 连接另一台机器上的 herdr。`--remote` 只能给一次；主机名不能以 `-` 开头。它只能用于默认的启动命令：搭配其他命令时，apollo 会打印 `error: --remote can only be used with the default launch command` 并以状态 2 退出。

## 快捷键

`--remote-keybindings local`（默认）沿用你本地配置里的快捷键。`--remote-keybindings server` 改用远程服务器的快捷键。它最多给一次，而且只能和 `--remote` 一起用。

## 有何不同

- 链接：远程窗格只链接网址；它们的路径指向另一台机器上的文件。参见[链接](Usage-zh-CN#链接)。
- 目录报告：对远程端点，`host_cwd = "osc7"` 不发送任何内容。参见[目录报告](Usage-zh-CN#目录报告)。
- `HERDR_REMOTE_BINARY`：远程端必须运行 herdr，所以如果这个覆盖指向 apollo（同一个文件、内容与 apollo 相同的文件，或 `--version` 自称 apollo 的程序），apollo 会在执行任何 SSH 命令之前拒绝它。
- 配置提示条的说明只由本地的 apollo 进程添加。

## 远程 herdr

远程机器上运行的是 herdr，从来不是 apollo。apollo 会在那里查找它所基于的 herdr 0.9.5，来自 herdr 的稳定渠道。如果没有，apollo 会先询问再安装；没有交互式终端时，它会直接报错停下。

如果正在运行的远程服务器需要被替换，例如它运行的是其他版本的 herdr，apollo 不会动它，而是停下并提示 `the remote herdr server on <host> is a different version (v<version>); update it with herdr on that host`。
