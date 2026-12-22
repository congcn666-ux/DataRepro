//! 约简事件流与幂等消费（D4-10）。
//!
//! 候选、最佳更新、预算、取消、结束使用运行内递增序号。
//! 重复序号不产生副作用，也不会再次扣减预算。

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::candidate_verdict::CandidateVerdictKind;
use crate::contract::{NegotiatedVersion, ProtocolVersion, RunEvent, RunEventKind};
use crate::PROJECT_PROTOCOL_VERSION;

/// 约简过程中的业务事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReduceEventKind {
    Candidate,
    BestUpdated,
    Budget,
    Cancel,
    Terminal,
}

impl ReduceEventKind {
    pub fn run_event_kind(self) -> RunEventKind {
        match self {
            Self::Candidate => RunEventKind::CandidateEvaluated,
            Self::BestUpdated => RunEventKind::BestUpdated,
            Self::Budget => RunEventKind::PreflightDone,
            Self::Cancel => RunEventKind::CancelRequested,
            Self::Terminal => RunEventKind::Terminal,
        }
    }

    pub fn stage(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::BestUpdated => "best_updated",
            Self::Budget => "budget",
            Self::Cancel => "cancel",
            Self::Terminal => "terminal",
        }
    }
}

/// 一次约简运行的事件日志。
#[derive(Debug, Clone, Default)]
pub struct ReduceEventLog {
    run_id: String,
    next_seq: u64,
    seen: BTreeSet<u64>,
    events: Vec<RunEvent>,
    used_candidates: u64,
    remaining_candidates: u64,
    best_rows: Vec<u64>,
}

impl ReduceEventLog {
    pub fn new(run_id: impl Into<String>, max_candidates: u64) -> Self {
        Self {
            run_id: run_id.into(),
            next_seq: 1,
            seen: BTreeSet::new(),
            events: Vec::new(),
            used_candidates: 0,
            remaining_candidates: max_candidates,
            best_rows: Vec::new(),
        }
    }

    pub fn events(&self) -> &[RunEvent] {
        &self.events
    }

    pub fn used_candidates(&self) -> u64 {
        self.used_candidates
    }

    pub fn remaining_candidates(&self) -> u64 {
        self.remaining_candidates
    }

    pub fn best_rows(&self) -> &[u64] {
        &self.best_rows
    }

    /// 追加一条新事件并分配下一个序号。
    pub fn append(&mut self, kind: ReduceEventKind, payload: Value) -> RunEvent {
        let event = self.build(self.next_seq, kind, payload);
        self.next_seq += 1;
        self.apply(&event, kind);
        event
    }

    /// 消费一条已有事件。重复序号直接忽略。
    pub fn consume(&mut self, event: &RunEvent) -> bool {
        if event.run_id != self.run_id || event.seq == 0 {
            return false;
        }
        if !self.seen.insert(event.seq) {
            return false;
        }
        if event.seq >= self.next_seq {
            self.next_seq = event.seq + 1;
        }
        let kind = kind_from_stage(&event.stage);
        self.events.push(event.clone());
        self.apply_payload(kind, &event.payload);
        true
    }

    fn build(&mut self, seq: u64, kind: ReduceEventKind, payload: Value) -> RunEvent {
        let event = RunEvent {
            protocol: NegotiatedVersion(ProtocolVersion {
                major: PROJECT_PROTOCOL_VERSION,
                minor: 0,
            }),
            run_id: self.run_id.clone(),
            seq,
            stage: kind.stage().into(),
            timestamp_utc: "1970-01-01T00:00:00Z".into(),
            event: kind.run_event_kind(),
            payload,
        };
        self.seen.insert(seq);
        self.events.push(event.clone());
        event
    }

    fn apply(&mut self, event: &RunEvent, kind: ReduceEventKind) {
        self.apply_payload(kind, &event.payload);
    }

    fn apply_payload(&mut self, kind: ReduceEventKind, payload: &Value) {
        match kind {
            ReduceEventKind::Candidate => {
                self.used_candidates = self.used_candidates.saturating_add(1);
                self.remaining_candidates = self.remaining_candidates.saturating_sub(1);
            }
            ReduceEventKind::BestUpdated => {
                if let Some(rows) = payload.get("best_rows").and_then(Value::as_array) {
                    self.best_rows = rows.iter().filter_map(Value::as_u64).collect();
                }
            }
            ReduceEventKind::Budget | ReduceEventKind::Cancel | ReduceEventKind::Terminal => {}
        }
    }
}

fn kind_from_stage(stage: &str) -> ReduceEventKind {
    match stage {
        "best_updated" => ReduceEventKind::BestUpdated,
        "budget" => ReduceEventKind::Budget,
        "cancel" => ReduceEventKind::Cancel,
        "terminal" => ReduceEventKind::Terminal,
        _ => ReduceEventKind::Candidate,
    }
}

/// 构造候选判定载荷。
pub fn candidate_payload(rows: &[u64], verdict: CandidateVerdictKind) -> Value {
    json!({ "rows": rows, "verdict": verdict })
}

/// 构造最佳更新载荷。
pub fn best_payload(rows: &[u64]) -> Value {
    json!({ "best_rows": rows })
}

/// 构造预算载荷。
pub fn budget_payload(remaining_candidates: u64, remaining_ms: u64) -> Value {
    json!({
        "remaining_candidates": remaining_candidates,
        "remaining_ms": remaining_ms
    })
}

/// 事件流只有最后一条为终态时才能作为通过依据。
pub fn event_stream_has_terminal(lines: &[&str]) -> bool {
    let Some(last) = lines.iter().rev().find(|line| !line.trim().is_empty()) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(last) else {
        return false;
    };
    value.get("event").and_then(Value::as_str) == Some("terminal")
        && value.get("run_id").and_then(Value::as_str).is_some()
        && value.get("seq").and_then(Value::as_u64).is_some()
        && value.get("stage").and_then(Value::as_str).is_some()
}
