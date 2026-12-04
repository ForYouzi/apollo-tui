# 用法

[English](Usage)

## 启动

在你的工作目录里运行 `apollo`。如果没有 herdr 服务器在运行，apollo 会用 `PATH` 上的 herdr 在后台启动 `herdr server`，并把服务器的套接字路径固定为 apollo 等待的那些，然后连接上去。

## 服务器命令

apollo 从不运行、替换或交接服务器。它会拒绝下列命令，告诉你应改用哪个 herdr 命令，并以状态 1 退出：

- `apollo server`，提示改用 `herdr server`；
- 会真正执行交接的 `apollo server live-handoff`；
- `apollo server --handoff-import`；
- 在 Windows 上，`apollo server --allow-unelevated-clients`。

其他服务器命令，例如 `apollo server stop`，会照常交给正在运行的 herdr 服务器。

## 智能体名称

连接本机的原版 herdr 0.9.5 服务器时，可用 `apollo agent list` 查看智能体的窗格 ID。运行 `apollo agent rename <pane-id> reviewer` 可将其命名为 `reviewer`；运行 `apollo agent rename <pane-id> --clear` 可清除名称。连接到同一服务器的其他客户端也能看到更改。不要依赖名称在服务器冷重启后保留：非托管智能体在恢复的窗格中重新报告状态时，原名称可能会丢失。

## 标签页

`[apollo.ui]` 里的 `tab_label` 是每个标签页标签的模板。它的占位符：

- `{number}`：标签页的编号；
- `{icon}`：`tab_icons` 里与该标签页智能体对应的条目，否则是 `default` 条目，再否则为空；
- `{name}`：重命名过的标签页显示它的名字，否则显示所在工作区的名字（重命名过的工作区保留其名字，否则取其活动标签页中聚焦窗格的目录名），后面跟 ` #n`，即该标签页在工作区里的位置；
- `{zoom}`：标签页被放大时为 `tab_zoom_text`，否则为空。模板里没有 `{zoom}` 时，它会被追加到末尾；
- `{status}`：标签页的智能体被阻塞时为 `!`，工作中为 `*`，其他情况为一个空格。

不设置 `tab_label` 时，标签页沿用原版 herdr 的标签。所有标签页相关的键见[配置](Configuration-zh-CN)。

## 链接

`link_detect` 让窗格里的普通文本变成可点击的链接：

- `off`（默认）：不检测链接；
- `urls`：网址；
- `urls_and_paths`：网址，以及本机上存在的文件路径。

远程端点只链接网址；标签或标题像 `ssh`、`mosh`、`et` 或 `sshpass` 的本地窗格也一样。herdr 不报告普通窗格的前台命令，所以本地窗格里没有标题的 ssh 会话，仍可能把打印出的路径链接到本机的同名文件。

`host_hyperlinks` 决定链接何时交给你的终端：`without_mouse_capture`（默认，与原版 herdr 相同）只在鼠标捕获关闭时发送；`always` 在开着鼠标捕获时也发送。

在 `master` 上（`apollo-v0.1.0-preview.1` 尚不支持），无需鼠标即可在[复制模式](Keybindings-zh-CN#复制模式)中打开网页链接。与 Ctrl 点击相同，服务器可以通过已安装的插件处理链接；否则 Apollo 只将 HTTP 或 HTTPS 链接交给本机浏览器，不会用这种方式打开文件路径。

## 目录报告

设置 `host_cwd = "osc7"` 后，当聚焦的本地窗格的目录变化或焦点移动时，apollo 会用 OSC 7（`ESC ] 7 ; file://...`）把该目录报告给你的终端，让终端里新开的标签页和分屏从那里开始。这个目录是操作系统报告的窗格前台进程所在的目录。

发送前，apollo 会先问服务器窗格里在运行哪些程序。只要窗格里运行着远程 shell、处在 SSH 登录中、是远程端点，或者窗格被标记为远程 shell，就不发送。它只在 macOS 和 Linux 上工作。默认值是 `off`。

## 配置提示条

原版 herdr 会把 `[apollo]` 表报告为未知配置段。如果这是它对 `config.toml` 唯一的意见，而且 apollo 能正常读取这个表，apollo 会显示同样的提示条，并加上说明 `[apollo] is apollo's section; stock herdr ignores it`。远程客户端进程不会加这条说明。

`[apollo]` 里的错误值只影响 apollo 自己的设置，并给出 `invalid apollo config` 警告：启动时 apollo 使用默认值，实时重载时保留当前设置。原版的所有设置都会保留。
