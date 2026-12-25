//! 可选实验：按受影响键预筛并回退与三策略统一调度（D4-13，覆盖 E07）。
//!
//! 仅在显式启用 `ReduceStrategy::PrescreenChunk` 时运行预筛。
//! 预筛后先对预筛子集做完整判定：命中则从预筛子集启动分块约简；
//! 未命中、未知或预筛集为空时立即回退全表，保证跨行累计等隐性依赖不丢失目标。

use std::cell::Cell;

use serde::{Deserialize, Serialize};

use crate::candidate_cache::{CacheScope, CandidateCache};
use crate::candidate_verdict::CandidateVerdictKind;
use crate::chunk_search::{search_chunks_with_gate, GatedChunkSearchResult, SearchTrial};
use crate::lifecycle::RunStatus;
use crate::reduce_budget::{
    check_before_dispatch, remaining_candidates, remaining_ms, BudgetObservation,
    BudgetedSearchResult, ReduceBudget, ReduceCheckpoint, ReduceLogEntry, ReduceStopReason,
};
use crate::source_trace::InputKeyRow;
use crate::target::FrozenTarget;

/// 约简搜索策略。默认仍为 `Chunk`，预筛仅在显式指定 `PrescreenChunk` 时启用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReduceStrategy {
    #[default]
    Chunk,
    Rowwise,
    PrescreenChunk,
}

impl ReduceStrategy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chunk => "chunk",
            Self::Rowwise => "rowwise",
            Self::PrescreenChunk => "prescreen_chunk",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "chunk" => Some(Self::Chunk),
            "rowwise" => Some(Self::Rowwise),
            "prescreen_chunk" => Some(Self::PrescreenChunk),
            _ => None,
        }
    }
}

/// 预筛执行结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrescreenOutcome {
    /// 未启用预筛策略。
    NotEnabled,
    /// 按受影响键未筛出任何行，直接退回全表。
    EmptyPrescreenFallback,
    /// 预筛集与全表相同，无需额外缩减直接进入全表分块。
    FullTableNoop,
    /// 预筛后完整判定命中，从预筛子集启动分块约简。
    Accepted,
    /// 预筛后完整判定未命中，退回全表分块约简（例如跨行累计）。
    FallbackMiss,
    /// 预筛后完整判定为未知（超时/异常/漂移），退回全表分块约简。
    FallbackUnknown,
    /// 预筛判定派发前预算耗尽或被取消。
    StoppedBeforeCheck,
}

/// 预筛与回退分支记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrescreenRecord {
    pub enabled: bool,
    pub strategy: ReduceStrategy,
    pub outcome: PrescreenOutcome,
    pub original_row_count: usize,
    pub prescreened_rows: Vec<u64>,
    pub verdict: Option<CandidateVerdictKind>,
    pub fell_back_to_full: bool,
    pub starting_row_count: usize,
    pub reason: String,
}

impl PrescreenRecord {
    pub fn not_enabled(strategy: ReduceStrategy, original_row_count: usize) -> Self {
        Self {
            enabled: false,
            strategy,
            outcome: PrescreenOutcome::NotEnabled,
            original_row_count,
            prescreened_rows: Vec::new(),
            verdict: None,
            fell_back_to_full: false,
            starting_row_count: original_row_count,
            reason: "未启用按受影响键预筛".into(),
        }
    }
}

/// 按目标条件中的受影响键提取原始有序逻辑行号。
pub fn select_affected_key_rows(input_rows: &[InputKeyRow], target: &FrozenTarget) -> Vec<u64> {
    let mut selected = Vec::new();
    for row in input_rows {
        let Some(token) = row.key_token.as_deref() else {
            continue;
        };
        if target
            .conditions
            .iter()
            .any(|condition| condition.key_token == token)
        {
            selected.push(row.logical_row);
        }
    }
    selected.sort_unstable();
    selected.dedup();
    selected
}

/// 带派发门控的逐行删除搜索（与分块约简共享相同预算/取消语义）。
pub fn search_rowwise_with_gate<F, G>(
    initial: &[u64],
    mut judge: F,
    mut gate: G,
) -> GatedChunkSearchResult
where
    F: FnMut(&[u64]) -> CandidateVerdictKind,
    G: FnMut() -> bool,
{
    let mut best = initial.to_vec();
    let mut trials = Vec::new();
    let mut judgments = 0_u64;
    let mut stopped_early = false;

    if best.is_empty() {
        return GatedChunkSearchResult {
            result: crate::chunk_search::ChunkSearchResult {
                best_rows: best,
                trials,
                judgments,
            },
            stopped_early: false,
        };
    }

    loop {
        let mut accepted_any = false;
        let snapshot = best.clone();
        for row in snapshot {
            let candidate: Vec<u64> = best.iter().copied().filter(|item| *item != row).collect();
            if !gate() {
                stopped_early = true;
                break;
            }
            let verdict = judge(&candidate);
            judgments += 1;
            let accepted = verdict == CandidateVerdictKind::Hit && candidate.len() < best.len();
            trials.push(SearchTrial {
                rows: candidate.clone(),
                verdict,
                accepted,
            });
            if accepted {
                best = candidate;
                accepted_any = true;
                break;
            }
        }
        if stopped_early || !accepted_any || best.is_empty() {
            break;
        }
    }

    GatedChunkSearchResult {
        result: crate::chunk_search::ChunkSearchResult {
            best_rows: best,
            trials,
            judgments,
        },
        stopped_early,
    }
}

/// 带预筛记录的策略搜索结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrategySearchResult {
    pub search: BudgetedSearchResult,
    pub prescreen: PrescreenRecord,
}

/// 在预算、取消与缓存约束下按指定策略执行搜索。
///
/// 仅当 `strategy == ReduceStrategy::PrescreenChunk` 时使用 `prescreened_rows`。
/// 预筛判定失败（Miss/Unknown）或为空时自动退回全表 `initial` 执行分块搜索。
#[allow(clippy::too_many_arguments)]
pub fn run_budgeted_strategy_search<F, E, C>(
    strategy: ReduceStrategy,
    initial: &[u64],
    prescreened_rows: Option<&[u64]>,
    scope: &CacheScope,
    cache: &mut CandidateCache,
    budget: ReduceBudget,
    mut elapsed_ms: E,
    mut cancelled: C,
    mut run: F,
) -> StrategySearchResult
where
    F: FnMut(&[u64]) -> (CandidateVerdictKind, u64),
    E: FnMut() -> u64,
    C: FnMut() -> bool,
{
    let used = Cell::new(0_u64);
    let stop_reason = Cell::new(None::<ReduceStopReason>);
    let mut prefix_trials = Vec::new();
    let mut start_rows = initial.to_vec();
    let mut pre_stopped = false;

    let prescreen = match strategy {
        ReduceStrategy::Chunk | ReduceStrategy::Rowwise => {
            PrescreenRecord::not_enabled(strategy, initial.len())
        }
        ReduceStrategy::PrescreenChunk => {
            let filtered: Vec<u64> = prescreened_rows
                .unwrap_or(&[])
                .iter()
                .copied()
                .filter(|row| initial.contains(row))
                .collect();
            if filtered.is_empty() {
                PrescreenRecord {
                    enabled: true,
                    strategy,
                    outcome: PrescreenOutcome::EmptyPrescreenFallback,
                    original_row_count: initial.len(),
                    prescreened_rows: Vec::new(),
                    verdict: None,
                    fell_back_to_full: true,
                    starting_row_count: initial.len(),
                    reason: "按受影响键未筛出输入行，退回全表分块约简".into(),
                }
            } else if filtered == initial {
                PrescreenRecord {
                    enabled: true,
                    strategy,
                    outcome: PrescreenOutcome::FullTableNoop,
                    original_row_count: initial.len(),
                    prescreened_rows: filtered,
                    verdict: None,
                    fell_back_to_full: false,
                    starting_row_count: initial.len(),
                    reason: "预筛行集与全表一致，直接进入全表分块约简".into(),
                }
            } else {
                let observation = BudgetObservation {
                    used_candidates: used.get(),
                    elapsed_ms: elapsed_ms(),
                    cancelled: cancelled(),
                };
                match check_before_dispatch(&budget, &observation) {
                    Err(reason) => {
                        stop_reason.set(Some(reason));
                        pre_stopped = true;
                        PrescreenRecord {
                            enabled: true,
                            strategy,
                            outcome: PrescreenOutcome::StoppedBeforeCheck,
                            original_row_count: initial.len(),
                            prescreened_rows: filtered,
                            verdict: None,
                            fell_back_to_full: false,
                            starting_row_count: initial.len(),
                            reason: "预筛完整判定前预算耗尽或已取消".into(),
                        }
                    }
                    Ok(()) => {
                        let verdict = cache.judge(scope, &filtered, false, || run(&filtered));
                        used.set(used.get() + 1);
                        let accepted =
                            verdict == CandidateVerdictKind::Hit && filtered.len() < initial.len();
                        prefix_trials.push(SearchTrial {
                            rows: filtered.clone(),
                            verdict,
                            accepted,
                        });
                        match verdict {
                            CandidateVerdictKind::Hit => {
                                start_rows = filtered.clone();
                                PrescreenRecord {
                                    enabled: true,
                                    strategy,
                                    outcome: PrescreenOutcome::Accepted,
                                    original_row_count: initial.len(),
                                    prescreened_rows: filtered.clone(),
                                    verdict: Some(verdict),
                                    fell_back_to_full: false,
                                    starting_row_count: filtered.len(),
                                    reason: format!(
                                        "预筛行集（{} 行）完整判定命中，从预筛子集启动分块约简",
                                        filtered.len()
                                    ),
                                }
                            }
                            CandidateVerdictKind::Miss => PrescreenRecord {
                                enabled: true,
                                strategy,
                                outcome: PrescreenOutcome::FallbackMiss,
                                original_row_count: initial.len(),
                                prescreened_rows: filtered.clone(),
                                verdict: Some(verdict),
                                fell_back_to_full: true,
                                starting_row_count: initial.len(),
                                reason: format!(
                                    "预筛行集（{} 行）未命中目标（可能存在跨行累计依赖），已回退全表（{} 行）",
                                    filtered.len(),
                                    initial.len()
                                ),
                            },
                            CandidateVerdictKind::Unknown => PrescreenRecord {
                                enabled: true,
                                strategy,
                                outcome: PrescreenOutcome::FallbackUnknown,
                                original_row_count: initial.len(),
                                prescreened_rows: filtered.clone(),
                                verdict: Some(verdict),
                                fell_back_to_full: true,
                                starting_row_count: initial.len(),
                                reason: format!(
                                    "预筛行集（{} 行）判定未知（超时/异常/漂移），已回退全表（{} 行）",
                                    filtered.len(),
                                    initial.len()
                                ),
                            },
                        }
                    }
                }
            }
        }
    };

    let gated = if pre_stopped {
        GatedChunkSearchResult {
            result: crate::chunk_search::ChunkSearchResult {
                best_rows: start_rows.clone(),
                trials: Vec::new(),
                judgments: 0,
            },
            stopped_early: true,
        }
    } else {
        let judge = |rows: &[u64]| {
            let verdict = cache.judge(scope, rows, false, || run(rows));
            used.set(used.get() + 1);
            verdict
        };
        let gate = || {
            let observation = BudgetObservation {
                used_candidates: used.get(),
                elapsed_ms: elapsed_ms(),
                cancelled: cancelled(),
            };
            match check_before_dispatch(&budget, &observation) {
                Ok(()) => true,
                Err(reason) => {
                    stop_reason.set(Some(reason));
                    false
                }
            }
        };
        match strategy {
            ReduceStrategy::Rowwise => search_rowwise_with_gate(&start_rows, judge, gate),
            ReduceStrategy::Chunk | ReduceStrategy::PrescreenChunk => {
                search_chunks_with_gate(&start_rows, judge, gate)
            }
        }
    };

    let used_total = used.get();
    let mut trials = prefix_trials;
    trials.extend(gated.result.trials);
    let total_judgments = trials.len() as u64;

    let mut logs = Vec::with_capacity(trials.len());
    let mut best_rows = initial.to_vec();
    let mut checkpoint = ReduceCheckpoint::from_best(
        best_rows.clone(),
        logs.clone(),
        remaining_candidates(&budget, used_total),
        remaining_ms(&budget, elapsed_ms()),
    );
    let mut any_accepted = false;

    for (index, trial) in trials.iter().enumerate() {
        logs.push(ReduceLogEntry {
            call_id: format!("cand-{}", index + 1),
            rows: trial.rows.clone(),
            verdict: trial.verdict,
            accepted: trial.accepted,
        });
        if trial.accepted {
            any_accepted = true;
            best_rows = trial.rows.clone();
            checkpoint = ReduceCheckpoint::from_best(
                best_rows.clone(),
                logs.clone(),
                remaining_candidates(&budget, used_total),
                remaining_ms(&budget, elapsed_ms()),
            );
        }
    }

    if !any_accepted {
        checkpoint = ReduceCheckpoint::from_best(
            best_rows.clone(),
            logs.clone(),
            remaining_candidates(&budget, used_total),
            remaining_ms(&budget, elapsed_ms()),
        );
    } else {
        checkpoint.logs = logs;
        checkpoint.remaining_candidates = remaining_candidates(&budget, used_total);
        checkpoint.remaining_ms = remaining_ms(&budget, elapsed_ms());
    }

    let final_stop_reason = if gated.stopped_early {
        stop_reason
            .get()
            .unwrap_or(ReduceStopReason::CountExhausted)
    } else {
        ReduceStopReason::SearchFinished
    };
    let stats = cache.stats();

    StrategySearchResult {
        search: BudgetedSearchResult {
            best_rows: gated.result.best_rows,
            trials,
            judgments: total_judgments,
            dispatched: used_total,
            process_launches: stats.process_launches,
            cache_hits: stats.cache_hits,
            stop_reason: final_stop_reason,
            status: final_stop_reason.run_status(),
            checkpoint,
        },
        prescreen,
    }
}

/// 策略统计中区分“完成”与“部分完成/取消”的辅助检查。
pub fn is_incomplete(status: RunStatus) -> bool {
    status != RunStatus::Completed
}
