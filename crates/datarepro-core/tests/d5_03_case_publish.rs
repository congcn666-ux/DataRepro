use datarepro_core::case_publish::{allow_case_publish, CasePublishError, ReverseCheckObservation};

fn hit() -> ReverseCheckObservation {
    ReverseCheckObservation {
        execution_ok: true,
        target_hit: true,
        failed_positive_count: 2,
        positive_count: 2,
        forbidden_count: 2,
    }
}

#[test]
fn exact_defect_reproduction_allows_publish() {
    allow_case_publish(&hit()).unwrap();
}

#[test]
fn empty_assertions_miss_exception_and_unfailed_positives_cannot_publish() {
    let mut empty = hit();
    empty.positive_count = 0;
    empty.failed_positive_count = 0;
    assert_eq!(
        allow_case_publish(&empty),
        Err(CasePublishError::EmptyAssertions)
    );

    let mut no_target = hit();
    no_target.forbidden_count = 0;
    assert_eq!(
        allow_case_publish(&no_target),
        Err(CasePublishError::EmptyAssertions)
    );

    let mut crashed = hit();
    crashed.execution_ok = false;
    assert_eq!(
        allow_case_publish(&crashed),
        Err(CasePublishError::ExecutionFailed)
    );

    let mut miss = hit();
    miss.target_hit = false;
    assert_eq!(allow_case_publish(&miss), Err(CasePublishError::TargetMiss));

    let mut still_correct = hit();
    still_correct.failed_positive_count = 1;
    assert_eq!(
        allow_case_publish(&still_correct),
        Err(CasePublishError::PositivesNotFailed)
    );
}
