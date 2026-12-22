# 合成基准样本说明（S0、S1、S4）

本目录仅存放经审核、100% 合成、不含任何真实业务或客户数据的测试基准。所有独立预期均手工编制，不调用被测比较器推导。

## 生成方式与稳定种子

- 生成器实现：[crates/datarepro-infra/src/synthetic.rs](../../../crates/datarepro-infra/src/synthetic.rs)（纯 Rust SplitMix64 伪随机，整数分精确格式化，无浮点金额）
- 重建命令：`cargo run --locked -p datarepro-infra --example gen_synthetic_fixtures`
- 独立校验测试：`cargo test --locked -p datarepro-infra --test d0_02_fixtures`

| 样本族 | 种子 | 规模 | 关键行坐标（数据行 / 物理行） | 手工预期摘要 |
|---|---|---|---|---|
| S0 等价对照 | `20260001` | 10 行（左右列名不同、行序相反） | 数据第 1–10 行 / 物理第 2–11 行 | 10 相同键，0 新增，0 缺失，0 修改，仅 `updated_at` 忽略；改序不变 |
| S1 键冲突 | `20261221` | 1,000 行 | 数据第 44 行（物理第 45 行）为文本 `123`；数据第 799 行（物理第 800 行）为文本 `00123` | A=1,000 条，B=999 条；998 相同键，缺失 1（`00123`），修改 1（`123`，4 个业务字段变化） |
| S1-rev 相反顺序 | `20261221` | 1,000 行 | 数据第 44 行为 `00123`；数据第 799 行为 `123` | A=1,000 条，B=999 条；999 相同键，缺失 1（`00123`），修改 0（验证输入顺序对缺陷行为的影响） |
| S4 约简压力 | 手工 | 3 至 6 行 | 单行第 3 行；累计第 2 与第 5 行；局部解 `[1,2]` 与全局最少 `[6]`；空表命中 | 见 `s4/s4_expected.json`，不从待测约简器推导 |

## 文件清单

- `s0/s0_left.csv`、`s0/s0_right_reordered.csv`、`s0/s0_expected.json`
- `s1/s1_input.csv`、`s1/s1_output_a.csv`、`s1/s1_output_b.csv`、`s1/s1_expected.json`
- `s1/s1_input_reversed_conflict.csv`、`s1/s1_rev_output_a.csv`、`s1/s1_rev_output_b.csv`
- `s4/s4_single_row.csv`、`s4/s4_cumulative.csv`、`s4/s4_local_global.csv`、`s4/s4_empty.csv`、`s4/s4_expected.json`
