# 智能体

[English](Agents)

Apollo TUI 和 Apollo app 认识相同的编码智能体，并对它们给出相同的说法。本页是这两个客户端、钩子和 apollo-core 之间的约定。对应的代码是 crate `crates/apollo-agents`。它不读取文件，也不调用任何程序：客户端把所需的内容交给它，再执行它给出的结果。它的 `examples` 文件夹中的文件展示了这些结果。每个客户端都可以在自己的测试中读取它们。

## 智能体

每个智能体有一个词，即它的标签。终端标签、报告、文档和命令只使用这个词。其他写法可以读取，但从不写入。

| 智能体 | 标签 | 钩子报告状态 | 能回到原来的会话 |
| --- | --- | --- | --- |
| Pi | `pi` | 是 | 是 |
| Claude Code | `claude` | 否 | 是 |
| Codex | `codex` | 否 | 是 |
| Gemini | `gemini` | 没有钩子 | 否 |
| Cursor | `cursor` | 否 | 是 |
| Devin | `devin` | 否 | 是 |
| Antigravity | `agy` | 否 | 是 |
| Cline | `cline` | 没有钩子 | 否 |
| oh-my-pi | `omp` | 是 | 是 |
| Mastra Code | `mastracode` | 是 | 是 |
| OpenCode | `opencode` | 是 | 是 |
| Copilot | `copilot` | 否 | 是 |
| Kimi | `kimi` | 是 | 是 |
| Kiro | `kiro` | 没有钩子 | 否 |
| Droid | `droid` | 否 | 是 |
| Amp | `amp` | 没有钩子 | 否 |
| Grok | `grok` | 否 | 是 |
| Hermes | `hermes` | 否 | 是 |
| Kilo Code | `kilo` | 是 | 是 |
| Qoder | `qodercli` | 否 | 是 |
| Qwen Code | `qwen` | 否 | 是 |
| Letta | `letta` | 否 | 是 |
| Maki | `maki` | 没有钩子 | 否 |
| Muse | `muse` | 没有钩子 | 否 |

`examples/agents.json` 包含每个智能体的名称、图标、颜色和命令。不在此列表中的智能体保留自己的词。

## 正在运行哪个智能体

终端中的进程说明它运行着哪个智能体。core 通过 `terminal.processes` 给出这些进程。智能体可能在前台、在 shell 后面，或者已经结束。如果进程列表不完整，就什么也不能确定，客户端也不做任何更改。智能体由进程及其启动时间确定：之后使用相同进程号的进程是另一个智能体。

屏幕内容按规则读取，每个智能体有一个规则文件。用户可以使用自己的规则，客户端也可以加载更新的规则。oh-my-pi 和 Mastra Code 没有规则，因为它们的钩子会报告状态。

## 标签

这些标签位于智能体所在的终端上。

| 标签 | 值 | 写入者 |
| --- | --- | --- |
| `apollo.conversation` | `<agent>/<id>`，例如 `claude/98eb3f24-ff28-46d9-b8ef-923a94959ad1`。Pi 和 oh-my-pi 的 id 是文件路径 | 钩子 |
| `apollo.conversation-pid` | 打开该会话的进程 | 钩子，在同一次调用中 |
| `apollo.conversation-folder` | 该进程的 `CLAUDE_CONFIG_DIR` 或 `CODEX_HOME` 的值 | 钩子，在同一次调用中 |
| `apollo.resume` | 该进程如何重新启动 | 最先看到该智能体的客户端 |
| `apollo.name` | 用户给智能体起的名称 | 客户端，来自 `apollo.names` |
| `apollo.name-kind` | 该名称所属的智能体 | 客户端，来自 `apollo.names` |

- 只有当 `apollo.conversation-pid` 的进程在终端中时，`apollo.conversation` 及其文件夹才有效。因此旧标签绝不会用于新的智能体。
- core 会丢弃空标签。有该进程的标签而没有文件夹，表示默认文件夹。没有该进程的标签，则文件夹未知。此时无法读取该进程环境的客户端不会写入 `apollo.resume`。

## 报告

钩子用 `apc report <state> --app <agent> --source apollo.<agent>` 报告状态。状态为 `working`、`idle` 或 `blocked`。给用户的文字通过 `--message=` 传递。只有上表中标为“是”的智能体会这样做。其他智能体的状态来自它们的屏幕以及程序自身的报告。

## 钩子

钩子是智能体文件夹中的一个小脚本或插件，由智能体的设置启动。

- 钩子只需要 `apc`，来自 `PATH` 或 core 的安装位置。它不需要任何客户端程序。
- 在 core 的终端之外，即没有 `APC_TERMINAL_ID` 时，它什么也不做。
- 它不输出任何会被智能体读取的内容，从不失败，也绝不会让智能体等待超过一秒。
- 在另一个智能体内部运行的智能体不报告会话：该终端属于外层的智能体。

安装、检查和移除只生成一个计划：按顺序写入、更改和移除哪些文件。客户端负责读写文件，可以在本机上进行，也可以通过另一台机器的 core 进行。只有当用户的文件仍与生成计划时相同，才会更改它。文件的顺序、格式和注释保持不变。版本不同或只安装了一部分的钩子视为过期。重新安装会替换它。

`examples/hooks` 包含每个智能体的用户设置，以及安装和移除后的内容。

## 会话与恢复

终端丢失后，core 用 `terminal.resume` 中的命令重新启动智能体。它的键是 `apollo.conversation` 的文本，最多 256 字节；路径更长时取其末尾。一个键对应一条命令，因此一个会话只恢复一次。如果两个终端有相同的会话，则由较新的终端保留。

`apollo.resume` 是 JSON，字段按以下顺序排列：

```json
{"agent":"claude","pid":812,"started_ms":1798610951200,"argv":["claude","--model","opus","--resume","{conversation}"]}
```

1. 最先看到智能体的客户端检查它的选项，并写入不含会话的命令。`{conversation}` 是会话的位置。
2. 钩子把自己的会话填入该位置，并调用 `terminal.resume`。只有当 `agent`、`pid` 和 `started_ms` 属于它自己的进程时才会这样做。因此没有客户端打开时，以及用户打开另一个会话时，也能正常工作。
3. 如果标签属于另一个进程，或 `argv` 为空，钩子会让 core 忘记它的命令。因此新的智能体绝不会带着前一个智能体的选项启动。
4. 已打开的客户端在写入 `apollo.resume` 之后，或在 `apollo.conversation` 变化时，自己调用 `terminal.resume`。命令相同，因此重复调用没有坏处。没有钩子的智能体只能通过这种方式恢复。

关于选项的规则只在该 crate 中：

- 智能体恢复时保留它的选项，尤其是有关权限的选项，但不带第一条消息。
- 它绝不会获得比原来更多的权限。如果有未知的选项，`argv` 为空，用户得到一个 shell。
- Claude Code 和 Codex 的选项是已知的。其他智能体只有在启动时没有选项，或只有选择会话的选项时才会恢复。
- 如果智能体的文件夹由变量指定，恢复时也使用该变量。在 Windows 上则得到一个 shell。

`examples/resume` 包含选项、标签和命令。钩子也用这些文件进行测试。

## 名称

用户给智能体起的名称保存在 core 的文档 `apollo.names` 中。

| 部分 | 内容 |
| --- | --- |
| `live` | 按名称：`terminal`、`kind`，以及已知时的 `session`。智能体启动期间还有 `starting_until_ms` |
| `dormant` | 按终端：当前未运行的智能体的 `name`，及其 `kind` 和 `session` |
| `cleared` | 按终端：用户已移除的名称的标签 |

- 一个名称属于一个正在运行的智能体。最先使用它的终端保留它。下一个终端得到带编号的名称，例如 `api 2`。
- 智能体结束后，它的名称会隐藏。当同类智能体再次在该终端运行，并且在会话已知时会话也相同，名称就会恢复。在此期间，其他智能体可以使用该名称。
- 标签跟随文档。其他客户端仅以标签形式写入的名称会被接管。
