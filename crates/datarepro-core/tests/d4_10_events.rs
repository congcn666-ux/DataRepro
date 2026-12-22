use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::reduce_events::{
    best_payload, budget_payload, candidate_payload, ReduceEventKind, ReduceEventLog,
};

#[test]
fn sequence_increases_and_duplicate_does_not_deduct_budget_twice() {
    let mut log = ReduceEventLog::new("run_parent", 5);
    let first = log.append(
        ReduceEventKind::Candidate,
        candidate_payload(&[1, 2], CandidateVerdictKind::Miss),
    );
    log.append(ReduceEventKind::BestUpdated, best_payload(&[1, 2, 3]));
    log.append(ReduceEventKind::Budget, budget_payload(4, 1000));
    assert_eq!(first.seq, 1);
    assert_eq!(log.events()[1].seq, 2);
    assert_eq!(log.events()[2].seq, 3);
    assert_eq!(log.used_candidates(), 1);
    assert_eq!(log.remaining_candidates(), 4);
    assert_eq!(log.best_rows(), &[1, 2, 3]);

    assert!(!log.consume(&first));
    assert_eq!(log.used_candidates(), 1);
    assert_eq!(log.remaining_candidates(), 4);
    assert_eq!(log.events().len(), 3);
}

#[test]
fn cancel_and_terminal_keep_increasing_sequence() {
    let mut log = ReduceEventLog::new("run_parent", 2);
    log.append(
        ReduceEventKind::Candidate,
        candidate_payload(&[9], CandidateVerdictKind::Hit),
    );
    let cancel = log.append(ReduceEventKind::Cancel, serde_json::json!({}));
    let terminal = log.append(
        ReduceEventKind::Terminal,
        serde_json::json!({ "status": "cancelled" }),
    );
    assert_eq!(cancel.seq, 2);
    assert_eq!(terminal.seq, 3);
    assert_eq!(log.used_candidates(), 1);
}
