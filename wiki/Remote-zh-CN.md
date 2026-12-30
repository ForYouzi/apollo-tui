# 远程

[English](Remote)

## 连接

`apollo --remote <host>`（或 `apollo --remote=<host>`）通过 SSH 连接另一台机器上的 Apollo。`--remote` 只能给一次；主机名不能以 `-` 开头。它只能用于默认的启动命令：搭配其他命令时，apollo 会打印 `error: --remote can only be used with the default launch command` 并以状态 2 退出。

## 已保存的机器

已保存机器上的智能体与本机智能体显示在同一个窗口中。一个标签页始终只属于一台机器。

### 添加机器

1. 按 `prefix+p`，选择 `Connect to remote`，再选择 `Add new remote machine`。
2. 填写表单。只有 `Host` 是必填项。`User` 会显示 SSH 将使用的用户名；输入其他名称即可更改。也可以把 `you@devbox:2222` 或 `ssh -p 2222 you@devbox` 粘贴到 `Host`。最后一行显示与所填内容对应的 `ssh` 命令。按 `Tab` 转到下一个字段，按 `Enter` 连接。
3. 在框中回答 SSH 的问题：是否信任这台机器，以及 SSH 要求的密码、密钥口令或验证码。按 `Esc` 取消，此时不会保存任何内容。
4. 如果那台机器上缺少 Apollo 或 apollo-core，或者那里的 Apollo 太旧，框中会显示安装命令。按 `Enter` 会在那里依次运行这些命令，一字不差。按 `c` 复制命令。
5. 连接成功后，可以在那里启动 Claude Code、Codex 或终端，也可以按 `Esc`。

也可以在列表中输入或粘贴地址。此时 `connect to ...` 会直接连接，不经过表单。

列表在已保存的机器下方显示 SSH 文件中的主机。Apollo 从 `~/.ssh/config`、它包含的文件和 `~/.ssh/known_hosts` 中读取名称，并跳过通配模式、哈希过的名称和代码托管网站。选择一台主机会打开已填好名称的表单，例如可以在其中设置用户名。Apollo 从不修改这些文件；你信任一台机器后，由 `ssh` 把它写入 `known_hosts`。

粘贴的命令只支持 `-p` 和 `-l`。其他 SSH 选项请写入 `~/.ssh/config`，再用其中的名称添加机器。

### 管理机器

`Connect to remote` 可以完成下面的所有操作。在面板中输入机器名称或地址也能找到它，并会以该内容作为搜索词打开列表。

列表显示已保存的机器，以及它们的地址、状态和智能体数量。当屏幕上是另一台机器时，列表还会显示这台电脑，方便你返回。输入文字即可搜索。以下按键作用于选中的机器：

| 按键 | 操作 |
| --- | --- |
| `Enter` | 转到那台机器。如果尚未连接，会先登录、重新连接或启用它。底部一行会说明是哪一种。 |
| `Tab` | 编辑主机、用户、端口和名称。 |
| `Ctrl+t` | 停用。Apollo 会断开连接，并在你重新启用之前保持断开。那里的智能体会继续运行。 |
| `Ctrl+d` | 从列表中移除。Apollo 会先询问，那里的智能体会继续运行。 |
| `Esc` | 先清除搜索，再返回上一级。 |

使用鼠标时，单击一行将其选中，再次单击即可打开。底部的按键也可以点击。

只想改名称时，右键单击侧栏中的机器并选择 `Rename machine`，或在命令面板中选择 `Rename machine`。命令面板会重命名屏幕上的机器，或你唯一保存的那台；否则会询问是哪一台。`Local`（这台电脑）的名称不变。

新名称会立即保存。新的主机、用户或端口只有在 Apollo 用它连接成功后才会保存。如果连接失败或你取消，这台机器会保留原来的地址。更改地址不会停止原地址上运行的智能体。

在 shell 中可使用 `apollo machine add <ssh-target>`、`apollo machine edit <machine> --target <ssh-target>`、`apollo machine list` 和 `apollo machine --help`。用 `--remote` 启动的窗口不能添加或更改机器。

### 密码和密钥

- Apollo 不保存密码。框中的每个回答都会被遮盖，发送给 `ssh` 后立即清除。
- SSH 会在最后一次使用后保留登录 10 分钟。之后，只接受密码的机器需要重新登录。在 SSH agent 中加载密钥可以避免这一点。
- 如果你在 `~/.ssh/config` 中为那台机器设置了 `ForwardAgent yes`，那里的程序就可以使用你 SSH agent 中的密钥。重新连接后，一直在运行的程序也能再次使用它们。Apollo 从不开启这个选项。
- 即使你的 SSH 设置会静默接受新密钥，Apollo 也总会先询问是否信任新机器。如果已知机器的密钥发生变化，Apollo 会停止。
- 这些提问需要你的电脑安装 OpenSSH 8.4 或更新版本。在 Windows 上，或在 `[remote]` 下设置了 `manage_ssh_config = false` 时，框中不能提问。请先在终端中运行一次 `ssh you@devbox` 来信任机器，并使用 SSH agent 中的密钥。

## 快捷键

`--remote-keybindings local`（默认）沿用你本地配置里的快捷键。`--remote-keybindings server` 改用远程机器上配置里的快捷键。它最多给一次，而且只能和 `--remote` 一起用。

## 有何不同

- 链接：远程窗格只链接网址；它们的路径指向另一台机器上的文件。参见[链接](Usage-zh-CN#链接)。
- 目录报告：对远程端点，`host_cwd = "osc7"` 不发送任何内容。参见[目录报告](Usage-zh-CN#目录报告)。
- 不支持 `APOLLO_REMOTE_BINARY`：Apollo 从不把自己上传到其他机器，设置该变量会报错并显示安装命令。
- 远程配置诊断始终显示；Apollo 仅在本地连接中过滤只由 `[apollo]` 引起的预期提示。

## 远程 Apollo

远程机器需要两个程序：同一个发行版的 `apollo`，以及让那里的程序保持运行的 `apollo-core`。请先在那里安装这两个程序。Apollo 的命令见[安装](Install-zh-CN)。下面的命令在 Linux 和 macOS 上安装 core：

```sh
curl -fsSL https://github.com/ForYouzi/apollo-core/releases/latest/download/install.sh | sh
```

两者都应位于 `~/.local/bin` 或 `PATH` 上。每次连接时，Apollo 都会通过 SSH 启动那里的 `apollo`。如果 core 尚未运行，那个 `apollo` 会启动它，并随连接一起结束。程序会在 core 中继续运行。连接中断后，已保存的机器会自动重新连接；用 `--remote` 启动的窗口会结束，并显示重新打开它的命令。

如果缺少什么，Apollo 会停下并显示要在那里运行的命令：

- 没有匹配的 Apollo：`no matching Apollo <version> on <host> (looked for ...); install it there with: ...`
- 那里是自带服务器的旧版 Apollo：`Apollo <old version> on <host> is too old for Apollo <version>; update it there with: ...`
- 没有 core：`apollo-core is not installed on <host>; install it there with: ...`
- 没有匹配 Apollo 的 Intel Mac：`<host> is an Intel Mac. Apollo 0.5.8 is the last version for Intel Macs; there is no newer build for them.` 这种情况没有可用的命令，命令面板也不会提供安装。

某台机器的窗口和命令使用同一个会话：你指定的会话，或者默认会话；即使那里的登录设置了 `APC_SESSION` 也是如此。不会向旧版 Apollo 发送任何命令。

远程主机是 Windows 时，显示的是 PowerShell 命令。`apollo --remote` 从不在远程机器上安装任何内容。只有命令面板可以安装，而且必须先由你确认它显示的命令。Apollo 从不上传自己。
