# DataRepro · 接手现场

**下一步**　已按用户指示完成公开前安全审查、双语开源门面（[README.md](README.md) / [README.zh-CN.md](README.zh-CN.md)）、完整双许可（[LICENSE-MIT](LICENSE-MIT) / [LICENSE-APACHE](LICENSE-APACHE)）、开源配套文档（[CHANGELOG.md](CHANGELOG.md)、[CONTRIBUTING.md](CONTRIBUTING.md)）、最新 Windows x64 离线安装包与独立 CLI 重打验机（`D6_15_ALL_VERIFIED`），并准备公开仓库与发布 `v0.1.0` GitHub Release。技术边界仍如实标注两项外部验证项（[D5-08](docs/tasks/records/D5-08.md) 与 [D6-14](docs/tasks/records/D6-14.md)）。

## 换模型先核对

1. 看 `git status -sb`、`git worktree list`、`git branch -avv` 和 `git log -5 --oneline --decorate`，再查暂存、未暂存与未跟踪文件。联网时先核对 origin 并更新远端引用。
2. **本页随分支保存。** 若当前位于 main 而已有在途任务，先读任务分支的本页和记录。可用 `git show <分支>:HANDOFF.md` 只读核对。确认原会话停止写入后，在原工作区继续，不重开同一任务。
3. [总清单](docs/tasks/progress.md)维护验收状态，任务记录保留完整证据。若本页滞后，按工作区、提交和实际验证结果补正。先处理未推提交或中断的检查，再继续下一步。

## 维护方式

本页只留最近一次现场。切换任务、完成一步、遇到阻塞、开始长跑或换模型前，若现场有变化，更新上表和顶部下一步，附实际任务分支、记录链接、验证结果及待续操作。与本步改动一起提交并推送。不要为了回填本次提交号再做一次提交。

[项目工作约定](AGENTS.md) · [完整接力和 Git 规则](docs/tasks/handoff.md)
