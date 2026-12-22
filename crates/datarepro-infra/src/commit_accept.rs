//! 验收适配器完成清单。进程退出 0 本身不能生成有效快照。
use crate::adapter_process::ProcessResult;
use crate::adapter_registry::{AdapterRef, AdapterRegistry};
use crate::artifact_publish::{publish_staged_snapshot, PublishedSnapshotManifest};
use crate::hash::sha256_file_prefixed;
use crate::invocation::InvocationWorkspace;
use crate::project_store::ProjectStore;
use crate::snapshot_store::{SnapshotSide, SnapshotStore};
use datarepro_core::contract::{
    manifest_is_acceptable_for_compare, parse_and_validate_manifest,
    parse_and_validate_record_line, CompletionManifest, FieldSchema, FieldType, RecordLine,
    SnapshotSourceKind, TypedValue,
};
use datarepro_core::rules::CompiledContract;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CommitAcceptError {
    #[error("提交清单验收失败：{0}")]
    Rejected(String),
    #[error("读取提交产物失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("登记信息不可用：{0}")]
    Registry(#[from] crate::adapter_registry::RegistryError),
}

#[derive(Debug, Clone)]
pub struct AcceptedCommit {
    pub manifest: CompletionManifest,
    pub records_path: PathBuf,
}

/// 核对进程结果与输出目录中的完成清单。通过后才允许写入已提交快照。
pub fn accept_invocation_commit(
    workspace: &InvocationWorkspace,
    process: &ProcessResult,
    adapter: &AdapterRef,
) -> Result<AcceptedCommit, CommitAcceptError> {
    let id = &workspace.request().invocation_id;
    if process.invocation_id != *id {
        return Err(reject("进程结果调用 ID 与本次请求不一致"));
    }
    if process.quarantined || workspace.root().join("QUARANTINED").try_exists()? {
        return Err(reject("工作区已隔离，拒绝验收提交清单"));
    }
    if process.failure.is_some() || process.exit_code != Some(0) {
        return Err(reject("进程未成功结束，拒绝生成有效快照"));
    }

    let output = PathBuf::from(&workspace.request().output_dir);
    let manifest_path = output.join("manifest.json");
    if output.join("manifest.json.tmp").try_exists()? {
        return Err(reject("完成清单仍为临时文件，尚未最后发布"));
    }
    if !manifest_path.is_file() {
        return Err(reject("缺少完成清单 manifest.json"));
    }

    let raw = fs::read_to_string(&manifest_path)?;
    let manifest = parse_and_validate_manifest(&raw)
        .map_err(|e| reject(format!("完成清单契约无效（{e}）")))?;
    if manifest.source_kind != SnapshotSourceKind::CommittedImport {
        return Err(reject("真实导入清单必须标注 committed_import"));
    }
    manifest_is_acceptable_for_compare(&manifest).map_err(reject)?;
    if manifest.invocation_id.as_deref() != Some(id.as_str()) {
        return Err(reject("完成清单调用 ID 与本次请求不一致"));
    }
    let registered = AdapterRegistry::resolve_user(adapter)?;
    if manifest.build_id.as_deref() != Some(registered.registration.spec.build_id.as_str()) {
        return Err(reject("完成清单构建标识与登记版本不一致"));
    }
    if manifest.records_file != "records.jsonl" {
        return Err(reject("记录文件必须是本次输出目录中的 records.jsonl"));
    }

    let records_path = output.join("records.jsonl");
    if !records_path.is_file() {
        return Err(reject("缺少记录文件 records.jsonl"));
    }
    let records_meta = fs::metadata(&records_path)?;
    let manifest_meta = fs::metadata(&manifest_path)?;
    if records_meta.modified()? > manifest_meta.modified()? {
        return Err(reject("完成清单已过期或未在记录文件之后最后发布"));
    }
    let digest = sha256_file_prefixed(&records_path).map_err(reject)?;
    if digest != manifest.records_digest {
        return Err(reject("记录文件摘要与完成清单不一致"));
    }

    let actual = verify_records(&records_path, &manifest.fields)?;
    if actual != manifest.row_count {
        return Err(reject(format!(
            "清单声明 {} 条但只收到 {} 条",
            manifest.row_count, actual
        )));
    }
    Ok(AcceptedCommit {
        manifest,
        records_path,
    })
}

fn verify_records(path: &Path, fields: &[FieldSchema]) -> Result<u64, CommitAcceptError> {
    let file = File::open(path)?;
    let mut count = 0u64;
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line = line?;
        if line.is_empty() {
            return Err(reject(format!("记录文件第 {} 行为空", index + 1)));
        }
        let record = parse_and_validate_record_line(&line)
            .map_err(|e| reject(format!("记录行契约无效（{e}）")))?;
        let expected = count + 1;
        if record.ordinal != expected {
            return Err(reject(format!(
                "记录序号不连续：期望 {expected}，实际 {}",
                record.ordinal
            )));
        }
        check_fields(&record, fields)?;
        count += 1;
    }
    Ok(count)
}

fn check_fields(record: &RecordLine, fields: &[FieldSchema]) -> Result<(), CommitAcceptError> {
    for name in record.fields.keys() {
        if !fields.iter().any(|f| f.name == *name) {
            return Err(reject(format!("记录含未声明字段 `{name}`")));
        }
    }
    for field in fields {
        match record.fields.get(&field.name) {
            None | Some(TypedValue::Missing) if field.nullable => {}
            None | Some(TypedValue::Missing) => {
                return Err(reject(format!("非空字段 `{}` 缺失", field.name)));
            }
            Some(TypedValue::Null) if field.nullable => {}
            Some(TypedValue::Null) => {
                return Err(reject(format!("非空字段 `{}` 为空值", field.name)));
            }
            Some(value) if type_matches(field.field_type, value) => {}
            Some(_) => {
                return Err(reject(format!("字段 `{}` 类型与清单不符", field.name)));
            }
        }
    }
    Ok(())
}

fn type_matches(expected: FieldType, value: &TypedValue) -> bool {
    matches!(
        (expected, value),
        (FieldType::Text, TypedValue::Text(_))
            | (FieldType::Integer, TypedValue::Integer(_))
            | (FieldType::Decimal, TypedValue::Decimal(_))
            | (FieldType::Boolean, TypedValue::Boolean(_))
            | (FieldType::Date, TypedValue::Date(_))
            | (FieldType::DateTime, TypedValue::DateTime(_))
    )
}

/// 验收通过后写入暂存快照，并复用 D2 的原子发布流程。
pub fn publish_accepted_commit(
    project: &ProjectStore,
    store: &mut SnapshotStore,
    run_id: &str,
    side: SnapshotSide,
    accepted: &AcceptedCommit,
    compiled: &CompiledContract,
) -> Result<PublishedSnapshotManifest, CommitAcceptError> {
    let summary = store
        .ingest_accepted_commit(side, accepted, compiled, None)
        .map_err(|e| reject(e.to_string()))?;
    publish_staged_snapshot(project, store, run_id, &summary.snapshot_id, None)
        .map_err(|e| reject(e.to_string()))
}

fn reject(message: impl Into<String>) -> CommitAcceptError {
    CommitAcceptError::Rejected(message.into())
}
