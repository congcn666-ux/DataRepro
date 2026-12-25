//! D4-13：可选实验，按受影响键预筛并回退（E07）与 06 规范三策略对照。

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use datarepro_core::candidate_cache::{CacheScope, CandidateCache};
use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::diff::DiffKind;
use datarepro_core::prescreen::{
    is_incomplete, run_budgeted_strategy_search, select_affected_key_rows, PrescreenOutcome,
    ReduceStrategy,
};
use datarepro_core::reduce_budget::{ReduceBudget, ReduceStopReason};
use datarepro_core::row_recheck::{recheck_rows, MinimalityKind};
use datarepro_core::source_trace::InputKeyRow;
use datarepro_core::target::{FrozenTarget, TargetBinding, TargetCondition};
use serde::Serialize;

const SEEDS: [u64; 5] = [20_260_101, 20_260_102, 20_260_103, 20_260_104, 20_260_105];
const SCALES: [usize; 3] = [100, 1_000, 10_000];

fn dummy_scope(tag: &str) -> CacheScope {
    CacheScope {
        original_digest: format!("sha256:orig-{tag}"),
        writer: "csv-v1".into(),
        left_build: "left@0.1.0".into(),
        right_build: "right@0.1.0".into(),
        seed_digest: "sha256:seed".into(),
        target_digest: format!("sha256:target-{tag}"),
        profile_digest: "sha256:profile".into(),
    }
}

fn independently_one_minimal<F>(candidate: &[u64], mut judge: F) -> bool
where
    F: FnMut(&[u64]) -> CandidateVerdictKind,
{
    if judge(candidate) != CandidateVerdictKind::Hit {
        return false;
    }
    candidate.iter().all(|row| {
        let remaining: Vec<u64> = candidate
            .iter()
            .copied()
            .filter(|item| item != row)
            .collect();
        judge(&remaining) != CandidateVerdictKind::Hit
    })
}

#[test]
fn e07_cross_row_cumulative_prescreen_misses_and_falls_back_to_full() {
    // 构造 30 行输入：第 5 行是另一键（累计前置行），第 22 行是目标受影响键（ACC-999）。
    // 仅保留目标键行（第 22 行）不能触发跨行累计故障，必须同时保留第 5 行与第 22 行。
    let input_rows: Vec<InputKeyRow> = (1..=30_u64)
        .map(|row| InputKeyRow {
            logical_row: row,
            physical_start_row: row + 1,
            physical_end_row: row + 1,
            origin_row: Some(row),
            key_token: Some(if row == 22 {
                "1;T:7:ACC-999".into()
            } else {
                format!("1;T:8:SKU-{row:04}")
            }),
        })
        .collect();

    let target = FrozenTarget {
        binding: TargetBinding {
            profile_digest: "sha256:p".into(),
            seed_digest: "sha256:s".into(),
        },
        conditions: vec![TargetCondition {
            kind: DiffKind::Modified,
            key_token: "1;T:7:ACC-999".into(),
            field: Some("amount".into()),
            left_canonical_value: Some("D:100".into()),
            right_canonical_value: Some("D:150".into()),
        }],
    };

    let prescreened = select_affected_key_rows(&input_rows, &target);
    assert_eq!(prescreened, vec![22]);

    let initial: Vec<u64> = (1..=30).collect();
    let judge = |rows: &[u64]| {
        if rows.contains(&5) && rows.contains(&22) {
            CandidateVerdictKind::Hit
        } else {
            CandidateVerdictKind::Miss
        }
    };

    let scope = dummy_scope("e07");
    let mut cache = CandidateCache::default();
    let result = run_budgeted_strategy_search(
        ReduceStrategy::PrescreenChunk,
        &initial,
        Some(&prescreened),
        &scope,
        &mut cache,
        ReduceBudget::default(),
        || 0,
        || false,
        |rows| (judge(rows), 2),
    );

    assert!(result.prescreen.enabled);
    assert_eq!(result.prescreen.outcome, PrescreenOutcome::FallbackMiss);
    assert_eq!(result.prescreen.verdict, Some(CandidateVerdictKind::Miss));
    assert!(result.prescreen.fell_back_to_full);
    assert_eq!(result.prescreen.starting_row_count, 30);
    assert_eq!(result.search.stop_reason, ReduceStopReason::SearchFinished);
    assert_eq!(result.search.best_rows, vec![5, 22]);

    let rechecked = recheck_rows(&result.search.best_rows, judge);
    assert_eq!(rechecked.minimality, MinimalityKind::Confirmed);
    assert_eq!(rechecked.best_rows, vec![5, 22]);
    assert!(independently_one_minimal(&rechecked.best_rows, judge));
}

#[test]
fn prescreen_unknown_verdict_falls_back_to_full_without_losing_target() {
    let initial: Vec<u64> = (1..=16).collect();
    let prescreened = vec![9_u64];
    let judge = |rows: &[u64]| {
        if rows == [9] {
            CandidateVerdictKind::Unknown
        } else if rows.contains(&4) && rows.contains(&9) {
            CandidateVerdictKind::Hit
        } else {
            CandidateVerdictKind::Miss
        }
    };
    let scope = dummy_scope("unknown-fallback");
    let mut cache = CandidateCache::default();
    let result = run_budgeted_strategy_search(
        ReduceStrategy::PrescreenChunk,
        &initial,
        Some(&prescreened),
        &scope,
        &mut cache,
        ReduceBudget::default(),
        || 0,
        || false,
        |rows| (judge(rows), 2),
    );

    assert_eq!(result.prescreen.outcome, PrescreenOutcome::FallbackUnknown);
    assert_eq!(
        result.prescreen.verdict,
        Some(CandidateVerdictKind::Unknown)
    );
    assert!(result.prescreen.fell_back_to_full);
    assert_eq!(result.search.best_rows, vec![4, 9]);
}

#[test]
fn default_chunk_strategy_records_prescreen_not_enabled() {
    let initial: Vec<u64> = (1..=12).collect();
    let scope = dummy_scope("disabled");
    let mut cache = CandidateCache::default();
    let result = run_budgeted_strategy_search(
        ReduceStrategy::Chunk,
        &initial,
        Some(&[3]),
        &scope,
        &mut cache,
        ReduceBudget::default(),
        || 0,
        || false,
        |rows| {
            (
                if rows.contains(&3) {
                    CandidateVerdictKind::Hit
                } else {
                    CandidateVerdictKind::Miss
                },
                2,
            )
        },
    );

    assert!(!result.prescreen.enabled);
    assert_eq!(result.prescreen.outcome, PrescreenOutcome::NotEnabled);
    assert!(!result.prescreen.fell_back_to_full);
    assert_eq!(result.search.best_rows, vec![3]);
}

#[derive(Debug, Clone, Copy)]
enum FaultShape {
    SingleRow,
    TwoRowSameKey,
    CrossRowCumulative,
    TimeoutInjected,
}

impl FaultShape {
    fn as_str(self) -> &'static str {
        match self {
            Self::SingleRow => "single_row",
            Self::TwoRowSameKey => "two_row_same_key",
            Self::CrossRowCumulative => "cross_row_cumulative",
            Self::TimeoutInjected => "timeout_injected",
        }
    }
}

#[derive(Debug, Serialize)]
struct RawSampleMeasurement {
    scale: usize,
    fault_shape: String,
    seed: u64,
    strategy: String,
    required_rows: Vec<u64>,
    prescreened_rows: Vec<u64>,
    prescreen_outcome: PrescreenOutcome,
    fell_back_to_full: bool,
    judgments: u64,
    process_launches: u64,
    cache_hits: u64,
    unknown_count: u64,
    elapsed_us: u128,
    stop_reason: ReduceStopReason,
    incomplete: bool,
    final_row_count: usize,
    target_preserved: bool,
}

#[derive(Debug, Serialize)]
struct StrategyScaleSummary {
    scale: usize,
    strategy: String,
    total_runs: usize,
    incomplete_runs: usize,
    incomplete_rate: f64,
    fallback_count: usize,
    timeout_unknown_total: u64,
    median_judgments: u64,
    max_judgments: u64,
    total_elapsed_us: u128,
}

#[derive(Debug, Serialize)]
struct BenchmarkArtifact {
    budget_max_candidates: u64,
    budget_total_ms: u64,
    scales: Vec<usize>,
    seeds: Vec<u64>,
    summaries: Vec<StrategyScaleSummary>,
    fallback_records: Vec<serde_json::Value>,
    timeout_records: Vec<serde_json::Value>,
    raw_measurements: Vec<RawSampleMeasurement>,
}

fn next_row(state: &mut u64, n: usize) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    ((*state >> 16) % (n as u64)) + 1
}

fn pick_distinct_rows(seed: u64, n: usize, count: usize) -> Vec<u64> {
    let mut state = seed ^ ((n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut picked = BTreeSet::new();
    while picked.len() < count {
        picked.insert(next_row(&mut state, n));
    }
    picked.into_iter().collect()
}

#[test]
fn benchmark_three_strategies_across_06_scales_and_five_seeds() {
    let budget = ReduceBudget::default(); // 200 candidates, 600_000 ms
    let shapes = [
        FaultShape::SingleRow,
        FaultShape::TwoRowSameKey,
        FaultShape::CrossRowCumulative,
        FaultShape::TimeoutInjected,
    ];
    let strategies = [
        ReduceStrategy::Rowwise,
        ReduceStrategy::Chunk,
        ReduceStrategy::PrescreenChunk,
    ];

    let mut raw_measurements = Vec::new();
    let mut fallback_records = Vec::new();
    let mut timeout_records = Vec::new();

    for &scale in &SCALES {
        let initial: Vec<u64> = (1..=scale as u64).collect();
        for &shape in &shapes {
            for &seed in &SEEDS {
                let (required, prescreened) = match shape {
                    FaultShape::SingleRow => {
                        let req = pick_distinct_rows(seed, scale, 1);
                        (req.clone(), req)
                    }
                    FaultShape::TwoRowSameKey => {
                        let req = pick_distinct_rows(seed ^ 0x1111, scale, 2);
                        (req.clone(), req)
                    }
                    FaultShape::CrossRowCumulative => {
                        // 两个不同键行共同触发；按受影响键预筛只命中第二行，必然遗漏累计行
                        let req = pick_distinct_rows(seed ^ 0x2222, scale, 2);
                        let pre = vec![req[1]];
                        (req, pre)
                    }
                    FaultShape::TimeoutInjected => {
                        let req = pick_distinct_rows(seed ^ 0x3333, scale, 2);
                        let pre = vec![req[0], req[1]];
                        (req, pre)
                    }
                };

                for &strategy in &strategies {
                    let scope = dummy_scope(&format!(
                        "{}-{}-{}-{}",
                        scale,
                        shape.as_str(),
                        seed,
                        strategy.as_str()
                    ));
                    let mut cache = CandidateCache::default();
                    let started = Instant::now();
                    let mut unknown_count = 0_u64;

                    let result = run_budgeted_strategy_search(
                        strategy,
                        &initial,
                        Some(&prescreened),
                        &scope,
                        &mut cache,
                        budget,
                        || started.elapsed().as_millis() as u64,
                        || false,
                        |rows| {
                            if matches!(shape, FaultShape::TimeoutInjected)
                                && rows.len() == scale / 2
                            {
                                unknown_count += 1;
                                return (CandidateVerdictKind::Unknown, 2);
                            }
                            let hit = required.iter().all(|row| rows.contains(row));
                            (
                                if hit {
                                    CandidateVerdictKind::Hit
                                } else {
                                    CandidateVerdictKind::Miss
                                },
                                2,
                            )
                        },
                    );
                    let elapsed_us = started.elapsed().as_micros();
                    let target_preserved = required
                        .iter()
                        .all(|row| result.search.best_rows.contains(row));
                    assert!(
                        target_preserved,
                        "策略 {} 在 scale={scale} shape={} seed={seed} 丢失目标",
                        strategy.as_str(),
                        shape.as_str()
                    );

                    // 跨行累计样例在启用预筛时必须触发回退并保持目标
                    if matches!(shape, FaultShape::CrossRowCumulative)
                        && strategy == ReduceStrategy::PrescreenChunk
                    {
                        assert!(result.prescreen.fell_back_to_full);
                        assert_eq!(result.prescreen.outcome, PrescreenOutcome::FallbackMiss);
                        assert_eq!(result.search.best_rows, required);
                        fallback_records.push(serde_json::json!({
                            "scale": scale,
                            "fault_shape": shape.as_str(),
                            "seed": seed,
                            "prescreened_rows": prescreened,
                            "required_rows": required,
                            "outcome": result.prescreen.outcome,
                            "final_rows": result.search.best_rows,
                            "judgments": result.search.judgments,
                        }));
                    }

                    if unknown_count > 0
                        || result.search.stop_reason != ReduceStopReason::SearchFinished
                    {
                        timeout_records.push(serde_json::json!({
                            "scale": scale,
                            "fault_shape": shape.as_str(),
                            "seed": seed,
                            "strategy": strategy.as_str(),
                            "unknown_count": unknown_count,
                            "stop_reason": result.search.stop_reason,
                            "judgments": result.search.judgments,
                            "final_row_count": result.search.best_rows.len(),
                        }));
                    }

                    raw_measurements.push(RawSampleMeasurement {
                        scale,
                        fault_shape: shape.as_str().into(),
                        seed,
                        strategy: strategy.as_str().into(),
                        required_rows: required.clone(),
                        prescreened_rows: prescreened.clone(),
                        prescreen_outcome: result.prescreen.outcome,
                        fell_back_to_full: result.prescreen.fell_back_to_full,
                        judgments: result.search.judgments,
                        process_launches: result.search.process_launches,
                        cache_hits: result.search.cache_hits,
                        unknown_count,
                        elapsed_us,
                        stop_reason: result.search.stop_reason,
                        incomplete: is_incomplete(result.search.status),
                        final_row_count: result.search.best_rows.len(),
                        target_preserved,
                    });
                }
            }
        }
    }

    // 汇总每个规模 × 策略的调用数、耗时与未完成率（包含所有超时/超预算样本）
    let mut summaries = Vec::new();
    for &scale in &SCALES {
        for &strategy in &strategies {
            let group: Vec<&RawSampleMeasurement> = raw_measurements
                .iter()
                .filter(|m| m.scale == scale && m.strategy == strategy.as_str())
                .collect();
            assert_eq!(group.len(), shapes.len() * SEEDS.len());
            let incomplete_runs = group.iter().filter(|m| m.incomplete).count();
            let fallback_count = group.iter().filter(|m| m.fell_back_to_full).count();
            let timeout_unknown_total: u64 = group.iter().map(|m| m.unknown_count).sum();
            let mut judgments: Vec<u64> = group.iter().map(|m| m.judgments).collect();
            judgments.sort_unstable();
            let median_judgments = judgments[judgments.len() / 2];
            let max_judgments = *judgments.last().unwrap();
            let total_elapsed_us: u128 = group.iter().map(|m| m.elapsed_us).sum();

            summaries.push(StrategyScaleSummary {
                scale,
                strategy: strategy.as_str().into(),
                total_runs: group.len(),
                incomplete_runs,
                incomplete_rate: (incomplete_runs as f64) / (group.len() as f64),
                fallback_count,
                timeout_unknown_total,
                median_judgments,
                max_judgments,
                total_elapsed_us,
            });
        }
    }

    // 验证：1000 行和 10000 行在 200 次候选预算下，rowwise 必然出现高未完成率；
    // chunk 与 prescreen_chunk 全部完成（0% 未完成率），且 prescreen_chunk 触发了全部 15 次跨行累计回退。
    let rowwise_1k = summaries
        .iter()
        .find(|s| s.scale == 1_000 && s.strategy == "rowwise")
        .unwrap();
    assert_eq!(rowwise_1k.incomplete_runs, 20);
    let chunk_10k = summaries
        .iter()
        .find(|s| s.scale == 10_000 && s.strategy == "chunk")
        .unwrap();
    assert_eq!(chunk_10k.incomplete_runs, 0);
    let pre_10k = summaries
        .iter()
        .find(|s| s.scale == 10_000 && s.strategy == "prescreen_chunk")
        .unwrap();
    assert_eq!(pre_10k.incomplete_runs, 0);
    assert_eq!(pre_10k.fallback_count, 5);
    assert_eq!(fallback_records.len(), 15);

    if let Ok(path) = std::env::var("DATAREPRO_WRITE_D4_13_BENCH") {
        let artifact = BenchmarkArtifact {
            budget_max_candidates: budget.max_candidates,
            budget_total_ms: budget.total_budget_ms,
            scales: SCALES.to_vec(),
            seeds: SEEDS.to_vec(),
            summaries,
            fallback_records,
            timeout_records,
            raw_measurements,
        };
        let out = PathBuf::from(path);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&out, serde_json::to_string_pretty(&artifact).unwrap()).unwrap();
    }
}
