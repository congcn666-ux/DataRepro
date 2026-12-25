# DataRepro 开发总清单

[项目总览](../../README.md) · [协作、换班与中断恢复](handoff.md) · [按功能或验收编号查任务](coverage.md) · [记录模板](records/TEMPLATE.md)

这是唯一的任务状态表。每行编号可打开对应的实现要求、验收标准和证据清单。全项目一次只由一个 Agent 推进一项任务，按编号顺序执行。换模型沿用分支和记录，优先核对未提交、未推送及未验证的工作。

**首次启动**　先做 [D0-01](D0.md#d0-01)，通过后依次做 [D0-02](D0.md#d0-02)、[D0-03](D0.md#d0-03)。每完成一个可复查步骤立即提交并推送。有实质改动时，持续编辑约 10 分钟或中断前先保存检查点。详见[接手规则](handoff.md)。

## 状态规则

- 勾选只代表验收完成。其余状态为待办、进行中、待验收、暂停、阻塞、返工或待启用。开工时将行末改成“进行中 · 分支 · 任务记录链接”。接力时在原记录追加现场和下一步。
- 检查直接前置、已开放范围与未完工作。前置依赖用于判断可执行性，不用于分派并行工作。外部条件缺失时标阻塞，按序转到可验证的下一项。返工需复查受影响的下游结果。
- 可选实验 D4-13 和扩展 D7 默认待启用。真实试点 D5-08、交互试用 D6-14 需要真实证据。缺条件可以继续独立实施，不能宣称对应里程碑已验收。

| 阶段 | 范围 | 任务数 | 发布条件 |
|---|---|---:|---|
| M1 | D0 至 D3 | 42 | D3-10 及其前置通过，声明验证到的适配范围 |
| M2 | D4 至 D5 | 23 | M1、D5-09、D5-08 均通过。启用预筛时加 D4-13 |
| M3 / V1 | D6 | 16 | M2、D6-16 和 D6-14 通过，安装验证有实测记录 |
| M4 | D7 | 5 | V1 通过且明确启用，D7-05 通过 |

## [D0　工程与接入试验](D0.md)

- [x] [D0-01](D0.md#d0-01) 建立可复测的工程骨架 · F01/F16 · 前置 无 · 基础/工程 · 已完成 · feat/d0-01-workspace · [记录](records/D0-01.md)
- [x] [D0-02](D0.md#d0-02) 独立编制 S0、S1 与手工预期 · F04/F08 · 前置 D0-01 · 验证/基准数据 · 已完成 · feat/d0-02-fixtures · [记录](records/D0-02.md)
- [x] [D0-03](D0.md#d0-03) 冻结首版接入与交付契约 · F05/F07/F16 · 前置 D0-01 · 契约/协议 · 已完成 · feat/d0-03-contracts · [记录](records/D0-03.md)
- [x] [D0-04](D0.md#d0-04) 试验导入器能否独立重放 · F05/F06 · 前置 D0-02、D0-03 · 接入/试验 · 已完成 · feat/d0-04-replay-probe · [记录](records/D0-04.md)
- [x] [D0-05](D0.md#d0-05) 确定接入范围和复现基线 · F01/F05/F16 · 前置 D0-04 · 集成/阶段验收 · 已完成 · feat/d0-05-baseline · [记录](records/D0-05.md)

## [D1　数据底座与规则](D1.md)

- [x] [D1-01](D1.md#d1-01) 创建、打开及迁移项目索引 · F01 · 前置 D0-05 · 存储/项目 · 已完成 · feat/d1-01-project-store · [记录](records/D1-01.md)
- [x] [D1-02](D1.md#d1-02) 管理草稿、冻结修订与复制运行 · F01 · 前置 D1-01 · 存储/项目 · 已完成 · feat/d1-02-revisions · [记录](records/D1-02.md)
- [x] [D1-03](D1.md#d1-03) 实现运行状态机与项目单写锁 · F01/F06 · 前置 D1-01 · 执行/生命周期 · 已完成 · feat/d1-03-lifecycle-lock · [记录](records/D1-03.md)
- [x] [D1-04](D1.md#d1-04) 建立命令路由和统一结果信封 · F16 · 前置 D1-01 · 入口/CLI · 已完成 · feat/d1-04-cli-envelope · [记录](records/D1-04.md)
- [x] [D1-05](D1.md#d1-05) 固定输入字节与来源标识 · F02 · 前置 D0-05 · 读取/输入 · 已完成 · feat/d1-05-input-intake · [记录](records/D1-05.md)
- [x] [D1-06](D1.md#d1-06) 流式解析 CSV 与逻辑行号 · F02 · 前置 D1-05 · 读取/CSV · 已完成 · feat/d1-06-csv-reader · [记录](records/D1-06.md)
- [x] [D1-07](D1.md#d1-07) 预检工作簿结构和不支持对象 · F02 · 前置 D1-05 · 读取/XLSX · 已完成 · feat/d1-07-xlsx-preflight · [记录](records/D1-07.md)
- [x] [D1-08](D1.md#d1-08) 保留单元格类型和原行坐标 · F02 · 前置 D1-07 · 读取/XLSX · 已完成 · feat/d1-08-xlsx-reader · [记录](records/D1-08.md)
- [x] [D1-09](D1.md#d1-09) 生成预览和全量风险统计 · F03 · 前置 D1-06、D1-08 · 分析/剖析 · 已完成 · feat/d1-09-profiler · [记录](records/D1-09.md)
- [x] [D1-10](D1.md#d1-10) 给出字段候选和业务键统计 · F03 · 前置 D1-09 · 分析/映射 · 已完成 · feat/d1-10-mapping-keys · [记录](records/D1-10.md)
- [x] [D1-11](D1.md#d1-11) 编译声明式比较契约 · F04 · 前置 D1-02、D1-10 · 规则/配置 · 已完成 · feat/d1-11-rules-compiler · [记录](records/D1-11.md)
- [x] [D1-12](D1.md#d1-12) 实现规范值和无歧义复合键 · F04 · 前置 D1-11 · 规则/类型 · 已完成 · feat/d1-12-canonical-values · [记录](records/D1-12.md)
- [x] [D1-13](D1.md#d1-13) 实现独立业务检查与容差 · F04 · 前置 D1-12 · 规则/断言 · 已完成 · feat/d1-13-assertions · [记录](records/D1-13.md)
- [x] [D1-14](D1.md#d1-14) 接入 inspect 和规则影响预演 · F03/F04/F16 · 前置 D1-04、D1-10、D1-13 · 入口/CLI · 已完成 · feat/d1-14-inspect-cli · [记录](records/D1-14.md)
- [x] [D1-15](D1.md#d1-15) 验收数据底座与规则回溯 · F01/F02/F03/F04/F16 · 前置 D1-03、D1-14 · 集成/阶段验收 · 已完成 · feat/d1-15-stage-acceptance · [记录](records/D1-15.md)

## [D2　离线快照比对](D2.md)

- [x] [D2-01](D2.md#d2-01) 接收离线结果并保留全部行 · F07 · 前置 D1-15 · 存储/快照 · 已完成 · feat/d2-01-snapshot-ingest · [记录](records/D2-01.md)
- [x] [D2-02](D2.md#d2-02) 验收并原子发布本地制品 · F07/F01 · 前置 D2-01 · 存储/发布 · 已完成 · feat/d2-02-artifact-publish · [记录](records/D2-02.md)
- [x] [D2-03](D2.md#d2-03) 隔离无效键与重复歧义组 · F08 · 前置 D2-02 · 比对/分类 · 已完成 · feat/d2-03-ambiguity-isolation · [记录](records/D2-03.md)
- [x] [D2-04](D2.md#d2-04) 按稳定键序归并快照 · F08 · 前置 D2-03 · 比对/归并 · 已完成 · feat/d2-04-stream-merge · [记录](records/D2-04.md)
- [x] [D2-05](D2.md#d2-05) 计算字段变化与允许项 · F08/F04 · 前置 D2-04 · 比对/字段 · 已完成 · feat/d2-05-field-diff-allowed · [记录](records/D2-05.md)
- [x] [D2-06](D2.md#d2-06) 持久化差异与分页查询 · F08 · 前置 D2-05 · 比对/查询 · 已完成 · feat/d2-06-diff-store-pagination · [记录](records/D2-06.md)
- [x] [D2-07](D2.md#d2-07) 开放双快照 compare 与退出码 · F08/F16 · 前置 D2-06 · 入口/CLI · 已完成 · feat/d2-07-compare-cli · [记录](records/D2-07.md)
- [x] [D2-08](D2.md#d2-08) 统一摘要模型和默认遮盖 · F15 · 前置 D2-06 · 报告/视图 · 已完成 · feat/d2-08-report-summary-masking · [记录](records/D2-08.md)
- [x] [D2-09](D2.md#d2-09) 导出离线 HTML 与 JSON · F15/F16 · 前置 D2-07、D2-08 · 报告/导出 · 已完成 · feat/d2-09-report-export · [记录](records/D2-09.md)
- [x] [D2-10](D2.md#d2-10) 实现历史索引与清理预览 · F01/F15 · 前置 D2-09 · 存储/历史 · 已完成 · feat/d2-10-history-cleanup · [记录](records/D2-10.md)
- [x] [D2-11](D2.md#d2-11) 测量离线对照的资源开销 · F08/F15 · 前置 D2-07、D2-09 · 验证/性能 · 已完成 · feat/d2-11-offline-benchmark · [记录](records/D2-11.md)
- [x] [D2-12](D2.md#d2-12) 验收可单独交付的离线工具 · F07/F08/F15/F16 · 前置 D2-10、D2-11 · 集成/阶段验收 · 已完成 · feat/d2-12-offline-acceptance · [记录](records/D2-12.md)

## [D3　双版本导入](D3.md)

- [x] [D3-01](D3.md#d3-01) 登记受信程序与构建指纹 · F05 · 前置 D2-12 · 接入/登记 · 已完成 · feat/d3-01-adapter-registry · [记录](records/D3-01.md)
- [x] [D3-02](D3.md#d3-02) 实现两种商品导入行为 · F05/F07 · 前置 D2-12 · 接入/样例 · 已完成 · feat/d3-02-product-adapters · [记录](records/D3-02.md)
- [x] [D3-03](D3.md#d3-03) 准备单次工作区与种子 · F06 · 前置 D3-01 · 执行/隔离 · 已完成 · feat/d3-03-invocation-workspace · [记录](records/D3-03.md)
- [x] [D3-04](D3.md#d3-04) 启动进程与有界诊断 · F06 · 前置 D3-03 · 执行/进程 · 已完成 · feat/d3-04-adapter-process · [记录](records/D3-04.md)
- [x] [D3-05](D3.md#d3-05) 实现超时、取消与进程树回收 · F06/F16 · 前置 D3-04 · 执行/进程 · 已完成 · feat/d3-05-process-tree · [记录](records/D3-05.md)
- [x] [D3-06](D3.md#d3-06) 验收真实提交清单 · F07 · 前置 D3-02 · 存储/接入 · 已完成 · feat/d3-06-commit-manifest · [记录](records/D3-06.md)
- [x] [D3-07](D3.md#d3-07) 检测接入稳定性及跨语言兼容 · F05/F06/F07 · 前置 D3-05、D3-06 · 接入/自检 · 已完成 · feat/d3-07-adapter-selfcheck · [记录](records/D3-07.md)
- [x] [D3-08](D3.md#d3-08) 串联双版本 compare · F05/F06/F07/F08/F16 · 前置 D3-07 · 执行/编排 · 已完成 · feat/d3-08-dual-compare · [记录](records/D3-08.md)
- [x] [D3-09](D3.md#d3-09) 接入 status、cancel 与失败报告 · F06/F15/F16 · 前置 D3-08 · 入口/运行控制 · 已完成 · feat/d3-09-status-cancel · [记录](records/D3-09.md)
- [x] [D3-10](D3.md#d3-10) 验证 M1 双模式发行候选 · F05/F06/F16 · 前置 D3-09 · 集成/阶段验收 · 已完成 · feat/d3-10-m1-acceptance · [记录](records/D3-10.md)

## [D4　差异定位与约简](D4.md)

- [x] [D4-01](D4.md#d4-01) 建立来源行追踪链 · F09 · 前置 D3-10 · 定位/证据 · 已完成 · feat/d4-01-source-trace · [记录](records/D4-01.md)
- [x] [D4-02](D4.md#d4-02) 冻结组合差异目标 · F09 · 前置 D4-01 · 定位/目标 · 已完成 · feat/d4-02-freeze-target · [记录](records/D4-02.md)
- [x] [D4-03](D4.md#d4-03) 重建保序候选文件 · F02/F10 · 前置 D3-10 · 读取/候选 · 已完成 · feat/d4-03-candidate-rebuild · [记录](records/D4-03.md)
- [x] [D4-04](D4.md#d4-04) 实现命中、未命中、未知三态判定 · F09/F10 · 前置 D4-02、D4-03 · 定位/判定 · 已完成 · feat/d4-04-three-state-verdict · [记录](records/D4-04.md)
- [x] [D4-05](D4.md#d4-05) 验证原件、重建整表与空表 · F10 · 前置 D4-04 · 定位/基线 · 已完成 · feat/d4-05-baseline-check · [记录](records/D4-05.md)
- [x] [D4-06](D4.md#d4-06) 实现分块删行搜索 · F10 · 前置 D4-04 · 算法/搜索 · 已完成 · feat/d4-06-chunk-search · [记录](records/D4-06.md)
- [x] [D4-07](D4.md#d4-07) 限制候选缓存的作用域 · F10 · 前置 D4-04 · 算法/缓存 · 已完成 · feat/d4-07-candidate-cache · [记录](records/D4-07.md)
- [x] [D4-08](D4.md#d4-08) 接入预算、取消和检查点 · F10/F11 · 前置 D4-05、D4-06、D4-07 · 执行/预算 · 已完成 · feat/d4-08-budget-checkpoint · [记录](records/D4-08.md)
- [x] [D4-09](D4.md#d4-09) 逐行复检与磁盘独立重放 · F10 · 前置 D4-08 · 算法/核验 · 已完成 · feat/d4-09-row-recheck · [记录](records/D4-09.md)
- [x] [D4-10](D4.md#d4-10) 保存事件流并从中断恢复 · F10/F11 · 前置 D4-08 · 执行/恢复 · 已完成 · feat/d4-10-event-recover · [记录](records/D4-10.md)
- [x] [D4-11](D4.md#d4-11) 公开目标选择、reduce 和事件模式 · F09/F10/F16 · 前置 D4-09、D4-10 · 入口/约简 · 已完成 · feat/d4-11-reduce-cli · [记录](records/D4-11.md)
- [x] [D4-12](D4.md#d4-12) 用小规模枚举检查约简性质 · F10 · 前置 D4-09 · 验证/算法 · 已完成 · feat/d4-12-reduce-enum · [记录](records/D4-12.md)
- [x] [D4-13](D4.md#d4-13) 可选实验，按受影响键预筛并回退 · F10 · 前置 D4-12 · 算法/预筛 · 已完成 · feat/d4-13-prescreen · [记录](records/D4-13.md)
- [x] [D4-14](D4.md#d4-14) 验收差异定位与可信停止 · F09/F10/F11/F16 · 前置 D4-11、D4-12 · 集成/阶段验收 · 已完成 · feat/d4-14-stage-acceptance · [记录](records/D4-14.md)

## [D5　回归案例与修复验证](D5.md)

- [x] [D5-01](D5.md#d5-01) 固化正向预期和禁止复发条件 · F13 · 前置 D4-14 · 案例/预期 · 已完成 · feat/d5-01-case-expectation · [记录](records/D5-01.md)
- [x] [D5-02](D5.md#d5-02) 封装可迁移的本地案例包 · F13 · 前置 D5-01 · 案例/打包 · 已完成 · feat/d5-02-case-pack · [记录](records/D5-02.md)
- [x] [D5-03](D5.md#d5-03) 执行缺陷版反证与 case 发布 · F13/F16 · 前置 D5-02 · 入口/案例 · 已完成 · feat/d5-03-case-publish · [记录](records/D5-03.md)
- [x] [D5-04](D5.md#d5-04) 实现修复版精简样本验证 · F14 · 前置 D5-03 · 复测/快速 · 已完成 · feat/d5-04-quick-verify · [记录](records/D5-04.md)
- [x] [D5-05](D5.md#d5-05) 比较原表并合并双范围结论 · F14 · 前置 D5-04 · 复测/全量 · 已完成 · feat/d5-05-full-verify · [记录](records/D5-05.md)
- [x] [D5-06](D5.md#d5-06) 接入 verify 并扩充报告 · F14/F15/F16 · 前置 D5-05 · 入口/复测 · 已完成 · feat/d5-06-verify-cli · [记录](records/D5-06.md)
- [x] [D5-07](D5.md#d5-07) 建立本地可重跑的 CI 流程 · F13/F16 · 前置 D5-06 · 交付/持续集成 · 已完成 · feat/d5-07-local-ci · [记录](records/D5-07.md)
- [ ] [D5-08](D5.md#d5-08) 真实导入器独立复现 · F05/F06/F07/F08/F09/F10/F13 · 前置 D5-06 · 验证/真实试点 · 阻塞 · [记录](records/D5-08.md)
- [x] [D5-09](D5.md#d5-09) 验收回归工具并判定 M2 状态 · F13/F14/F15/F16 · 前置 D5-07 · 集成/阶段验收 · 已完成 · test/d5-09-acceptance · [记录](records/D5-09.md)

## [D6　Windows 桌面与交付](D6.md)

- [x] [D6-01](D6.md#d6-01) 建立 Windows 桌面工程与测试入口 · F16 · 前置 D5-09 · 桌面/工程 · 已完成 · feat/d6-01-desktop · [记录](records/D6-01.md)
- [x] [D6-02](D6.md#d6-02) 建立 Tauri 命令与进度通道 · F11/F16 · 前置 D5-09 · 入口/桥接 · 已完成 · feat/d6-02-channel · [记录](records/D6-02.md)
- [x] [D6-03](D6.md#d6-03) 连接本机引擎和受限桌面桥 · F16 · 前置 D6-01、D6-02 · 桌面/Rust 后端 · 已完成 · feat/d6-03-inspect · [记录](records/D6-03.md)
- [x] [D6-04](D6.md#d6-04) 实现项目首页与三种入口 · F01/F15 · 前置 D6-03 · 桌面/项目 · 已完成 · feat/d6-04-projects · [记录](records/D6-04.md)
- [x] [D6-05](D6.md#d6-05) 实现输入预检和字段剖析页 · F02/F03 · 前置 D6-04 · 桌面/预检 · 已完成 · feat/d6-05-inspect-page · [记录](records/D6-05.md)
- [x] [D6-06](D6.md#d6-06) 实现规则编辑与草稿管理 · F04 · 前置 D6-05 · 桌面/规则 · 已完成 · feat/d6-06-rules · [记录](records/D6-06.md)
- [x] [D6-07](D6.md#d6-07) 实现适配器登记与运行中心 · F05/F06 · 前置 D6-04 · 桌面/执行 · 已完成 · feat/d6-07-run-center · [记录](records/D6-07.md)
- [x] [D6-08](D6.md#d6-08) 实现分页差异工作台与组合选择 · F08/F09 · 前置 D6-06、D6-07 · 桌面/差异 · 已完成 · feat/d6-08-diff-workbench · [记录](records/D6-08.md)
- [x] [D6-09](D6.md#d6-09) 绘制约简进度和候选明细 · F11 · 前置 D6-08 · 桌面/进度 · 已完成 · feat/d6-09-reduce-progress · [记录](records/D6-09.md)
- [x] [D6-10](D6.md#d6-10) 验证取消、重开与历史恢复 · F01/F06/F11 · 前置 D6-09 · 桌面/进度 · 已完成 · feat/d6-10-reduce-recovery · [记录](records/D6-10.md)
- [x] [D6-11](D6.md#d6-11) 实现案例库与修复对照页面 · F13/F14 · 前置 D6-08 · 桌面/案例 · 已完成 · feat/d6-11-case-verify · [记录](records/D6-11.md)
- [x] [D6-12](D6.md#d6-12) 实现历史报告与导出确认 · F15 · 前置 D6-04 · 桌面/导出 · 已完成 · feat/d6-12-report-export · [记录](records/D6-12.md)
- [x] [D6-13](D6.md#d6-13) 核对桌面、CLI、离线报告的一致性 · F11/F16 · 前置 D6-10、D6-11、D6-12 · 验证/三端 · 已完成 · feat/d6-13-consistency · [记录](records/D6-13.md)
- [ ] [D6-14](D6.md#d6-14) 验证键盘、缩放和新用户试用 · F11/F15 · 前置 D6-10、D6-11、D6-12 · 验证/交互 · 阻塞 · [记录](records/D6-14.md)
- [x] [D6-15](D6.md#d6-15) 封装 Windows x64 离线安装包 · F16 · 前置 D6-13 · 交付/安装包 · 已完成 · feat/d6-15-installer · [记录](records/D6-15.md)
- [x] [D6-16](D6.md#d6-16) 核对 V1 交付边界 · F11/F15/F16 · 前置 D6-15 · 集成/阶段验收 · 已完成 · feat/d6-16-v1-boundary · [记录](records/D6-16.md)

## [D7　样本替换与分享增强](D7.md)

- [x] [D7-01](D7.md#d7-01) 确定可替换字段与依赖保护 · F12 · 前置 D6-16 · 脱敏/策略 · 已完成 · feat/d7-01-replace-policy · [记录](records/D7-01.md)
- [x] [D7-02](D7.md#d7-02) 一致替换并重建纯数据文件 · F12 · 前置 D7-01 · 脱敏/副本 · 已完成 · feat/d7-02-sanitize-copy · [记录](records/D7-02.md)
- [x] [D7-03](D7.md#d7-03) 在副本上重新验证目标 · F12/F10 · 前置 D7-02 · 脱敏/核验 · 已完成 · feat/d7-03-sanitize-verify · [记录](records/D7-03.md)
- [x] [D7-04](D7.md#d7-04) 接入本地副本预览和导出 · F12/F15/F16 · 前置 D7-03 · 脱敏/导出 · 已完成 · feat/d7-04-sanitize-export · [记录](records/D7-04.md)
- [x] [D7-05](D7.md#d7-05) 验收分享增强与退化行为 · F12/F15 · 前置 D7-04 · 集成/阶段验收 · 已完成 · feat/d7-05-m4-acceptance · [记录](records/D7-05.md)
