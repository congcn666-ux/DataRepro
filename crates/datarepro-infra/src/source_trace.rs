//! 从已存快照记录生成来源追踪。分类规则在 core，这里只读取已保存的全部来源。

use datarepro_core::source_trace::{trace_output_record, InputKeyRow, SourceTrace};

use crate::snapshot_store::StoredSnapshotRecord;

/// 使用快照中保存的 `source_refs` 追踪，不把兼容字段里的序号回退当成直接证据。
pub fn trace_stored_record(
    record: &StoredSnapshotRecord,
    input_rows: &[InputKeyRow],
) -> SourceTrace {
    trace_output_record(
        record.snapshot_id.clone(),
        record.ordinal,
        record.key_token.clone(),
        &record.source_refs,
        input_rows,
    )
}
