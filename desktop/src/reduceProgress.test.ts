import { describe, expect, it } from "vitest";
import type { Progress } from "./progress";
import {
  applyReduceEvent,
  buildCurveCoordinates,
  filterCandidates,
  fromReduceSnapshot,
  type ReduceProgressSnapshot,
} from "./reduceProgress";

function baseSnapshot(): ReduceProgressSnapshot {
  return {
    run_id: "run_reduce_1",
    parent_run_id: "run_parent_1",
    status: "running",
    status_label: "约简运行中",
    stop_reason: null,
    original_rows: 1000,
    best_rows_count: 1000,
    best_rows: [1, 2, 3],
    judgments: 0,
    hits: 0,
    misses: 0,
    unknowns: 0,
    cache_enabled: true,
    cache_hits: 0,
    process_launches: 0,
    max_candidates: 20,
    used_candidates: 0,
    remaining_candidates: 20,
    total_budget_ms: 60000,
    elapsed_ms: 0,
    remaining_ms: 60000,
    side_timeout_ms: 30000,
    timings_ms: {
      trial_ms: 0,
      cache_ms: 0,
      verify_ms: 0,
      cleanup_ms: 0,
      total_ms: 0,
    },
    independently_rechecked: false,
    row_minimal: false,
    stability: null,
    verified_label: "尚未独立复验",
    can_continue: false,
    cancel_requested: false,
    recycle_status: "约简运行中",
    sample_artifact_id: null,
    sample_digest: null,
    last_seq: 1,
    terminal: false,
    curve: [],
    candidates: [],
  };
}

function candidateEvent(seq: number, payload: Record<string, unknown>): Progress {
  return {
    protocol: { major: 1, minor: 0 },
    run_id: "run_reduce_1",
    seq,
    event: "candidate_evaluated",
    stage: "candidate",
    timestamp_utc: "2026-12-25T00:00:00Z",
    payload,
  };
}

describe("reduceProgress 状态归约", () => {
  it("F11-T01: 重复收到同一序号时曲线与计数不重复累加", () => {
    let state = fromReduceSnapshot(baseSnapshot());
    const ev = candidateEvent(2, {
      judgment_index: 1,
      row_count: 500,
      removed_ranges: ["第 501-1000 行"],
      verdict: "hit",
      verdict_label: "命中",
      accepted: true,
      reason: "命中冻结组合目标",
      cost_ms: 25,
      from_cache: false,
      best_rows_after: 500,
      used_candidates: 1,
      remaining_candidates: 19,
      elapsed_ms: 25,
      remaining_ms: 59975,
    });
    state = applyReduceEvent(state, ev);
    state = applyReduceEvent(state, ev);
    expect(state.judgments).toBe(1);
    expect(state.hits).toBe(1);
    expect(state.curve).toHaveLength(1);
    expect(state.candidates).toHaveLength(1);
    expect(state.best_rows_count).toBe(500);
  });

  it("F11-T02: 较大候选或失败/未知候选不会让最佳行数曲线反弹", () => {
    let state = fromReduceSnapshot(baseSnapshot());
    state = applyReduceEvent(
      state,
      candidateEvent(2, {
        judgment_index: 1,
        row_count: 400,
        removed_ranges: ["第 401-1000 行"],
        verdict: "hit",
        accepted: true,
        reason: "命中",
        cost_ms: 20,
        from_cache: false,
      }),
    );
    state = applyReduceEvent(
      state,
      candidateEvent(3, {
        judgment_index: 2,
        row_count: 750,
        removed_ranges: ["第 751-1000 行"],
        verdict: "hit",
        accepted: true,
        reason: "较大命中不应反弹",
        cost_ms: 15,
        from_cache: false,
      }),
    );
    state = applyReduceEvent(
      state,
      candidateEvent(4, {
        judgment_index: 3,
        row_count: 300,
        removed_ranges: ["第 301-400 行"],
        verdict: "unknown",
        accepted: false,
        reason: "超时记未知",
        cost_ms: 30,
        from_cache: false,
      }),
    );
    state = applyReduceEvent(
      state,
      candidateEvent(5, {
        judgment_index: 4,
        row_count: 200,
        removed_ranges: ["第 201-400 行"],
        verdict: "miss",
        accepted: false,
        reason: "未命中",
        cost_ms: 1,
        from_cache: true,
      }),
    );
    expect(state.best_rows_count).toBe(400);
    expect(state.curve.map(p => p.best_rows)).toEqual([400, 400, 400, 400]);
    expect(state.unknowns).toBe(1);
    expect(state.misses).toBe(1);
    expect(filterCandidates(state.candidates, "hit")).toHaveLength(2);
    expect(filterCandidates(state.candidates, "miss")).toHaveLength(1);
    expect(filterCandidates(state.candidates, "unknown")).toHaveLength(1);
    const coords = buildCurveCoordinates(state.curve, state.original_rows);
    expect(coords).toHaveLength(4);
    expect(coords[0].y).toBe(coords[3].y);
  });
});
