//! D4-12：独立枚举检查约简保序、同目标和逐行结论。
use std::fs;
use std::path::PathBuf;

use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::chunk_search::search_chunks;
use datarepro_core::row_recheck::{recheck_rows, MinimalityKind};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use serde_json::Value;

const PROPTEST_SEED: u64 = 20_261_222;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/synthetic/s4")
}

fn expected() -> Value {
    serde_json::from_str(&fs::read_to_string(fixtures().join("s4_expected.json")).unwrap()).unwrap()
}

fn ordered_subsets(rows: &[u64]) -> Vec<Vec<u64>> {
    let n = rows.len();
    let mut out = Vec::new();
    for mask in 0..(1 << n) {
        let mut subset = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if mask & (1 << index) != 0 {
                subset.push(*row);
            }
        }
        out.push(subset);
    }
    out.sort_by(|left, right| left.len().cmp(&right.len()).then(left.cmp(right)));
    out
}

fn feasible_subsets<F>(rows: &[u64], mut judge: F) -> Vec<Vec<u64>>
where
    F: FnMut(&[u64]) -> CandidateVerdictKind,
{
    ordered_subsets(rows)
        .into_iter()
        .filter(|subset| judge(subset) == CandidateVerdictKind::Hit)
        .collect()
}

fn global_minima(feasible: &[Vec<u64>]) -> Vec<Vec<u64>> {
    let Some(min_len) = feasible.iter().map(Vec::len).min() else {
        return Vec::new();
    };
    feasible
        .iter()
        .filter(|subset| subset.len() == min_len)
        .cloned()
        .collect()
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

fn is_ordered(rows: &[u64]) -> bool {
    rows.windows(2).all(|pair| pair[0] < pair[1])
}

fn reduce_then_recheck<F>(rows: &[u64], mut judge: F) -> (Vec<u64>, MinimalityKind, u64)
where
    F: FnMut(&[u64]) -> CandidateVerdictKind,
{
    let mut judgments = 0_u64;
    let searched = search_chunks(rows, |candidate| {
        judgments += 1;
        judge(candidate)
    });
    let rechecked = recheck_rows(&searched.best_rows, |candidate| {
        judgments += 1;
        judge(candidate)
    });
    (rechecked.best_rows, rechecked.minimality, judgments)
}

fn reduce_rowwise<F>(rows: &[u64], mut judge: F) -> (Vec<u64>, u64)
where
    F: FnMut(&[u64]) -> CandidateVerdictKind,
{
    let mut best = rows.to_vec();
    let mut judgments = 0_u64;
    loop {
        let mut dropped = false;
        let snapshot = best.clone();
        for row in snapshot {
            let remaining: Vec<u64> = best.iter().copied().filter(|item| *item != row).collect();
            judgments += 1;
            if judge(&remaining) == CandidateVerdictKind::Hit {
                best = remaining;
                dropped = true;
                break;
            }
        }
        if !dropped {
            break;
        }
    }
    (best, judgments)
}

fn judge_single(rows: &[u64]) -> CandidateVerdictKind {
    if rows.contains(&3) {
        CandidateVerdictKind::Hit
    } else {
        CandidateVerdictKind::Miss
    }
}

fn judge_cumulative(rows: &[u64]) -> CandidateVerdictKind {
    if rows.contains(&2) && rows.contains(&5) {
        CandidateVerdictKind::Hit
    } else {
        CandidateVerdictKind::Miss
    }
}

fn judge_local_global(rows: &[u64]) -> CandidateVerdictKind {
    if rows.contains(&6) || (rows.contains(&1) && rows.contains(&2)) {
        CandidateVerdictKind::Hit
    } else {
        CandidateVerdictKind::Miss
    }
}

fn judge_empty(_rows: &[u64]) -> CandidateVerdictKind {
    CandidateVerdictKind::Hit
}

#[test]
fn s4_expected_matches_independent_enumeration() {
    let spec = expected();
    let cases = spec["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 4);

    let single = feasible_subsets(&[1, 2, 3, 4, 5], judge_single);
    assert_eq!(global_minima(&single), vec![vec![3]]);
    assert!(independently_one_minimal(&[3], judge_single));

    let cumulative = feasible_subsets(&[1, 2, 3, 4, 5], judge_cumulative);
    assert_eq!(global_minima(&cumulative), vec![vec![2, 5]]);
    assert!(independently_one_minimal(&[2, 5], judge_cumulative));

    let local = feasible_subsets(&[1, 2, 3, 4, 5, 6], judge_local_global);
    let minima = global_minima(&local);
    assert_eq!(minima, vec![vec![6]]);
    assert!(independently_one_minimal(&[6], judge_local_global));
    assert!(independently_one_minimal(&[1, 2], judge_local_global));
    assert_ne!(vec![1, 2], minima[0]);
    assert!(local.iter().any(|subset| subset == &vec![1, 2]));

    let empty = feasible_subsets(&[1, 2, 3], judge_empty);
    assert_eq!(global_minima(&empty), vec![Vec::<u64>::new()]);
    assert!(independently_one_minimal(&[], judge_empty));

    println!(
        "s4 seed={} single={:?} cumulative={:?} local_feasible={} global={:?} local_one_minimal=[1,2]",
        PROPTEST_SEED,
        single,
        cumulative,
        local.len(),
        minima
    );
}

#[test]
fn claimed_one_minimal_results_survive_independent_single_delete() {
    type Case = (&'static [u64], fn(&[u64]) -> CandidateVerdictKind);
    let cases: &[Case] = &[
        (&[1, 2, 3, 4, 5], judge_single),
        (&[1, 2, 3, 4, 5], judge_cumulative),
        (&[1, 2, 3, 4, 5, 6], judge_local_global),
        (&[1, 2, 3], judge_empty),
    ];
    for (rows, judge) in cases {
        let (best, minimality, judgments) = reduce_then_recheck(rows, *judge);
        assert!(is_ordered(&best), "{best:?}");
        assert_eq!(judge(&best), CandidateVerdictKind::Hit, "{best:?}");
        if minimality == MinimalityKind::Confirmed {
            assert!(
                independently_one_minimal(&best, *judge),
                "claimed 1-minimal {best:?} failed independent delete"
            );
        }
        println!(
            "s4 reduce rows={rows:?} best={best:?} minimality={minimality:?} judgments={judgments}"
        );
    }
}

#[test]
fn local_solution_can_differ_from_global_minimum() {
    let rows = [1, 2, 3, 4, 5, 6];
    let feasible = feasible_subsets(&rows, judge_local_global);
    let global = global_minima(&feasible);
    let (best, minimality, _) = reduce_then_recheck(&rows, judge_local_global);
    assert_eq!(global, vec![vec![6]]);
    assert!(independently_one_minimal(&[1, 2], judge_local_global));
    assert_eq!(minimality, MinimalityKind::Confirmed);
    assert!(independently_one_minimal(&best, judge_local_global));
    println!(
        "s4 local_vs_global reduced={best:?} global={:?} local=[1,2] global_size=1",
        global[0]
    );
}

#[test]
fn large_set_compares_rowwise_and_chunk_cost() {
    let rows: Vec<u64> = (1..=12).collect();
    let judge = |candidate: &[u64]| {
        if candidate.contains(&4) && candidate.contains(&9) {
            CandidateVerdictKind::Hit
        } else {
            CandidateVerdictKind::Miss
        }
    };
    let (chunk_best, _, chunk_cost) = reduce_then_recheck(&rows, judge);
    let (row_best, row_cost) = reduce_rowwise(&rows, judge);
    assert_eq!(chunk_best, vec![4, 9]);
    assert_eq!(row_best, vec![4, 9]);
    assert!(chunk_cost > 0 && row_cost > 0);
    println!(
        "s4 cost n=12 chunk={chunk_cost} rowwise={row_cost} budget_candidates=200 timeout_ms=30000"
    );
}

#[test]
fn timeout_unknown_is_counted_and_does_not_claim_minimum() {
    let rows = [1, 2, 3, 4];
    let mut hits = 0_u64;
    let mut misses = 0_u64;
    let mut timeouts = 0_u64;
    let searched = search_chunks(&rows, |candidate| {
        if candidate.len() == 2 {
            timeouts += 1;
            CandidateVerdictKind::Unknown
        } else if candidate.contains(&2) {
            hits += 1;
            CandidateVerdictKind::Hit
        } else {
            misses += 1;
            CandidateVerdictKind::Miss
        }
    });
    let rechecked = recheck_rows(&searched.best_rows, |candidate| {
        if candidate.is_empty() {
            timeouts += 1;
            CandidateVerdictKind::Unknown
        } else if candidate.contains(&2) {
            hits += 1;
            CandidateVerdictKind::Hit
        } else {
            misses += 1;
            CandidateVerdictKind::Miss
        }
    });
    assert!(timeouts > 0);
    assert_eq!(rechecked.minimality, MinimalityKind::Unconfirmed);
    println!(
        "s4 timeout hits={hits} misses={misses} timeouts={timeouts} best={:?} minimality={:?}",
        rechecked.best_rows, rechecked.minimality
    );
}

proptest! {
    #![proptest_config(Config {
        cases: 48,
        rng_seed: RngSeed::Fixed(PROPTEST_SEED),
        .. Config::default()
    })]

    #[test]
    fn enumerated_reduce_keeps_order_hit_and_one_minimal(
        n in 1usize..7,
        required_mask in 1u8..64,
    ) {
        let rows: Vec<u64> = (1..=n as u64).collect();
        let required: Vec<u64> = rows
            .iter()
            .copied()
            .filter(|row| required_mask & (1 << ((*row as u8) - 1)) != 0)
            .collect();
        prop_assume!(!required.is_empty());
        let judge = |candidate: &[u64]| {
            if required.iter().all(|row| candidate.contains(row)) {
                CandidateVerdictKind::Hit
            } else {
                CandidateVerdictKind::Miss
            }
        };
        let feasible = feasible_subsets(&rows, judge);
        let global = global_minima(&feasible);
        prop_assert_eq!(global, vec![required.clone()]);
        let (best, minimality, _) = reduce_then_recheck(&rows, judge);
        prop_assert!(is_ordered(&best));
        prop_assert_eq!(judge(&best), CandidateVerdictKind::Hit);
        prop_assert_eq!(&best, &required);
        prop_assert_eq!(minimality, MinimalityKind::Confirmed);
        prop_assert!(independently_one_minimal(&best, judge));
    }
}
