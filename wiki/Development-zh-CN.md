# 开发指南

[English](Development)

## 参与 Apollo 开发

AI 智能体与人类贡献者使用同一套流程。先查找已有议题，选择里程碑和标签，再在功能分支上开发。没有写权限的贡献者可以从自己的派生仓库提交拉取请求。目标仓库是 `ForYouzi/apollo-tui`，而不是上游项目。

## 验证改动

使用 `just test` 运行主要测试，用 `just check` 运行完整的本地检查。在 Unix 上，后者还会检查 Windows 目标，需要已安装的 SDK。交叉编译不能代替原生运行测试。改动涉及用户界面时，在临时会话中运行真实客户端。报告实际验证的提交、命令、结果，以及未运行的检查。

## 审查与合并

在拉取请求中关联议题。只有受审提交的所有必需检查都成功后才能合并。等待、缺失、失败、取消或跳过的必需任务都不算通过。再次推送后，旧提交的审查结果不能代替新提交的检查。合并后，核对合并提交的默认分支检查和 [Wiki 发布](Wiki-Publication-zh-CN)。

## 智能体入口

[AGENTS.md](https://github.com/ForYouzi/apollo-tui/blob/master/AGENTS.md) 是智能体指南的唯一规则来源。[CLAUDE.md](https://github.com/ForYouzi/apollo-tui/blob/master/CLAUDE.md) 供 Claude Code 加载该指南。[CONTRIBUTING.md](https://github.com/ForYouzi/apollo-tui/blob/master/CONTRIBUTING.md) 说明如何提交改动。这些文件不会授予 GitHub 权限。
