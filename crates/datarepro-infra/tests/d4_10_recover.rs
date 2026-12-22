use std::fs;
use std::path::PathBuf;

use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::reduce_budget::ReduceCheckpoint;
use datarepro_core::reduce_events::{
    best_payload, budget_payload, candidate_payload, ReduceEventKind, ReduceEventLog,
};
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::reduce_recover::{
    append_event, read_last_verified_rows, recover_child, replay_events, save_parent_record,
    ParentReduceRecord,
};

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("datarepro_d4_10_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn checkpoint() -> ReduceCheckpoint {
    ReduceCheckpoint::from_best(vec![44, 799], Vec::new(), 12, 30_000)
}

#[test]
fn force_stop_keeps_verified_rows_and_recover_does_not_rewrite_parent() {
    let dir = temp_dir("recover");
    let events = dir.join("events.jsonl");
    let mut log = ReduceEventLog::new("run_parent", 20);
    let candidate = log.append(
        ReduceEventKind::Candidate,
        candidate_payload(&[44, 799], CandidateVerdictKind::Hit),
    );
    append_event(&events, &candidate).unwrap();
    append_event(&events, &candidate).unwrap();
    let best = log.append(ReduceEventKind::BestUpdated, best_payload(&[44, 799]));
    append_event(&events, &best).unwrap();
    let budget = log.append(ReduceEventKind::Budget, budget_payload(19, 50_000));
    append_event(&events, &budget).unwrap();

    save_parent_record(
        &dir,
        &ParentReduceRecord {
            run_id: "run_parent".into(),
            left_build: "adapter-a@1".into(),
            right_build: "adapter-b@1".into(),
            confirmed: true,
            checkpoint: checkpoint(),
        },
    )
    .unwrap();
    let parent_before = sha256_file_prefixed(&dir.join("parent.json")).unwrap();

    assert_eq!(read_last_verified_rows(&dir).unwrap(), vec![44, 799]);
    let replayed = replay_events(&events, "run_parent", 20).unwrap();
    assert_eq!(replayed.used_candidates(), 1);
    assert_eq!(replayed.remaining_candidates(), 19);

    let child = recover_child(&dir, "run_child", "adapter-a@1", "adapter-b@1", |_| {
        CandidateVerdictKind::Hit
    })
    .unwrap();
    assert_eq!(child.child_run_id, "run_child");
    assert_eq!(child.parent_run_id, "run_parent");
    assert_eq!(child.best_rows, vec![44, 799]);
    assert_eq!(
        sha256_file_prefixed(&dir.join("parent.json")).unwrap(),
        parent_before
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn build_change_or_failed_reverify_refuses_checkpoint() {
    let dir = temp_dir("reject");
    save_parent_record(
        &dir,
        &ParentReduceRecord {
            run_id: "run_parent".into(),
            left_build: "adapter-a@1".into(),
            right_build: "adapter-b@1".into(),
            confirmed: true,
            checkpoint: checkpoint(),
        },
    )
    .unwrap();

    let build_err = recover_child(&dir, "run_child", "adapter-a@2", "adapter-b@1", |_| {
        CandidateVerdictKind::Hit
    })
    .unwrap_err();
    assert!(build_err.to_string().contains("回到原件"));

    let verify_err = recover_child(&dir, "run_child", "adapter-a@1", "adapter-b@1", |_| {
        CandidateVerdictKind::Miss
    })
    .unwrap_err();
    assert!(verify_err.to_string().contains("回到原件"));
    let _ = fs::remove_dir_all(&dir);
}
