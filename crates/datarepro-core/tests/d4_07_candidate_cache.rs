use datarepro_core::candidate_cache::{CacheScope, CandidateCache};
use datarepro_core::candidate_verdict::CandidateVerdictKind;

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

#[test]
fn same_candidate_revisit_does_not_launch() {
    let mut cache = CandidateCache::default();
    let scope = scope();
    let first = cache.judge(&scope, &[2, 5], false, || (CandidateVerdictKind::Hit, 2));
    let second = cache.judge(&scope, &[2, 5], false, || {
        panic!("相同候选再次访问不应启动导入器")
    });
    assert_eq!(first, CandidateVerdictKind::Hit);
    assert_eq!(second, CandidateVerdictKind::Hit);
    let stats = cache.stats();
    assert_eq!(stats.logical_judgments, 2);
    assert_eq!(stats.cache_hits, 1);
    assert_eq!(stats.process_launches, 2);
}

#[test]
fn seed_or_rule_change_unknown_and_recheck_must_rerun() {
    let mut cache = CandidateCache::default();
    let base = scope();
    cache.judge(&base, &[1, 2], false, || (CandidateVerdictKind::Miss, 2));

    let mut new_seed = base.clone();
    new_seed.seed_digest = "seed-b".into();
    let mut launches = 0;
    cache.judge(&new_seed, &[1, 2], false, || {
        launches += 1;
        (CandidateVerdictKind::Hit, 2)
    });
    assert_eq!(launches, 1);

    let mut new_rules = base.clone();
    new_rules.profile_digest = "rules-b".into();
    cache.judge(&new_rules, &[1, 2], false, || {
        launches += 1;
        (CandidateVerdictKind::Hit, 2)
    });
    assert_eq!(launches, 2);

    cache.judge(&base, &[9], false, || {
        launches += 1;
        (CandidateVerdictKind::Unknown, 2)
    });
    cache.judge(&base, &[9], false, || {
        launches += 1;
        (CandidateVerdictKind::Unknown, 2)
    });
    assert_eq!(launches, 4);

    cache.judge(&base, &[1, 2], true, || {
        launches += 1;
        (CandidateVerdictKind::Miss, 2)
    });
    assert_eq!(launches, 5);

    let stats = cache.stats();
    assert_eq!(stats.logical_judgments, 6);
    assert_eq!(stats.cache_hits, 0);
    assert_eq!(stats.process_launches, 12);
}

#[test]
fn disabled_cache_never_reuses_or_hits() {
    let mut cache = CandidateCache::disabled();
    let scope = scope();
    assert!(!cache.enabled());
    let mut launches = 0;
    cache.judge(&scope, &[2, 5], false, || {
        launches += 1;
        (CandidateVerdictKind::Hit, 2)
    });
    cache.judge(&scope, &[2, 5], false, || {
        launches += 1;
        (CandidateVerdictKind::Hit, 2)
    });
    assert_eq!(launches, 2);
    let stats = cache.stats();
    assert_eq!(stats.logical_judgments, 2);
    assert_eq!(stats.cache_hits, 0);
    assert_eq!(stats.process_launches, 4);
}
