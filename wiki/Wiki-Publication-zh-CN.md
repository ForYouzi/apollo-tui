# Wiki 发布

[English](Wiki-Publication)

## 唯一来源

仓库里的 `wiki/` 目录是 apollo 唯一的文档来源。每个页面由英文的 `<Page>.md` 和简体中文的 `<Page>-zh-CN.md` 组成，两者的标题层级大纲相同。请同时更新两个文件，并对照代码核实每一个事实。在浏览器里对 GitHub wiki 的修改会被下一次发布覆盖。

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

CI 会运行 `just maintenance-test`，其中包括检查器自身的测试，以及用检查器检查这个 wiki。
