# 远程

[English](Remote)

## 连接

`apollo --remote <host>`（或 `apollo --remote=<host>`）通过 SSH 显示另一台机器上的工作区。`--remote` 只能给一次；主机名不能以 `-` 开头。它只能用于默认的启动命令：搭配其他命令时，apollo 会打印 `error: --remote can only be used with the default launch command` 并以状态 2 退出。

## 已保存的机器

已保存机器上的智能体与本机智能体显示在同一个窗口中。一个工作区或标签页可以有多台机器的程序，请见[多台机器](Several-Machines-zh-CN)。

### 添加机器

1. 按 `prefix+p`，选择 `Connect to remote`，再选择 `Add new remote machine`。
2. 填写表单。只有 `Host` 是必填项。`User` 会显示 SSH 将使用的用户名；输入其他名称即可更改。也可以把 `you@devbox:2222` 或 `ssh -p 2222 you@devbox` 粘贴到 `Host`。最后一行显示与所填内容对应的 `ssh` 命令。按 `Tab` 转到下一个字段，按 `Enter` 连接。
3. 在框中回答 SSH 的问题：是否信任这台机器，以及 SSH 要求的密码、密钥口令或验证码。按 `Esc` 取消，此时不会保存任何内容。
4. 如果那台机器上缺少 apollo-core 或版本太旧，框中会显示安装它的命令。按 `Enter` 运行，按 `c` 复制。不按 `Enter` 就不会安装任何内容。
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
| `Ctrl+r` | 将那里的 apollo-core 更新到你这台电脑上的版本。Apollo 会先询问。那里的智能体会继续运行，与它的连接会短暂中断。期间可以关闭此框；结束时会有通知说明结果。 |
| `Esc` | 先清除搜索，再返回上一级。 |

使用鼠标时，单击一行将其选中，再次单击即可打开。底部的按键也可以点击。

只想改名称时，右键单击侧栏中的机器并选择 `Rename machine`，或在命令面板中选择 `Rename machine`。命令面板会重命名屏幕上的机器，或你唯一保存的那台；否则会询问是哪一台。`Local`（这台电脑）的名称不变。

命令面板中还有 `Add machine`、`Disconnect machine` 和 `Remove machine`。`Update apollo-core` 会询问是哪台电脑：这台电脑会得到最新发布的版本，其他机器会得到这台电脑上的版本。在 shell 中对应的命令是 `apollo machine update local` 或 `apollo machine update <machine>`。

新名称会立即保存。新的主机、用户或端口只有在 Apollo 用它连接成功后才会保存。如果连接失败或你取消，这台机器会保留原来的地址。更改地址不会停止原地址上运行的智能体。

名称最多 32 个字符：小写字母、数字、`-`、`_` 和 `.`。Apollo 会把大写字母改为小写，把空格改为 `-`。

这份列表属于你电脑上的 apollo-core，每个会话各有一份。Apollo 应用显示同样的机器，在一边所做的更改也会出现在另一边。Apollo 0.5.8 保存的机器会在你打开窗口时加入列表，前提是那台机器有响应。

在 shell 中可使用 `apollo machine add <ssh-target>`、`apollo machine edit <machine> --target <ssh-target>`、`apollo machine list` 和 `apollo machine --help`。用 `--remote` 启动的窗口不能添加或更改机器。

### 对一台机器运行命令

`apollo --machine <machine> <command>` 对已保存的机器运行命令，例如 `apollo --machine office agent list`。它可用于 `workspace`、`worktree`、`tab`、`pane`、`agent`（`agent attach` 除外）、`notification`、`api call`、`api subscribe`、`api snapshot`、`status server` 和 `server`。它不能与 `--session` 或 `--remote` 一起使用。

### 密码和密钥

- Apollo 不保存密码。框中的每个回答都会被遮盖，发送给 `ssh` 后立即清除。
- SSH 会在最后一次使用后保留登录 10 分钟。之后，只接受密码的机器需要重新登录。在 SSH agent 中加载密钥可以避免这一点。
- 如果你在 `~/.ssh/config` 中为那台机器设置了 `ForwardAgent yes`，那里的程序就可以使用你 SSH agent 中的密钥。重新连接后，一直在运行的程序也能再次使用它们。Apollo 从不开启这个选项。
- 即使你的 SSH 设置会静默接受新密钥，Apollo 也总会先询问是否信任新机器。如果已知机器的密钥发生变化，Apollo 会停止。
- 这些提问需要你的电脑安装 OpenSSH 8.4 或更新版本。在 Windows 上，框中不能提问。请先在终端中运行一次 `ssh you@devbox` 来信任机器，并使用 SSH agent 中的密钥。

### 文件和图片

把文件拖放到另一台机器的窗格上，或只粘贴它们的完整路径。Apollo 会把文件复制过去，并输入新的路径。屏幕上会用一行说明复制了什么、复制到哪里，例如 `copied report.pdf to devbox`。对于剪贴板中的图片，`Ctrl+v`（`remote_image_paste`）的作用相同。

- 单个文件最大 16 MiB。通知会列出每个未能复制的文件。
- 副本供该窗格中的程序使用。它们放在那里的 `~/.local/state/apollo-core/<session>/files/<terminal>/` 中。你关闭窗格时，apollo-core 会删除它们；如果程序自行结束，则在一天后删除。因此不会永久留下任何内容。要保留文件，请把它复制到别处。
- 以下路径保持为文本，不会复制任何内容：另一台机器上也存在的路径、文件夹、含有 `.ssh` 或 `.env` 等隐藏部分的路径，以及 `/etc/hosts` 这类系统路径。
- 复制期间输入的内容会排在路径之后。10 秒后 Apollo 会放弃这次粘贴并说明，然后输入等待中的内容，除非[连接也已中断](#那里运行什么)。

## 快捷键

`--remote-keybindings local`（默认）沿用你本地配置里的快捷键。`--remote-keybindings server` 改用远程机器上 Apollo 配置里的快捷键（如果那里有配置）。它最多给一次，而且只能和 `--remote` 一起用。

## 有何不同

- 链接：`Ctrl` 单击路径会在那台机器上该路径所在的目录中打开新标签页；你的终端只会收到网址链接。参见[链接](Usage-zh-CN#链接)。
- 目录报告：对远程端点，`host_cwd = "osc7"` 不发送任何内容。参见[目录报告](Usage-zh-CN#目录报告)。
- 不支持 `APOLLO_REMOTE_BINARY`：Apollo 从不把自己上传到其他机器，设置该变量会报错。

## 那里运行什么

另一台机器只需要 `apollo-core`，它让那里的程序保持运行。下面的命令在 Linux 和 macOS 上安装它：

```sh
curl -fsSL https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.sh | sh
```

那里不需要 Apollo。即使已经安装，你电脑上的窗口也不会启动它。

一台机器的工作区、标签页和名称保存在它自己的 core 中。无论窗口在哪里运行，同一台机器的每个窗口都显示相同的内容。那里的 shell、起始目录、回滚、工作树目录和按键命令遵循那台机器的 Apollo 配置：`[terminal]`、`[session]`、`[worktrees]`、`[advanced]` 和 `[keys]`。没有配置时使用默认值，例如那里的登录 shell。其中某一部分有错误时，窗口会说明，重新加载时保留原来的设置。颜色、声音和侧栏以你的电脑为准。

连接中断或那里的 core 重启时，窗口会保留，并自动重新连接。那里的程序在此期间继续运行。

- 如果连接在你输入后的 10 秒内恢复，输入的内容会送到这些程序。排在[复制](#文件和图片)之后的等待时间也计算在内。否则它会被丢弃，直到该行结束。
- 切换到另一台机器后可以立即输入。输入的内容会等到那台机器显示在前面，最多 10 秒。如果它没有显示，输入的内容会被丢弃，直到该行结束，窗口会说明这一点。
- 超过这 10 秒后，机器会显示为 `reconnecting`。
- 用 `--remote` 启动的窗口会一直保留，不管要等多久。只有在连接中断后那台机器要求登录，或有人已停止你电脑上的会话时，它才会结束。

如果缺少什么，Apollo 会说明原因和处理方法：

- 那里的 core 太旧：`apollo-core on <machine> is too old; update it with: apollo machine update <machine>`
- SSH 需要你操作：`<machine> needs a login: ...`
- 没有响应：`<machine> is unreachable: ...`

某台机器的窗口和命令使用同一个会话：你指定的会话，或者默认会话；即使那里的登录设置了 `APC_SESSION` 也是如此。

## 自 0.5.8 以来的变化

### 在另一台机器上

- 那里只需要 `apollo-core`。不会在那里查找、启动或安装 Apollo。
- 一台机器的布局保存在那台机器的 core 中。Apollo 0.5.8 在那里保存的布局仍归 Apollo 0.5.8 所有。
- 机器名称遵循上述 core 的规则。每个会话有一份列表，与 Apollo 应用共用。
- 那里窗格中的程序没有 `APOLLO_*` 变量；除非你自行安装，否则也没有 `apollo` 命令。它们可以使用 `apc`。
- 那里的 core 会找出正在运行的智能体及其状态，无人连接时也是如此。这需要那里的 core 为 0.1.4 或更新版本。core 较旧时其他功能都可使用；窗口会提示一次 `agents on <machine> show no state`，并给出更新命令。
- 如果某个窗格的程序在没有窗口连接时结束，该窗格会在下一次有窗口连接时关闭。没有窗口时，插件的钩子也会运行。
- 在没有窗口连接时启动的智能体，恢复后是 shell。在此期间更换了对话的智能体，会带着之前的对话回来。如果它的钩子已把新对话告诉 core，则带着新对话回来。
- 那里的插件使用 `apc`：`APOLLO_BIN_PATH` 指向一个只会说明 Apollo 不在那里的程序。参见[其他机器上的插件](Usage-zh-CN#其他机器上的插件)。
- `apollo --machine <name> plugin install`、`update` 和 `uninstall` 可以使用，因为无法在那里运行 Apollo 来完成这些操作。
- 无人连接时，会话开始、智能体变化和 `pane.exited` 的钩子仍会运行；关闭窗格、标签页和工作区的钩子会在下一次有窗口连接时运行。
- `apollo --machine <name> server stop` 会结束那里属于 Apollo 的终端。那里的 core 继续运行。
- `[remote]` 下的 `manage_ssh_config` 不再起作用。由 core 运行 `ssh`，所有连接共用一次登录。

### 在所有机器上

- 关闭窗格会结束其中的程序。用 `nohup` 放到后台的程序会继续运行。
- core 会自行恢复窗格和智能体，不需要打开窗口。窗格恢复时使用建立它时设置中的 shell。
- 智能体只会带着启动时的选项回来。如果其中有 Apollo 不认识的选项，窗格会得到 shell。
- 只有 Claude Code 和 Codex 会带着选项回来。其他智能体只有在启动时没有带选项，或自己报告了命令时才会回来。否则窗格会得到 shell。
- 设置 `startup_per_agent_delay_ms` 已移除。保存文件后不久，`resume_agents_on_restore` 的改动就会生效，无需重启。
