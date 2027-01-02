# 用法

[English](Usage)

## 启动

在工作目录中运行 `apollo`。你的程序运行在 [apollo-core](https://github.com/apollo-dev-tools/apollo-core) 中，所有窗口关闭后，它仍会保持终端运行。`apollo` 先找 `apollo-core`，再找 `apc`，查找位置是 `PATH` 和 `~/.local/bin`（Windows 上为 `%LOCALAPPDATA%\Programs\apollo-core`）；没有 core 在运行时会启动它。绝不会使用另一个恰好也叫 `apc` 的程序。core 缺失或过旧时，Apollo 用一行文字说明，并给出对应的命令。需要几组互相独立的工作区时，参见[会话](#会话)。Apollo 应用显示同样的工作区和标签页；apollo-core 的[布局](https://github.com/apollo-dev-tools/apollo-core/wiki/Layout-zh-CN)页面说明它们如何保存。

Apollo TUI 不会在 Apollo 应用的终端中打开，因为两者会给同样的窗格设定不同的大小。它会输出 `Can't open Apollo TUI in the Apollo app. Open it in another terminal.` 并以退出码 1 结束。`apollo agent list` 等命令在那里可以正常使用。

## 关于 Apollo

按 `prefix+p` 并选择 `About Apollo`，查看当前连接的快照。按 `c` 复制完整报告，包括窗口外的行。分享前请先检查。`Copy sent` 表示 Apollo 已发出剪贴板请求，终端可能会阻止该请求。按 `Esc` 关闭。

运行 `apollo about` 查看本地会话，或运行 `apollo about --json` 供脚本使用。两者都不会启动 core。即使 core 未运行或响应缓慢，也能查看本地诊断信息。缺失值显示为 `Unavailable` 或 JSON `null`，而不是零。当标准输出不是终端时，终端尺寸不可用。

报告显示客户端版本、构建标识、更新通道、core 的版本（显示为 `Server`）、协议兼容性和配置状态。core 有自己的版本号。`version mismatch` 表示已安装的 core 与正在运行的 core 不是同一版本。系统信息包括客户端的操作系统、架构、可识别的 shell 和终端、终端尺寸与颜色支持。运行时统计包括工作区、标签页、窗格、已连接智能体（`Active agents`）和后台智能体（`Background`）的数量。报告不含用户名、主机名、会话名称、路径、原始环境变量值、配置文本或终端内容。

## 列出智能体与窗格

当标准输出连接到终端时，`apollo agent list`、`apollo workspace list`、`apollo tab list` 和 `apollo pane list` 会显示表格。第一列是可用于其他命令的 ID。缺少标签或目录时显示 `-`。如果一个工作区分布在[多台机器](Several-Machines-zh-CN)上，`workspace list` 还会显示它的组：它在每台机器上都相同。

这些命令都可以加 `--json` 输出完整响应。用管道或重定向标准输出时仍输出原有 JSON。`tab list` 和 `pane list` 仍支持 `--workspace`。`apollo session list` 不变。

## 服务器命令

- `apollo server` 启动 core 而不打开窗口，例如用于只能通过 SSH 访问的电脑。在 Windows 上，从提升权限的终端运行 `apollo server --allow-unelevated-clients`，会启动一个本账户的普通程序也能使用的 core；这些程序由此获得该 core 的权限。它取代 0.5.8 的设置 `[server].allow_unelevated_clients`。
- `apollo server stop` 结束 Apollo 在 core 中运行的程序，不会询问。打开的窗口会关闭。布局中的窗格会在下次启动时回来，在原来的目录中使用新的 shell。
- core 也会停止，除非其他程序（例如 Apollo 桌面应用）在其中还有终端。这时 core 继续运行，命令会说明这一点。
- `apollo server stop --all` 停止 core 以及其中的一切。它会先列出其他程序的终端。在终端中运行时，它会先询问再结束它们；在脚本中不询问。
- `apollo server reload-config` 让每个打开的窗口重新读取 `config.toml`。该命令会显示文件中的错误；有错误的部分保留原来的设置。
- `apollo status` 显示本程序和 core 的状态，不会启动 core。`apollo status --json` 为脚本打印同样的内容：`protocol` 是 core 的协议代数，`server_binary_stale` 表示磁盘上的 core 已更新，而旧的仍在运行。0.5.8 的字段 `detached_server_daemon`、`surface_interest` 和 `capabilities.live_handoff` 已移除。

core 重启或更新时，程序会继续运行。

## 会话

每个会话是一个独立的 core，有自己的终端和工作区。两个会话只共享已安装的[插件](#插件)。名称由 1 到 32 个 `a-z 0-9 - _ .` 字符组成；其他名称会被拒绝。没有指定名称时，Apollo 使用 `APC_SESSION` 中的会话。

- `apollo --session NAME` 或 `apollo session attach NAME` 在某个会话上打开窗口。`--session NAME` 也可以用于其他命令。
- `apollo session list` 显示 core 的所有会话，状态为 `running`、`stopped` 或 `unknown`。状态为 `unknown` 时，下一行说明 core 无法判断的原因。脚本可加 `--json`。
- `apollo session stop NAME` 与 `apollo --session NAME server stop` 相同。
- `apollo session delete NAME` 删除已停止的会话及其中的全部内容：工作区、等待恢复的终端、文档和机器。Apollo 应用显示的是同一批工作区，所以在那里也会消失。正在运行的会话不会被删除。没有会话使用该名称时会报错。

## 在脚本中调用 API

API 的每个方法都能从命令行调用，包括没有专用命令的方法：

```sh
apollo api call pane.edges '{"pane_id":"w1:p1"}'
apollo api subscribe '{"subscriptions":[{"type":"workspace.created"}]}'
```

`apollo api call <method> [json]` 用一行 JSON 输出结果。错误输出到标准错误，退出码为 1。用法错误或参数不是 JSON 时，退出码为 2。`apollo api schema --json` 输出所有方法及其参数。

`apollo api subscribe [json]` 为每个事件输出一行。第一行表示订阅已开始。不带参数时，会收到所有不需要指定窗格的事件。它会一直运行，直到输出关闭或会话停止。

无论哪个窗口或命令做了更改，每个订阅者都会收到一次事件。如果订阅者与 core 的连接中断，它会把当前布局与自己所知的布局比较，然后输出变化。在此期间打开又关闭的窗格不会报告。`workspace.focused`、`tab.focused` 和 `pane.focused` 由每个窗口各自发出。`pane.scroll_changed` 需要有打开的窗口正在显示该窗格。

不需要打开窗口。涉及界面显示的方法（例如 `pane.focus`）会交给打开的窗口处理。没有窗口时，`pane.scroll` 和 `pane.edit_scrollback` 返回 `no_window`。`pane.list` 不读取历史，因此会省略该窗格的 `scroll`；`pane.get` 总是包含它。对任何其他方法，`api call` 返回 `unknown_method`。

## 插件

插件是包含 `apollo-plugin.toml` 的文件夹。`apollo plugin install OWNER/REPO` 从 GitHub 获取插件，`apollo plugin link FOLDER` 使用你自己的文件夹。所有会话共享已安装的插件。`plugin link`、`list`、`install`、`update` 和 `uninstall` 在 core 未运行时也能使用，并且不会启动 core。Apollo 把列表保存在设置文件夹的 `plugins/registry.json` 中；core 中有一份副本。

- **操作**立即在后台运行。窗口关闭后，操作会继续运行。
- **事件钩子**对每个事件运行一次，没有打开窗口时也会运行：`apollo workspace create` 会运行 `workspace.created` 钩子。
- **启动钩子**在会话开始时运行一次。core 启动且没有终端带有之前就在运行的程序时，会话才算开始：电脑启动之后，或 `server stop` 之后。如果 core 重启或崩溃而程序继续运行，启动钩子不会再次运行。其他机器上的规则相同。

钩子由一个脚本运行，它位于 core 的一个名为 `apollo-hooks` 的终端中。没有窗口会显示这个终端。只要有插件使用钩子，它就一直在；它意外结束时，core 会再次启动它。Apollo 应用的 mod 也使用同一个脚本。apollo-core 的[钩子](https://github.com/apollo-dev-tools/apollo-core/wiki/Hooks-zh-CN)页面列出了事件和钩子的变量，并说明窗口或脚本中途结束时会怎样：等待中的钩子稍后运行，已经开始的钩子不会再次运行。只有 core 本身结束时，等待中的钩子才可能丢失。

`apollo plugin log list` 显示最近的运行及其输出和退出码。每个会话有自己的运行记录，保存在 Apollo 状态文件夹旁边的 `apollo.hooks` 文件夹中。每个插件最近的 200 次运行会保留 30 天，输出和错误各保留 64 KiB。更早的运行会不时被删除。每个会话最多同时运行 32 个插件命令。命令结束时，运行也随之结束。命令留在后台的程序会继续运行，但它之后输出的内容不会进入日志。

插件命令在插件的文件夹中运行，并获得以下变量：

| 变量 | 内容 |
| --- | --- |
| `APOLLO_BIN_PATH` | `apollo` 的路径。用它调用 Apollo：`"$APOLLO_BIN_PATH" workspace list` |
| `APOLLO_ENV` | `1` |
| `APOLLO_PLUGIN_ID`, `APOLLO_PLUGIN_ROOT` | 插件及其文件夹 |
| `APOLLO_PLUGIN_CONFIG_DIR`, `APOLLO_PLUGIN_STATE_DIR` | 用于其设置和数据的文件夹 |
| `APOLLO_PLUGIN_CONTEXT_JSON` | 启动位置：工作区、标签页、窗格、文件夹、选中的文本 |
| `APOLLO_WORKSPACE_ID`, `APOLLO_TAB_ID`, `APOLLO_PANE_ID` | 相关的位置（如果有） |
| `APOLLO_PLUGIN_ACTION_ID` | 用于操作 |
| `APOLLO_PLUGIN_ENTRYPOINT_ID` | 用于插件的窗格 |
| `APOLLO_PLUGIN_EVENT`, `APOLLO_PLUGIN_EVENT_JSON` | 用于钩子：事件名称，以及 `apollo api subscribe` 输出的事件内容 |
| `APOLLO_PLUGIN_CLICKED_URL`, `APOLLO_PLUGIN_LINK_HANDLER_ID` | 用于链接 |
| `APC_SESSION`, `APC_TERMINAL_ID` | core 的会话，以及窗格的终端 |

`APOLLO_SOCKET_PATH` 已移除。自行写入该套接字的脚本请改用 `apollo api call`。

### 其他机器上的插件

插件在安装它的机器上工作。在命令前加上 `--machine <name>`：`apollo --machine office plugin install OWNER/REPO`、`plugin link /full/path`、`plugin list`、`plugin log list`。文件、列表和运行记录都在那台机器上，插件的命令和窗格也在那里运行。从 GitHub 安装时，那里需要有 Git。

连接结束后，操作和钩子会继续运行。那里的钩子由同一个脚本运行，因此没有电脑连接时也会运行。它只需要 `apollo-core`。那里的 core 也能看到自身不报告状态的智能体在做什么，因此它的钩子也会运行。它需要的内容都在那里状态文件夹的 `apollo.hooks` 文件夹中。较新的 Apollo 会把较新的脚本放到那里，较旧的 Apollo 不会改动它。

那台机器上没有 `apollo`，因此那里的插件使用 `apc`。其他程序也可能叫这个名字，因此使用 `apollo-core` 更可靠：它是同一个程序。`APC_TERMINAL_ID` 是该窗格的终端。`APOLLO_BIN_PATH` 指向一个只会说明这一点并以代码 127 结束的程序。

| 这里 | 那里 |
| --- | --- |
| `pane list`, `agent list` | `apc ls` |
| `pane read <pane>` | `apc read "$APC_TERMINAL_ID"` |
| `pane run <pane> <text>` | `apc send "$APC_TERMINAL_ID" <text>` |
| `pane send-keys <pane> <keys>` | `apc keys "$APC_TERMINAL_ID" <keys>` |
| `pane process-info` | `apc ps "$APC_TERMINAL_ID"` |
| `pane report-agent <pane> --state working` | `apc report working --terminal "$APC_TERMINAL_ID"` |
| `pane report-metadata` | `apc label "$APC_TERMINAL_ID" key=value` |
| `agent wait <agent>` | `apc wait "$APC_TERMINAL_ID"` |

工作区、标签页、拆分、焦点和通知没有对应的命令。

## 工作区树

右键单击侧栏中的智能体或终端名称，可打开对应的窗格菜单，不会切换焦点。选择 `Rename pane` 可更改终端名称。若要更改已连接智能体的 Apollo 名称，请选择 `Rename agent`。两个名称互不影响。只有同一标签页中的其他窗格才会显示 `Swap with focused pane`。按 `Esc` 取消。若条目在另一台机器上，请先切换到该机器。

桌面侧栏先列出 **Agents**，再列出 **Terminals**。每个工作区分组以标题行开始：先是文件夹图标，然后是加粗的工作区名称，保留原始大小写。打开的文件夹表示分组已展开；关闭的文件夹表示分组已折叠。点击文件夹可折叠或展开分组。没有可折叠内容的工作区显示打开的文件夹，且没有折叠目标。标题是一行较浅的背景，工作区名称放在其中的色块标签上，标签使用工作区颜色。当前焦点所在的工作区标签为亮色，其他工作区为暗色，不含焦点的折叠分组为灰色。同一工作区同时出现在 Agents 和 Terminals 下时，只有焦点条目上方的标签为亮色。标签的两端像标签页一样倾斜。关闭 `tab_caps` 或侧栏较窄时，两端是直的。

智能体和终端显示在标题下方的卡片上。每个条目左侧有一条细边，使用所属工作区的颜色。焦点条目的边较宽，背景带有主题强调色的浅色调。智能体分两行显示，与 Apollo 应用相同：先是名称，然后是状态和持续时间，例如 `Working · 12m`。状态有 `Needs you`、`Working`、`Done` 和 `Idle`。空闲的智能体比其他的更暗。智能体叫什么名称，请见[名称](#名称)。如果用户起的名称遮住了会话标题，可在[详情](#查看条目详情)中查看标题。

智能体按优先级排序时，显示为一个没有工作区标题的列表。这时工作区写在智能体名称前面，例如 `Shop · Fix the login`。如果名称是用户起的，工作区写在第二行：`Working · Shop · 12m`。后台智能体也分两行显示，工作区在第二行。

普通终端使用两行：名称和状态，然后是命令和运行时长。智能体不会在普通终端列表中重复出现。智能体图标使用产品自己的颜色，例如 Claude Code 是橙色。黑色或白色标志的产品，以及颜色未知的产品，使用文字颜色。只有在颜色难以辨认时，Apollo 才会调整它。相邻条目之间不留空行。Agents 区域与 Terminals 标题之间留一条空行。工作区颜色共有四种，更多工作区会循环使用。工作区颜色和工作区折叠状态按机器保存，重启后保持不变。

两种视图中的工作区颜色一致。`>` 和选中高亮表示键盘预览，不改变输入目标。悬停只改变行背景；焦点条目保留自己的色调。菜单或对话框接收按键时，色调会消失。每个区域的标题用色块标签显示机器名称，并统计它的条目数，例如 `Agents`、`Local`、`2`。`Local` 就是这台电脑。有多台机器时，两个区域会为每台机器重新开始。列表上方的标题会跟随滚动位置变化。点击标签中的图标可折叠该机器；折叠后只保留一个标题，显示 `▸`、智能体数量和最紧急的状态。点击名称可切换到该机器。右键单击其他机器的名称可[重命名](Remote-zh-CN#管理机器)；`Local` 的名称不变。没有条目的机器共用最后一行，并显示各自的状态，例如 `lab ◐`。空间足够时显示 `reconnecting` 等文字；`+2` 表示还有两台机器，`workspaces` 视图会列出所有机器。在工作区列表中，带工作树的仓库父工作区也在名称前显示同样的文件夹；点击它可折叠其工作树分组。

### 按机器或工作区分组

侧栏可按机器或按工作区列出正在运行的内容。点击带有 `▾` 的第一个标题，在 `Group by` 下选择 `Machine` 或 `Workspace`。`prefix+m` 可直接切换，命令面板中也有 `Group by machine` 和 `Group by workspace`。只有列表会变化：当前显示的内容、标签页和所有程序都保持不变。每个窗口会保存自己的选择。两种列表各自保留滚动位置和折叠状态。

**按机器**是默认方式。每台机器有自己的 **Agents** 和 **Terminals**。当前所在机器的色块标签为亮色。

**按工作区**时，每个工作区先列出智能体，再列出终端。在另一台机器上运行的条目，会在第二行右侧显示那台机器的名称。最后一行列出其他机器。

另一台机器无法连接时，它的名称带有 `◐`。三秒后，它的条目变暗，并显示最后的状态：`Was working · 5m`、`Needed you` 或 `Was running`。时间表示已断开多久。这些条目留在原处，只有用户断开那台机器时才会消失。

同一菜单中还有智能体的顺序：`In order` 或 `Priority`。按优先级排序时，所有工作区的智能体组成一个列表，最紧急的排在最前。

### 查看条目详情

终端命令来自现有进程观察，只显示安全的可执行文件名，不显示参数，也不读取 shell 历史。`Running:` 表示当前观察到的命令；`Last:` 表示最近观察到已完成的命令，时长保持不变。`Command unavailable` 表示没有可靠观察。探测失败不代表命令完成。短命令和 shell 内置命令可能在两次探测之间结束，因此这不是完整命令历史。按 `prefix+i`、在命令面板选择 `Inspect sidebar entry`，或在管理树行上按 `i`，可查看完整安全值，不改变输入焦点。对于智能体，其中包括原生会话名称；没有该名称时，以 `· reported: <名称>` 显示报告的标题。`Session name unavailable` 表示没有人报告过名称，`Unnamed session` 表示智能体说明自己没有名称。

### 只看一个工作区

要在某个窗口中只看一个工作区，右键单击工作区标签并选 `Focus workspace`，或在命令面板中选择 `Focus workspace` 锁定当前工作区。两个区域都会被筛选，标签栏显示该窗口活动工作区的标签。点击标题中的 `All workspaces` 或在命令面板中选择它可取消筛选。工作区关闭后，窗口会提示并恢复显示全部工作区。此选择仅在该窗口生效，不写入会话设置。上一个/下一个智能体或终端快捷键（`prefix+Up` / `prefix+Down`）仅在该工作区的智能体和终端中循环（跳过折叠的工作区）；按索引选择智能体的快捷键以及仅切智能体的命令面板操作只计算这些智能体。

等待焦点确认时，Apollo 不会向原窗格发送输入或粘贴内容。按 `Esc` 取消，也可以用分离快捷键（默认 `prefix+d`）。如果无法确认焦点，窗口会显示提示，不会一直锁住。要跳转到此工作区以外的通知，或打开会切换焦点的工作树，请先选 `All workspaces`。

要在同一个会话上打开两个窗口，在两个终端中分别运行以下命令，使用已有工作区的 ID 或准确且唯一的名称：

```sh
apollo --workspace 'Build team'
apollo --workspace w2
```

Apollo 先在这台电脑上查找该名称。如果没有找到，就询问其他机器，并最多等待 8 秒，直到全部响应。如果那里有两个不同的工作区使用该名称，Apollo 会说明，并且不打开任何一个。ID 始终指这台电脑上的工作区。分布在多台机器上的工作区会显示全部部分，你可以切换到其中任何一个部分。

按 `prefix+w` 或点击 `workspaces`，可打开同一侧栏的管理视图。每台机器有一行，名称使用同样的色块标签，状态显示在右侧。折叠的机器用 `▸` 代替图标。即使只有这台电脑，它也有自己的一行。机器下按工作区分组；智能体和普通终端使用与日常视图相同的两行条目。工作区标签、卡片、细边和焦点条目的色调与日常视图一致。选中的行显示 `>` 和选中高亮。优先级排序只影响同组条目，不改变工作区顺序。在日常视图中，自定义视图保持自己的顺序：每一段属于同一工作区的智能体都有一个标题。折叠工作区标题不会改变输入目标。空间足够时，标题显示报告的分支和领先、落后提交数。折叠的分组会汇总智能体数量和紧急状态。离线机器仍可见，但不显示过期子项；工作区缺失的智能体会显示警告，且不能切换焦点。

高度允许时，两种视图都保留全部身份信息行。名称按终端单元格截断；状态和时长保持完整。省略号表示文本被截断；详情视图显示完整安全值。core 知道智能体处于当前状态有多久，因此在新窗口中时长也是正确的。时长先是 `<1m`，然后是分钟、小时或天：`12m`、`3h`、`2d`。如果 core 没有给出时长，窗口从首次看到该状态时开始计时，并显示 `≥3m`。

## 名称

智能体、它的标签页和它的工作区叫什么，由 apollo-core 决定。Apollo 应用、`apc ls` 和智能体之间的消息使用相同的名称。

| 在工作区 "Shop" 中 | 智能体的名称 |
| --- | --- |
| `~/code/api` 中的新智能体，在窗格 2 中 | `Shop · api #2` |
| 它的会话标题是 "Fix the login" | `Shop · Fix the login` |
| 用户把它叫作 "Backend" | `Backend` |

- **智能体：** 用户给它、它的窗格，或它的标签页（该标签页中没有其他智能体时）起的名称。否则是工作区加会话标题。再否则是工作区加它的目录和窗格编号。
- **标签页：** 用户起的名称，否则是其中第一个智能体的名称，不含工作区。没有智能体时，是第一个终端的名称，例如 `api #2`。
- **工作区：** 用户起的名称，否则是其中第一个终端的目录。工作树使用它的目录名；标题显示它的分支。
- **没有窗格的智能体：** 使用它的 `--name`，否则是会话标题，再否则是它的程序名。

在标题下方或标签页中，Apollo 省略工作区：`api #2`。在命令面板、`apollo agent list` 和询问中，它显示完整名称。core 给出名称之前，Apollo 显示程序的名称。命令接受用户起的名称或 ID，不接受 core 得出的名称，因为它会变化，而且两个智能体可能同名。

## 智能体名称

按 `prefix+a` 或在命令面板中选择 `Rename agent`，可为当前聚焦的智能体命名。若要在不切换焦点的情况下为另一个智能体命名，请按 `prefix+w` 打开树，选中该智能体后按 `r`。输入名称（例如 `Agent Hello`），或清空后保存以重新使用 [core 得出的名称](#名称)。名称被拒绝时，输入内容会保留。在其他机器和 Windows 上同样可用。智能体所在的机器必须显示在屏幕上。

名称区分大小写，原样保留空格、标点和 Unicode 字符。名称必须是非空白的单行文本，最多 1024 个 UTF-8 字节。不能使用控制字符、换行符或 `w1:p2` 这样的窗格 ID。正在运行且已显式命名的智能体不能重名。在 shell 中，请用引号包住带空格的名称：

```sh
apollo agent rename w1:p2 'Agent Hello'
apollo agent get 'Agent Hello'
```

如果目标名称或新名称形似选项，请在**目标之前**加 `--`。例如，`apollo agent rename -- w1:p2 --clear` 将智能体命名为 `--clear`；`apollo agent rename -- --clear New` 再将同一智能体改名为 `New`。若要清除名称，请使用不带分隔符的 `apollo agent rename w1:p2 --clear`。形如窗格或终端 ID 的目标，例如 `w1:p2` 或 `t7`，始终指该窗格或终端，不会指同名的智能体。如果名称与终端 ID 或智能体类型重合，在终端命令中请使用窗格 ID 选择目标智能体。

用 `apollo agent list --workspace <id>` 只列出一个工作区，或在 Apollo 窗格内运行 `apollo agent list --current`，使用该窗格当前所属的工作区。`--current` 会拒绝缺失的调用方上下文、远程目标和显式会话覆盖。窗格移动后，它会使用实时位置，而不是继承的旧工作区 ID。有效但空的工作区返回空列表。不带这两个选项时仍列出全部智能体。JSON 和表格使用相同筛选规则。后台智能体按记录的原工作区匹配。

运行 `apollo agent rename <pane-id> reviewer` 可命名智能体，运行 `apollo agent rename <pane-id> --clear` 可清除名称。所有窗口都会看到更改，桌面应用和 `apc ls` 也一样：名称记录在 core 的终端上。如果其他客户端给出的名称在这里已被占用，智能体会得到带编号的名称，例如 `reviewer 2`。Apollo 别名和原生会话名称相互独立，不会覆盖对方。

`apollo agent resolve 'reviewer'` 返回 core、终端、实例和原生会话身份。缺少实时证据时会失败，不会仅信任恢复的引用。别名重命名保留此身份；进程或原生会话被替换后，旧身份失效。解析身份不代表消息已送达。

可信集成可用 `apollo agent session-name reviewer 'Native title' --seq 1` 报告已知原生标题，或用 `--unavailable --seq 2` 标记不可用。同一身份的序号必须递增。空文本表示原生会话未命名。这只报告元数据，不会重命名 Claude Code 或 Copilot、读取私有对话文件，也不代表消息已送达。可在[详情](#查看条目详情)中查看它。侧栏中的名称来自 core，不随它变化。

为运行中的智能体设置名称后，切换工作区，或该智能体在同一终端中创建、清空、恢复或压缩原生对话，都不会改变名称。已接受的会话更新也会更新保存名称的会话引用。仍可显式重命名或清除名称。智能体结束，或其终端中运行了另一类型的智能体时，名称会隐藏。同类型的智能体再次在该终端运行时，名称会恢复；如果知道对话，还必须是同一对话。在此期间，其他智能体可以占用该名称。这时两者都可能显示它，而命令只找到占用它的那个。

core 或电脑重启后也是如此。空 shell 不是智能体；恢复的是名称，而不是进程或对话。

## 标签页

`[apollo.ui]` 里的 `tab_label` 是每个标签页标签的模板。它的占位符：

- `{number}`：标签页的编号，前面的标签页关闭后保持不变；
- `{icon}`：`tab_icons` 中焦点窗格智能体对应的图标，否则取 `default` 或留空；
- `{name}`：标签页在工作区里的位置，然后是它的[名称](#名称)，例如 `2 docs #2`。`prefix+1` 到 `prefix+9` 转到该位置。模板中有 `{number}` 时，只显示名称；
- `{zoom}`：标签页被放大时为 `tab_zoom_text`，否则为空。模板里没有 `{zoom}` 时，它会被追加到末尾；
- `{status}`：标签页的智能体被阻塞时为 `!`，工作中为 `*`，其他情况为一个空格。

默认模板为 `" {icon} {name}{zoom} "`，带 Powerline 端帽，不显示 `+` 新建标签页按钮。core 给出标签页名称之前，Apollo 显示其中智能体的名称，否则显示 `Tab`。所有标签页相关的键见[配置](Configuration-zh-CN)。

## 移动标签页和窗格

移动时，其中的程序会继续运行。[多台机器](Several-Machines-zh-CN#一个标签页中有多台机器的窗格)的标签页和窗格也用同样的方法移动。

**移动一步。** `prefix+alt+h`、`j`、`k`、`l` 把当前窗格向左、下、上、右移动一步。它会越过旁边的窗格、进入旁边的列或行，或离开自己所在的列或行。因此左右并排的两个窗格可以变成上下排列。到达边缘时，Apollo 会说明，例如 `Already at the left`。已放大的标签页会先取消放大。

**把标签页放进另一个标签页。** 整个标签页连同所有分割一起移过去，它的名称随之消失。如果标签页只有一个窗格，你给标签页起的名称会转给该窗格。工作区的最后一个标签页移走后，工作区也会关闭；黄色区域会事先说明。

- 使用键盘：按 `prefix+shift+t`，选择标签页并按 `Enter`。Apollo 会显示那个标签页，并用黄色区域标出放置位置。方向键选择哪一侧，`Tab` 选择另一个窗格或整个标签页。按 `Enter` 放下，按 `Esc` 回到原处。
- 使用鼠标：把标签页拖到某个窗格上。黄色区域标出离指针最近的一侧。在另一个标签页上停留半秒，可把它切换到前面。按 `Esc` 或没有放在窗格上时，一切保持不变。沿标签栏拖动则是排序。

**把窗格放到另一个窗格旁边。** 把它在侧栏中的行拖到另一个窗格的某一侧。也可以在它的菜单或命令面板中选择 `Move pane...`，再选择标签页和哪一侧。`Move pane to new tab` 会为它新建单独的标签页。

在脚本中：

```sh
apollo tab join <tab-id> --into <tab-id> [--target-pane <pane-id>] [--side left|right|up|down]
apollo pane move <pane-id> --direction left|right|up|down [--beside <pane-id>]
```

不带 `--beside` 时窗格移动一步。无法移动时，回答中有 `"changed": false`。

## 启动智能体

可以在 shell 中输入智能体的名称，也可以从列表中选择。打开列表的方式有三种：标签页菜单中的 `Start an agent...`、命令面板中的同名命令，或 `prefix+shift+c`。列表先显示这台机器的 shell 能找到的智能体，再以灰色显示其余的，灰色的不能选择。输入文字可搜索，用 `Up` / `Down` 选择。`Enter` 在新标签页中启动，`Ctrl+w` 在新工作区中启动，并使用当前工作区的目录。`Esc` 关闭列表。有其他机器时，用 `Left` 和 `Right` 选择[在哪里启动](Several-Machines-zh-CN#在某台机器上启动)。

![可启动的智能体列表：先是三个已安装的，再以灰色显示其余的](https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/assets/screenshots/start-agent.png)

每次打开列表时，Apollo 都会询问设置中的 shell，因此它知道你的 shell 所知道的程序。在另一台机器上，它询问那里的 shell。在 Windows 上，无论使用哪种 shell，它都在新窗格启动时的 `PATH` 中查找，不包括 PowerShell 配置文件添加的内容。新 shell 一等待命令，Apollo 就启动智能体。如果那里有别的程序运行了 15 秒，它不会输入任何内容，并会告诉你。

## 中断智能体

右键点击正在工作的智能体并选择 `Interrupt`，或按 `prefix+shift+i` 中断当前智能体。智能体会停下手中的工作并等待你，如同你按了它自己的中断键。Apollo 不会先询问。只有智能体在工作时才有这一项。

在脚本中运行 `apollo agent interrupt <target>`。所有智能体都收到 `Esc`。回答中的 `outcome` 说明结果：`stopped`、`exited`、`still_working`；如果之前没有看到智能体在工作，则为 `unknown`。

## 后台智能体

关闭标签页通常会停止其中的所有终端。若要在关闭标签页的同时让正在运行的智能体留在后台继续工作，请加上 `--keep-agents`：

```sh
apollo tab close <tab-id> --keep-agents
```

该标签页中的普通 shell 窗格会照常关闭，智能体终端则在 core 中继续运行。关闭之前，Apollo 会再次查找智能体。来不及检查的终端也会转入后台。如果此标签页中的某个程序显示在另一台机器的标签页中，它会继续运行；显示在这里的其他机器的程序也会继续运行。关闭工作区会结束属于它的所有程序，包括显示在别处的程序。回答中的 `notes` 会说明是哪些程序。

API 请求可以限制结束哪些程序：在 `params` 中加入 `"named": ["t5", "t7"]` 后，如果还会结束其他终端，则不会关闭任何内容。`pane.close`、`tab.close`、`tab.detach_close`、`workspace.close` 和 `worktree.remove` 支持此参数。

也可以直接分离单个智能体：

```sh
apollo agent detach <target>
```

后台智能体响铃和发送通知的方式，与不在前面的标签页中的智能体相同。

`apollo agent list` 会在 `BACKGROUND AGENTS` 表格中列出后台智能体（JSON 输出中位于 `detached_agents` 字段）。之后可按终端 ID、智能体名称或原窗格 ID 将其重新放回标签页，或将其停止：

```sh
apollo agent reattach <target> [--workspace <id>] [--tab <id> --split right|down] [--label <label>] [--no-focus]
apollo agent stop <target>
```

在界面中，右键点击包含智能体的标签页并选择 `Close tab (keep agents)`，或在命令面板中运行 `Close tab (keep agents)`。[命令面板](Keybindings-zh-CN#命令面板)里还有 `Send agent to background`、`Bring back agent` 和 `Stop background agent`。后台智能体会显示在侧栏底部的 `BACKGROUND` 区域；点击或按 `Enter` 可将其重新附着到标签页，右键可选择 `Reattach`、`Rename agent`、`Interrupt` 或 `Stop`。

![终端列表下方的 BACKGROUND 区域中，有一个名为 benchmark 的后台智能体](https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/assets/screenshots/background-agents.png)

保存会话时会一并保留后台智能体，即使所有标签页都已关闭也是如此。分离期间，钩子和状态报告会继续送达后台智能体，直到重新附着或停止为止。

### 由智能体启动的智能体

智能体可以用 `apc run` 启动另一个智能体。后者没有窗格。侧栏把它直接显示在启动它的智能体下方，向右缩进一级，图标前有 `↳`。`workspaces` 视图、命令面板和其他智能体列表也是如此。无论哪种排序，它都在那里，并随上方的智能体一起移动。它需要你时，两者在优先级排序中一起上移。它从不显示 `Done`。它向你提问时，Apollo 会像对其他智能体一样通知你一次：`<name> needs you`，并附上启动它的工作区和标签页。

![智能体 tests 和 docs 位于启动它们的 builder 下方；notes 已保留为标签页](https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/assets/screenshots/agent-children.png)

点击它、在它上面按 `Enter`，或用切换智能体的按键转到它，即可在标签页上方的卡片中查看它。卡片顶部的横条显示它的名称、状态和持续时间。后面的窗格会变暗，大小不变。

- 所有按键、粘贴的文本以及卡片中的鼠标操作都交给程序，因此你直接在它自己的输入框中输入。`Esc` 和 `Tab` 也交给它。
- `prefix+x`、点击 `✕` 或点击变暗的部分可关闭卡片。智能体继续运行，你输入的内容留在它的输入框中。
- 智能体结束时，卡片会说明这一点，并保留到你关闭它为止。此时 `Esc` 也能关闭它。
- 复制模式和大小调整模式只用于窗格。请先关闭卡片，或将智能体保留为标签页。

![标签页上方的卡片中是智能体 tests 的屏幕，横条显示其状态，下方是它自己的输入框](https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/assets/screenshots/agent-card.png)

![智能体提出问题，横条显示 Needs you，按键交给程序](https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/assets/screenshots/agent-question.png)

右键点击该条目或卡片的横条可进行更多操作：

- `Keep as a tab` 让智能体在启动它的智能体所在的工作区中拥有自己的标签页。此后它与其他智能体无异，启动它的智能体结束后它仍继续运行。卡片打开时的按键是 `prefix+t`。右键点击它并选择 `Send back to ...` 可撤销。
- `Interrupt` 停止它当前的工作。
- `End` 在询问后结束该智能体。卡片打开时的按键是 `prefix+shift+e`。
- `Rename agent` 更改它的名称。

`apollo agent list` 在 `STARTED BY AGENTS` 表格中列出这些智能体，包括终端 ID 和启动者（JSON 输出中位于 `children` 字段）。`apollo agent focus`、`rename`、`reattach` 和 `stop` 接受其 ID 或列表中的名称。

关闭启动它们的智能体时，其下方的智能体也会结束，除非你已保留它们。如果其中有的正在工作或等待你，Apollo 会先询问；关闭它们所在的窗格、标签页或工作区前也一样。命令不会询问，设置 `confirm_close = false` 时 Apollo 也不会询问。启动者已不在而自身仍在运行的智能体位于 `BACKGROUND` 区域，你留在后台的智能体所启动的智能体也在那里。

### 没有窗口时的智能体

没有窗口打开时，智能体继续运行，相关命令也能使用。apollo-core 的[智能体](https://github.com/apollo-dev-tools/apollo-core/wiki/Agents-zh-CN)页面列出了 Apollo 认识的智能体。`apollo agent list`、`get`、`read`、`prompt`、`wait`、`start`、`rename`、`detach`、`reattach` 和 `stop` 不需要窗口，钩子的报告也不需要。没有窗口时，`apollo agent focus` 会改变下一个窗口打开的位置，该智能体也算作已看过。

core 0.1.4 或更新版本会找出正在运行的智能体，并读取不报告状态的智能体的屏幕。为此不需要运行任何 Apollo 程序。这台电脑上较旧的 core 必须先更新：Apollo 会说明这一点并给出命令。core 配置中的 `agents = false` 会关闭此功能；该文件旁边的 `agents/<agent>.toml` 可更改某个智能体的屏幕规则。见[智能体](https://github.com/apollo-dev-tools/apollo-core/wiki/Agents-zh-CN)。

`apollo agent explain <agent>` 说明智能体的状态以及由谁报告：智能体自己、它的钩子，或读取其屏幕的 core。

在 1.0.2 及之前，由一个没有窗口的程序完成这项工作：终端 `tui-helper` 中的 `apollo helper`。打开窗口，或运行涉及窗格或智能体的命令时，Apollo 会结束仍在运行的这种程序。

有些工作要等窗口打开。打开多个窗口时，由其中一个替所有窗口完成：

- 没有窗口时程序结束的窗格，会在下一个窗口打开时关闭。它的窗格关闭钩子也在那时运行。
- 没有窗口时启动者已结束的智能体，会在下一个窗口打开时出现在 `BACKGROUND` 中。如果 core 或电脑在此之前重启，它不会恢复。
- 没有窗口时启动的智能体，在 core 或电脑重启后恢复为 shell。只要它运行期间打开过窗口，它就会带着对话恢复。

智能体完成了工作，但还没有人在任何窗口中看过时，状态是 `done`。只要有一个拥有焦点的窗口显示了它的标签页，状态就变为 `idle`。没有窗口打开时，下一个窗口打开后会显示的标签页视为已看过。所有窗口、命令和桌面应用的结论都一致。报告错误的智能体状态是 `blocked`，因为它需要你处理，但仍可以向它发送提示。

打开多个窗口时，由拥有焦点的窗口响铃、播放声音、发送通知和写入剪贴板。没有窗口拥有焦点时，由最近使用的窗口负责。没有窗口时，这些都不会发生，`apollo notification show` 会返回 `no_foreground_client`；通知关闭时（默认）返回 `disabled`。 在 Windows 上，如果 Apollo 或 apollo-core 的文件夹中有 `conpty\x64\OpenConsole.exe`，点击系统通知会转到对应的窗格；apollo-core 的安装脚本会带上这个文件。没有它时，通知仍会出现，但点击没有作用，日志中会有说明。

与 core 或某台机器的连接断开并恢复后，窗口会等待 2 秒，再告诉你智能体在此期间的变化。只提醒一次，而且只在智能体仍处于该状态、你也没有正在查看它时才提醒。

新窗格中的程序在两秒内因错误结束时，该窗格会立即消失。此时会有一条通知显示退出码和最后几行输出。如果前台显示的是另一台机器，通知会写明是哪一台机器。

`apollo agent start` 会把命令输入到 shell 正在等待命令的窗格中。仍在启动的 shell 有 10 秒时间；如果 `--timeout` 更短，则以它为准。当 `sh`、`bash`、`zsh`、`ksh`、`tcsh`、`fish` 或 `nu` 正在运行脚本时，它会拒绝启动。在 macOS 和 Linux 上，当 `bash`、`zsh` 或 `tcsh` 自己正在向你提问时，它也会拒绝。在其他 shell 中，Apollo 无法区分这样的提问和提示符。如果 shell 标记了提示符（OSC 133），而那里已经输入了内容，它会拒绝启动。如果它失败、用时过长，或停在需要你回答的问题上，名称会重新可用。

`apollo agent read <agent> --lines 200` 也会读取全屏智能体（例如 Claude Code）在屏幕上方的内容。为此 core 会滚动该智能体，然后恢复它的视图；两个读取者轮流进行。智能体必须空闲，否则命令以 `agent_not_idle` 失败。当有人用 `apollo agent attach` 连接到它时，不会滚动它：脚本只得到屏幕上的行，也没有错误。如果 core 无法滚动到您要求的位置，您会得到已找到的内容，API 会返回 `truncated: true`。

## 链接

`link_detect` 让窗格里的普通文本变成可点击的链接：

- `off`：不检测链接；
- `urls`：网址；
- `urls_and_paths`（默认）：网址，以及窗格所在机器上存在的文件路径。

在其他机器上，按住 `Ctrl` 并移到路径上，就能看出它是否存在：存在时会显示下划线。`Ctrl` 单击会在那台机器上打开新标签页，位于该目录或该文件所在的目录。带空格的路径无法识别。

标签或标题像 `ssh`、`mosh`、`et` 或 `sshpass` 的本地窗格只链接网址。链接检测不使用侧栏中尽力获取的命令摘要，所以本地窗格里没有标题的 ssh 会话，仍可能把打印出的路径链接到本机的同名文件。

`host_hyperlinks` 决定链接何时交给你的终端：`without_mouse_capture` 只在鼠标捕获关闭时发送；`always`（默认）在开着鼠标捕获时也发送。

按住 `Ctrl` 并点击链接即可打开它。普通点击不会在 Apollo 中打开链接；读取鼠标的程序会收到这次点击。终端可以用自己的手势打开它收到的链接，例如 macOS 上的 `Cmd` 点击。

从 Apollo 0.1.1 起，无需鼠标即可在[复制模式](Keybindings-zh-CN#复制模式)中打开网页链接。与 Ctrl 点击相同，已安装的插件可以处理链接；否则 Apollo 只将 HTTP 或 HTTPS 链接交给本机浏览器，不会用这种方式打开文件路径。

支持 OSC 7501 的智能体可直接报告状态。收到 `state=clear` 报告或返回空闲 shell 后，该状态结束。重复的相同报告不会唤醒检测。在 macOS 和 Linux 上，已识别的智能体在窗格后台继续运行或暂停时，会保留身份和匹配的名称，直到进程退出或被替换。匹配的钩子仍可提供状态；前台屏幕不能代表后台任务。Copilot CLI 检测会将选择提示与底部控制提示配对，并检查底部 14 行中的后台智能体工作状态。

## 图像

窗格里的程序可以用 Kitty 图形协议显示图像。Apollo 在你的终端里绘制它们，所以你的终端也必须支持 Kitty 图形。客户端启动时会询问你的终端是否支持 Kitty 图形；如果终端作答但不接受，Apollo 就不向它发送图像。与终端设备属性回复一起到达的回答也算数，即使排在它之后。在 `debug` 级别下，[日志](#日志)会记录图像是否开启，以及图像以数据还是文件发送。此功能默认开启。在 `[terminal]` 下设置 `kitty_graphics = false` 可关闭；改动需要重启 Apollo 才生效。

开启时，窗格用 `kitty apollo <version>` 回答 XTVERSION 查询（`CSI > q`）。Claude Code 只在这个名称以 `ghostty` 或 `kitty` 开头时显示图像缩略图；以 `ghostty` 开头时，它还会在普通点击时打开链接。Claude Code 只在全屏渲染器（`/tui fullscreen`）中绘制缩略图。从 2.1.353 起缩略图默认开启，但使用第三方提供方或网关时除外。在这些情况下，或在 2.1.346 到 2.1.352 版中，设置 `CLAUDE_CODE_IMAGE_THUMBNAILS=1` 即可开启。Apollo 把每张缩略图按行发送为带裁剪的放置；1.6.1 之前的 SonicTerm 忽略裁剪，每一行都会把整张图压扁绘制。没有缩略图时，粘贴的图片显示为文字 `[Image #1]`。关闭图像时，新窗格回答 `apollo <version>`。窗格会一直使用它启动时的名称。

窗格还会设置 `TERM_PROGRAM=kitty` 和 `TERM_PROGRAM_VERSION=apollo <version>`，因为有些程序只读取这些变量。关闭图像时，它们是 `apollo` 和 `<version>`，这样程序就不会发送无法绘制的图像。要判断程序是否运行在 Apollo 中，请查看 `APOLLO_PANE_ID`，而不是 `TERM_PROGRAM`。

这些智能体只看环境变量：

- pi：开启图像时，Apollo 会在新窗格中设置 `PI_IMAGE_PROTOCOL=kitty`，除非它已被设置。设为 `none` 可关闭 pi 的图像。
- Copilot CLI：显示图像，因为它支持 `TERM_PROGRAM=kitty`。
- Codex CLI：以图像显示它的宠物，因为它支持 `TERM_PROGRAM=kitty`。

Apollo 不显示窗格中的 iTerm2（OSC 1337）或 Sixel 图像。

## 目录报告

设置 `host_cwd = "osc7"` 后，当聚焦的本地窗格的目录变化或焦点移动时，apollo 会用 OSC 7（`ESC ] 7 ; file://...`）把该目录报告给你的终端，让终端里新开的标签页和分屏从那里开始。这个目录是操作系统报告的窗格前台进程所在的目录。

发送前，Apollo 会先问 core 窗格里在运行哪些程序。只要窗格里运行着远程 shell、处在 SSH 登录中、是远程端点，或者窗格被标记为远程 shell，就不发送。它只在 macOS 和 Linux 上工作。默认值是 `osc7`；设置 `host_cwd = "off"` 可禁用。

## 消息

Apollo 在窗格区域的左上角显示简短消息。每条消息是一个带图标的实心色块，颜色表示类型：绿色表示 `copied to clipboard`，红色表示错误和需要你处理的智能体，蓝色表示已完成的智能体，黄色表示警告和断开的连接，强调色表示更新以及来自插件或 API 的消息。多条消息会依次向下排列，不会遮住标签页或侧栏。

点击智能体消息可切换到它的窗格。点击错误可关闭它。色块的两端像标签页一样倾斜。关闭 `tab_caps` 或空间不足时，两端是直的；关闭 `tab_caps` 时图标使用普通字符。在窄屏上，智能体消息和错误占用最后一行。

要改用其他角落，请在 `[ui.toast.apollo]` 下为智能体消息设置 `position`，在 `[ui.toast.clipboard]` 下为 `copied to clipboard` 设置。只有在 `[ui.toast]` 下设置 `delivery = "apollo"` 时，智能体消息才会显示在 Apollo 内；默认值是 `"off"`。

## 配置提示条

`config.toml` 有错误时，窗口中的提示条会说明。`apollo config check` 会显示所有错误，即使没有 core 在运行。

`[apollo]` 里的错误值只影响 apollo 自己的设置，并给出 `invalid apollo config` 警告：启动时 apollo 使用默认值，实时重载时保留当前设置。其他所有设置都会保留。

## 日志

出问题时，请查看状态目录 `~/.local/state/apollo/`（Windows 上为 `%LOCALAPPDATA%\apollo`）中的 `apollo.log`。`apollo --help` 会打印它的路径。所有窗口、命令和会话都写入这一个文件：

```text
2026-12-29T17:30:12.123Z info  tui[4242]: started, apollo 1.0.1, session default
2026-12-29T17:31:40.007Z error tui[4242]: cannot show a notification: No such file or directory (os error 2)
2026-12-29T17:32:08.310Z info  tui[4242]: machine "office" is out of reach
2026-12-29T18:02:51.660Z info  cmd[5151]: stops session default
2026-12-29T18:02:51.671Z info  tui[4242]: cmd[5151] stopped the session
2026-12-29T18:02:51.734Z info  tui[4242]: ended: the session was stopped
```

每个事件占一行：UTC 时间、级别、写入者及其进程号，以及发生了什么。窗口以 `tui` 写入，命令以 `cmd` 写入。

| 级别 | 用途 |
| --- | --- |
| `error` | 有操作失败，你丢失了内容，或可能需要处理 |
| `info` | 少见的事件：窗口启动，或结束及其原因；Apollo-core 已连接或失去连接；谁停止了会话；机器连上或离线；更新；插件失败。这是默认级别 |
| `debug` | 有助于查找故障的信息 |

用[设置](Configuration-zh-CN#日志)中的 `log` 选择级别，或用 `APOLLO_LOG=debug apollo` 只为一次启动选择。窗格里的程序不会得到这个变量。

反复失败的事情只在开始时写一行。之后的每次尝试都是 `debug`，结束时再写一行。关于终端的行会带上你熟悉的名称：`t7 (agent "Fix login", pane "server", space "storefront")`。

日志从不包含你输入的内容、程序的输出、程序的参数、提示词、消息、剪贴板或令牌，也不引用你的设置、ssh 或服务器的原文，只说明是哪类错误。日志会包含终端和机器的名称，以及路径。

文件超过 1 MB 时会移到 `apollo.log.1`，替换更早的那个。[Apollo-core 有自己的日志](https://github.com/apollo-dev-tools/apollo-core/wiki/Usage#logs)，记录程序何时启动和结束。
