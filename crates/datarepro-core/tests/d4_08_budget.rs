use std::cell::Cell;

use datarepro_core::candidate_cache::{CacheScope, CandidateCache};
use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::lifecycle::RunStatus;
use datarepro_core::reduce_budget::{
    check_before_dispatch, fingerprint_rows, run_budgeted_search, BudgetObservation, ReduceBudget,
    ReduceStopReason, DEFAULT_MAX_CANDIDATES, DEFAULT_SIDE_TIMEOUT_MS, DEFAULT_TOTAL_BUDGET_MS,
};

fn scope() -> CacheScope {
    CacheScope {
        original_digest: "orig-a".into(),
        writer: "csv-v1".into(),
        left_build: "adapter-a@1".into(),
        right_build: "adapter-b@1".into(),
        seed_digest: "seed-a".into(),
        target_digest: "target-a".into(),
        profile_digest: "rules-a".into(),
    }
}

fn hits_if_contains(required: &'static [u64]) -> impl FnMut(&[u64]) -> (CandidateVerdictKind, u64) {
    move |rows| {
        if required.iter().all(|row| rows.contains(row)) {
            (CandidateVerdictKind::Hit, 2)
        } else {
            (CandidateVerdictKind::Miss, 2)
        }
    }
}

#[test]
fn default_budget_is_200_candidates_10_minutes_and_30s_side() {
    let budget = ReduceBudget::default();
    assert_eq!(budget.max_candidates, DEFAULT_MAX_CANDIDATES);
    assert_eq!(budget.max_candidates, 200);
    assert_eq!(budget.total_budget_ms, DEFAULT_TOTAL_BUDGET_MS);
    assert_eq!(budget.total_budget_ms, 10 * 60 * 1000);
    assert_eq!(budget.side_timeout_ms, DEFAULT_SIDE_TIMEOUT_MS);
    assert_eq!(budget.side_timeout_ms, 30_000);
}

#[test]
fn dispatch_is_blocked_before_count_time_or_cancel() {
    let budget = ReduceBudget {
        max_candidates: 1,
        total_budget_ms: 100,
        side_timeout_ms: 30_000,
    };
    assert_eq!(
        check_before_dispatch(
            &budget,
            &BudgetObservation {
                used_candidates: 1,
                elapsed_ms: 0,
                cancelled: false,
            }
        ),
        Err(ReduceStopReason::CountExhausted)
    );
    assert_eq!(
        check_before_dispatch(
            &budget,
            &BudgetObservation {
                used_candidates: 0,
                elapsed_ms: 100,
                cancelled: false,
            }
        ),
        Err(ReduceStopReason::TimeExhausted)
    );
    assert_eq!(
        check_before_dispatch(
            &budget,
            &BudgetObservation {
                used_candidates: 0,
                elapsed_ms: 0,
                cancelled: true,
            }
        ),
        Err(ReduceStopReason::Cancelled)
    );
}

#[test]
fn f10_t03_one_candidate_keeps_checkpoint_without_claiming_minimal() {
    let mut cache = CandidateCache::default();
    let budget = ReduceBudget {
        max_candidates: 1,
        total_budget_ms: DEFAULT_TOTAL_BUDGET_MS,
        side_timeout_ms: DEFAULT_SIDE_TIMEOUT_MS,
    };
    let result = run_budgeted_search(
        &[1, 2, 3, 4],
        &scope(),
        &mut cache,
        budget,
        || 0,
        || false,
        hits_if_contains(&[2, 4]),
    );
    assert_eq!(result.dispatched, 1);
    assert_eq!(result.judgments, 1);
    assert_eq!(result.stop_reason, ReduceStopReason::CountExhausted);
    assert_eq!(result.status, RunStatus::Partial);
    assert!(result.checkpoint.verify_rows());
    assert_eq!(
        result.checkpoint.fingerprint,
        fingerprint_rows(&result.checkpoint.best_rows)
    );
    assert!(!result.checkpoint.success);
    assert!(!result.checkpoint.row_minimal);
    assert!(!result.checkpoint.independently_rechecked);
    assert_eq!(result.checkpoint.remaining_candidates, 0);
    assert!(!result.checkpoint.logs.is_empty());
}

#[test]
fn time_budget_stops_before_second_dispatch() {
    let mut cache = CandidateCache::default();
    let budget = ReduceBudget {
        max_candidates: 200,
        total_budget_ms: 50,
        side_timeout_ms: 30_000,
    };
    let calls = Cell::new(0_u64);
    let result = run_budgeted_search(
        &[1, 2, 3, 4],
        &scope(),
        &mut cache,
        budget,
        || {
            if calls.get() == 0 {
                0
            } else {
                50
            }
        },
        || false,
        |rows| {
            calls.set(calls.get() + 1);
            hits_if_contains(&[2, 4])(rows)
        },
    );
    assert_eq!(result.dispatched, 1);
    assert_eq!(calls.get(), 1);
    assert_eq!(result.stop_reason, ReduceStopReason::TimeExhausted);
    assert_eq!(result.status, RunStatus::Partial);
    assert!(result.checkpoint.verify_rows());
    assert!(!result.checkpoint.success);
    assert_eq!(result.checkpoint.remaining_ms, 0);
}

#[test]
fn cancel_stops_further_dispatch_and_keeps_last_hit() {
    let mut cache = CandidateCache::default();
    let budget = ReduceBudget::default();
    let cancelled = Cell::new(false);
    let result = run_budgeted_search(
        &[1, 2, 3, 4],
        &scope(),
        &mut cache,
        budget,
        || 0,
        || cancelled.get(),
        |rows| {
            cancelled.set(true);
            hits_if_contains(&[2, 4])(rows)
        },
    );
    assert_eq!(result.dispatched, 1);
    assert_eq!(result.stop_reason, ReduceStopReason::Cancelled);
    assert_eq!(result.status, RunStatus::Cancelled);
    assert!(result.checkpoint.verify_rows());
    assert!(!result.checkpoint.success);
    assert!(!result.checkpoint.row_minimal);
}

#[test]
fn finished_search_still_has_no_success_without_recheck() {
    let mut cache = CandidateCache::default();
    let result = run_budgeted_search(
        &[1, 2, 3, 4, 5, 6],
        &scope(),
        &mut cache,
        ReduceBudget::default(),
        || 0,
        || false,
        hits_if_contains(&[2, 5]),
    );
    assert_eq!(result.best_rows, vec![2, 5]);
    assert_eq!(result.stop_reason, ReduceStopReason::SearchFinished);
    assert_eq!(result.status, RunStatus::Completed);
    assert!(result.dispatched <= 200);
    assert!(result.checkpoint.verify_rows());
    assert_eq!(result.checkpoint.best_rows, vec![2, 5]);
    assert!(!result.checkpoint.success);
    assert!(!result.checkpoint.row_minimal);
}
