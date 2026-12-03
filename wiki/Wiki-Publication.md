# Wiki Publication

[简体中文](Wiki-Publication-zh-CN)

## Source of truth

The `wiki/` folder in the repository is the only documentation source for apollo. Each page is an English `<Page>.md` and a Simplified Chinese `<Page>-zh-CN.md` with the same heading-depth outline. Update both files together and check every fact against the code. Browser edits to the GitHub wiki are overwritten by the next publish.

Navigation is generated, not written by hand: all of `_Sidebar.md`, and the list between the `GENERATED: pages` markers on each Home page. After adding, renaming or retitling a page, run `python3 scripts/check-wiki.py --write`.

Pages use the strict Markdown subset that `scripts/check-wiki.py` accepts:

- links are `[text](Page)`, `[text](Page#anchor)`, `[text](#anchor)`, or an `https://`, `http://` or `mailto:` URL, with no title;
- images are `![alt](https://...)` only;
- no reference-style links or definitions, escaped brackets, blockquotes, multi-backtick code spans, or raw HTML outside code. Only `_Sidebar.md` uses the `details`, `summary` and `b` tags.

## Local checks

Run these before opening a pull request:

```sh
python3 scripts/check-wiki.py --write
python3 scripts/check-wiki.py
python3 -m unittest scripts.test_check_wiki
bash scripts/test-publish-wiki.sh
```

`just maintenance-test`, which CI runs, includes the checker's tests and a run of the checker on this wiki.
