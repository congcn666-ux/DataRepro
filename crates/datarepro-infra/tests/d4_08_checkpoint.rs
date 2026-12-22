use std::fs;
use std::path::PathBuf;

use datarepro_core::candidate_cache::{CacheScope, CandidateCache};
use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::reduce_budget::{run_budgeted_search, ReduceBudget};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::reduce_checkpoint::{save_best_checkpoint, verify_best_checkpoint};

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("datarepro_d4_08_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn best_copy_can_be_verified_and_original_stays_unchanged() {
    let dir = temp_dir("copy");
    let original = dir.join("original.csv");
    fs::write(&original, "sku\n00123\n123\nP0001\nP0002\n").unwrap();
    let before = sha256_file_prefixed(&original).unwrap();

    let mut cache = CandidateCache::default();
    let scope = CacheScope {
        original_digest: before.clone(),
        writer: "csv-v1".into(),
        left_build: "a".into(),
        right_build: "b".into(),
        seed_digest: "seed".into(),
        target_digest: "target".into(),
        profile_digest: "rules".into(),
    };
    let result = run_budgeted_search(
        &[1, 2, 3, 4],
        &scope,
        &mut cache,
        ReduceBudget {
            max_candidates: 1,
            total_budget_ms: 600_000,
            side_timeout_ms: 30_000,
        },
        || 0,
        || false,
        |rows| {
            if rows.contains(&2) && rows.contains(&4) {
                (CandidateVerdictKind::Hit, 2)
            } else {
                (CandidateVerdictKind::Miss, 2)
            }
        },
    );
    assert_eq!(result.dispatched, 1);
    assert!(!result.checkpoint.success);

    let work = dir.join("work");
    let saved = save_best_checkpoint(
        &original,
        &work,
        &result.checkpoint,
        &CsvReadOptions::default(),
    )
    .unwrap();
    verify_best_checkpoint(&saved, &original, &CsvReadOptions::default()).unwrap();
    assert_eq!(sha256_file_prefixed(&original).unwrap(), before);
    assert!(saved.copy_path.exists());
    assert_ne!(saved.checkpoint.fingerprint, result.checkpoint.fingerprint);

    fs::write(&saved.copy_path, "sku\ntampered\n").unwrap();
    let err = verify_best_checkpoint(&saved, &original, &CsvReadOptions::default()).unwrap_err();
    assert!(err.to_string().contains("摘要") || err.to_string().contains("指纹"));
    let _ = fs::remove_dir_all(&dir);
}
