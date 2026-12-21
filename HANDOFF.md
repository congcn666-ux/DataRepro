# DataRepro · 接手现场

**下一步**　在 `feat/d0-01-workspace` 完成含空格干净目录的 `cargo build --locked` 与 `cargo test --locked` 复测，补齐 [D0-01 记录](docs/tasks/records/D0-01.md) 并验收合入 `main`，随后进入 [D0-02](docs/tasks/D0.md#d0-02)。

| 核对项 | 最近一次已知现场 |
|---|---|
| 工作位置 | 分支 `feat/d0-01-workspace`（基于 `fea9fe5`），任务 [D0-01](docs/tasks/D0.md#d0-01) |
| 上次完成 | 已建立 4-crate Cargo workspace（`datarepro-core`/`app`/`infra`/`cli`）、`rust-toolchain.toml`、`Cargo.lock` 与 [开发说明](docs/dev.md) |
| 验证边界 | 已在仓库目录通过 `cargo fmt --all -- --check`、`cargo build --locked`、`cargo test --locked`（7 条全过）和 `cargo clippy --workspace --all-targets --locked -- -D warnings`；尚未完成独立含空格干净目录整仓构建测试 |
| 未完成或阻塞 | 无阻塞，无在途后台进程。待跑独立含空格目录复测并合入 `main` |
| 开工后的第一步 | 导出当前分支快照到含空格临时目录执行 `cargo build --locked` 和 `cargo test --locked`，核验通过后勾选 D0-01 并合并到 `main` |

## 换模型先核对

1. 看 `git status -sb`、`git worktree list`、`git branch -avv` 和 `git log -5 --oneline --decorate`，再查暂存、未暂存与未跟踪文件。联网时先核对 origin 并更新远端引用。
2. **本页随分支保存。** 若当前位于 main 而已有在途任务，先读任务分支的本页和记录。可用 `git show <分支>:HANDOFF.md` 只读核对。确认原会话停止写入后，在原工作区继续，不重开同一任务。
3. [总清单](docs/tasks/progress.md)维护验收状态，任务记录保留完整证据。若本页滞后，按工作区、提交和实际验证结果补正。先处理未推提交或中断的检查，再继续下一步。

## 维护方式

本页只留最近一次现场。切换任务、完成一步、遇到阻塞、开始长跑或换模型前，若现场有变化，更新上表和顶部下一步，附实际任务分支、记录链接、验证结果及待续操作。与本步改动一起提交并推送。不要为了回填本次提交号再做一次提交。

[项目工作约定](AGENTS.md) · [完整接力和 Git 规则](docs/tasks/handoff.md)
