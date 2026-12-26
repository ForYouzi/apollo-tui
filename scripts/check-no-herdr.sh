#!/bin/sh
# Fail when the upstream name "herdr" appears outside the allowed places.
# Apollo is a renamed fork of herdr; only attribution, vendored upstream code,
# frozen wire fixtures and the one-time config copy may still name it.
set -eu
cd "$(dirname "$0")/.."

# Whole files that may name herdr.
allowed_files='^(LICENSE|NOTICE|vendor/.*|crates/apollo-app/tests/fixtures/endpoint-[a-z-]+-v1\.json|scripts/check-no-herdr\.sh|scripts/check-apollo-docs\.sh|scripts/test_check_apollo_docs\.py|scripts/test_vendor_portable_pty\.py)$'

# Exact lines that may name herdr anywhere else (fixed strings).
allowed_lines_file=$(mktemp "${TMPDIR:-/tmp}/check-no-herdr.XXXXXX")
trap 'rm -f "$allowed_lines_file"' EXIT HUP INT TERM
cat <<'LINES' >"$allowed_lines_file"
        run: sh scripts/check-no-herdr.sh
    sh scripts/check-no-herdr.sh
    expect(runs).toContain("sh scripts/check-no-herdr.sh");
- Work on Apollo, not on its upstream repository. Before a remote write, check the fetch **and push** URLs, `gh auth status`, the target repository and the authenticated account’s live GitHub permission. Never push to `herdrdev/herdr`. A local Git author name is not proof of permission.
**Upgrading from 0.1.x:** Apollo now keeps its config, sockets and sessions in `~/.config/apollo`, apart from herdr. The first start copies `~/.config/herdr/config.toml` there once and leaves herdr untouched. Sessions start fresh. Run `apollo integration install <agent>` again for each agent you use, so its hooks report to Apollo.
- **Side by side with herdr.** Apollo uses its own folder, sockets, environment variables (`APOLLO_*`) and hook files, so a herdr install keeps working next to it.
## Thanks, herdr
Apollo is a fork of [herdr](https://github.com/herdrdev/herdr). Read the [herdr docs](https://herdr.dev/docs/) for everything apollo does not change. It keeps herdr's [LICENSE](LICENSE); see [NOTICE](NOTICE) for what changed.
**从 0.1.x 升级：** Apollo 现在把配置、套接字和会话放在 `~/.config/apollo`，与 herdr 分开。首次启动时，会把 `~/.config/herdr/config.toml` 复制过去一次，不改动 herdr。会话重新开始。请对你使用的每个智能体重新运行 `apollo integration install <agent>`，让它的钩子向 Apollo 报告。
- **与 herdr 并存。** Apollo 使用自己的目录、套接字、环境变量（`APOLLO_*`）和钩子文件，同一台机器上的 herdr 可照常使用。
## 感谢 herdr
Apollo 是 [herdr](https://github.com/herdrdev/herdr) 的分支。apollo 没有改动的部分，请阅读 [herdr 文档](https://herdr.dev/zh-cn/docs/)。它保留了 herdr 的 [LICENSE](LICENSE)；改动见 [NOTICE](NOTICE)。
apollo reads `~/.config/apollo/config.toml` by default on macOS and Linux (`APOLLO_CONFIG_PATH` overrides it). Client looks go in its `[apollo.ui]` table. Apollo uses its own folders, sockets and environment variables, so a herdr install on the same machine keeps working.
在 macOS 和 Linux 上，apollo 默认读取 `~/.config/apollo/config.toml`（`APOLLO_CONFIG_PATH` 可以覆盖它）。客户端外观写在其中的 `[apollo.ui]` 表里。Apollo 使用自己的目录、套接字和环境变量，同一台机器上的 herdr 可照常使用。
Apollo keeps its config, sockets and sessions in `~/.config/apollo` and its state in `~/.local/state/apollo`. A herdr install on the same machine keeps working: Apollo uses its own folders, socket names, `APOLLO_*` environment variables and agent hook files. [Remote](Remote) uses the Apollo that is installed on the other machine. Apollo never uploads itself, and [installs itself there](Remote#add-a-machine) only after you confirm the command it shows.
Apollo 0.2.0 no longer shares herdr's folder. On the first `apollo` start, it copies `~/.config/herdr/config.toml` (or `$XDG_CONFIG_HOME/herdr/config.toml`) to `~/.config/apollo/config.toml` once, as a regular file, and leaves the herdr file untouched. If that file is a link, Apollo copies what it points to; update tools that generate it to write the Apollo path instead. Sessions start fresh, and nothing under `~/.config/herdr` is moved or deleted. When `APOLLO_CONFIG_PATH` is set, Apollo skips migration. On Windows without `XDG_CONFIG_HOME`, Apollo looks under `%APPDATA%`, or `%USERPROFILE%\AppData\Roaming` if `APPDATA` is unset, for both the old and new config directories.
Agent hooks installed by 0.1.x report to herdr names Apollo no longer reads. Run `apollo integration install <agent>` for each agent you use. This adds Apollo's own hook files next to any herdr hooks and never edits or removes herdr's.
- To roll back, save work, stop the same named listener again and keep its final files. Start the previous matching pair. Apollo 0.1.x used herdr's folder, so a 0.1.x pair does not see 0.2.0 sessions. Both read the v3 snapshot format. If you need the earlier state, restore the matching backed-up snapshot and history while the listener is stopped; doing so replaces changes made since the backup.
Apollo 把配置、套接字和会话放在 `~/.config/apollo`，把状态放在 `~/.local/state/apollo`。同一台机器上的 herdr 可照常使用：Apollo 有自己的目录、套接字名称、`APOLLO_*` 环境变量和智能体钩子文件。[远程连接](Remote-zh-CN)使用对方机器上已安装的 Apollo。Apollo 从不上传自己，并且只有在你确认它显示的命令后，才会[在那里安装自己](Remote-zh-CN#添加机器)。
Apollo 0.2.0 不再与 herdr 共用目录。首次启动 `apollo` 时，会把 `~/.config/herdr/config.toml`（或 `$XDG_CONFIG_HOME/herdr/config.toml`）作为普通文件复制到 `~/.config/apollo/config.toml`，只复制一次，不改动 herdr 的文件。如果该文件是链接，Apollo 会复制它指向的内容；请让生成它的工具改写 Apollo 的路径。会话重新开始，`~/.config/herdr` 下的内容不会被移动或删除。设置了 `APOLLO_CONFIG_PATH` 时，Apollo 跳过迁移。在 Windows 上，如果未设置 `XDG_CONFIG_HOME`，新旧配置目录都在 `%APPDATA%` 下查找；若也未设置 `APPDATA`，则使用 `%USERPROFILE%\AppData\Roaming`。
0.1.x 安装的智能体钩子报告给 Apollo 不再读取的 herdr 名称。请对你使用的每个智能体运行 `apollo integration install <agent>`。它会在 herdr 钩子旁添加 Apollo 自己的钩子文件，绝不编辑或删除 herdr 的钩子。
- 回滚时，先保存工作，再次停止同一个指定服务并保留其最终文件。切回上一对匹配的程序。Apollo 0.1.x 使用 herdr 的目录，因此 0.1.x 看不到 0.2.0 的会话。两者都读取 v3 快照格式。如需恢复之前的状态，请在服务停止时还原配套的快照和历史备份；这会替换备份之后的改动。
    // The frozen generation-1 wire value is the upstream name `"herdr"`
    #[serde(rename = "herdr", alias = "apollo")]
            "\"herdr\""
        for input in ["\"herdr\"", "\"apollo\""] {
            "herdr",
              "const": "herdr",
              "description": "The frozen generation-1 wire value is the upstream name `\"herdr\"`\n(see tests/fixtures/endpoint-method-shapes-v1.json); `\"apollo\"` is\naccepted as input. Users only ever see `apollo`.",
              "default": "herdr"
    /// A config copied from herdr on first start may still say `"herdr"`.
    #[serde(alias = "herdr")]
            // A config copied from herdr on first start may use `[ui.toast.herdr]`.
            #[serde(alias = "herdr")]
delivery = "herdr"
[ui.toast.herdr]
/// The herdr name of the config dir, used only to find a config to copy once.
const LEGACY_DIR_NAME: &str = "herdr";
/// Marker that records a finished one-time copy from the herdr config.
const MIGRATION_MARKER: &str = ".migrated-from-herdr";
/// The herdr config this user would have, resolved like [`config_dir`].
/// On the first default `apollo` launch, copy the herdr config into Apollo's
        Ok(true) => tracing::info!(from = %source.display(), "copied the herdr config into Apollo"),
        Err(err) => tracing::warn!(err = %err, "could not copy the herdr config"),
/// later writes by Apollo never reach the herdr file. The copy goes through a
        let source = root.join("herdr/config.toml");
        // Writing Apollo's copy never changes the herdr side.
        std::fs::write(&source, "theme = \"herdr\"\n").unwrap();
        assert!(!super::migrate_config_file(&root.join("herdr/config.toml"), &dest_dir).unwrap());
/// Prefix of the stock herdr pane environment; see [`apply_pane_launch_env`].
const STOCK_ENV_PREFIX: &str = "HERDR_";
    // A stock herdr running next to Apollo exports its own pane identity. Its
    fn pane_launch_env_drops_inherited_stock_herdr_identity() {
        for key in ["HERDR_ENV", "HERDR_PANE_ID", "HERDR_SOCKET_PATH"] {
        base = r'herdr 0\.9\.5 ' if version.startswith('0.1.') else ''
        self.payload = {role: data.replace(f'{VERSION} ('.encode(), b'0.1.3 (herdr 0.9.5 ') for role, data in current.items()}
                assets=[{'name': name} for name in (names if apollo else ['SHA256SUMS', 'herdr-linux-x86_64'])])
    let existing = hooks.join(CLAUDE_HOOK_INSTALL_NAME.replace("apollo-", "herdr-"));
LINES

status=0
for file in $(git ls-files -co --exclude-standard); do
    [ -f "$file" ] || continue
    printf '%s\n' "$file" | grep -Eq "$allowed_files" && continue
    grep -Iqi 'herdr' "$file" 2>/dev/null || continue
    hits=$(grep -ni 'herdr' "$file" | while IFS= read -r hit; do
        line=${hit#*:}
        grep -Fxq -e "$line" -- "$allowed_lines_file" || printf '%s\n' "$hit"
    done)
    if [ -n "$hits" ]; then
        printf '%s\n' "$hits" | sed "s#^#$file:#" >&2
        status=1
    fi
done
if [ "$status" -ne 0 ]; then
    echo 'check-no-herdr: the name "herdr" appears outside the allowlist (see scripts/check-no-herdr.sh)' >&2
fi
exit "$status"
