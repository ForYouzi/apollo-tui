# 配置

[English](Configuration)

## 文件

apollo 读取 `~/.config/apollo/config.toml`（Windows 上为 `%APPDATA%\apollo\config.toml`）里的 `[apollo.ui]` 表。每个键都是可选的。`apollo --default-config` 列出此表之外的设置。Apollo 的桌面侧边栏默认在右侧；设置 `sidebar_side = "left"` 可改到左侧。例如：

```toml
[apollo.ui]
link_detect = "urls_and_paths"
host_hyperlinks = "always"
tab_label = " {icon} {name}{zoom} "
tab_bar_left = [{ type = "session", pad = 1 }]
tab_bar_right = [{ type = "datetime", format = "%H:%M", pad = 1 }]

[apollo.ui.tab_style.active]
fg = "#141617"
bg = "#83a598"
bold = true
```

- `[apollo]` 下的未知键会被忽略，每个都给出一条 `unknown config key` 警告。
- 类型或结构错误的值会让整个 `[apollo]` 表被拒绝，并给出 `invalid apollo config` 警告：启动时 apollo 使用默认值，实时重载时保留当前设置。原版的设置都会保留。
- 无效的颜色会回退为默认颜色，并给出一条指明其 `apollo.ui.*` 键的警告。颜色的写法与主题接受的相同，例如 `#83a598`、`#fff` 或 `rgb(131, 165, 152)`。
- 胶囊标签的 `pad` 会被限制在 0–16 之间，并给出警告。

`tab_style` 包含四个表：`active` `inactive` `activity` `bell`；胶囊标签的类型有 `session` `datetime` `text` `zoom`。

Apollo 的桌面侧栏展开时默认为 40 列，可在 18–64 列之间调整。可在 `[ui]` 中用 `sidebar_width`、`sidebar_min_width` 和 `sidebar_max_width` 覆盖这些值。已保存的手动宽度优先；按 `prefix+Ctrl+Home` 可恢复配置的宽度。

全新安装使用可移植的 dot-configs 设置：Ctrl+Q 前缀、Gruvbox 配色、底部标签栏、无窗格外边框或间隙，以及折叠隐藏的侧栏。已有设置会覆盖这些默认值，部分配置也一样。`apollo --default-config` 只打印内置设置，不修改文件。命令面板为 `prefix+p`，智能体重命名为 `prefix+a`，智能体切换为 `prefix+Up/Down`，标签页切换为 `prefix+Left/Right`。

省略 `[theme]` 或将其留空时，使用 `name = "gruvbox"`、`auto_switch = false` 和参考配置中的自定义配色。未显式设置 `name` 且关闭自动切换时，部分 `[theme.custom]` 只覆盖列出的颜色；省略的颜色保留内置自定义配色。空的自定义表会保留全部内置颜色。将颜色设为 `"reset"` 可使用宿主终端的默认颜色。

显式设置 `name`（包括 `"gruvbox"`）时，使用该内置主题自己的颜色，除非同时提供 `[theme.custom]`。设置 `auto_switch = true` 也会停用内置自定义配色，即使没有显式设置主题名，以免深色配色覆盖浅色主题。在这两种情况下，只有列出的自定义颜色会覆盖所选基础主题。Apollo 的标签页和胶囊标签颜色由独立的 `[apollo.ui]` 设置控制。

## 键

| 键 | 取值 | 默认值 |
| --- | --- | --- |
| `sidebar_side` | 桌面侧边栏的位置：`"right"` 或 `"left"`。也可以在设置（`prefix+shift+s`）的 `sidebar` 部分选择。无效值会触发警告并回退到右侧。 | `"right"` |
| `host_hyperlinks` | `"without_mouse_capture"` 只在鼠标捕获关闭时把链接发给终端；`"always"` 在开着鼠标捕获时也发送 | `"always"` |
| `rename_agent_key` | 为智能体重命名的前缀快捷键。空字符串只禁用快捷键；无效组合会触发警告并回退到默认值。已占用的快捷键和命令面板快捷键优先。 | `"prefix+a"` |
| `command_palette_key` | 命令面板的前缀快捷键。空字符串会禁用它；无效的快捷键会触发警告并回退到默认值。 | `"prefix+p"` |
| `link_detect` | `"off"`、`"urls"`，或 `"urls_and_paths"`（网址以及窗格所在机器上存在的文件路径） | `"urls_and_paths"` |
| `host_cwd` | `"off"`，或 `"osc7"`：报告聚焦的本地窗格的目录（macOS 和 Linux） | `"osc7"` |
| `tab_label` | 模板，可用 `{number}`、`{icon}`、`{name}`、`{zoom}` 和 `{status}` | `" {icon} {name}{zoom} "` |
| `tab_zoom_text` | 标签页被放大时 `{zoom}` 展开成的文本 | `" ZOOM"` |
| `tab_caps` | 两个字符串：画在每个标签页左右两侧的端帽；侧栏的工作区标签也使用它们 | `["", ""]` |
| `tab_separator` | 标签页之间的文本。第一个标签页与左侧胶囊标签之间留出同样宽度的空白。使用 `" "` 可留出一个单元格的间隔 | `""` |
| `tab_bar_new_tab_button` | 显示 `+` 新建标签页按钮 | `false` |
| `tab_icons` | CLI 类型到图标的表，也覆盖笔记中该 CLI 的图标（空字符串表示隐藏）。`default` 用于没有已知智能体的标签页 | `claude = ""`、`copilot = ""`、`default = ""` |
| `sidebar_group_by` | 侧栏如何排列正在运行的内容：`"machine"` 或 `"workspace"`。窗口中作出的选择会保存在那里，并优先于此设置；见[用法](Usage-zh-CN#按机器或工作区分组) | `"machine"` |
| `sidebar_icons` | 侧栏图标覆盖表：`folder_open`、`folder_closed`、`terminal`、`local` 和 `remote`。后两个分别标记本机和其他机器。省略的键使用内置图标。设为 `"[-]"` 和 `"[+]"` 可使用纯文本文件夹。空字符串隐藏该图标；空文件夹图标还会移除鼠标折叠目标，键盘折叠仍可用 | 内置 Nerd Font 文件夹、笔记本电脑和服务器图标，以及 `>_` |
| `tab_style` | `active`、`inactive`、`activity` 和 `bell` 四个表；见标签页样式 | 下表中的颜色 |
| `tab_bar_left` | 画在标签页左侧的胶囊标签；见胶囊标签 | 一个带样式的 `session` 胶囊标签 |
| `tab_bar_right` | 画在标签页右侧的胶囊标签，取代 `[ui].tab_bar_right` | 一个带样式的 `datetime` 胶囊标签 |

标签模板的占位符见[用法](Usage-zh-CN#标签页)，链接见[用法](Usage-zh-CN#链接)。默认端帽和图标需要字体包含对应字形。设置 `tab_caps = ["", ""]` 可移除标签页和侧栏的端帽。提供 `tab_icons` 表时，只改变其中列出的键；省略的键保留内置图标。将图标设为空字符串可隐藏该图标。

## 标签页样式

`[apollo.ui.tab_style.active]`、`inactive`、`activity` 和 `bell` 都接受 `fg`（文字颜色）、`bg`（背景颜色）和 `bold`（`true` 或 `false`）。省略的表和字段使用以下默认值：

| 表 | `fg` | `bg` | `bold` |
| --- | --- | --- | --- |
| `active` | `"#141617"` | `"#83a598"` | `true` |
| `inactive` | `"#d5c4a1"` | `"#504945"` | 未设置 |
| `activity` | `"#ffa598"` | `"#504945"` | `true` |
| `bell` | `"#141617"` | `"#fb4934"` | `true` |

聚焦的标签页使用 `active`。其他标签页使用 `inactive`，其智能体被阻塞时再叠加 `bell`，工作中时叠加 `activity`。部分样式表只修改列出的字段。例如，只设置 `active.fg` 会保留默认的蓝色背景和粗体文字。使用 `bold = false` 可关闭粗体，使用 `fg = "reset"` 或 `bg = "reset"` 可采用宿主终端的默认颜色。`{status}` 标记在被阻塞时使用 `bell` 的 `bg`，工作中时使用 `activity` 的 `fg`。

## 胶囊标签

`tab_bar_left` 和 `tab_bar_right` 是胶囊标签的列表。提供列表时，会替换该侧的默认值；`[]` 移除该侧的胶囊标签。两个右侧列表都未设置时，Apollo 显示下表中的默认客户端胶囊标签。如果显式设置了 `[ui].tab_bar_right`，但省略 `[apollo.ui].tab_bar_right`，则显示它自己的状态段，空列表也会生效。两个列表都显式设置时，Apollo 列表优先；`[]` 会隐藏右侧内容，而不是恢复 `[ui].tab_bar_right` 的状态段。这些规则适用于启动和重载。

| 位置 | 类型 | 文字或格式 | `fg` | `bg` | `bold` | `pad` |
| --- | --- | --- | --- | --- | --- | --- |
| 左侧 | `session` | 主机名 | `"#141617"` | `"#fabd2f"` | `true` | `1` |
| 右侧 | `datetime` | `format = "%H:%M"` | `"#d5c4a1"` | `"#141617"` | 未设置 | `1` |

自定义胶囊标签接受以下键。下表的字段默认值适用于新定义的胶囊标签，不是上面的内置列表：

| 键 | 取值 | 默认值 |
| --- | --- | --- |
| `type` | `"session"`、`"prefix"`、`"datetime"`、`"text"` 或 `"zoom"` | 必填 |
| `text` | `text` 胶囊标签的文字；在 zoom 胶囊标签上取代 `ZOOM`；超过 64 个单元格会被截断 | — |
| `format` | `datetime` 胶囊标签的 strftime 风格时间格式；无效的格式会回退为默认值 | `"%H:%M"` |
| `fg` | 文字颜色 | — |
| `bg` | 背景颜色 | — |
| `bold` | `true` 或 `false` | — |
| `pad` | 文字两侧各留的空格数，0 到 16 | `0` |

各类型显示的内容：

- `session`：屏幕上那台机器的短主机名，不是会话名，最多 19 个单元格。在[控制模式](Keybindings-zh-CN#控制模式)中，它会显示 `Control Mode`；该标签的宽度随文字变化，标签页也随之移动。已保存的机器在未连接或主机名未知时，显示它在侧栏中的名称；使用 `--remote` 时，未知主机显示 `Remote`；
- `prefix`：旧的模式标签。现有配置仍可加载，但它不再显示任何内容；
- `datetime`：按 `format` 显示的当前时间；
- `text`：它的 `text`；
- `zoom`：聚焦的标签页被放大时显示 `ZOOM`。

不设置颜色时沿用原版外观。

## 日志

`config.toml` 顶部的 `log` 决定 Apollo 向[日志](Usage-zh-CN#日志)写入多少内容：`"error"`、`"info"`（默认）或 `"debug"`。

```toml
log = "debug"
```

已打开的窗口在重新读取设置时采用新值，即按 `prefix+r` 或运行 `apollo server reload-config`。其他任何值都会给出警告，并按 `"info"` 处理。`APOLLO_LOG=debug apollo` 只为一次启动设置级别，不管设置里写了什么。

## 重启之后

计算机重启或 apollo-core 结束后，apollo-core 再次运行时会立即恢复所有窗格，每个窗格都回到原来的文件夹，不需要打开窗口。普通窗格会得到新的 shell，按建立窗格时的 `[terminal] default_shell` 和 `shell_mode` 启动。如果窗格的文件夹已不存在，窗格会说明原因并等待。文件夹重新出现后，它会自动启动。apollo-core 大约每秒查看一次窗格的文件夹，因此崩溃后可能缺少最后一次 `cd`。

- `[session] resume_agents_on_restore`（默认 `true`）：已知对话的智能体会继续该对话。如果两个窗格有同一个对话，只有较新的窗格会继续，另一个得到 shell。设为 `false` 时，所有窗格都得到 shell。有窗口打开时，保存文件后几秒内改动就会生效；对另一台机器上的智能体，最多约 30 秒后生效。否则在下一个窗口打开时生效。`apollo server reload-config` 会让它更快生效。对另一台机器上的智能体，以那台机器上的文件为准。apollo-core 只知道 Apollo 告诉它的内容，因此如果在没有打开的窗口时改动，智能体仍可能回来。以 root 身份运行，或在 Windows 上以管理员权限运行的 core 不保存这些命令，此时每个窗格都得到 shell。
- Claude Code 和 Codex 会带着启动时的选项回来，例如权限模式、沙盒和模型，但不带第一条消息。如果其中有 Apollo 不认识的选项，窗格会得到 shell，这样智能体不会带着更多权限回来。其他智能体只有在启动时没有带选项，或自己报告了命令时才会回来。否则窗格会得到 shell。

若要在新 shell 上方看到旧文字，请在 apollo-core 的配置文件 `~/.config/apollo-core/config.toml` 中设置 `restore_screen = true`。默认值为 `false`；继续对话的智能体从不显示旧文字。以前由 `[experimental] pane_history` 控制。它不再起作用，Apollo 会提示您删除它。

## 参考配置

[crates/apollo-app/tests/fixtures/dot_configs_apollo.toml](https://github.com/apollo-dev-tools/apollo-tui/blob/master/crates/apollo-app/tests/fixtures/dot_configs_apollo.toml) 记录了 Apollo 内置默认值使用的可移植 dot-configs 设置，也是 README 截图的基础配置，包括自定义配色、快捷键和 `[apollo.ui]` 表。测试会将其与启动和重载时的默认值比较。截图脚本明确设置 `sidebar_width = 40`；内置默认宽度为 40 列。截图使用当前外观设置的安全图标副本和 Rec Mono St.Helens 字体。脚本不读取实时配置。脚本还用固定的 `apollo` 标签替代主机名，并在临时演示环境中禁用受管 SSH 配置。
