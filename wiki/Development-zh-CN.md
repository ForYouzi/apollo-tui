# 开发指南

[English](Development)

## 参与 Apollo 开发

AI 智能体与人类贡献者使用同一套流程。先查找已有议题，选择 `vX.Y.Z` 格式的里程碑和标签，再在功能分支上开发。没有写权限的贡献者可以从自己的派生仓库提交拉取请求。目标仓库是 `apollo-dev-tools/apollo-tui`，而不是上游项目。上游历史和许可证不决定 Apollo 的贡献流程。

维护者负责日常决策，并将已授权的工作推进到验证、交付和清理。只向用户询问确实需要其决定的事项。这份责任不会授予 GitHub 权限，也不授权任务范围以外的操作。

## 验证改动

先复现缺陷，添加失败的回归测试，修复后重放相同操作。功能改动先定义可观察的结果。根据当前改动的提交检查代码、默认值和工作流；版本与分支的行为可能不同。报告实际主机、提交、命令、结果及未运行的检查。

使用 `justfile` 中的任务：

```sh
just test
just lint
just check
cargo build --release --locked --features apollo --bin apollo
```

这些命令会启用 `apollo` 特性。它只增加 Apollo CLI 测试，因此运行一次也覆盖默认构建。

启动 `apollo` 的测试需要 apollo-core。请将 `APOLLO_TEST_CORE` 设为它所在的文件夹。`crates/apollo-app/tests/support/own_folders.rs` 为测试启动的每个程序提供独立的文件夹和会话，并为剪贴板、声音、通知、浏览器和 launchd 提供替身程序。访问桌面的代码先向 `platform::desktop` 询问要运行哪个程序。

以下构建任务在 GitHub 上运行。`mac-tests` 是单独的一次运行（`Mac tests`），其余的在 `CI` 中：

| 任务 | 运行器 | 内容 |
|---|---|---|
| `check` | Linux、Windows | 代码检查、完整测试套件一次、脚本测试，以及程序的版本检查。 |
| `mac-tests` | Apple 芯片的 macOS | `check` 的步骤（不含代码检查），以及本机和通过 SSH 的验收。 |
| `macos lint` | Linux | 针对 Apple 芯片检查 macOS 代码。 |
| `windows installer` | Windows | 测试安装脚本，包含一次完整的发布构建。 |

每个作业都在 GitHub 提供的最新系统上运行：`ubuntu-latest`、`macos-latest`（Apple 芯片）和 `windows-latest`。arm64 Linux 没有这样的名称，因此发布使用 `ubuntu-26.04-arm`。GitHub 的 Mac 很少，因此 Mac 测试和发布各只使用一台。没有任何作业需要 Intel Mac；v0.5.8 是支持 Intel Mac 的最后一个发行版。

发布的文件仍可在较旧的系统上运行。如果 Mac 程序需要高于 macOS 11.0 的系统，或 Linux 程序需要高于 2.28 的 glibc，发布就会停止。

`check` 任务限时 45 分钟。时间预算包含冒烟测试和缓存上传。所有测试及失败门禁仍然有效。测试套件之后，即使前面的步骤失败，版本、安装脚本和冒烟步骤仍会报告结果。两个 Windows 任务都会安装固定版本 `6.0.0.20250209` 的 Chocolatey `unzip`，并在构建或测试前通过 Bash 验证它。

`mac-tests` 在 GitHub 有可用机器时报告结果。15 分钟内没有机器，它就会放弃。没有任何任务、门禁或发布等待它，它也不影响 `CI` 的结果，因此请单独查看它。它下载官方 tmux 3.8a，核对固定的 SHA-256，在私有 socket 上试用，最后将其删除。没有这个 tmux，验收不会运行，任务会失败。

拉取请求的证明来自维护者的 Mac。`just mac-proof` 检查当前检出的提交；有文件被修改或新增时，它会拒绝运行。它运行代码检查、完整测试套件和脚本测试、版本检查、安装脚本测试，以及本机和通过 SSH 的验收。某项检查失败不会掩盖后面的检查。最后它会输出提交和各项数字，供拉取请求使用。新的提交需要新的证明。

`mac-proof` 需要 `just`、`cargo-nextest`、Zig 0.16.0 和 tmux，并需要把 `APOLLO_TEST_CORE` 设为 `checks.yml` 所指定的 apollo-core 提交所在的文件夹；`scripts/build-test-core.sh` 可以构建它。它只在私有 socket 上使用已安装的 tmux，从不使用你的 tmux 服务。所有检查的输出都在 `target/mac-proof.log` 中。

在 Unix 上，`just check` 包含 Windows 交叉检查。通过 `LIBGHOSTTY_VT_WINDOWS_LIBC` 使用已有 SDK，或在许可证持有人同意后运行 `just setup-windows-cross`。不得擅自接受许可证或安装共享工具链。交叉编译不能代替原生运行测试。每台机器同时只运行一个大型 Cargo 检查，并避免并行工作树覆盖相同的目标二进制文件。

涉及用户可见行为时，在临时会话中运行真实 CLI 或 TUI，并运行 Apollo 功能测试。`scripts/apollo-accept.sh` 和 `scripts/apollo-screenshots.sh` 使用 `scripts/apollo-env.sh`。它们需要包含 `apollo-core` 的文件夹（前者用 `--core DIR`，后者用第二个参数），否则从 `APOLLO_TEST_CORE` 或 `PATH` 中查找，并在本机和模拟的 SSH 主机上各启动自己的 core。每次 tmux 调用都通过私有 socket 上的 `tm`。不要修改操作者的配置、socket、SSH 文件、tmux 服务或 launchd 任务。受版本管理的截图必须由捕获脚本生成，通过隐私检查后才能复制图片。tmux 不保留图片，所以脚本在 `scripts/apollo-graphics-host.py` 下运行客户端。它回应 Kitty 图形查询，记录客户端放置的图片，再由渲染器把图片画在捕获的文字上。演示文字使用 Rec Mono St.Helens 的常规、粗体、斜体和粗斜体，单元格宽度为 0.6 em。私用区图标使用 Symbols Nerd Font Mono。St.Helens 缺少的少数符号来自 Menlo 和 Apple Symbols。脚本要求已安装这些字形，并将副本放入临时目录。光栅化程序通过 Fontconfig 使用它们，看不到其他字体；在 macOS 上，默认的 CoreText 会在没有提示的情况下用其他字体代替直立字形。如果暂存的字体都没有某个符号，脚本会停止。图片中的普通文字（例如 `assets/og-card.png` 的标题）使用 Rec Sans Mt.Baker。请查看最终 PNG。

## 审查与合并

每个拉取请求都必须关联议题。完全解决议题时使用 `Fixes #123` 或 `Closes #123`；部分完成或相关工作使用 `Refs #123`。修复 PR 合并后即可关闭已完成的议题，无需等待版本发布。未完成的议题保持开放。版本发布单独跟踪；议题关闭不代表版本已经发布。

从最新的 `origin/master` 开始；并行工作使用独立工作树。不要混入无关改动，并说明依赖关系。提交标题使用小写 conventional 格式，不使用 emoji 或 AI 联名署名行。提交前先提出标题，正文中包含 `refs #123`。检查差异的范围和敏感信息后，只推送任务分支。

获准推送和创建 PR 后，先检查差异的范围和敏感信息，再推送内容完整相关的任务提交，并尽早创建关联议题的草稿 PR。托管 CI 可与本地验证和审查并行。列出待完成的检查，在本地验证和审查完成前保持草稿状态。不要宣称未完成的工作已经完成。最终审查、精确提交的 CI、合并和发布门禁全部保留。

PR 应包含范围、议题、实际命令、结果和剩余限制，并设置里程碑和标签。及时更新议题，区分本地测试与托管 CI。草稿可以请求审查，但不代表发布批准。指南修改也要经过 PR。

远程写入前核对 fetch 和 push 地址、`gh auth status`、目标仓库以及账号的实时权限。本地 Git 作者名不是权限证明。不要向上游仓库推送。只有任务要求且账号具有权限时才能合并或发布。创建 PR 不代表获准发布、移动标签或更改权限。

只有受审提交的所有必需检查成功后才能合并。缺失、等待、失败、取消或跳过的必需任务都会阻止合并；旧提交的结果不能沿用。不得绕过分支保护、关闭检查或使用管理员强制覆盖。合并后，核对合并 SHA 的默认分支 CI 和 [Wiki 发布](Wiki-Publication-zh-CN)，包括日志中的源 SHA。Wiki 无变化也可以是成功的空操作。

## 工程约定

- `AppState` 和 `PaneState` 必须能在没有 PTY 的情况下测试。终端句柄、异步任务和进程属于运行时对象。渲染前完成几何计算和状态修改；渲染只负责绘制。
- 每个 `apollo` 进程都自己运行共享状态，代码在 `src/server/` 和 `src/app/` 中，由 `src/engine.rs` 启动。所有窗口和命令必须一致的内容保存在 apollo-core 中。可行时将共享会话事实放在那里和公共 API 中。选择、侧栏布局、鼠标状态、浮层和绘制留在客户端。不要把预览或待处理的焦点请求当作键盘输入目标。
- 不要通过 SSH 上传程序。只有在引导式设置中，并且用户确认了确切的命令后，才能通过 SSH 安装 apollo-core。
- generation-1 编解码、枚举标签、测试样本摘要和方法结构不可变。新增 JSON 字段必须可选或具有字段专用默认值。不兼容改动要协商新方法或编解码。测试旧读取器和服务器，不得改写样本来掩盖不兼容。可选操作失败只能影响发起请求的客户端。
- 操作系统专属实现放在 `crates/apollo-app/src/platform/`，使用编译期条件。日志使用 `tracing` 的 `error!`、`info!` 或 `debug!`，并只写一段自己的文字；规则在 `src/logging.rs` 中，绕过它们的代码会让一个测试失败。生产代码避免 `unwrap()`，优先复用已有依赖、辅助函数和 UI 模式。
- 删除没有任何地方使用的代码。`just lint` 遇到这种代码会失败，`ghostty-vt` 中公开但无人使用的内容和没有用到的依赖也一样。`scripts/dead_code.py` 把两个 crate 当作一个程序来检查。如果只有某个系统或只有测试需要这段代码，请写 `expect(dead_code, reason = "...")`，或把名称列入该脚本的 `FOR_TESTS`。`allow(dead_code)` 只用于 `tests/support/` 中的辅助代码。
- 在渲染、布局、检测、PTY 和广播路径中，按事件、窗格和连接客户端计算工作量。展示操作避免 I/O 和终端锁，并保留隐藏窗格的提前返回。修改热点路径时，固定几何尺寸，用一个和至少 15 个有内容的窗格运行 `just bench-render-scale`，同时保留确定性正确性测试。`APOLLO_RENDER_PROF=<文件>` 每秒把绘制的次数和用时写入一个文件。
- 弹出窗口和覆盖窗格只属于一个窗口。它的终端带有标签 `tui.popup` 和 `tui.window`，不在布局中。窗口关闭时会结束它。窗口被强制终止后，由该 core 上的下一个 Apollo 进程结束它。绝不要在 `App::change_layout` 中启动这类程序，或其他只能运行一次的命令：如果其他进程同时修改了布局，这次修改会再运行一遍。
- 每个打开的窗口都在文档 `apollo.window.<id>` 中说明自己的状态。该文档只在它所用 core 的内存中，字段有 `shows`（终端）、`focused`、`used_ms`、`rings`、`off_for` 和 `expires_ms`。Apollo 应用写入相同的字段。`off_for` 列出智能体的种类，例如 `claude`：对这些智能体，该窗口既不发出声音，也不显示系统或终端通知。如果窗格由其他客户端创建或调整过大小，窗口在显示它之前绝不改变其大小。只有一个窗口为所有窗口发出提醒：在 `rings` 为真且 `off_for` 中没有该智能体种类的窗口中，选择有焦点的窗口；没有时选择最近使用的窗口。与 core 重新连接后，窗口在自己的文档重新写入 2 秒后才决定是否提醒，这样其他窗口也已恢复。
- 修改恢复或身份逻辑时，测试对抗性的工作区、标签和窗格状态，并使用已有不变量辅助函数。保存的别名不是进程或恢复命令：仅当智能体类型及已有原生会话引用与窗格中的实时证据匹配时才恢复。
- apollo-core 找出智能体，并用 crate `apollo-agents` 中的规则读取它们的屏幕。Apollo 从终端的记录中取得智能体及其状态。同一时间由一个窗口（租约 `windows` 的持有者）维护文档 `tui.agent.<terminal>`、名称，以及智能体如何重新启动（`src/app/leading.rs`）。规则请在 apollo-core 中修改。在这里，请在临时会话中测试真实的空闲、工作和阻塞转换。
- 关于智能体的一切都在 crate `apollo-agents` 中：智能体列表、如何找到它们、屏幕规则、钩子，以及它们如何恢复。它不读取文件，也不调用任何程序。`src/integration` 在本机上写入钩子，`src/detect` 向它提供进程。钩子只需要 apollo-core，不需要任何 Apollo 程序。见[智能体](https://github.com/apollo-dev-tools/apollo-core/wiki/Agents-zh-CN)。
- 插件的命令和钩子通过 apollo-core 的 crate `apollo-hooks` 运行。它的脚本在插件所在的电脑上运行它们，Apollo TUI 和 Apollo 应用都使用它。`src/plugin_hooks.rs` 把已安装插件的钩子交给它，`src/app/plugins_on_core.rs` 记下本进程做了什么。更改布局的进程在更改前记下事件，在更改后确认或撤销它们。如果 core 说过没有钩子需要这些事件，它就什么也不记。更改之后，它通过 core 本来就会发来的消息确认当时确实如此，否则这时再记下。窗口在 `src/app/hooks_beside.rs` 中做钩子的其余工作，在主循环之外按顺序进行。见[钩子](https://github.com/apollo-dev-tools/apollo-core/wiki/Hooks-zh-CN)。
- 智能体的会话以及它如何重新启动，只记录在其终端的标签上，由 core 决定谁保留会话。文档 `tui.agent.<terminal>` 只包含 Apollo TUI 自己需要的内容：智能体的种类和进程、它开始新会话的次数、它自己的标题、它的钩子以及它的启动。
- 保留第三方代码历史、许可证和声明。在 `vendor/libghostty-vt.patches.md` 中记录每个 libghostty-vt 补丁、原因、基线、验证和移除条件。更新第三方代码后，确认保留的补丁仍可反向应用。
- `THIRD-PARTY-NOTICES` 包含 `apollo` 内含的所有第三方代码的许可证原文。修改 `Cargo.lock` 后，运行 `just notices` 并提交该文件。文件过期时 CI 会失败。关于 Ghostty、Zig、Rust 和 cargo-zigbuild，见 `packaging/notices/README.md`。

## 目录与 crate 结构

Apollo 在仓库根目录使用虚拟 Cargo 工作区，在 `Cargo.toml` 中统一声明共享元数据和依赖，与 SonicTerm 的目录与 crate 约定保持一致：

- `crates/apollo-app/` — `apollo` 包（包含程序 `apollo`，以及 `src/`、`tests/`、`build.rs`）。操作系统专属代码放在 `crates/apollo-app/src/platform/`，单元测试和集成测试放在所属 crate 内。
- `apollo-layout`、`apollo-agents` 和 `apollo-hooks` 来自 crates.io，版本写在 `Cargo.toml` 中。它们的代码在 apollo-core 仓库中。它们是 Apollo TUI 和 Apollo 应用共用的布局、智能体知识和插件钩子，见[布局](https://github.com/apollo-dev-tools/apollo-core/wiki/Layout-zh-CN)、[智能体](https://github.com/apollo-dev-tools/apollo-core/wiki/Agents-zh-CN)和[钩子](https://github.com/apollo-dev-tools/apollo-core/wiki/Hooks-zh-CN)。先在那里修改，再更新这里的版本。
- `crates/ghostty-vt/` — 绑定内置 `libghostty-vt` 运行时的 `ghostty-vt` crate。
- `assets/`、`packaging/`、`schema/`、`skills/`、`scripts/`、`vendor/`、`wiki/` — 仓库级资源、内置组件的许可证文本、公共 API 模式、内置技能、维护与验收脚本、第三方源码及补丁、文档。`schema/apollo-methods.tsv` 列出 API 每个方法对应的命令和一个测试；新方法需要在其中加一行。
- 仅在有明确职责或依赖边界时才在 `crates/` 下新增 crate，不要人为拆分空壳 crate。根目录的 `install.sh` 和 `install.ps1` 继续作为面向用户的安装入口。

## 文档约定

`wiki/` 是唯一文档源。根目录 README 介绍 Apollo；`AGENTS.md` 是简短工作指南。计划、规格、审查和实验放在本地忽略文件中，不要另建受版本管理的文档树。

- 同时修改平铺的英文 `Page.md` 和简体中文 `Page-zh-CN.md`，保持标题深度、示例和事实一致。开头放双向语言链接。其他 Wiki 链接使用读者语言和不带 `.md` 的页面名。使用短句和等价的 Mermaid 图。
- 自动生成 `_Sidebar.md`、Home 导航和快捷键表，不要手动编辑。每种语言中每页只出现一次，英文展开、简体中文折叠，按读者任务分组。每个 Home 列出本语言的其他页面。
- 修改页面集合或标题后运行 `python3 scripts/check-wiki.py --write`，再运行 `python3 scripts/check-wiki.py`。修改导航或发布逻辑时，还要运行 `python3 -m unittest scripts.test_check_wiki` 和 `bash scripts/test-publish-wiki.sh`。
- 使用 `sh scripts/check-apollo-docs.sh` 检查 README；保留语言链接、根相对图片路径以及结尾的上游致谢。
- 已发布的 Wiki 镜像 `master` 上的 `wiki/`。不要直接编辑，也不要保存发布令牌。按 [Wiki 发布](Wiki-Publication-zh-CN)验证结果版本和侧栏两种语言中的代表性链接。

## 发布验证

新标签只能使用规范的 `vX.Y.Z`，例如 `v0.2.0`：三段十进制数字，无前导零、额外前缀或后缀。确认候选提交的[安装](Install-zh-CN)文档和发布工作流支持该格式，否则停止。不得重新指向标签，也不得更改历史标签、发行版本、校验和或下载地址。工作流试运行不是发布。

仅发布 `origin/master` 上已审查且该 SHA 所有必需检查成功的提交。使用 Apollo 工作流，不使用上游渠道。发布门禁与各平台构建并行运行；全部通过后才会发布。智能体规则在 apollo-core 仓库中测试。

验证二进制文件的标签、版本和内嵌身份。每个压缩包恰好包含对应平台的 `apollo`（Windows 上为 `apollo.exe`）、`LICENSE`、`NOTICE` 和 `THIRD-PARTY-NOTICES`，并列在 `SHA256SUMS` 中。CI 生成发行说明；不要另行跟踪或上传发行说明文件。其中依次有 `What's new`、`Downloads`、`Resolved issues`、`Changes since vX.Y.Z` 和 `Verification`。`What's new` 就是与标签同名的里程碑的描述：请在打标签之前写好，用浅显的句子，不加标题，并写明所需的 apollo-core 版本。任何一次查询失败都会中止发布。验证 GitHub Release 和附件后，才能报告已发布。

## 清理

任务结束时移除任务拥有的临时文件、构建输出、缓存和已停止进程。保留受版本管理的文件、用户文件、共享缓存和所有权不明的内容；不得为让工作树看似干净而大范围清理。

合并后拉取基础分支，检查 Git 状态、工作树和活跃会话。通过 PR 元数据确认 squash 或 rebase 合并，不能只看祖先关系。只移除干净、闲置且已合并的任务工作树和分支，再清理失效的工作树及远程跟踪引用。安全时返回更新后的基础分支。保留未提交或未合并的工作、stash、活跃会话及锁、无关文件和共享进程。报告删除了什么、保留了什么及原因；所有权或安全性不明时询问用户。

## 智能体入口

[AGENTS.md](https://github.com/apollo-dev-tools/apollo-tui/blob/master/AGENTS.md) 是简明智能体指南，并链接到这些详细约定。[CLAUDE.md](https://github.com/apollo-dev-tools/apollo-tui/blob/master/CLAUDE.md) 供 Claude Code 加载。[CONTRIBUTING.md](https://github.com/apollo-dev-tools/apollo-tui/blob/master/CONTRIBUTING.md) 说明如何提交改动。这些文件不会授予 GitHub 权限。
