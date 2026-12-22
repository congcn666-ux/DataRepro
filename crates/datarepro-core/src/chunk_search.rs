//! 分块删行搜索（D4-06）。
//!
//! 按原行顺序从两块起，依次尝试删去一块。命中且更短才更新最佳并降低粒度；
//! 整轮未命中则细分至单行。单行时试空表。未知不更新最佳。

use serde::{Deserialize, Serialize};

use crate::candidate_verdict::CandidateVerdictKind;

/// 一次候选判定记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchTrial {
    pub rows: Vec<u64>,
    pub verdict: CandidateVerdictKind,
    pub accepted: bool,
}

/// 分块搜索结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkSearchResult {
    pub best_rows: Vec<u64>,
    pub trials: Vec<SearchTrial>,
    pub judgments: u64,
}

/// 把有序行号尽量等分成 `parts` 块。
pub fn split_chunks(rows: &[u64], parts: usize) -> Vec<Vec<u64>> {
    if rows.is_empty() {
        return Vec::new();
    }
    let parts = parts.clamp(1, rows.len());
    let base = rows.len() / parts;
    let rem = rows.len() % parts;
    let mut chunks = Vec::with_capacity(parts);
    let mut start = 0;
    for index in 0..parts {
        let size = base + usize::from(index < rem);
        chunks.push(rows[start..start + size].to_vec());
        start += size;
    }
    chunks
}

/// 从已命中的行序列出发做分块删行。`judge` 只提供三态，不启动外部进程。
pub fn search_chunks<F>(initial: &[u64], judge: F) -> ChunkSearchResult
where
    F: FnMut(&[u64]) -> CandidateVerdictKind,
{
    search_chunks_with_gate(initial, judge, || true).result
}

/// 带派发门控的分块搜索。`gate` 在每次候选判定前调用，返回假则立即停止且不派发。
pub fn search_chunks_with_gate<F, G>(
    initial: &[u64],
    mut judge: F,
    mut gate: G,
) -> GatedChunkSearchResult
where
    F: FnMut(&[u64]) -> CandidateVerdictKind,
    G: FnMut() -> bool,
{
    let mut best = initial.to_vec();
    let mut trials = Vec::new();
    let mut judgments = 0_u64;
    if best.is_empty() {
        return GatedChunkSearchResult {
            result: ChunkSearchResult {
                best_rows: best,
                trials,
                judgments,
            },
            stopped_early: false,
        };
    }

    let mut parts = 2;
    let limit = best.len().saturating_mul(best.len()).saturating_mul(4) + 8;
    let mut steps = 0_usize;
    let mut stopped_early = false;

    loop {
        steps += 1;
        if steps > limit {
            break;
        }
        if best.len() == 1 {
            if !try_candidate(
                &mut best,
                &[],
                &mut judge,
                &mut gate,
                &mut trials,
                &mut judgments,
            )
            .dispatched
            {
                stopped_early = true;
            }
            break;
        }

        parts = parts.clamp(2, best.len());
        let chunks = split_chunks(&best, parts);
        let mut accepted = false;
        for chunk in &chunks {
            let candidate = without_chunk(&best, chunk);
            if candidate.len() >= best.len() {
                continue;
            }
            let outcome = try_candidate(
                &mut best,
                &candidate,
                &mut judge,
                &mut gate,
                &mut trials,
                &mut judgments,
            );
            if !outcome.dispatched {
                stopped_early = true;
                break;
            }
            if outcome.accepted {
                parts = parts.saturating_sub(1).max(2);
                accepted = true;
                break;
            }
        }
        if stopped_early {
            break;
        }
        if accepted {
            continue;
        }
        if parts >= best.len() {
            if !try_candidate(
                &mut best,
                &[],
                &mut judge,
                &mut gate,
                &mut trials,
                &mut judgments,
            )
            .dispatched
            {
                stopped_early = true;
            }
            break;
        }
        parts = (parts * 2).min(best.len());
    }

    GatedChunkSearchResult {
        result: ChunkSearchResult {
            best_rows: best,
            trials,
            judgments,
        },
        stopped_early,
    }
}

/// 带提前停止标记的分块搜索结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatedChunkSearchResult {
    pub result: ChunkSearchResult,
    pub stopped_early: bool,
}

struct CandidateAttempt {
    dispatched: bool,
    accepted: bool,
}

fn try_candidate<F, G>(
    best: &mut Vec<u64>,
    candidate: &[u64],
    judge: &mut F,
    gate: &mut G,
    trials: &mut Vec<SearchTrial>,
    judgments: &mut u64,
) -> CandidateAttempt
where
    F: FnMut(&[u64]) -> CandidateVerdictKind,
    G: FnMut() -> bool,
{
    if !gate() {
        return CandidateAttempt {
            dispatched: false,
            accepted: false,
        };
    }
    let verdict = judge(candidate);
    *judgments += 1;
    let accepted = verdict == CandidateVerdictKind::Hit && candidate.len() < best.len();
    trials.push(SearchTrial {
        rows: candidate.to_vec(),
        verdict,
        accepted,
    });
    if accepted {
        *best = candidate.to_vec();
    }
    CandidateAttempt {
        dispatched: true,
        accepted,
    }
}

fn without_chunk(rows: &[u64], chunk: &[u64]) -> Vec<u64> {
    rows.iter()
        .copied()
        .filter(|row| !chunk.contains(row))
        .collect()
}
