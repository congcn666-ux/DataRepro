import type { Progress } from "./progress";

export type ReduceTimings = {
  trial_ms: number;
  cache_ms: number;
  verify_ms: number;
  cleanup_ms: number;
  total_ms: number;
};

export type CurvePoint = {
  seq: number;
  judgment_index: number;
  best_rows: number;
};

export type CandidateDetail = {
  seq: number;
  judgment_index: number;
  row_count: number;
  removed_ranges: string[];
  verdict: "hit" | "miss" | "unknown";
  verdict_label: string;
  accepted: boolean;
  reason: string;
  cost_ms: number;
  from_cache: boolean;
  best_rows_after: number;
};

export type ReduceProgressSnapshot = {
  run_id: string;
  parent_run_id: string;
  status: string;
  status_label: string;
  stop_reason?: string | null;
  original_rows: number;
  best_rows_count: number;
  best_rows: number[];
  judgments: number;
  hits: number;
  misses: number;
  unknowns: number;
  cache_enabled: boolean;
  cache_hits: number;
  process_launches: number;
  max_candidates: number;
  used_candidates: number;
  remaining_candidates: number;
  total_budget_ms: number;
  elapsed_ms: number;
  remaining_ms: number;
  side_timeout_ms: number;
  timings_ms: ReduceTimings;
  independently_rechecked: boolean;
  row_minimal: boolean;
  stability?: string | null;
  verified_label: string;
  can_continue: boolean;
  cancel_requested: boolean;
  recycle_status: string;
  sample_artifact_id?: string | null;
  sample_digest?: string | null;
  last_seq: number;
  terminal: boolean;
  curve: CurvePoint[];
  candidates: CandidateDetail[];
  unverified_items?: string[];
  recovered_from_disk?: boolean;
  parent_immutable?: boolean;
  total_candidates?: number;
  verdict_filter?: string;
  events?: Progress[];
  error?: string | null;
};

export type ReduceProgressState = ReduceProgressSnapshot & {
  seenSeqs: number[];
};

export type VerdictFilter = "all" | "hit" | "miss" | "unknown";

export function fromReduceSnapshot(snapshot: ReduceProgressSnapshot): ReduceProgressState {
  const seen = new Set<number>();
  const curve: CurvePoint[] = [];
  const candidates: CandidateDetail[] = [];
  let runningBest = snapshot.original_rows;

  for (const item of snapshot.candidates) {
    if (seen.has(item.seq)) continue;
    seen.add(item.seq);
    const clampedBest =
      item.verdict === "hit" && item.accepted
        ? Math.min(runningBest, item.row_count, item.best_rows_after)
        : runningBest;
    runningBest = clampedBest;
    candidates.push({ ...item, best_rows_after: clampedBest });
  }

  const curveSeen = new Set<number>();
  let curveBest = snapshot.original_rows;
  for (const point of snapshot.curve) {
    if (curveSeen.has(point.seq)) continue;
    curveSeen.add(point.seq);
    curveBest = Math.min(curveBest, point.best_rows);
    curve.push({ ...point, best_rows: curveBest });
  }
  for (const event of snapshot.events ?? []) {
    seen.add(event.seq);
  }

  return {
    ...snapshot,
    best_rows_count: Math.min(snapshot.best_rows_count, curveBest, snapshot.original_rows),
    curve,
    candidates,
    seenSeqs: [...seen].sort((a, b) => a - b),
  };
}

export function applyReduceEvent(
  state: ReduceProgressState,
  event: Progress,
): ReduceProgressState {
  if (event.run_id !== state.run_id || !Number.isSafeInteger(event.seq) || event.seq <= 0) {
    return state;
  }
  if (state.seenSeqs.includes(event.seq)) {
    return state;
  }
  const nextSeen = [...state.seenSeqs, event.seq].sort((a, b) => a - b);
  const last_seq = Math.max(state.last_seq, event.seq);
  const payload = (event.payload ?? {}) as Record<string, unknown>;

  if (event.event === "candidate_evaluated") {
    const verdictRaw = payload.verdict;
    const verdict: "hit" | "miss" | "unknown" =
      verdictRaw === "hit" || verdictRaw === "miss" || verdictRaw === "unknown"
        ? verdictRaw
        : "unknown";
    const rowCount =
      typeof payload.row_count === "number" ? payload.row_count : state.best_rows_count;
    const accepted = payload.accepted === true && verdict === "hit" && rowCount < state.best_rows_count;
    const nextBest = accepted ? Math.min(state.best_rows_count, rowCount) : state.best_rows_count;
    const judgmentIndex =
      typeof payload.judgment_index === "number"
        ? payload.judgment_index
        : state.judgments + 1;
    const removedRanges = Array.isArray(payload.removed_ranges)
      ? payload.removed_ranges.filter((item): item is string => typeof item === "string")
      : ["无删行"];
    const costMs = typeof payload.cost_ms === "number" ? payload.cost_ms : 0;
    const fromCache = payload.from_cache === true;
    const detail: CandidateDetail = {
      seq: event.seq,
      judgment_index: judgmentIndex,
      row_count: rowCount,
      removed_ranges: removedRanges,
      verdict,
      verdict_label:
        typeof payload.verdict_label === "string"
          ? payload.verdict_label
          : verdict === "hit"
            ? "命中"
            : verdict === "miss"
              ? "未命中"
              : "未知",
      accepted,
      reason: typeof payload.reason === "string" ? payload.reason : "",
      cost_ms: costMs,
      from_cache: fromCache,
      best_rows_after: nextBest,
    };
    const timings = (payload.timings_ms ?? null) as Partial<ReduceTimings> | null;
    return {
      ...state,
      best_rows_count: nextBest,
      judgments: state.judgments + 1,
      hits: state.hits + (verdict === "hit" ? 1 : 0),
      misses: state.misses + (verdict === "miss" ? 1 : 0),
      unknowns: state.unknowns + (verdict === "unknown" ? 1 : 0),
      used_candidates:
        typeof payload.used_candidates === "number"
          ? payload.used_candidates
          : state.used_candidates + 1,
      remaining_candidates:
        typeof payload.remaining_candidates === "number"
          ? payload.remaining_candidates
          : Math.max(0, state.remaining_candidates - 1),
      elapsed_ms:
        typeof payload.elapsed_ms === "number" ? payload.elapsed_ms : state.elapsed_ms,
      remaining_ms:
        typeof payload.remaining_ms === "number" ? payload.remaining_ms : state.remaining_ms,
      cache_hits:
        typeof payload.cache_hits === "number"
          ? payload.cache_hits
          : state.cache_hits + (fromCache ? 1 : 0),
      process_launches:
        typeof payload.process_launches === "number"
          ? payload.process_launches
          : state.process_launches,
      timings_ms: timings
        ? {
            trial_ms: timings.trial_ms ?? state.timings_ms.trial_ms,
            cache_ms: timings.cache_ms ?? state.timings_ms.cache_ms,
            verify_ms: timings.verify_ms ?? state.timings_ms.verify_ms,
            cleanup_ms: timings.cleanup_ms ?? state.timings_ms.cleanup_ms,
            total_ms: timings.total_ms ?? state.timings_ms.total_ms,
          }
        : state.timings_ms,
      last_seq,
      curve: [...state.curve, { seq: event.seq, judgment_index: judgmentIndex, best_rows: nextBest }],
      candidates: [...state.candidates, detail],
      seenSeqs: nextSeen,
    };
  }

  if (event.event === "best_updated") {
    const candidateBest =
      typeof payload.best_rows_count === "number"
        ? payload.best_rows_count
        : state.best_rows_count;
    return {
      ...state,
      best_rows_count: Math.min(state.best_rows_count, candidateBest),
      last_seq,
      seenSeqs: nextSeen,
    };
  }

  if (event.event === "cancel_requested") {
    return {
      ...state,
      cancel_requested: true,
      recycle_status: "等待子进程回收，将保留最后命中检查点",
      last_seq,
      seenSeqs: nextSeen,
    };
  }

  if (event.event === "terminal") {
    const status = typeof payload.status === "string" ? payload.status : state.status;
    const stopReason =
      typeof payload.stop_reason === "string" ? payload.stop_reason : state.stop_reason;
    const independentlyRechecked =
      typeof payload.independently_rechecked === "boolean"
        ? payload.independently_rechecked
        : state.independently_rechecked;
    const rowMinimal =
      typeof payload.row_minimal === "boolean" ? payload.row_minimal : state.row_minimal;
    const canContinue =
      typeof payload.can_continue === "boolean" ? payload.can_continue : state.can_continue;
    const statusLabel =
      typeof payload.status_label === "string"
        ? payload.status_label
        : status === "partial"
          ? "部分完成"
          : status === "cancelled"
            ? "已取消（保留最后命中检查点）"
            : status === "completed"
              ? "约简完成（已独立复验）"
              : state.status_label;
    const verifiedLabel =
      typeof payload.verified_label === "string"
        ? payload.verified_label
        : independentlyRechecked
          ? "已独立复验"
          : "未独立复验（仅最后命中检查点，不宣称逐行最小）";
    return {
      ...state,
      status,
      status_label: statusLabel,
      stop_reason: stopReason,
      independently_rechecked: independentlyRechecked,
      row_minimal: rowMinimal,
      verified_label: verifiedLabel,
      can_continue: canContinue,
      terminal: true,
      last_seq,
      seenSeqs: nextSeen,
    };
  }

  return { ...state, last_seq, seenSeqs: nextSeen };
}

export function filterCandidates(
  candidates: CandidateDetail[],
  verdict: VerdictFilter,
): CandidateDetail[] {
  if (verdict === "all") return candidates;
  return candidates.filter(item => item.verdict === verdict);
}

export function buildCurveCoordinates(
  curve: CurvePoint[],
  originalRows: number,
  width = 360,
  height = 120,
  pad = 16,
): { x: number; y: number; point: CurvePoint }[] {
  if (!curve.length) return [];
  const maxY = Math.max(1, originalRows);
  const innerW = width - pad * 2;
  const innerH = height - pad * 2;
  return curve.map((point, index) => {
    const x = curve.length === 1 ? pad + innerW / 2 : pad + (index / (curve.length - 1)) * innerW;
    const ratio = Math.min(1, Math.max(0, point.best_rows / maxY));
    const y = pad + (1 - ratio) * innerH;
    return { x: Number(x.toFixed(1)), y: Number(y.toFixed(1)), point };
  });
}
