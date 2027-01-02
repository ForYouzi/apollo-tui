# 快捷键

[English](Keybindings)

## 快捷键放在哪里

快捷键放在 `~/.config/apollo/config.toml` 的 `[keys]` 表里。`keys.prefix` 未设置或无效时，前缀键是 `ctrl+q`。内置默认值与可移植的[参考配置](https://github.com/apollo-dev-tools/apollo-tui/blob/master/crates/apollo-app/tests/fixtures/dot_configs_apollo.toml) 一致。用户显式设置的快捷键优先。

下表描述当前源码版本。旧发行版的默认值可能不同；可用 `apollo --version` 查看构建版本。

在 apollo 中，先按前缀键，再按 `F10`，即可打开全局菜单，即使侧边栏已隐藏也可以。用方向键选择，按 `Enter` 打开，按 `Esc` 关闭。如果配置已绑定 `prefix+F10`，则优先使用配置中的操作。单独按 `F10` 不受影响。

按前缀键后，`F7` 打开当前工作区的菜单，`F8` 打开当前标签页的菜单，`F9` 打开当前窗格的菜单。这些菜单与右键菜单相同：用 `Up` 或 `Down` 选择，按 `Enter` 执行，按 `Esc` 取消。如果配置中已绑定这些组合键，则优先执行配置中的操作。

先按前缀键，再按 `Shift+Up` 或 `Shift+Down`，可将当前工作区向前或向后移动一位，焦点不变。父工作区与关联的工作树一起移动；子工作树不能单独移动。在列表边界不会移动。已有的快捷键配置优先。

在桌面布局中展开侧边栏后，先按前缀键，再按 `Shift+Left` 或 `Shift+Right` 可将侧边栏缩窄或加宽一列。也可以用 `Ctrl+Left` 和 `Ctrl+Right`，但 macOS 默认用它们切换空间，按键可能不会到达终端。`prefix+Ctrl+Home` 恢复配置中的宽度。`prefix+F6` 可在 `in order` 和 `priority` 两种排序之间切换；脚本或插件设置了自己的智能体视图时不可切换。`prefix+m` 可让列表[在按机器和按工作区之间切换](Usage-zh-CN#按机器或工作区分组)。关闭鼠标捕获也可使用这些快捷键，已有的快捷键配置优先。

如需在不切换机器的情况下收起或展开某台机器的工作区，请展开桌面侧边栏，打开导航器（默认 `prefix+g`），用 `Up` 或 `Down` 选中机器标题，再按 `Space`。导航器会关闭，焦点仍在原来的窗格上。在搜索框中，`Space` 仍然输入空格。

在导航器中，`Enter` 只会打开 Apollo 已在屏幕上高亮显示的条目。如果刚移动选择就按下 `Enter`，而屏幕上的高亮尚未移动，请等高亮更新后再按一次。如果选中条目所属的机器重新连接，请用方向键或修改搜索词，重新选择窗格或工作区。等结果高亮后，再按 `Enter`。

按 `prefix+Up` 切换到侧栏绘制顺序中的上一个智能体或终端，按 `prefix+Down` 切换到下一个智能体或终端。折叠工作区中的条目会被跳过，切换时会在侧栏中滚动显示目标行。这两个快捷键直接切换焦点；启用 `Focus workspace` 后，只在固定工作区内循环。可用 `keys.previous_agent` 和 `keys.next_agent` 重映射或禁用。如需跳过终端、只在智能体之间切换，可在命令面板中使用 **previous agent** 和 **next agent**，或自行绑定 `keys.previous_agent_only` 和 `keys.next_agent_only`（默认未绑定）。

按 `prefix+Alt+Down` 或 `prefix+Alt+Up` 在索引中预览其他智能体，不切换输入窗格。按 `prefix+w` 选择树中的一行。`Up`、`Down` 只预览，不移动焦点；`Left` 折叠分支，`Right` 展开分支，`h`、`l` 仍按配置切换窗格。`>` 和选中高亮标记当前预览，活动行使用焦点背景高亮。等预览标记显示后，按 `Enter` 切换到该工作区或智能体。在树选择界面中，单按 `r` 可重命名当前机器上选中的工作区，不会切换焦点。在选择界面外，默认的 `prefix+r` 重新加载配置，`prefix+Shift+R` 进入窗格大小调整模式。`W`（重命名）、`D`（关闭）、`Shift+N`（新建工作区）等工作区命令均针对屏幕上选中的工作区，确认时也不会改换目标。选中智能体后按 `r` 可将其重命名，不会切换窗格焦点。要操作另一台机器上的工作区，请先切换机器。窗格命令需要当前焦点。选中行消失时，请按 `Up` 或 `Down` 选择附近的行，待高亮显示后再按 `Enter`。按 `Esc` 或前缀键取消。在小屏幕上或侧栏已收起、隐藏时，只会临时显示选择界面，不会改变侧栏偏好。

## 控制模式

按前缀键进入控制模式。整个标签栏会变成红色，左侧的主机名变为 `Control Mode`（控制模式）。当前标签页使用浅色背景，智能体受阻的标签页以粗体和下划线显示。空余位置会提示如何恢复输入和查看按键。此后每个按键都是命令，直到按 `Esc` 才恢复输入。例如，按 `ctrl+q`，再连按几次 `Shift+Left` 缩窄侧边栏，最后按 `Esc` 继续输入。界面上把正常输入称为 `Normal Mode`（普通模式）。

这些页面和 `config.toml` 中的 `prefix+x` 表示控制模式中的 `x`：先按前缀键，再按 `x`；已在控制模式中时，只按 `x` 即可。命令面板会说明每个按键何时可用：`Control Mode + x`，或者输入时也能使用的 `ctrl+v in Normal Mode`。按键帮助只显示 `x`，并标出可在 Normal Mode 中使用的按键。

- 所有命令执行后都会留在控制模式，包括拆分窗格、新建标签页和关闭。在新窗格中输入前，请先按 `Esc`。
- 不必等新标签页、拆分窗格、工作区或弹出窗口出现。在此期间按下的所有键（包括快捷键）都会等待新窗格，然后按顺序在其中生效。如果窗格没有启动、你去了别处，或超过 10 秒，这些键会被丢弃。
- 没有对应命令的按键不起作用。
- 提示框、菜单和命令面板关闭后，会回到控制模式。
- 复制模式、大小调整模式和工作区树有各自的按键。退出大小调整模式或工作区树后恢复输入，退出复制模式也一样。打开弹窗的命令同样会恢复输入。如果从复制模式进入控制模式，按 `Esc` 会回到复制模式。
- 单击鼠标左键或粘贴会恢复输入。粘贴的内容会送到窗格。
- 执行命令后再按前缀键，仍会留在控制模式。要把前缀键本身发送给窗格，请连按两次，中间不要按其他键。
- 终端能报告长按时，按住按键会重复执行移动、调整大小和逐项切换的命令。新建、关闭、打开和开关类命令不会重复。
- `prefix+x` 和 `prefix+&` 是前缀键之后的第一个按键时，会立即关闭。如果之前已按过其他键，Apollo 会先询问，因为这可能是想输入的文字。在 `[ui]` 中设置 `confirm_close = false` 可关闭所有关闭确认。
- 位于前面的窗格或弹窗自行结束后的一秒内，关闭键不起作用，以免误关下一个。

如果标签栏上没有主机名，空余位置会显示 `Control Mode`。放不下完整文字时，改由底部的红色横条显示。

## 命令面板

按 `prefix+p` 可以按命令名称、分组或快捷键搜索。搜索词不分大小写，顺序不限。用 `Up` / `Down` 或 `Ctrl+p` / `Ctrl+n` 选择，按 `Enter` 或点击已显示的行来执行。`Esc` 先清除搜索词，搜索框为空时再按一次即可关闭面板。操作沿用原有的提示框和确认流程。最近使用的命令按机器分别保存，关闭窗口后仍会保留。

每个操作在这里都有一行，旁边是它的按键。暂时不能执行的行会说明原因。下列操作没有按键：

| 行 | 作用 |
| --- | --- |
| `Send agent to background` | 关闭当前窗格，智能体继续运行 |
| `Bring back agent · <name>` / `Stop background agent · <name>` | 把[后台智能体](Usage-zh-CN#后台智能体)重新放回标签页，或结束它 |
| `Send back to <agent>` | 关闭当前窗格，其中的智能体回到启动它的智能体下面 |
| `Rename agent · <name>` | 为没有窗格的智能体命名 |
| `Close tab (keep agents)` | 关闭标签页，其中的智能体转入后台 |
| `Go to newest alert` | 转到最近一个等你处理或完成后还没看过的智能体 |
| `Move pane to tab · <tab>` / `Move pane to new tab` | 在工作区内移动当前窗格 |
| `Move pane to workspace · <workspace>` / `Move pane to new workspace` | 把当前窗格移到那里的新标签页 |
| `Move tab to tab · <tab>` | 把当前标签页[放进另一个标签页](Usage-zh-CN#移动标签页和窗格)的右侧 |
| `Move pane...` | 选择[另一个窗格旁边的位置](Usage-zh-CN#移动标签页和窗格) |
| `Swap pane with · <pane>` | 与标签页里的另一个窗格交换位置 |
| `Clear pane name` | 去掉你给窗格起的名称 |
| `Send right-clicks to pane` / `Use Apollo right-click menu` | 决定窗格里的右键点击交给谁 |
| `Collapse worktrees` / `Expand worktrees` | 折叠或展开工作区下的工作树 |
| `Focus workspace` / `All workspaces` | 在此窗口只显示一个工作区，或显示全部 |

也可以用其他常见的说法搜索，例如用 `empty terminal` 找到 `clear pane`，用 `history editor` 找到 `edit scrollback`。

选择 `Connect to remote` 即可[添加另一台机器](Remote-zh-CN#添加机器)，或[转到、重新连接、编辑、停用、移除已保存的机器](Remote-zh-CN#管理机器)。输入机器名称或 `you@devbox` 这样的地址也能找到它。选择 `Rename machine` 可只更改另一台机器的名称。`Add machine`、`Disconnect machine`、`Remove machine` 和 `Update apollo-core` 各[只做一件事](Remote-zh-CN#管理机器)。

使用默认标签页快捷键时，Apollo 用 `prefix+Left` 切换到上一个标签页，用 `prefix+Right` 或 `prefix+n` 切换到下一个。重新绑定或禁用标签页快捷键时不会添加相应的方向键快捷键，已有的方向键绑定也不会被覆盖。可在 `[apollo.ui]` 中设置 `command_palette_key` 来更改或禁用命令面板快捷键。

若 `prefix+a` 未被占用，可按此组合键，或在命令面板中选择 `Rename agent`，[重命名当前智能体](Usage-zh-CN#智能体名称)。通过 `rename_agent_key` 更改组合键；设为空字符串则只保留命令面板入口。

选择 [About Apollo](Usage-zh-CN#关于-apollo) 查看诊断信息。用 `Up` / `Down`、`PageUp` / `PageDown`、`Home` 或 `End` 滚动，按 `c` 复制完整报告，按 `Esc` 关闭。

## 复制模式

先按前缀键，再按 `[`（复制模式的默认快捷键）。用方向键将光标移到网页链接上，按 `o` 打开链接。打开后仍处于复制模式。按住 `o` 只会打开一次；如需再次打开，请先移动光标。输入搜索词时，`o` 只是普通字符。

## 通过 --remote 连接时

使用 `apollo --remote <host>` 时，`--remote-keybindings local`（默认）沿用你本地配置里的快捷键，`--remote-keybindings server` 改用远程机器的快捷键。参见[远程](Remote-zh-CN#快捷键)。

## 快捷键表

下表列出内置 `[keys]` 配置项及其默认快捷键。破折号表示默认未绑定。用户配置的快捷键和自定义命令可能不同，可打开快捷键帮助（默认 `prefix+?`）查看。上文介绍的 Apollo 专用快捷键不属于 `[keys]` 配置项。

`move_pane_left`、`move_pane_down`、`move_pane_up`、`move_pane_right` 以前叫 `swap_pane_left` 等。Apollo 仍会读取旧名称；两者都有时以新名称为准。

旧版 `[keys.indexed]` 表使用修饰键，而不是完整的快捷键。例如，`tabs = "ctrl"` 会将切换标签页的快捷键从默认的 `prefix+1..9` 改为直接按 `ctrl+1` 至 `ctrl+9`。新配置建议使用 `[keys]` 中的 `switch_tab`、`switch_workspace` 和 `focus_agent`。

<!-- BEGIN GENERATED: keybindings -->
| Group / availability | Action | Effective Apollo default |
| --- | --- | --- |
| Agents | `focus_agent` | — |
| Agents | `next_agent_only` | — |
| Agents | `next_agent` | `prefix+down` |
| Agents | `previous_agent_only` | — |
| Agents | `previous_agent` | `prefix+up` |
| Apollo (adjacent workspace group) | `workspace_earlier` | `prefix+shift+up` |
| Apollo (adjacent workspace group) | `workspace_later` | `prefix+shift+down` |
| Apollo (agent in the card over the tab) | `end_agent` | `prefix+shift+e` |
| Apollo (agent in the card over the tab) | `keep_agent` | `prefix+t` |
| Apollo (agents of this machine) | `start_agent` | `prefix+shift+c` |
| Apollo (connected endpoint) | `global_menu` | `prefix+f10` |
| Apollo (control mode) | `command_palette` | `prefix+p` |
| Apollo (copy mode, visible link) | `copy_link` | `o` |
| Apollo (expanded agent index) | `index_next` | `prefix+alt+down` |
| Apollo (expanded agent index) | `index_previous` | `prefix+alt+up` |
| Apollo (expanded desktop sidebar) | `sidebar_narrower` | `prefix+shift+left` / `prefix+ctrl+left` |
| Apollo (expanded desktop sidebar) | `sidebar_wider` | `prefix+shift+right` / `prefix+ctrl+right` |
| Apollo (expanded sidebar, no custom agent view) | `agent_order` | `prefix+f6` |
| Apollo (focused agent) | `rename_agent` | `prefix+a` |
| Apollo (focused pane) | `pane_menu` | `prefix+f9` |
| Apollo (focused tab) | `join_tab` | `prefix+shift+t` |
| Apollo (focused tab) | `tab_menu` | `prefix+f8` |
| Apollo (focused workspace) | `workspace_menu` | `prefix+f7` |
| Apollo (global menu, release notes) | `whats_new` | `Enter` |
| Apollo (list in the sidebar) | `group_by` | `prefix+m` |
| Apollo (manual sidebar width) | `sidebar_reset` | `prefix+ctrl+home` |
| Apollo (navigator machine header) | `machine_fold` | `Space` |
| Apollo (selected or focused pane) | `inspect_sidebar` | `prefix+i` |
| Apollo (tree selector) | `tree_expand` | `Right` |
| Apollo (tree selector) | `tree_fold` | `Left` |
| Apollo (working agent) | `interrupt_agent` | `prefix+shift+i` |
| Global | `detach` | `prefix+d` |
| Global | `help` | `prefix+?` |
| Global | `open_notification_target` | `prefix+shift+o` |
| Global | `prefix` | `ctrl+q` |
| Global | `reload_config` | `prefix+r` |
| Global | `settings` | `prefix+shift+s` |
| Legacy indexed | `indexed.agents` | — |
| Legacy indexed | `indexed.tabs` | — |
| Legacy indexed | `indexed.workspaces` | — |
| Navigation | `goto` | `prefix+g` |
| Navigation | `navigate_pane_down` | `j` |
| Navigation | `navigate_pane_left` | `h` |
| Navigation | `navigate_pane_right` | `l` |
| Navigation | `navigate_pane_up` | `k` |
| Navigation | `navigate_workspace_down` | `down` |
| Navigation | `navigate_workspace_up` | `up` |
| Navigation | `workspace_picker` | `prefix+w` / `prefix+s` |
| Panes | `clear_pane` | — |
| Panes | `close_pane` | `prefix+x` |
| Panes | `copy_mode` | `prefix+v` / `prefix+[` |
| Panes | `cycle_pane_next` | `prefix+o` |
| Panes | `cycle_pane_previous` | `prefix+shift+tab` |
| Panes | `edit_scrollback` | `prefix+e` |
| Panes | `focus_pane_down` | `prefix+j` |
| Panes | `focus_pane_left` | `prefix+h` |
| Panes | `focus_pane_right` | `prefix+l` |
| Panes | `focus_pane_up` | `prefix+k` |
| Panes | `last_pane` | `prefix+tab` / `prefix+;` |
| Panes | `move_pane_down` | `prefix+alt+j` |
| Panes | `move_pane_left` | `prefix+alt+h` |
| Panes | `move_pane_right` | `prefix+alt+l` |
| Panes | `move_pane_up` | `prefix+alt+k` |
| Panes | `rename_pane` | `prefix+shift+p` |
| Panes | `resize_mode` | `prefix+shift+r` |
| Panes | `resize_pane_down` | `prefix+shift+j` |
| Panes | `resize_pane_left` | `prefix+shift+h` |
| Panes | `resize_pane_right` | `prefix+shift+l` |
| Panes | `resize_pane_up` | `prefix+shift+k` |
| Panes | `split_horizontal` | `prefix+-` |
| Panes | `split_vertical` | `prefix+|` |
| Panes | `zoom` | `prefix+z` |
| Remote | `remote_image_paste` | `ctrl+v` |
| Sidebar | `toggle_sidebar` | `prefix+b` |
| Tabs | `close_tab` | `prefix+&` / `prefix+shift+x` |
| Tabs | `move_tab_next` | — |
| Tabs | `move_tab_previous` | — |
| Tabs | `new_tab` | `prefix+c` |
| Tabs | `next_tab` | `prefix+right` |
| Tabs | `previous_tab` | `prefix+left` |
| Tabs | `rename_tab` | `prefix+n` / `prefix+,` |
| Tabs | `switch_tab` | `prefix+1..9` |
| Workspaces | `close_workspace` | `prefix+shift+d` |
| Workspaces | `new_workspace` | `prefix+shift+n` |
| Workspaces | `new_worktree` | `prefix+shift+g` |
| Workspaces | `next_workspace` | — |
| Workspaces | `open_worktree` | — |
| Workspaces | `previous_workspace` | — |
| Workspaces | `remove_worktree` | — |
| Workspaces | `rename_workspace` | `prefix+$` / `prefix+shift+w` |
| Workspaces | `switch_workspace` | — |
<!-- END GENERATED: keybindings -->
