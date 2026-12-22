use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::chunk_search::{search_chunks, split_chunks};

fn hits_if_contains(required: &'static [u64]) -> impl FnMut(&[u64]) -> CandidateVerdictKind {
    move |rows| {
        if required.iter().all(|row| rows.contains(row)) {
            CandidateVerdictKind::Hit
        } else {
            CandidateVerdictKind::Miss
        }
    }
}

fn accepted_lengths(result: &datarepro_core::chunk_search::ChunkSearchResult) -> Vec<usize> {
    result
        .trials
        .iter()
        .filter(|trial| trial.accepted)
        .map(|trial| trial.rows.len())
        .collect()
}

fn assert_strictly_decreasing(lengths: &[usize]) {
    for pair in lengths.windows(2) {
        assert!(pair[1] < pair[0], "accepted lengths {lengths:?}");
    }
}

#[test]
fn split_chunks_keeps_order_and_near_equal_sizes() {
    assert_eq!(
        split_chunks(&[1, 2, 3, 4, 5], 2),
        vec![vec![1, 2, 3], vec![4, 5]]
    );
    assert_eq!(
        split_chunks(&[1, 2, 3, 4, 5], 3),
        vec![vec![1, 2], vec![3, 4], vec![5]]
    );
}

#[test]
fn noncontiguous_two_rows_are_kept() {
    let initial = [1, 2, 3, 4, 5, 6];
    let result = search_chunks(&initial, hits_if_contains(&[2, 5]));
    assert_eq!(result.best_rows, vec![2, 5]);
    assert_strictly_decreasing(&accepted_lengths(&result));
    assert!(result.judgments > 0);
}

#[test]
fn odd_row_count_still_reduces() {
    let initial = [1, 2, 3, 4, 5];
    let result = search_chunks(&initial, hits_if_contains(&[1, 5]));
    assert_eq!(result.best_rows, vec![1, 5]);
    assert_strictly_decreasing(&accepted_lengths(&result));
}

#[test]
fn already_minimal_rows_are_not_dropped() {
    let initial = [4, 9];
    let result = search_chunks(&initial, hits_if_contains(&[4, 9]));
    assert_eq!(result.best_rows, vec![4, 9]);
    assert!(accepted_lengths(&result).is_empty());
}

#[test]
fn one_of_several_feasible_rows_is_kept() {
    let initial = [1, 2, 3];
    let result = search_chunks(&initial, |rows| {
        if rows.contains(&1) || rows.contains(&2) {
            CandidateVerdictKind::Hit
        } else {
            CandidateVerdictKind::Miss
        }
    });
    assert_eq!(result.best_rows.len(), 1);
    assert!(result.best_rows[0] == 1 || result.best_rows[0] == 2);
    assert_strictly_decreasing(&accepted_lengths(&result));
}

#[test]
fn unknown_does_not_update_best_or_loop_forever() {
    let initial = [1, 2, 3, 4];
    let mut seen = 0_u32;
    let result = search_chunks(&initial, |rows| {
        seen += 1;
        if rows.contains(&2) && rows.contains(&3) {
            if rows.len() == 4 {
                CandidateVerdictKind::Hit
            } else if rows.len() == 3 {
                CandidateVerdictKind::Unknown
            } else {
                CandidateVerdictKind::Miss
            }
        } else {
            CandidateVerdictKind::Miss
        }
    });
    assert_eq!(result.best_rows, vec![1, 2, 3, 4]);
    assert!(result.trials.iter().all(|trial| !trial.accepted));
    assert!(result
        .trials
        .iter()
        .any(|trial| trial.verdict == CandidateVerdictKind::Unknown));
    assert!(seen < 40);
}

#[test]
fn single_row_tries_empty_table() {
    let result = search_chunks(&[7], |_| CandidateVerdictKind::Hit);
    assert!(result.best_rows.is_empty());
    assert_eq!(result.trials.last().unwrap().rows, Vec::<u64>::new());
}
