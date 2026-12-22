//! 约简预算、取消与检查点（D4-08，覆盖 F10-T03）。
//!
//! 默认 200 次候选判定、10 分钟总预算，单侧 30 秒。计数从搜索开始，基线不计入。
//! 每次派发前检查剩余次数、剩余时间和取消。未独立复验时没有成功标记，也不宣称逐行最小。
//! 核心不读取系统时钟，已用时间由调用方注入。

use std::cell::Cell;

use serde::{Deserialize, Serialize};

use crate::candidate_cache::{CacheScope, CandidateCache};
use crate::candidate_verdict::CandidateVerdictKind;
use crate::chunk_search::{search_chunks_with_gate, SearchTrial};
use crate::lifecycle::RunStatus;

/// 默认候选判定上限。
pub const DEFAULT_MAX_CANDIDATES: u64 = 200;
/// 默认总预算，毫秒。
pub const DEFAULT_TOTAL_BUDGET_MS: u64 = 10 * 60 * 1000;
/// 默认单侧导入超时，毫秒。
pub const DEFAULT_SIDE_TIMEOUT_MS: u64 = 30_000;

/// 一次约简的预算。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReduceBudget {
    pub max_candidates: u64,
    pub total_budget_ms: u64,
    pub side_timeout_ms: u64,
}

impl Default for ReduceBudget {
    fn default() -> Self {
        Self {
            max_candidates: DEFAULT_MAX_CANDIDATES,
            total_budget_ms: DEFAULT_TOTAL_BUDGET_MS,
            side_timeout_ms: DEFAULT_SIDE_TIMEOUT_MS,
        }
    }
}

/// 派发前观察到的预算现场。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetObservation {
    pub used_candidates: u64,
    pub elapsed_ms: u64,
    pub cancelled: bool,
}

/// 约简停止原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReduceStopReason {
    SearchFinished,
    CountExhausted,
    TimeExhausted,
    Cancelled,
}

impl ReduceStopReason {
    /// 预算耗尽为部分完成，取消为已取消，搜完但未复验仍只表示执行结束。
    pub fn run_status(self) -> RunStatus {
        match self {
            Self::SearchFinished => RunStatus::Completed,
            Self::CountExhausted | Self::TimeExhausted => RunStatus::Partial,
            Self::Cancelled => RunStatus::Cancelled,
        }
    }
}

/// 派发前检查。取消优先，其次次数，再次总时间。
pub fn check_before_dispatch(
    budget: &ReduceBudget,
    observation: &BudgetObservation,
) -> Result<(), ReduceStopReason> {
    if observation.cancelled {
        return Err(ReduceStopReason::Cancelled);
    }
    if observation.used_candidates >= budget.max_candidates {
        return Err(ReduceStopReason::CountExhausted);
    }
    if observation.elapsed_ms >= budget.total_budget_ms {
        return Err(ReduceStopReason::TimeExhausted);
    }
    Ok(())
}

/// 剩余候选次数。
pub fn remaining_candidates(budget: &ReduceBudget, used: u64) -> u64 {
    budget.max_candidates.saturating_sub(used)
}

/// 剩余总时间，毫秒。
pub fn remaining_ms(budget: &ReduceBudget, elapsed_ms: u64) -> u64 {
    budget.total_budget_ms.saturating_sub(elapsed_ms)
}

/// 行集指纹。核心用规范行序列，磁盘副本由基础设施改用文件摘要。
pub fn fingerprint_rows(rows: &[u64]) -> String {
    let mut fingerprint = String::from("rows");
    for row in rows {
        fingerprint.push(':');
        fingerprint.push_str(&row.to_string());
    }
    fingerprint
}

/// 一次候选日志。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReduceLogEntry {
    pub call_id: String,
    pub rows: Vec<u64>,
    pub verdict: CandidateVerdictKind,
    pub accepted: bool,
}

/// 最后命中检查点。未独立复验时成功标记和逐行最小均为假。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReduceCheckpoint {
    pub best_rows: Vec<u64>,
    pub fingerprint: String,
    pub logs: Vec<ReduceLogEntry>,
    pub remaining_candidates: u64,
    pub remaining_ms: u64,
    pub independently_rechecked: bool,
    pub row_minimal: bool,
    pub success: bool,
}

impl ReduceCheckpoint {
    /// 用当前最佳命中建立检查点。D4-08 不把复验结论写成成功。
    pub fn from_best(
        best_rows: Vec<u64>,
        logs: Vec<ReduceLogEntry>,
        remaining_candidates: u64,
        remaining_ms: u64,
    ) -> Self {
        let fingerprint = fingerprint_rows(&best_rows);
        Self {
            best_rows,
            fingerprint,
            logs,
            remaining_candidates,
            remaining_ms,
            independently_rechecked: false,
            row_minimal: false,
            success: false,
        }
    }

    /// 核对检查点行集与指纹一致。
    pub fn verify_rows(&self) -> bool {
        self.fingerprint == fingerprint_rows(&self.best_rows)
            && !self.success
            && !self.row_minimal
            && !self.independently_rechecked
    }
}

/// 带预算的分块搜索结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetedSearchResult {
    pub best_rows: Vec<u64>,
    pub trials: Vec<SearchTrial>,
    pub judgments: u64,
    pub dispatched: u64,
    pub process_launches: u64,
    pub cache_hits: u64,
    pub stop_reason: ReduceStopReason,
    pub status: RunStatus,
    pub checkpoint: ReduceCheckpoint,
}

/// 在预算、取消和缓存约束下做分块删行。每次判定前检查，命中后更新检查点。
pub fn run_budgeted_search<F, E, C>(
    initial: &[u64],
    scope: &CacheScope,
    cache: &mut CandidateCache,
    budget: ReduceBudget,
    mut elapsed_ms: E,
    mut cancelled: C,
    mut run: F,
) -> BudgetedSearchResult
where
    F: FnMut(&[u64]) -> (CandidateVerdictKind, u64),
    E: FnMut() -> u64,
    C: FnMut() -> bool,
{
    let used = Cell::new(0_u64);
    let stop_reason = Cell::new(None::<ReduceStopReason>);
    let mut logs = Vec::new();
    let mut best_rows = initial.to_vec();
    let mut checkpoint = ReduceCheckpoint::from_best(
        best_rows.clone(),
        logs.clone(),
        remaining_candidates(&budget, used.get()),
        remaining_ms(&budget, elapsed_ms()),
    );

    let gated = search_chunks_with_gate(
        initial,
        |rows| {
            let verdict = cache.judge(scope, rows, false, || run(rows));
            used.set(used.get() + 1);
            verdict
        },
        || {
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
        },
    );
    let used = used.get();

    for (index, trial) in gated.result.trials.iter().enumerate() {
        logs.push(ReduceLogEntry {
            call_id: format!("cand-{}", index + 1),
            rows: trial.rows.clone(),
            verdict: trial.verdict,
            accepted: trial.accepted,
        });
        if trial.accepted {
            best_rows = trial.rows.clone();
            checkpoint = ReduceCheckpoint::from_best(
                best_rows.clone(),
                logs.clone(),
                remaining_candidates(&budget, used),
                remaining_ms(&budget, elapsed_ms()),
            );
        }
    }

    if !gated.result.trials.iter().any(|trial| trial.accepted) {
        checkpoint = ReduceCheckpoint::from_best(
            best_rows.clone(),
            logs.clone(),
            remaining_candidates(&budget, used),
            remaining_ms(&budget, elapsed_ms()),
        );
    } else {
        checkpoint.logs = logs.clone();
        checkpoint.remaining_candidates = remaining_candidates(&budget, used);
        checkpoint.remaining_ms = remaining_ms(&budget, elapsed_ms());
    }

    let stop_reason = if gated.stopped_early {
        stop_reason
            .get()
            .unwrap_or(ReduceStopReason::CountExhausted)
    } else {
        ReduceStopReason::SearchFinished
    };
    let stats = cache.stats();
    BudgetedSearchResult {
        best_rows: gated.result.best_rows,
        trials: gated.result.trials,
        judgments: gated.result.judgments,
        dispatched: used,
        process_launches: stats.process_launches,
        cache_hits: stats.cache_hits,
        stop_reason,
        status: stop_reason.run_status(),
        checkpoint,
    }
}
