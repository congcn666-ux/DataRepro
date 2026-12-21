# DataRepro · 接手现场

**下一步**　[D1-03](docs/tasks/D1.md#d1-03) 已验收合入 `main`，接下来从 `main` 创建任务分支开始 [D1-04 建立命令路由和统一结果信封](docs/tasks/D1.md#d1-04)。

| 核对项 | 最近一次已知现场 |
|---|---|
| 工作位置 | `main`（`D0` 全部、`D1-01` 至 `D1-03` 已完成并合入），下一任务为 [D1-04](docs/tasks/D1.md#d1-04) |
| 上次完成 | 完成 [D1-03](docs/tasks/records/D1-03.md)：实现运行状态机（终态不可回写）与跨连接项目单写锁及崩溃恢复（F01-T03） |
| 验证边界 | 已通过 `cargo fmt --all -- --check`、`cargo test --locked`（28 条全过）和 `cargo clippy --workspace --all-targets --locked -- -D warnings` |
| 未完成或阻塞 | 无技术阻塞 |
| 开工后的第一步 | 从 `main` 建 `feat/d1-04-cli-envelope` 分支，引入 `clap` 建立 `datarepro` 命令路由（version/project/inspect/compare/report/reduce/case/verify/status/cancel）与统一 JSON 信封，未开放命令明确返回错误与退出码 2 |

## 换模型先核对

1. 看 `git status -sb`、`git worktree list`、`git branch -avv` 和 `git log -5 --oneline --decorate`，再查暂存、未暂存与未跟踪文件。联网时先核对 origin 并更新远端引用。
2. **本页随分支保存。** 若当前位于 main 而已有在途任务，先读任务分支的本页和记录。可用 `git show <分支>:HANDOFF.md` 只读核对。确认原会话停止写入后，在原工作区继续，不重开同一任务。
3. [总清单](docs/tasks/progress.md)维护验收状态，任务记录保留完整证据。若本页滞后，按工作区、提交和实际验证结果补正。先处理未推提交或中断的检查，再继续下一步。

## 维护方式

本页只留最近一次现场。切换任务、完成一步、遇到阻塞、开始长跑或换模型前，若现场有变化，更新上表和顶部下一步，附实际任务分支、记录链接、验证结果及待续操作。与本步改动一起提交并推送。不要为了回填本次提交号再做一次提交。

[项目工作约定](AGENTS.md) · [完整接力和 Git 规则](docs/tasks/handoff.md)
