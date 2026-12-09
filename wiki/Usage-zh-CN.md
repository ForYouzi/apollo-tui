# 用法

[English](Usage)

## 启动

在工作目录中运行 `apollo`。如有兼容服务正在监听，它会直接连接。没有时，启动客户端同目录下匹配的 `apollo-server`；配套程序缺失或不匹配时会报错，并显示安装命令。要显式启动命名会话，参见[安装](Install-zh-CN#启动独立会话)。

## 列出智能体与窗格

当标准输出连接到终端时，`apollo agent list`、`apollo workspace list`、`apollo tab list` 和 `apollo pane list` 会显示表格。第一列是可用于其他命令的 ID。缺少标签或目录时显示 `-`。

这些命令都可以加 `--json` 输出完整响应。用管道或重定向标准输出时仍输出原有 JSON。`tab list` 和 `pane list` 仍支持 `--workspace`。`apollo session list` 不变。

## 服务器命令

`apollo` 客户端本身不充当服务器，也不替换或交接正在运行的会话。它会拒绝下列命令，告诉你应改为运行什么，并以状态 1 退出：

- `apollo server`，提示 Apollo 会自动启动 `apollo-server`，以及如何手动启动；
- 会真正执行交接的 `apollo server live-handoff`；
- `apollo server --handoff-import`；
- 在 Windows 上，`apollo server --allow-unelevated-clients`。

其他服务器命令，例如 `apollo server stop`，会照常交给正在运行的 `apollo-server`。

## 工作区树

桌面侧栏先列出 **Agents**，再列出 **Terminals**。智能体卡片显示 CLI 图标、粗体名称和状态，下一行用暗色斜体显示任务和时长，最后一行显示工作区名称。没有任务时显示 `No task reported`。普通终端用一行 `>_` 显示标签或文件夹以及所属工作区。智能体不会在终端列表中重复出现。同一工作区在两个区域使用相同颜色；不用颜色也能读出名称。`▎` 标出接收输入的窗格，`>` 仅预览智能体，不改变键盘输入目标。断开的机器只显示连接状态，不显示过期窗格。

要在某个窗口中只看一个工作区，右键单击工作区标签并选 `Focus workspace`，或在命令面板中选择 `Focus workspace` 锁定当前工作区。两个区域都会被筛选，标签栏显示该窗口活动工作区的标签。点击标题中的 `All workspaces` 或在命令面板中选择它可取消筛选。工作区关闭后，窗口会提示并恢复显示全部工作区。此选择仅在该窗口生效，不写入会话设置。

等待焦点确认时，Apollo 不会向原窗格发送输入或粘贴内容。按 `Esc` 取消，也可以用分离快捷键（默认 `prefix+q`）。如果无法确认焦点，窗口会显示提示，不会一直锁住。要跳转到此工作区以外的通知，或打开会切换焦点的工作树，请先选 `All workspaces`。

要打开连接到同一本机服务器的两个窗口，在两个终端中分别运行以下命令，使用已有工作区的 ID 或准确且唯一的名称：

```sh
apollo --workspace 'Build team'
apollo --workspace w2
```

按 `prefix+w` 或点击 `workspaces` 打开管理树。树中用 `├─` 把智能体连到其工作区，最后一项用 `└─`。状态靠右对齐，无需切换焦点即可找到 `blocked`。连接多台机器时，每台机器各占一个分支。优先级排序只影响同一工作区内的智能体，不改变工作区顺序。空间足够时，工作区行右侧显示服务器报告的分支和领先、落后提交数。折叠机器或工作区后会显示智能体总数和最紧急的状态。例如，`2 agents · blocked`（工作区行显示 `2·blocked`）表示两个智能体中至少有一个需要处理，并非两者都受阻。机器离线时仍会显示机器行，但其工作区和智能体行会隐藏。若智能体报告的工作区不存在，则会在机器下显示警告，不能切换到该智能体。

管理树宽度至少为 25 列时，第二行显示终端标题（或标签页名称）和观察到的时长。较窄时优先显示名称和紧急状态，名称被截断处用省略号标记。`blocked` 表示需要处理。时长由当前客户端观察得到：`≥3m` 表示首次观察到该状态是在三分钟前；`3m` 表示客户端看到了三分钟前的状态切换。重新连接后重新计时。

## 智能体名称

按 `prefix+a` 或在命令面板中选择 `Rename agent`，可为当前聚焦的智能体命名。若要在不切换焦点的情况下为另一个智能体命名，请按 `prefix+w` 打开树，选中该智能体后按 `r`。输入名称（例如 `Agent Hello`），或清空后保存以恢复原有标签。服务器拒绝时，输入内容会保留。键盘和命令面板重命名只支持 macOS 或 Linux 上经验证的活动 Local 连接。使用 `--remote`、已保存的 SSH 端点、仅覆盖客户端套接字路径、两个套接字路径不匹配或 Windows 时不可用。

名称区分大小写，原样保留空格、标点和 Unicode 字符。名称必须是非空白的单行文本，最多 1024 个 UTF-8 字节。不能使用控制字符、换行符或 `w1:p2` 这样的窗格 ID。正在运行且已显式命名的智能体不能重名。在 shell 中，请用引号包住带空格的名称：

```sh
apollo agent rename w1:p2 'Agent Hello'
apollo agent get 'Agent Hello'
```

如果目标名称或新名称形似选项，请在**目标之前**加 `--`。例如，`apollo agent rename -- w1:p2 --clear` 将智能体命名为 `--clear`；`apollo agent rename -- --clear New` 再将同一智能体改名为 `New`。若要清除名称，请使用不带分隔符的 `apollo agent rename w1:p2 --clear`。如果名称与终端 ID 或智能体类型重合，在终端命令中请使用窗格 ID 选择目标智能体。

可用 `apollo agent list` 查看智能体的窗格 ID。运行 `apollo agent rename <pane-id> reviewer` 可将其命名为 `reviewer`；运行 `apollo agent rename <pane-id> --clear` 可清除名称。连接到同一服务器的其他客户端也能看到更改。

服务器冷重启后，已保存的非托管智能体别名不会立即显示：只有同一恢复窗格中有同类型智能体重新报告活动才会恢复。如果保存过原生会话引用，还必须匹配该引用。空 shell 不是智能体；恢复的是名称，而不是进程或对话。

## 标签页

`[apollo.ui]` 里的 `tab_label` 是每个标签页标签的模板。它的占位符：

- `{number}`：标签页的编号；
- `{icon}`：`tab_icons` 中焦点窗格智能体对应的图标，否则取 `default` 或留空。旧服务器不提供分屏焦点时，只有图标可以取该标签页中第一个智能体的图标；
- `{name}`：优先显示手动设置的标签页名称，其次是该标签页焦点窗格中智能体的自定义名称，否则显示该标签页的目录名，后面跟 ` #n`，即该标签页在工作区里的位置；
- `{zoom}`：标签页被放大时为 `tab_zoom_text`，否则为空。模板里没有 `{zoom}` 时，它会被追加到末尾；
- `{status}`：标签页的智能体被阻塞时为 `!`，工作中为 `*`，其他情况为一个空格。

未设置模板时，Apollo 显示名称、位置和放大标记。焦点在普通 shell 上时，不会借用其他分屏中的智能体名称。旧服务器不提供各标签页焦点时，无法确定焦点的分屏会显示目录名。标签页没有可用目录时，使用工作区的起始目录，再回退为 `Tab`。所有标签页相关的键见[配置](Configuration-zh-CN)。

## 后台智能体

关闭标签页通常会停止其中的所有终端。若要在关闭标签页的同时让正在运行的智能体留在后台继续工作，请加上 `--keep-agents`：

```sh
apollo tab close <tab-id> --keep-agents
```

该标签页中的普通 shell 窗格会照常关闭，智能体终端则在服务器后台继续运行。也可以直接分离单个智能体：

```sh
apollo agent detach <target>
```

`apollo agent list` 会在 `BACKGROUND AGENTS` 表格中列出后台智能体（JSON 输出中位于 `detached_agents` 字段）。之后可按终端 ID、智能体名称或原窗格 ID 将其重新放回标签页，或将其停止：

```sh
apollo agent reattach <target> [--workspace <id>] [--tab <id> --split right|down] [--label <label>] [--no-focus]
apollo agent stop <target>
```

在界面中，右键点击包含智能体的标签页并选择 `Close tab (keep agents)`，或在命令面板中运行 `Close tab (keep agents)`。后台智能体会显示在侧栏底部的 `BACKGROUND` 区域；点击或按 `Enter` 可将其重新附着到标签页，右键可选择 `Reattach` 或 `Stop`。

保存会话时会一并保留后台智能体，即使所有标签页都已关闭也是如此。分离期间，钩子和状态报告会继续送达后台智能体，直到重新附着或停止为止。

## 链接

`link_detect` 让窗格里的普通文本变成可点击的链接：

- `off`（默认）：不检测链接；
- `urls`：网址；
- `urls_and_paths`：网址，以及本机上存在的文件路径。

远程端点只链接网址；标签或标题像 `ssh`、`mosh`、`et` 或 `sshpass` 的本地窗格也一样。服务器不报告普通窗格的前台命令，所以本地窗格里没有标题的 ssh 会话，仍可能把打印出的路径链接到本机的同名文件。

`host_hyperlinks` 决定链接何时交给你的终端：`without_mouse_capture`（默认）只在鼠标捕获关闭时发送；`always` 在开着鼠标捕获时也发送。

从 Apollo 0.1.1 起，无需鼠标即可在[复制模式](Keybindings-zh-CN#复制模式)中打开网页链接。与 Ctrl 点击相同，服务器可以通过已安装的插件处理链接；否则 Apollo 只将 HTTP 或 HTTPS 链接交给本机浏览器，不会用这种方式打开文件路径。

支持 OSC 7501 的智能体可直接报告状态。收到 `state=clear` 报告或返回空闲 shell 后，该状态结束。重复的相同报告不会唤醒检测。在 macOS 和 Linux 上，已识别的智能体在窗格后台继续运行或暂停时，会保留身份和匹配的名称，直到进程退出或被替换。匹配的钩子仍可提供状态；前台屏幕不能代表后台任务。单靠状态报告不会恢复重启前的智能体名称。Copilot CLI 检测会将选择提示与底部控制提示配对，并检查底部 14 行中的后台智能体工作状态。

## 目录报告

设置 `host_cwd = "osc7"` 后，当聚焦的本地窗格的目录变化或焦点移动时，apollo 会用 OSC 7（`ESC ] 7 ; file://...`）把该目录报告给你的终端，让终端里新开的标签页和分屏从那里开始。这个目录是操作系统报告的窗格前台进程所在的目录。

发送前，apollo 会先问服务器窗格里在运行哪些程序。只要窗格里运行着远程 shell、处在 SSH 登录中、是远程端点，或者窗格被标记为远程 shell，就不发送。它只在 macOS 和 Linux 上工作。默认值是 `off`。

## 配置提示条

`apollo-server` 读取共享设置，并把仅供客户端使用的 `[apollo]` 表报告为未知配置段。在本地连接中，如果 Apollo 对该表的解析没有问题，Apollo 就隐藏这一条预期的提示。混合警告、不匹配的摘要和远程诊断仍会显示。`apollo config check` 会同时检查两者。

`[apollo]` 里的错误值只影响 apollo 自己的设置，并给出 `invalid apollo config` 警告：启动时 apollo 使用默认值，实时重载时保留当前设置。原版的所有设置都会保留。
