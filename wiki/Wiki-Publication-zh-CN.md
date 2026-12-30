# Wiki 发布

[English](Wiki-Publication)

## 唯一来源

仓库里的 `wiki/` 目录是 apollo 唯一的文档来源。每个页面由英文的 `<Page>.md` 和简体中文的 `<Page>-zh-CN.md` 组成，两者的标题层级大纲相同。请同时更新两个文件，并对照代码核实每一个事实。在浏览器里对 GitHub wiki 的修改会被下一次发布覆盖。

侧栏默认展开英文、折叠简体中文。每种语言都分为用户手册和贡献指南，每个页面只在所属语言下出现一次。每页链接到对应译文；其他 Wiki 链接留在当前语言内，不带 `.md`。日常开发可先读英文，发布前核对两种语言。

导航是生成的，不要手写：整个 `_Sidebar.md`，以及每个 Home 页面上 `GENERATED: pages` 标记之间的列表。新增、重命名页面或修改页面标题后，运行 `python3 scripts/check-wiki.py --write`。

页面只能使用 `scripts/check-wiki.py` 接受的严格 Markdown 子集：

- 链接写成 `[text](Page)`、`[text](Page#anchor)`、`[text](#anchor)`，或者 `https://`、`http://`、`mailto:` 网址，且不带标题；
- 图片只能写成 `![alt](https://...)`；
- 不允许引用式链接或链接定义、转义的方括号、引用块、多反引号代码片段，以及代码之外的原始 HTML。只有 `_Sidebar.md` 使用 `details`、`summary` 和 `b` 标签。

## 本地检查

提交拉取请求之前运行：

```sh
python3 scripts/check-wiki.py --write
python3 scripts/check-wiki.py
python3 -m unittest scripts.test_check_wiki
bash scripts/test-publish-wiki.sh
```

如需重新生成两种语言快捷键页面中的默认 `[keys]` 表，请在仓库根目录运行以下命令。不设置 `APOLLO_WRITE_WIKI` 时，测试只检查页面，不会写入。

```sh
APOLLO_WRITE_WIKI=1 cargo test --locked --bin apollo default_keybinding_wiki_matches_config
```

CI 会运行 `just maintenance-test`，其中包括检查器自身的测试，以及用检查器检查这个 wiki。

## 发布

`.github/workflows/publish-wiki.yml` 在每次推送到 `master` 以及手动触发时运行；从其他引用手动触发的运行会被跳过。每次运行都检出 `ref: master`，记录 `publishing <sha>` 并发布这个最新提交，因此之后的运行或重跑都能修复失败的那次。只有 master 上的运行共享一个并发队列，运行之间从不互相取消。

```mermaid
flowchart TD
  merge["推送到 master，或在 master 上手动触发"] --> co["检出 ref: master；记录发布的 SHA"]
  other["从其他引用手动触发"] --> skipped["独立的并发组；作业被 if 跳过"]
  co --> chk["check-wiki.py"]
  chk -->|有错误| f1["作业失败；wiki 不变"]
  chk --> clone["git clone wiki 仓库；令牌只在单个进程的请求头里"]
  clone -->|wiki 还没有页面| f2["错误：先在网页上创建一次 Home 页面，再重跑"]
  clone --> pre["publish-wiki.sh 预检：普通文件；没有自带的 .git/info/attributes"]
  pre -->|被拒绝| f5["作业在任何写入之前失败"]
  pre --> mirror["镜像：中和属性；强制添加"]
  mirror -->|字节、页面集合或文件类型不同| f3["作业在推送之前失败"]
  mirror -->|changed=false| noop["成功，不推送"]
  mirror -->|changed=true| push["推送 HEAD:master"]
  push -->|克隆之后 wiki 有变动| f4["非快进推送失败；任何重跑都会重新同步"]
```

- 作业先运行 `python3 scripts/check-wiki.py`；失败时 wiki 保持不变。
- 它用短期有效的 `GITHUB_TOKEN` 克隆 `apollo-dev-tools/apollo-tui.wiki.git`。令牌只放在单个进程的 HTTP 请求头里，从不出现在网址或 `.git/config` 中；不使用任何长期凭据。
- `scripts/publish-wiki.sh` 镜像 `wiki/*.md` 这一组平铺的页面，因此重命名和删除都会同步过去。在写入任何内容之前，它会检查每个页面都是普通文件，并拒绝带有自己的 `.git/info/attributes` 的克隆。
- Git 属性和过滤器会被中和，每个提交的页面都必须与源文件逐字节相同，提交的页面集合也必须与源集合相同。
- 只有内容有变化时，它才提交 `Publish wiki from <sha>`，也只有这时才推送到 wiki 的 `master`。浏览器里的修改会被下一次发布覆盖。

## 首次设置

GitHub wiki 在有第一个页面之前没有 Git 仓库，也没有 API 可以创建它。仓库管理员需要做一次：

1. 在 Settings、General、Features 中启用 Wikis，并勾选 *Restrict editing to collaborators only*。
2. 在 Wiki 标签页里保存一个 `Home` 页面。

`apollo-dev-tools/apollo-tui` 已于 2026-12-03 完成这一步：wiki 的 `master` 已存在，发布工作流可以克隆它。

在此之前，克隆步骤会失败并给出这条说明。之后重跑失败的运行，或者运行 `gh workflow run publish-wiki.yml --ref master`；任何一次运行都会发布 master 当前的最新提交。

## 核实一次发布

每次合并后，用这次合并核对线上的 wiki。在仓库的最新克隆里运行下面的脚本，并把合并提交的 SHA 传给它，这个 SHA 可以用 `gh pr view <number> --json mergeCommit --jq .mergeCommit.oid` 取得。它选取这次合并的推送所触发的发布运行，而不是之后的手动触发；只有该运行成功、并且线上 wiki 的 Git 树恰好包含合并时 `wiki/` 里的那些 `*.md` 条目（路径、模式和 blob id 都相同）时，脚本才不会以 1 退出（`exit 1`）。它比较的是 Git 树而不是检出的文件，所以属性和换行符无法掩盖差异：

```bash
set -euo pipefail
merge_sha="$1"
runs="$(gh run list --workflow=publish-wiki.yml --event push --commit "$merge_sha" --limit 1 \
  --json databaseId,conclusion --jq '.[] | "\(.databaseId) \(.conclusion)"')"
if [ -z "$runs" ]; then echo "no push run of publish-wiki.yml for $merge_sha"; exit 1; fi
read -r run conclusion <<<"$runs"
if [ "$conclusion" != success ]; then echo "run $run concluded '$conclusion'"; exit 1; fi
want="$(git -c core.quotePath=false ls-tree -r "$merge_sha:wiki" | grep -E '\.md"?$' | LC_ALL=C sort || true)"
if [ -z "$want" ]; then echo "no wiki pages at $merge_sha; fetch it first"; exit 1; fi
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
git clone -q https://github.com/apollo-dev-tools/apollo-tui.wiki.git "$tmp/wiki"
live="$(git -c core.quotePath=false -C "$tmp/wiki" ls-tree -r HEAD | grep -E '\.md"?$' | LC_ALL=C sort || true)"
if ! diff <(printf '%s\n' "$want") <(printf '%s\n' "$live"); then
  echo "the live wiki's pages differ from wiki/ at $merge_sha (mode, blob or path)"; exit 1
fi
echo "the live wiki matches wiki/ at $merge_sha"
```

请在之后的推送改动 `wiki/` 之前运行它，否则 wiki 显示的是那个更新的提交。没有任何变化的运行会记录 `wiki already matches <sha>`，不会产生 wiki 提交，比较结果依然成立。最后打开线上的 wiki，点一些有代表性的英文和中文链接与锚点。
