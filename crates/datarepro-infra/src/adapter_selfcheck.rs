//! 接入自检：同一版本两轮复跑，漂移则列出差异并禁用约简。
use crate::adapter_process::run_adapter;
use crate::adapter_registry::{AdapterRef, AdapterRegistry};
use crate::commit_accept::accept_invocation_commit;
use crate::invocation::FrozenInputs;
use chrono::{Duration, Utc};
use datarepro_core::contract::{parse_and_validate_record_line, RecordLine};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SelfCheckError {
    #[error("自检失败：{0}")]
    Failed(String),
    #[error(transparent)]
    Invocation(#[from] crate::invocation::InvocationError),
    #[error(transparent)]
    Accept(#[from] crate::commit_accept::CommitAcceptError),
    #[error("I/O 错误：{0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoundEvidence {
    pub invocation_id: String,
    pub row_count: u64,
    pub records_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SelfCheckReport {
    pub stable: bool,
    pub reduction_allowed: bool,
    pub reset_declared: bool,
    pub diffs: Vec<String>,
    pub empty_rounds: Vec<RoundEvidence>,
    pub small_rounds: Vec<RoundEvidence>,
}

pub fn run_self_check(
    project_root: &Path,
    empty: &FrozenInputs,
    small: &FrozenInputs,
    adapter: &AdapterRef,
) -> Result<SelfCheckReport, SelfCheckError> {
    let registered = AdapterRegistry::resolve_user(adapter)
        .map_err(|e| SelfCheckError::Failed(e.to_string()))?;
    let reset_declared = registered.registration.spec.supports_reset;
    if !reset_declared {
        return Ok(SelfCheckReport {
            stable: false,
            reduction_allowed: false,
            reset_declared: false,
            diffs: vec!["未声明可重置，禁用约简".into()],
            empty_rounds: Vec::new(),
            small_rounds: Vec::new(),
        });
    }
    let empty_rounds = run_rounds(project_root, empty, adapter, "empty")?;
    let small_rounds = run_rounds(project_root, small, adapter, "small")?;
    let mut diffs = Vec::new();
    diffs.extend(compare_rounds(project_root, &empty_rounds)?);
    diffs.extend(compare_rounds(project_root, &small_rounds)?);
    let stable = diffs.is_empty();
    Ok(SelfCheckReport {
        stable,
        reduction_allowed: stable && reset_declared,
        reset_declared,
        diffs,
        empty_rounds,
        small_rounds,
    })
}

fn run_rounds(
    project_root: &Path,
    inputs: &FrozenInputs,
    adapter: &AdapterRef,
    label: &str,
) -> Result<Vec<RoundEvidence>, SelfCheckError> {
    let mut rounds = Vec::new();
    for round in 1..=2 {
        let workspace = inputs.prepare(
            project_root,
            &format!("{label}-{round}"),
            Utc::now() + Duration::seconds(30),
        )?;
        let process = run_adapter(&workspace, adapter, 42, &Default::default())?;
        let accepted = accept_invocation_commit(&workspace, &process, adapter)?;
        rounds.push(RoundEvidence {
            invocation_id: accepted.manifest.invocation_id.clone().unwrap_or_default(),
            row_count: accepted.manifest.row_count,
            records_digest: accepted.manifest.records_digest,
        });
    }
    Ok(rounds)
}

fn compare_rounds(
    project_root: &Path,
    rounds: &[RoundEvidence],
) -> Result<Vec<String>, SelfCheckError> {
    let left = load_records(project_root, &rounds[0].invocation_id)?;
    let right = load_records(project_root, &rounds[1].invocation_id)?;
    let mut diffs = Vec::new();
    if left.len() != right.len() {
        diffs.push(format!("行数不同：{} 与 {}", left.len(), right.len()));
    }
    for (a, b) in left.iter().zip(right.iter()) {
        if a.fields != b.fields {
            diffs.push(format!(
                "第 {} 行字段不同：{:?} 与 {:?}",
                a.ordinal, a.fields, b.fields
            ));
        }
    }
    Ok(diffs)
}

fn load_records(
    project_root: &Path,
    invocation_id: &str,
) -> Result<Vec<RecordLine>, SelfCheckError> {
    let path = project_root
        .join("work")
        .join(invocation_id)
        .join("output")
        .join("records.jsonl");
    let raw = fs::read_to_string(path)?;
    raw.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            parse_and_validate_record_line(line).map_err(|e| SelfCheckError::Failed(e.to_string()))
        })
        .collect()
}
