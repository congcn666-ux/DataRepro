//! 来源行追踪：直接证据、精确键推断与未知（D4-01，覆盖 F09-T02）。
//!
//! 有适配器来源时标为直接追踪。没有来源时只用精确业务键列出可能输入。
//! 城市、姓名等近似文本不参与归因。无法定位时标未知，不编造原行号。

use serde::{Deserialize, Serialize};

use crate::contract::SourceRef;

/// 来源可信度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceConfidence {
    /// 适配器或离线读取给出的来源映射。
    Direct,
    /// 没有来源映射，按精确业务键列出的可能输入。
    Inferred,
    /// 无法定位到输入行。
    Unknown,
}

/// 输入表中的一行，供精确键推断使用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputKeyRow {
    pub logical_row: u64,
    pub physical_start_row: u64,
    pub physical_end_row: u64,
    pub origin_row: Option<u64>,
    pub key_token: Option<String>,
}

/// 一条输出记录的来源追踪结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceTrace {
    pub snapshot_id: String,
    pub ordinal: u64,
    pub key_token: Option<String>,
    pub confidence: SourceConfidence,
    /// 直接证据中的全部来源，含多行归并。
    pub sources: Vec<SourceRef>,
    /// 推断出的可能输入行。直接证据或未知时为空。
    pub inferred_inputs: Vec<InputKeyRow>,
    pub reason: String,
}

/// 把输出记录号、来源映射和输入键索引连成一条追踪结果。
pub fn trace_output_record(
    snapshot_id: impl Into<String>,
    ordinal: u64,
    key_token: Option<String>,
    adapter_sources: &[SourceRef],
    input_rows: &[InputKeyRow],
) -> SourceTrace {
    let snapshot_id = snapshot_id.into();
    if !adapter_sources.is_empty() {
        return SourceTrace {
            snapshot_id,
            ordinal,
            key_token,
            confidence: SourceConfidence::Direct,
            sources: adapter_sources.to_vec(),
            inferred_inputs: Vec::new(),
            reason: "适配器提供来源映射".to_string(),
        };
    }

    let Some(key) = key_token.as_deref() else {
        return SourceTrace {
            snapshot_id,
            ordinal,
            key_token,
            confidence: SourceConfidence::Unknown,
            sources: Vec::new(),
            inferred_inputs: Vec::new(),
            reason: "记录没有有效业务键，且没有来源映射".to_string(),
        };
    };

    let inferred_inputs: Vec<InputKeyRow> = input_rows
        .iter()
        .filter(|row| row.key_token.as_deref() == Some(key))
        .cloned()
        .collect();
    if inferred_inputs.is_empty() {
        SourceTrace {
            snapshot_id,
            ordinal,
            key_token,
            confidence: SourceConfidence::Unknown,
            sources: Vec::new(),
            inferred_inputs,
            reason: "没有来源映射，精确键也未匹配到输入行".to_string(),
        }
    } else {
        SourceTrace {
            snapshot_id,
            ordinal,
            key_token,
            confidence: SourceConfidence::Inferred,
            sources: Vec::new(),
            inferred_inputs,
            reason: "没有来源映射，按精确业务键列出可能输入".to_string(),
        }
    }
}
