# 配置

[English](Configuration)

## 文件

apollo 读取 herdr 的 `config.toml` 里的 `[apollo.ui]` 表。每个键都是可选的。Apollo 的桌面侧边栏默认在右侧；设置 `sidebar_side = "left"` 可恢复原版的位置。例如：

```toml
[apollo.ui]
link_detect = "urls_and_paths"
host_hyperlinks = "always"
tab_label = " {icon} {name}{zoom} "
tab_bar_left = [{ type = "session", pad = 1 }]
tab_bar_right = [{ type = "prefix" }, { type = "datetime", format = "%H:%M", pad = 1 }]

[apollo.ui.tab_style.active]
fg = "#141617"
bg = "#83a598"
bold = true
```

- `[apollo]` 下的未知键会被忽略，每个都给出一条 `unknown config key` 警告。
- 类型或结构错误的值会让整个 `[apollo]` 表被拒绝，并给出 `invalid apollo config` 警告：启动时 apollo 使用默认值，实时重载时保留当前设置。原版的设置都会保留。
- 无效的颜色会回退为原版颜色，并给出一条指明其 `apollo.ui.*` 键的警告。颜色的写法与 herdr 主题接受的相同，例如 `#83a598`、`#fff` 或 `rgb(131, 165, 152)`。
- 胶囊标签的 `pad` 会被限制在 0–16 之间，并给出警告。

`tab_style` 包含四个表：`active` `inactive` `activity` `bell`；胶囊标签的类型有 `session` `prefix` `datetime` `text` `zoom`。

Apollo 的桌面侧栏展开时默认为 40 列，可在 18–48 列之间调整。可在 `[ui]` 中用 `sidebar_width`、`sidebar_min_width` 和 `sidebar_max_width` 覆盖这些值。已保存的手动宽度优先；按 `prefix+Ctrl+Home` 可恢复配置的宽度。原版 herdr 仍默认 26 列。

## 键

| 键 | 取值 | 默认值 |
| --- | --- | --- |
| `sidebar_side` | 桌面侧边栏的位置：`"right"` 或 `"left"`。无效值会触发警告并回退到右侧；原版 herdr 仍在左侧显示侧边栏。 | `"right"` |
| `host_hyperlinks` | `"without_mouse_capture"` 只在鼠标捕获关闭时把链接发给终端；`"always"` 在开着鼠标捕获时也发送 | `"without_mouse_capture"` |
| `rename_agent_key` | 为智能体重命名的前缀快捷键。空字符串只禁用快捷键；无效组合会触发警告并回退到默认值。已占用的快捷键和命令面板快捷键优先。 | `"prefix+a"` |
| `command_palette_key` | 命令面板的前缀快捷键。空字符串会禁用它；无效的快捷键会触发警告并回退到默认值。 | `"prefix+p"` |
| `link_detect` | `"off"`、`"urls"`，或 `"urls_and_paths"`（网址以及本机上存在的文件路径） | `"off"` |
| `host_cwd` | `"off"`，或 `"osc7"`：报告聚焦的本地窗格的目录（macOS 和 Linux） | `"off"` |
| `tab_label` | 模板，可用 `{number}`、`{icon}`、`{name}`、`{zoom}` 和 `{status}`；不设置时沿用原版标签 | — |
| `tab_zoom_text` | 标签页被放大时 `{zoom}` 展开成的文本 | `" ZOOM"` |
| `tab_caps` | 两个字符串：画在每个标签页左右两侧的端帽 | — |
| `tab_separator` | 标签页之间的文本 | `" "` |
| `tab_bar_new_tab_button` | 显示 `+` 新建标签页按钮 | `true` |
| `tab_icons` | CLI 类型到图标的表，也覆盖笔记中该 CLI 的图标（空字符串表示隐藏）。`default` 用于没有已知智能体的标签页 | — |
| `tab_style` | `active`、`inactive`、`activity` 和 `bell` 四个表；见标签页样式 | — |
| `tab_bar_left` | 画在标签页左侧的胶囊标签；见胶囊标签 | — |
| `tab_bar_right` | 画在标签页右侧的胶囊标签；设置后会取代服务器右侧的状态段 | — |

标签模板的占位符见[用法](Usage-zh-CN#标签页)，链接见[用法](Usage-zh-CN#链接)。

## 标签页样式

`[apollo.ui.tab_style.active]`、`inactive`、`activity` 和 `bell` 每个都接受这些键：

| 键 | 取值 | 默认值 |
| --- | --- | --- |
| `fg` | 文字颜色 | — |
| `bg` | 背景颜色 | — |
| `bold` | `true` 或 `false` | — |

聚焦的标签页使用 `active`。其他标签页使用 `inactive`，其智能体被阻塞时再叠加 `bell`，工作中时叠加 `activity`。未设置的键沿用下一层的设置。使用自定义标签模板或端帽时，非活动标签页的文字默认使用主题的 teal 色，显式指定的颜色优先；未配置的标签页沿用原版样式。`{status}` 标记在被阻塞时使用 `bell` 的 `bg`，工作中时使用 `activity` 的 `fg`；不设置时分别为红色和黄色。

## 胶囊标签

`tab_bar_left` 和 `tab_bar_right` 是胶囊标签的列表。每个胶囊标签接受这些键：

| 键 | 取值 | 默认值 |
| --- | --- | --- |
| `type` | `"session"`、`"prefix"`、`"datetime"`、`"text"` 或 `"zoom"` | 必填 |
| `text` | `text` 胶囊标签的文字；在 prefix 或 zoom 胶囊标签上取代 `PREFIX` 或 `ZOOM`；超过 64 个单元格会被截断 | — |
| `format` | `datetime` 胶囊标签的 strftime 风格时间格式；无效的格式会回退为默认值 | `"%H:%M"` |
| `fg` | 文字颜色 | — |
| `bg` | 背景颜色 | — |
| `bold` | `true` 或 `false` | — |
| `pad` | 文字两侧各留的空格数，0 到 16 | `0` |

各类型显示的内容：

- `session`：会话名，最多 19 个单元格；更长的名字以 `…` 结尾；
- `prefix`：前缀键等待下一个键时显示 `PREFIX`；
- `datetime`：按 `format` 显示的当前时间；
- `text`：它的 `text`；
- `zoom`：聚焦的标签页被放大时显示 `ZOOM`。

不设置颜色时沿用原版外观。

## 参考配置

[tests/fixtures/dot_configs_herdr.toml](https://github.com/ForYouzi/apollo-tui/blob/master/tests/fixtures/dot_configs_herdr.toml) 是 README 截图所用的完整配置，设置了每个 `[apollo.ui]` 表。
