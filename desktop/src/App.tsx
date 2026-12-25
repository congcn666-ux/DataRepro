import { useEffect, useRef, useState } from "react";
import { dispatch, RunFeed } from "./progress";
import {
  applyReduceEvent,
  buildCurveCoordinates,
  filterCandidates,
  fromReduceSnapshot,
  type ReduceProgressSnapshot,
  type ReduceProgressState,
  type VerdictFilter,
} from "./reduceProgress";
import {
  BrandMark,
  IconAlert,
  IconCase,
  IconCopy,
  IconDiff,
  IconFolder,
  IconHistory,
  IconInspect,
  IconReduce,
  IconReport,
  IconRules,
  IconRun,
  IconShield,
} from "./icons";

type ProjectMeta = {
  project_id: string;
  name: string;
  mode: "snapshot_only" | "dual_import";
};

type ProjectStatus = {
  opened?: boolean;
  name?: string;
  mode?: string;
  readonly?: boolean;
  trial?: boolean;
};

type HistoryEntry = {
  run_id: string;
  baseline_label: string;
  candidate_label: string;
  status: string;
  outcome: string;
  archived: boolean;
  missing_inputs: string[];
};

type ClonedRun = {
  source_run_id: string;
  expired_input_ids: string[];
  draft: { draft_id: string };
};

type CleanupPreview = {
  deletes_files: boolean;
  reclaimable_bytes: number;
  blocked: boolean;
  block_reason?: string;
};

type ColumnRisk = {
  column_name: string;
  has_mixed_types: boolean;
  first_mixed_row?: number | null;
  leading_zero_count: number;
  first_leading_zero_row?: number | null;
  ambiguous_date_count: number;
  first_ambiguous_date_row?: number | null;
};

type PreviewRow = {
  logical_row: number;
  physical_start_row: number;
  kinds: string[];
};

type FieldRule = {
  canonical_name: string;
  field_type: string;
  decimal?: { scale: number; rounding?: string };
  date_format?: string;
  null_markers?: string[];
};

type RuleContract = {
  protocol: number;
  input_mapping: Record<string, string>;
  left_mapping: Record<string, string>;
  right_mapping: Record<string, string>;
  fields: FieldRule[];
  business_keys: string[];
  ignored_fields: { field: string; reason: string }[];
  allowed_changes: { rule_id: string; field: string; reason: string; revision: number; key_scope?: string }[];
};

type RuleDraft = {
  draft_id: string;
  name: string;
  config_json: string;
  edit_reason: string;
  base_profile_id?: string | null;
  base_revision?: number | null;
};

type RuleRevision = {
  profile_id: string;
  revision: number;
  name: string;
  config_json: string;
  edit_reason: string;
};

type RuleEditor = {
  draft: RuleDraft;
  revisions: RuleRevision[];
  latest_revision?: RuleRevision | null;
  default_contract: RuleContract;
};

type RuleCompile = {
  can_run: boolean;
  violations?: { field_path: string; code: string; message: string }[];
};

type RuleImpact = {
  can_run: boolean;
  compile?: RuleCompile;
  key_merge_risk_groups?: number;
  key_merge_risk_rows?: number;
  conversion_error_rows?: number;
};

type Blocker = { kind: string; location: string; detail: string };

type RunSide = {
  alias: string;
  revision: number;
  fingerprint: string;
  supports_reset?: boolean;
  reusable: boolean;
  block_reason?: string;
};

type RunCenter = {
  mode: string;
  left?: RunSide | null;
  right?: RunSide | null;
  seed_digest?: string | null;
  duration_ms?: number | null;
  recycle?: string;
  close_pending?: boolean;
  active?: boolean;
  hide_fake_diffs?: boolean;
  run?: {
    status?: string;
    summary?: string;
    show_diffs?: boolean;
    total_diff_items?: number;
    failed_sides?: string[];
  } | null;
};

type DiffRow = {
  diff_id: string;
  kind: string;
  kind_label: string;
  key: string;
  field?: string | null;
  left_label: string;
  right_label: string;
  selected: boolean;
  replay_blocked?: boolean;
};

type DiffPage = {
  run_id: string;
  mode: string;
  page_size: number;
  total_matched: number;
  has_more: boolean;
  next_cursor?: string | null;
  items: DiffRow[];
  selected_ids: string[];
  selected_count: number;
  hidden_count: number;
  replay_allowed: boolean;
  snapshot_blocks_replay: boolean;
};

type DiffEvidence = {
  left: { label: string; reason: string };
  right: { label: string; reason: string };
};

type CaseItem = {
  case_id: string;
  sample_digest?: string;
  positive_count?: number;
  forbidden_count?: number;
  left_alias?: string;
  right_alias?: string;
  valid: boolean;
  error?: string;
};

type CaseCandidate = {
  key: string;
  label: string;
  alias: string;
  fingerprint: string;
};

type CaseLibraryData = {
  cases: CaseItem[];
  candidates: CaseCandidate[];
  original_available: boolean;
  original_name?: string | null;
  original_digest?: string | null;
  has_trial_original_backup: boolean;
  missing_original_hint?: string | null;
  can_save_verified: boolean;
  readonly: boolean;
};

type CaseVerifyResult = {
  case_id: string;
  candidate_key: string;
  candidate_label: string;
  mode: string;
  quick_conclusion: string;
  quick_label: string;
  quick_positives_passed: boolean;
  quick_extra_changes: number;
  quick_rule_failures: number;
  full_scope_executed: boolean;
  full_conclusion: string;
  full_label: string;
  combined_conclusion: string;
  combined_label: string;
  full_pass: boolean;
  other_diff_keys: string[];
  full_extra_changes: number;
  full_rule_failures: number;
  original_available: boolean;
  missing_original_hint?: string | null;
};

type ReportCenterData = {
  runs: {
    run_id: string;
    mode: string;
    status: string;
    outcome: string;
    baseline_label: string;
    candidate_label: string;
    total_diff_items: number;
    missing_count: number;
    replayable: boolean;
    replay_label: string;
  }[];
  selected_run_id?: string | null;
  detail?: {
    run_id: string;
    mode: string;
    status: string;
    outcome: string;
    total_diff_items: number;
    shown_diff_items: number;
    truncated: boolean;
    unexecuted_steps: string[];
    limitations: string[];
    missing_artifacts: { kind: string; id: string; label: string; detail: string }[];
    has_missing_artifacts: boolean;
    replayable: boolean;
    replay_label: string;
    masked_items: string[];
    sensitive_attachment_warning: string;
  } | null;
  exported_reports: {
    report_id: string;
    run_id: string;
    dir_label: string;
    file_stem: string;
    includes_raw_values: boolean;
    masking_applied: boolean;
    has_html: boolean;
    has_json: boolean;
    generated_at: string;
  }[];
  trial: boolean;
};

type LocalReportSummary = {
  report_id: string;
  dir_label: string;
  file_stem: string;
  run_id: string;
  mode: string;
  outcome: string;
  masking_applied: boolean;
  includes_raw_values: boolean;
  total_diff_items: number;
  shown_diff_items: number;
  json_digest: string;
  html_readable: boolean;
  html_digest?: string | null;
};

type SanitizeFieldPolicy = {
  input_column: string;
  canonical_name?: string | null;
  classification: "replaceable" | "protected" | "unknown";
  impact_explanation: string;
};

type SanitizeRemainingPreview = {
  selected_columns: string[];
  remaining_columns: {
    input_column: string;
    classification: string;
    category_label: string;
    reason: string;
  }[];
  anonymization_disclaimer: string;
};

type SanitizeExportEntry = {
  export_id: string;
  extension_enabled: boolean;
  degraded_to_v1_summary: boolean;
  verify_status?: string | null;
  reproducible_copy_ready: boolean;
  copy_usability_label: string;
  attachment_scope: string;
  exported_files: { file_name: string; kind: string; sha256: string }[];
  remaining_sensitivity?: SanitizeRemainingPreview | null;
  anonymization_disclaimer: string;
  network_transmission_enabled: boolean;
  claims_full_anonymization: boolean;
  mapping_exported: boolean;
};

type SanitizeCenterData = {
  ready: boolean;
  run_id?: string;
  extension_enabled: boolean;
  reason?: string;
  sample_file_name?: string;
  preview?: {
    policy: {
      columns: SanitizeFieldPolicy[];
      replaceable_columns: string[];
      protected_columns: string[];
      unknown_columns: string[];
    };
    selection_preview?: SanitizeRemainingPreview | null;
    anonymization_disclaimer: string;
    network_transmission_enabled: boolean;
  };
  exports: SanitizeExportEntry[];
  network_transmission_enabled: boolean;
  claims_full_anonymization: boolean;
};

const ROW_HEIGHT = 48;
const VIEWPORT = 192;

const sideText = (label: string, side?: RunSide | null) => {
  if (!side) return `${label} 未选择`;
  if (!side.reusable) return `${label} ${side.alias} · ${side.block_reason ?? "阻止复用"}`;
  return `${label} ${side.alias} 修订 ${side.revision} · 指纹 ${side.fingerprint} · 重置 ${side.supports_reset ? "可重置" : "不可重置"}`;
};

const formatMap = (map: Record<string, string> = {}) =>
  Object.entries(map).map(([src, canon]) => `${src}=${canon}`).join(", ");

const parseMap = (text: string) => {
  const out: Record<string, string> = {};
  for (const part of text.split(/[,\n]/)) {
    const [src, canon] = part.split("=").map(item => item.trim());
    if (src && canon) out[src] = canon;
  }
  return out;
};

const parseContract = (raw: string, fallback: RuleContract): RuleContract => {
  try {
    const parsed = JSON.parse(raw) as RuleContract;
    if (parsed && parsed.protocol === 1 && Array.isArray(parsed.fields)) return parsed;
  } catch {
    /* 草稿尚未形成合法契约时回退到默认可编辑模板 */
  }
  return fallback;
};

type InspectResult = {
  ok?: boolean;
  summary?: string;
  scanned_rows?: number;
  column_count?: number;
  sampled?: boolean;
  input_digest?: string;
  columns?: ColumnRisk[];
  preview_rows?: PreviewRow[];
  blockers?: Blocker[];
};

const modeLabel = (mode?: string) =>
  mode === "dual_import" ? "双导入" : mode === "snapshot_only" ? "双快照" : "";

export function App() {
  const [status, setStatus] = useState("尚未打开项目");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [opened, setOpened] = useState(false);
  const [readonly, setReadonly] = useState(false);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [version, setVersion] = useState("");
  const [includeArchived, setIncludeArchived] = useState(false);
  const [selected, setSelected] = useState("");
  const [notice, setNotice] = useState("");
  const [trial, setTrial] = useState(false);
  const [artifact, setArtifact] = useState<{ artifact_id: string; file_name: string } | null>(null);
  const [delimiter, setDelimiter] = useState(",");
  const [inspectProgress, setInspectProgress] = useState("");
  const [inspect, setInspect] = useState<InspectResult | null>(null);
  const [rulesOpen, setRulesOpen] = useState(false);
  const [draft, setDraft] = useState<RuleDraft | null>(null);
  const [contract, setContract] = useState<RuleContract | null>(null);
  const [revisions, setRevisions] = useState<RuleRevision[]>([]);
  const [reviewing, setReviewing] = useState<RuleRevision | null>(null);
  const [dirty, setDirty] = useState(false);
  const [leftMap, setLeftMap] = useState("");
  const [rightMap, setRightMap] = useState("");
  const [keys, setKeys] = useState("");
  const [ignoreField, setIgnoreField] = useState("");
  const [ignoreReason, setIgnoreReason] = useState("");
  const [allowField, setAllowField] = useState("");
  const [allowReason, setAllowReason] = useState("");
  const [nullField, setNullField] = useState("product_name");
  const [nullMarkers, setNullMarkers] = useState("");
  const [scaleField, setScaleField] = useState("amount");
  const [scale, setScale] = useState("2");
  const [compile, setCompile] = useState<RuleCompile | null>(null);
  const [impact, setImpact] = useState<RuleImpact | null>(null);
  const [ruleNotice, setRuleNotice] = useState("");
  const [runOpen, setRunOpen] = useState(false);
  const [center, setCenter] = useState<RunCenter | null>(null);
  const [runNotice, setRunNotice] = useState("");
  const [selfCheck, setSelfCheck] = useState("");
  const [diffOpen, setDiffOpen] = useState(false);
  const [diffPage, setDiffPage] = useState<DiffPage | null>(null);
  const [diffKind, setDiffKind] = useState("");
  const [diffKey, setDiffKey] = useState("");
  const [diffField, setDiffField] = useState("");
  const [diffCursors, setDiffCursors] = useState<(string | null)[]>([null]);
  const [diffPageIndex, setDiffPageIndex] = useState(0);
  const [diffScroll, setDiffScroll] = useState(0);
  const [diffPreview, setDiffPreview] = useState("");
  const [diffEvidence, setDiffEvidence] = useState("");
  const [diffNotice, setDiffNotice] = useState("");
  const [reduceOpen, setReduceOpen] = useState(false);
  const [reduceState, setReduceState] = useState<ReduceProgressState | null>(null);
  const [reduceMaxCandidates, setReduceMaxCandidates] = useState("200");
  const [reduceBudgetMs, setReduceBudgetMs] = useState("600000");
  const [reduceFilter, setReduceFilter] = useState<VerdictFilter>("all");
  const [expandedSeq, setExpandedSeq] = useState<number | null>(null);
  const [reduceSample, setReduceSample] = useState<{
    file_name: string;
    digest: string;
    data_row_count: number;
    preview_lines: string[];
  } | null>(null);
  const [reduceNotice, setReduceNotice] = useState("");
  const [reduceRunsOpen, setReduceRunsOpen] = useState(false);
  const [reduceRuns, setReduceRuns] = useState<{
    run_id: string;
    parent_run_id: string;
    status: string;
    status_label: string;
    best_rows_count: number;
    original_rows: number;
    judgments: number;
    independently_rechecked: boolean;
    can_continue: boolean;
    has_checkpoint: boolean;
  }[]>([]);
  const [caseOpen, setCaseOpen] = useState(false);
  const [caseLib, setCaseLib] = useState<CaseLibraryData | null>(null);
  const [caseIdInput, setCaseIdInput] = useState("s1_case");
  const [selectedCaseId, setSelectedCaseId] = useState("");
  const [selectedCandidate, setSelectedCandidate] = useState("fixed_c");
  const [verifyResult, setVerifyResult] = useState<CaseVerifyResult | null>(null);
  const [caseNotice, setCaseNotice] = useState("");
  const [reportOpen, setReportOpen] = useState(false);
  const [reportCenter, setReportCenter] = useState<ReportCenterData | null>(null);
  const [reportSlot, setReportSlot] = useState("export_a");
  const [reportStem, setReportStem] = useState("s1_report");
  const [reportDir, setReportDir] = useState<{ dir_id: string; dir_name: string } | null>(null);
  const [includeRaw, setIncludeRaw] = useState(false);
  const [confirmSensitive, setConfirmSensitive] = useState(false);
  const [localSummary, setLocalSummary] = useState<LocalReportSummary | null>(null);
  const [reportNotice, setReportNotice] = useState("");
  const [sanitizeOpen, setSanitizeOpen] = useState(false);
  const [sanitizeCenter, setSanitizeCenter] = useState<SanitizeCenterData | null>(null);
  const [sanitizeSelected, setSanitizeSelected] = useState<string[]>([]);
  const [sanitizePreview, setSanitizePreview] = useState<SanitizeRemainingPreview | null>(null);
  const [sanitizeSlot, setSanitizeSlot] = useState("sanitize_a");
  const [sanitizeStem, setSanitizeStem] = useState("share_bundle");
  const [sanitizeIncludeSample, setSanitizeIncludeSample] = useState(false);
  const [sanitizeNotice, setSanitizeNotice] = useState("");
  const alertRef = useRef<HTMLParagraphElement | null>(null);

  useEffect(() => {
    if (error && alertRef.current) {
      alertRef.current.focus();
      alertRef.current.scrollIntoView?.({ block: "nearest" });
    }
  }, [error]);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError("");
    try {
      await action();
    } catch (err) {
      setError(err instanceof Error ? err.message : "操作失败");
    } finally {
      setBusy(false);
    }
  }

  function show(meta: ProjectMeta | ProjectStatus, extra = "") {
    const name = meta.name ?? "未命名项目";
    const mode = modeLabel(meta.mode);
    const flags = [
      "trial" in meta && meta.trial ? "试用" : "",
      "readonly" in meta && meta.readonly ? "只读" : "",
      extra,
    ].filter(Boolean);
    setStatus(`已打开 ${name}${mode ? ` · ${mode}` : ""}${flags.length ? ` · ${flags.join(" · ")}` : ""}`);
    setOpened(true);
    setReadonly(Boolean("readonly" in meta && meta.readonly));
    setTrial(Boolean(("trial" in meta && meta.trial) || extra === "试用"));
  }

  async function loadHistory(nextVersion = version, archived = includeArchived) {
    const rows = await dispatch<HistoryEntry[]>("query_history", {
      ...(nextVersion.trim() ? { version_label: nextVersion.trim() } : {}),
      include_archived: archived,
    });
    setHistory(rows);
    setSelected(current => rows.some(row => row.run_id === current) ? current : (rows[0]?.run_id ?? ""));
  }

  async function openAndLoad(meta: ProjectMeta | ProjectStatus, extra = "") {
    show(meta, extra);
    setNotice("");
    setArtifact(null);
    setInspect(null);
    setInspectProgress("");
    await loadHistory("", false);
    setVersion("");
    setIncludeArchived(false);
    await loadRules();
    setRunOpen(false);
    setCenter(null);
    setRunNotice("");
    setSelfCheck("");
    setDiffOpen(false);
    setDiffPage(null);
    setDiffKind("");
    setDiffKey("");
    setDiffField("");
    setDiffCursors([null]);
    setDiffPageIndex(0);
    setDiffScroll(0);
    setDiffPreview("");
    setDiffEvidence("");
    setDiffNotice("");
    setReduceOpen(false);
    setReduceState(null);
    setReduceFilter("all");
    setExpandedSeq(null);
    setReduceSample(null);
    setReduceNotice("");
    setReduceRunsOpen(false);
    setReduceRuns([]);
    setCaseOpen(false);
    setCaseLib(null);
    setSelectedCaseId("");
    setVerifyResult(null);
    setCaseNotice("");
    setReportOpen(false);
    setReportCenter(null);
    setReportDir(null);
    setIncludeRaw(false);
    setConfirmSensitive(false);
    setLocalSummary(null);
    setReportNotice("");
    setSanitizeOpen(false);
    setSanitizeCenter(null);
    setSanitizeSelected([]);
    setSanitizePreview(null);
    setSanitizeIncludeSample(false);
    setSanitizeNotice("");
  }

  async function loadSanitizeCenter(runId?: string) {
    const data = await dispatch<SanitizeCenterData>("load_sanitize_center", {
      ...(runId ? { run_id: runId } : {}),
    });
    setSanitizeCenter(data);
    setSanitizeOpen(true);
    return data;
  }

  async function loadReportCenter(runId?: string) {
    const data = await dispatch<ReportCenterData>("load_report_center", {
      ...(runId ? { run_id: runId } : {}),
    });
    setReportCenter(data);
    setReportOpen(true);
    return data;
  }

  async function loadCaseLibrary() {
    const lib = await dispatch<CaseLibraryData>("load_case_library", {});
    setCaseLib(lib);
    setCaseOpen(true);
    if (lib.cases.length && !lib.cases.some(item => item.case_id === selectedCaseId)) {
      setSelectedCaseId(lib.cases[0].case_id);
    }
    if (lib.candidates.length && !lib.candidates.some(item => item.key === selectedCandidate)) {
      setSelectedCandidate(lib.candidates[0].key);
    }
    return lib;
  }

  async function loadReduceRuns() {
    const res = await dispatch<{ runs: typeof reduceRuns }>("list_reduce_runs", {});
    setReduceRuns(res.runs);
    setReduceRunsOpen(true);
    return res.runs;
  }

  async function reopenReduceRun(runId: string) {
    setReduceSample(null);
    setExpandedSeq(null);
    const snap = await dispatch<ReduceProgressSnapshot>("reopen_reduce_run", { run_id: runId });
    const next = fromReduceSnapshot(snap);
    setReduceState(next);
    setReduceOpen(true);
    setReduceNotice(next.status_label);
    return next;
  }

  async function loadReduceProgress(runId?: string) {
    const snap = await dispatch<ReduceProgressSnapshot>("load_reduce_progress", {
      ...(runId ? { run_id: runId } : {}),
    });
    const next = fromReduceSnapshot(snap);
    setReduceState(next);
    setReduceOpen(true);
    return next;
  }

  async function startReduceRun() {
    const maxCandidates = Number(reduceMaxCandidates);
    const totalBudgetMs = Number(reduceBudgetMs);
    if (!Number.isInteger(maxCandidates) || maxCandidates < 1) {
      throw new Error("候选预算必须为正整数");
    }
    if (!Number.isInteger(totalBudgetMs) || totalBudgetMs < 1) {
      throw new Error("时间预算必须为正整数毫秒");
    }
    setReduceSample(null);
    setExpandedSeq(null);
    setReduceNotice("");
    const started = await dispatch<{ run_id: string }>("start_reduce", {
      max_candidates: maxCandidates,
      total_budget_ms: totalBudgetMs,
      cache_enabled: true,
    });
    const initial = await loadReduceProgress(started.run_id);
    setReduceNotice(initial.status_label);
  }

  async function loadRunCenter() {
    const next = await dispatch<RunCenter>("load_run_center", {});
    setCenter(next);
    setRunOpen(true);
    return next;
  }

  async function loadDiffPage(index = diffPageIndex, cursors = diffCursors, kind = diffKind, key = diffKey, field = diffField) {
    const cursor = cursors[index] ?? null;
    const next = await dispatch<DiffPage>("load_diff_workbench", {
      page_size: 2,
      ...(kind ? { kinds: [kind] } : {}),
      ...(key.trim() ? { key_query: key.trim() } : {}),
      ...(field.trim() ? { field: field.trim() } : {}),
      ...(cursor ? { cursor } : {}),
    });
    setDiffPage(next);
    setDiffOpen(true);
    setDiffPageIndex(index);
    setDiffCursors(cursors);
    return next;
  }

  useEffect(() => {
    if (!opened || !runOpen) return;
    const timer = window.setInterval(() => {
      void dispatch<RunCenter>("load_run_center", {}).then(setCenter).catch(() => undefined);
    }, 400);
    return () => window.clearInterval(timer);
  }, [opened, runOpen]);

  const activeReduceId = reduceState?.run_id;
  const activeReduceTerminal = reduceState?.terminal ?? true;
  const activeReduceStatus = reduceState?.status;

  useEffect(() => {
    if (!opened || !activeReduceId || activeReduceTerminal || activeReduceStatus === "ready") return;
    let disposed = false;
    const feed = new RunFeed(
      activeReduceId,
      event => {
        if (disposed) return;
        setReduceState(current => (current ? applyReduceEvent(current, event) : current));
        if (event.event === "terminal") {
          void dispatch<ReduceProgressSnapshot>("load_reduce_progress", { run_id: activeReduceId })
            .then(snap => {
              const next = fromReduceSnapshot(snap);
              setReduceState(next);
              setReduceNotice(next.status_label);
            })
            .catch(() => undefined);
        }
      },
      () => undefined,
    );
    void feed.subscribe().catch(() => undefined);
    const timer = window.setInterval(() => {
      void dispatch<ReduceProgressSnapshot>("load_reduce_progress", { run_id: activeReduceId })
        .then(snap => {
          if (disposed) return;
          const next = fromReduceSnapshot(snap);
          setReduceState(next);
          if (next.terminal) {
            setReduceNotice(next.status_label);
          }
        })
        .catch(() => undefined);
    }, 250);
    return () => {
      disposed = true;
      feed.close();
      window.clearInterval(timer);
    };
  }, [opened, activeReduceId, activeReduceTerminal, activeReduceStatus]);

  function applyContract(next: RuleContract) {
    setContract(next);
    setLeftMap(formatMap(next.left_mapping));
    setRightMap(formatMap(next.right_mapping));
    setKeys(next.business_keys.join(","));
    setIgnoreField(next.ignored_fields[0]?.field ?? "");
    setIgnoreReason(next.ignored_fields[0]?.reason ?? "");
    setAllowField(next.allowed_changes[0]?.field ?? "");
    setAllowReason(next.allowed_changes[0]?.reason ?? "");
    const amount = next.fields.find(field => field.canonical_name === "amount");
    setScale(String(amount?.decimal?.scale ?? 2));
    const named = next.fields.find(field => field.canonical_name === nullField) ?? next.fields[0];
    setNullMarkers((named?.null_markers ?? []).join(","));
  }

  function currentContract(): RuleContract {
    if (!contract) throw new Error("尚未加载规则");
    const fields = contract.fields.map(field => {
      const next = { ...field };
      if (field.canonical_name === scaleField && field.field_type === "decimal") {
        next.decimal = { scale: Number(scale) || 0, rounding: field.decimal?.rounding ?? "half_up" };
      }
      if (field.canonical_name === nullField) {
        next.null_markers = nullMarkers.split(",").map(item => item.trim()).filter(Boolean);
      }
      return next;
    });
    return {
      ...contract,
      left_mapping: parseMap(leftMap),
      right_mapping: parseMap(rightMap),
      input_mapping: parseMap(leftMap),
      fields,
      business_keys: keys.split(",").map(item => item.trim()).filter(Boolean),
      ignored_fields: ignoreField.trim()
        ? [{ field: ignoreField.trim(), reason: ignoreReason.trim() || "未填写理由" }]
        : [],
      allowed_changes: allowField.trim()
        ? [{
            rule_id: "allow-1",
            field: allowField.trim(),
            reason: allowReason.trim() || "未填写理由",
            revision: (draft?.base_revision ?? 1) + 1,
          }]
        : [],
    };
  }

  async function loadRules() {
    const editor = await dispatch<RuleEditor>("load_rule_editor", {});
    setDraft(editor.draft);
    setRevisions(editor.revisions);
    applyContract(parseContract(editor.draft.config_json, editor.default_contract));
    setReviewing(null);
    setDirty(false);
    setCompile(null);
    setImpact(null);
    setRuleNotice("");
    setRulesOpen(true);
  }

  async function saveDraft(reason = "离开前保留草稿") {
    if (!draft || readonly) return;
    const saved = await dispatch<RuleDraft>("save_rule_draft", {
      draft_id: draft.draft_id || undefined,
      name: draft.name || "规则草稿",
      config_json: JSON.stringify(currentContract()),
      edit_reason: reason,
      base_profile_id: draft.base_profile_id ?? revisions.at(-1)?.profile_id,
      base_revision: draft.base_revision ?? revisions.at(-1)?.revision,
    });
    setDraft(saved);
    setDirty(false);
    setRuleNotice("已保留规则草稿");
  }

  async function leaveRules() {
    if (dirty) {
      const keep = window.confirm("规则尚未保存为修订。是否保留草稿并离开？");
      if (!keep) return;
      await saveDraft();
    }
    setRulesOpen(false);
  }

  async function chooseInput(next: { artifact_id: string; file_name: string }) {
    setArtifact(next);
    setInspect(null);
    setInspectProgress("");
  }

  async function runInspect(full: boolean) {
    if (!artifact) throw new Error("请先选择输入");
    setInspect(null);
    setInspectProgress(full ? "正在全量扫描" : "正在采样预览");
    const started = await dispatch<{ run_id: string }>("inspect", {
      artifact_id: artifact.artifact_id, full_scan: full, delimiter,
    });
    const feed = new RunFeed(started.run_id, event => setInspectProgress(event.stage), error => {
      throw error instanceof Error ? error : new Error("检查进度中断");
    });
    await feed.subscribe();
    for (let i = 0; i < 200 && feed.exitCode === undefined; i++) {
      await new Promise(resolve => setTimeout(resolve, 50));
      await feed.refresh();
    }
    feed.close();
    if (feed.exitCode === undefined) throw new Error("检查未在时限内结束");
    setInspect(await dispatch<InspectResult>("inspect_result", { run_id: started.run_id }));
    setInspectProgress(feed.exitCode === 0 ? "检查完成" : "检查未通过");
  }

  const current = history.find(row => row.run_id === selected);

  const entryActions = (
    <div className="actions">
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_trial", {}), "试用");
      })}><IconRun size={14} />试用示例</button>
      <button disabled={busy} onClick={() => run(async () => {
        const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
        await openAndLoad(await dispatch<ProjectMeta>("create_project", {
          dir_id: dir.dir_id, name: dir.dir_name, mode: "snapshot_only",
        }));
      })}><IconDiff size={14} />双快照</button>
      <button disabled={busy} onClick={() => run(async () => {
        const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
        await openAndLoad(await dispatch<ProjectMeta>("create_project", {
          dir_id: dir.dir_id, name: dir.dir_name, mode: "dual_import",
        }));
      })}><IconReduce size={14} />双导入</button>
      <button disabled={busy} onClick={() => run(async () => {
        const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
        await dispatch<ProjectMeta>("open_project", { dir_id: dir.dir_id, readonly: false });
        await openAndLoad(await dispatch<ProjectStatus>("project_status", {}));
      })}><IconFolder size={14} />打开项目</button>
      <button disabled={busy} onClick={() => run(async () => {
        const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
        await dispatch<ProjectMeta>("open_project", { dir_id: dir.dir_id, readonly: true });
        await openAndLoad(await dispatch<ProjectStatus>("project_status", {}));
      })}><IconShield size={14} />只读打开</button>
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_run_trial", {}), "运行试用");
        await loadRunCenter();
      })}>试用运行</button>
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_diff_trial", {}), "差异试用");
        await loadRunCenter();
      })}>试用差异</button>
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_case_trial", {}), "案例试用");
        await loadCaseLibrary();
      })}>试用案例与修复</button>
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_snapshot_diff_trial", {}), "快照差异试用");
        await loadDiffPage(0, [null], "", "", "");
      })}>试用快照差异</button>
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_ambiguous_diff_trial", {}), "歧义差异试用");
        await loadDiffPage(0, [null], "", "", "");
      })}>试用歧义差异</button>
    </div>
  );

  if (!opened) {
    return (
      <main>
        <div className="welcome-shell">
          <aside className="welcome-brand">
            <div>
              <div className="brand-lockup">
                <BrandMark size={38} />
                <h1>DataRepro</h1>
              </div>
              <p role="status" className="status-pill">{status}</p>
              <p className="welcome-subtitle">
                面向结构化表格导入的跨版本结果比对、最小故障样本自动约简、回归修复对照与本地脱敏分享工作台。
              </p>
              <ul className="welcome-stages">
                <li><IconInspect size={15} />CSV / 纯值 XLSX 全量风险预检与声明式规则</li>
                <li><IconDiff size={15} />键序归并、歧义隔离与跨页组合差异定位</li>
                <li><IconReduce size={15} />预算可控分块约简、逐行复检与双轮独立重放</li>
                <li><IconShield size={15} />默认遮盖脱敏报告与受保护字段替换复验</li>
              </ul>
            </div>
            <p className="welcome-footnote">离线本机运行 · 无自动外发 · 原样本只读保护</p>
          </aside>
          <div className="welcome-panel">
            <div>
              <h2 className="welcome-heading">开始新的比对与回归任务</h2>
              <p className="welcome-desc">
                选择新建或打开本地项目目录，或一键进入内置合成样例体验完整分析链路。
              </p>
            </div>
            {error ? (
              <p role="alert" ref={alertRef} tabIndex={-1}>
                <IconAlert size={16} />
                <span>{error}</span>
              </p>
            ) : null}
            {entryActions}
          </div>
        </div>
      </main>
    );
  }

  return (
    <main className="opened">
      <aside className="sidebar" aria-label="工作台导航">
        <div className="brand-lockup">
          <BrandMark size={30} />
          <h1>DataRepro</h1>
        </div>
        <p role="status" className="sidebar-status">{status}</p>
        <p className="sidebar-section-label">工作流面板</p>
        <nav className="sidebar-nav">
          <a href="#panel-history" className={history.length ? "is-active" : undefined}>
            <IconHistory size={15} />运行历史<span className={history.length ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a href="#panel-inspect" className={inspect ? "is-active" : undefined}>
            <IconInspect size={15} />输入预检<span className={inspect ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a href="#panel-rules" className={rulesOpen ? "is-active" : undefined}>
            <IconRules size={15} />规则编辑<span className={rulesOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a href="#panel-run" className={runOpen ? "is-active" : undefined}>
            <IconRun size={15} />运行中心<span className={runOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a href="#panel-diff" className={diffOpen ? "is-active" : undefined}>
            <IconDiff size={15} />差异工作台<span className={diffOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a href="#panel-reduce" className={reduceOpen || reduceRunsOpen ? "is-active" : undefined}>
            <IconReduce size={15} />约简与恢复<span className={reduceOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a href="#panel-case" className={caseOpen ? "is-active" : undefined}>
            <IconCase size={15} />案例与修复<span className={caseOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a href="#panel-report" className={reportOpen ? "is-active" : undefined}>
            <IconReport size={15} />历史报告<span className={reportOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a href="#panel-sanitize" className={sanitizeOpen ? "is-active" : undefined}>
            <IconShield size={15} />脱敏与分享<span className={sanitizeOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
        </nav>
        <div className="sidebar-switcher">
          <p className="sidebar-section-label">切换项目或试验场景</p>
          {entryActions}
        </div>
      </aside>
      <div className="workspace-main">
        <header className="workspace-topbar">
          <div className="topbar-meta">
            <span className="topbar-badge">{trial ? "内置试验环境" : "本地工作区"}</span>
            {readonly ? <span className="topbar-badge warn">只读模式</span> : null}
          </div>
          <div className="actions reduce-nav">
            <button disabled={busy} onClick={() => run(async () => { await loadReduceRuns(); })}><IconHistory size={14} />约简历史与恢复</button>
            <button disabled={busy} onClick={() => run(async () => { await loadCaseLibrary(); })}><IconCase size={14} />打开案例库</button>
            <button disabled={busy} onClick={() => run(async () => { await loadReportCenter(); })}><IconReport size={14} />历史报告与导出</button>
            <button disabled={busy} onClick={() => run(async () => { await loadSanitizeCenter(); })}><IconShield size={14} />脱敏副本与分享</button>
            {reduceState && !reduceOpen ? (
              <button className="btn-primary" disabled={busy} onClick={() => run(async () => { await reopenReduceRun(reduceState.run_id); })}>回到约简任务</button>
            ) : null}
          </div>
        </header>
        <div className="workspace-content">
          {error ? (
            <p role="alert" ref={alertRef} tabIndex={-1}>
              <IconAlert size={16} />
              <span>{error}</span>
            </p>
          ) : null}
          <section id="panel-history" className="panel history" aria-label="运行历史">
            <div className="panel-head">
              <div className="panel-title">
                <IconHistory size={17} />
                <h2>运行历史</h2>
              </div>
              <span className="panel-hint">按版本筛选、只读复制或预览清理范围</span>
            </div>
            <form className="filters" onSubmit={event => {
              event.preventDefault();
              void run(() => loadHistory());
            }}>
              <label>
                版本
                <input value={version} onChange={event => setVersion(event.target.value)} />
              </label>
              <label>
                <input type="checkbox" checked={includeArchived}
                  onChange={event => setIncludeArchived(event.target.checked)} />
                包含已归档
              </label>
              <button disabled={busy} type="submit">筛选历史</button>
            </form>
            {history.length === 0 ? <p>没有匹配的运行</p> : (
              <ul>
                {history.map(row => (
                  <li key={row.run_id}>
                    <label>
                      <input type="radio" name="run" checked={selected === row.run_id}
                        onChange={() => setSelected(row.run_id)} />
                      {row.baseline_label} / {row.candidate_label} · {row.status} · {row.outcome}
                      {row.archived ? " · 已归档" : ""}
                      {row.missing_inputs.length ? ` · 缺失附件 ${row.missing_inputs.length}` : ""}
                    </label>
                  </li>
                ))}
              </ul>
            )}
            <div className="actions">
              <button disabled={busy || readonly || !selected} onClick={() => run(async () => {
                const cloned = await dispatch<ClonedRun>("clone_run", { run_id: selected });
                await loadHistory();
                setNotice(cloned.expired_input_ids.length
                  ? `已复制 ${cloned.source_run_id}，需重选 ${cloned.expired_input_ids.length} 个附件`
                  : `已复制 ${cloned.source_run_id}，历史未改`);
              })}>复制运行</button>
              <button disabled={busy || readonly || !selected} onClick={() => run(async () => {
                await dispatch("archive_run", { run_id: selected });
                await loadHistory();
                setNotice("已归档所选运行");
              })}>归档运行</button>
              <button disabled={busy || !selected} onClick={() => run(async () => {
                const preview = await dispatch<CleanupPreview>("preview_cleanup", {
                  action: "archive_run", run_id: selected,
                });
                setNotice(preview.blocked
                  ? (preview.block_reason ?? "清理被阻止")
                  : preview.deletes_files
                    ? `清理将删除文件，可回收 ${preview.reclaimable_bytes} 字节`
                    : "归档预览不删除文件");
              })}>预览清理</button>
            </div>
            {current?.missing_inputs.map(inputId => (
              <div className="actions" key={inputId}>
                <button disabled={busy || readonly} onClick={() => run(async () => {
                  const file = await dispatch<{ artifact_id: string; file_name: string }>("pick_input", {});
                  await dispatch("rebind_input", { input_id: inputId, artifact_id: file.artifact_id });
                  await loadHistory();
                  setNotice(`已重新绑定 ${file.file_name}`);
                })}>重新选择附件</button>
              </div>
            ))}
            {notice ? <p role="note">{notice}</p> : null}
          </section>

          <section id="panel-inspect" className="panel inspect" aria-label="输入预检">
            <div className="panel-head">
              <div className="panel-title">
                <IconInspect size={17} />
                <h2>输入预检</h2>
              </div>
              <span className="panel-hint">采样与全量类型剖析，阻断公式、宏与前导零风险</span>
            </div>
            <div className="filters">
              <button disabled={busy} onClick={() => run(async () => {
                await chooseInput(await dispatch("pick_input", {}));
              })}><IconFolder size={14} />选择输入</button>
              {trial ? (
                <>
                  <button disabled={busy} onClick={() => run(async () => {
                    await chooseInput(await dispatch("register_trial_input", { side: "left" }));
                  })}>检查左侧样本</button>
                  <button disabled={busy} onClick={() => run(async () => {
                    await chooseInput(await dispatch("register_trial_input", { side: "right" }));
                  })}>检查右侧样本</button>
                </>
              ) : null}
              <label>
                分隔符
                <select value={delimiter} onChange={event => setDelimiter(event.target.value)}>
                  <option value=",">逗号</option>
                  <option value=";">分号</option>
                  <option value="tab">制表符</option>
                  <option value="|">竖线</option>
                </select>
              </label>
            </div>
            <div className="inspect-meta">
              {artifact ? <p>当前输入 <code className="sku-token">{artifact.file_name}</code></p> : <p>尚未选择输入</p>}
              <div className="actions" style={{ marginTop: 0 }}>
                <button disabled={busy || !artifact} onClick={() => run(() => runInspect(false))}>采样预览</button>
                <button className="btn-primary" disabled={busy || !artifact} onClick={() => run(() => runInspect(true))}>全量扫描</button>
              </div>
            </div>
            {inspectProgress ? <p className="inspect-progress">{inspectProgress}</p> : null}
            {inspect ? (
              <div className="inspect-result">
                {inspect.ok === false ? (
                  <>
                    <p>{inspect.summary ?? "检查未通过"}</p>
                    <ul>
                      {(inspect.blockers ?? []).map(blocker => (
                        <li key={`${blocker.kind}-${blocker.location}`}>
                          {blocker.kind} · {blocker.location} · {blocker.detail}
                        </li>
                      ))}
                    </ul>
                  </>
                ) : (
                  <>
                    <p>{inspect.sampled ? "采样预览" : "全量扫描"} · {inspect.scanned_rows} 行 · {inspect.column_count} 列</p>
                    <ul>
                      {(inspect.columns ?? []).map(column => (
                        <li key={column.column_name}>
                          {column.column_name}
                          {column.has_mixed_types ? ` · 混合类型，首行 ${column.first_mixed_row}` : ""}
                          {column.leading_zero_count ? ` · 前导零，首行 ${column.first_leading_zero_row}` : ""}
                          {column.ambiguous_date_count ? ` · 歧义日期，首行 ${column.first_ambiguous_date_row}` : ""}
                        </li>
                      ))}
                    </ul>
                    <ol>
                      {(inspect.preview_rows ?? []).map(row => (
                        <li key={row.logical_row}>
                          逻辑行 {row.logical_row} · 物理行 {row.physical_start_row} · {row.kinds.join("/")}
                        </li>
                      ))}
                    </ol>
                  </>
                )}
              </div>
            ) : null}
          </section>

          {(!rulesOpen || !runOpen) ? (
            <div className="panel-opener-bar">
              {!rulesOpen ? (
                <button disabled={busy} onClick={() => run(loadRules)}><IconRules size={14} />打开规则</button>
              ) : null}
              {!runOpen ? (
                <button disabled={busy} onClick={() => run(async () => { await loadRunCenter(); })}><IconRun size={14} />打开运行中心</button>
              ) : null}
            </div>
          ) : null}

          {rulesOpen && contract ? (
            <section id="panel-rules" className="panel rules" aria-label="规则编辑">
              <div className="panel-head">
                <div className="panel-title">
                  <IconRules size={17} />
                  <h2>规则编辑</h2>
                </div>
                <span className="panel-hint">
                  {reviewing ? `只读回看修订 ${reviewing.revision}` : "声明式比较契约与不可变修订管理"}
                </span>
              </div>
              {reviewing ? <p>正在回看修订 {reviewing.revision} · {reviewing.edit_reason}</p> : <p>当前草稿可编辑，历史修订只能新建</p>}
              <div className="rules-grid">
                <label>
                  左侧映射
                  <input value={leftMap} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setLeftMap(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  右侧映射
                  <input value={rightMap} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setRightMap(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  业务键
                  <input value={keys} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setKeys(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  精度字段
                  <input value={scaleField} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setScaleField(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  小数位
                  <input value={scale} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setScale(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  空值字段
                  <input value={nullField} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setNullField(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  空值标记
                  <input value={nullMarkers} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setNullMarkers(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  忽略字段
                  <input value={ignoreField} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setIgnoreField(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  忽略理由
                  <input value={ignoreReason} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setIgnoreReason(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  允许字段
                  <input value={allowField} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setAllowField(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  允许理由
                  <input value={allowReason} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setAllowReason(event.target.value); setDirty(true); }} />
                </label>
              </div>
              <div className="actions">
                <button disabled={busy || readonly || Boolean(reviewing)} onClick={() => run(() => saveDraft("手动保存草稿"))}>保存草稿</button>
                <button disabled={busy || Boolean(reviewing)} onClick={() => run(async () => {
                  const compiled = await dispatch<RuleCompile>("compile_rule_draft", {
                    config_json: JSON.stringify(currentContract()),
                  });
                  setCompile(compiled);
                  setRuleNotice(compiled.can_run ? "规则可以运行" : `冲突规则不能运行：${compiled.violations?.[0]?.code ?? "RULE_CONFLICT"}`);
                })}>检查冲突</button>
                <button disabled={busy || Boolean(reviewing)} onClick={() => run(async () => {
                  const file = artifact ?? (trial
                    ? await dispatch<{ artifact_id: string; file_name: string }>("register_trial_input", { side: "left" })
                    : null);
                  if (!file) throw new Error("请先选择输入");
                  if (!artifact) setArtifact(file);
                  const preview = await dispatch<RuleImpact>("preview_rule_impact", {
                    artifact_id: file.artifact_id,
                    config_json: JSON.stringify(currentContract()),
                    full_scan: true,
                  });
                  setImpact(preview);
                  setCompile(preview.compile ?? { can_run: preview.can_run });
                  setRuleNotice(preview.can_run
                    ? `键合并 ${preview.key_merge_risk_groups} 组 ${preview.key_merge_risk_rows} 行`
                    : `冲突规则不能运行：${preview.compile?.violations?.[0]?.code ?? "RULE_CONFLICT"}`);
                })}>预演影响</button>
                <button className="btn-primary" disabled={busy || readonly || Boolean(reviewing) || !draft?.draft_id} onClick={() => run(async () => {
                  await saveDraft("保存新修订");
                  const frozen = await dispatch<RuleRevision>("freeze_rule_revision", { draft_id: draft!.draft_id });
                  await loadRules();
                  setRuleNotice(`已保存修订 ${frozen.revision}`);
                })}>保存新修订</button>
                <button disabled={busy} onClick={() => run(leaveRules)}>离开规则</button>
              </div>
              {revisions.length ? (
                <ul className="rule-revisions">
                  {revisions.map(item => (
                    <li key={`${item.profile_id}-${item.revision}`}>
                      <button disabled={busy} onClick={() => run(async () => {
                        if (dirty) {
                          const keep = window.confirm("规则尚未保存为修订。是否保留草稿并回看旧版？");
                          if (!keep) return;
                          await saveDraft();
                        }
                        const rev = await dispatch<RuleRevision>("get_rule_revision", {
                          profile_id: item.profile_id, revision: item.revision,
                        });
                        setReviewing(rev);
                        applyContract(parseContract(rev.config_json, contract));
                        setDirty(false);
                        setRuleNotice(`已回看修订 ${rev.revision}`);
                      })}>{`回看修订 ${item.revision}`}</button>
                    </li>
                  ))}
                </ul>
              ) : null}
              {reviewing ? (
                <div className="actions">
                  <button disabled={busy || readonly} onClick={() => run(async () => {
                    setReviewing(null);
                    await loadRules();
                    setRuleNotice("已回到草稿，保存将新建修订");
                  })}>回到草稿</button>
                </div>
              ) : null}
              {compile && !compile.can_run ? (
                <ul className="rule-conflicts">
                  {(compile.violations ?? []).map(item => (
                    <li key={`${item.field_path}-${item.code}`}>{item.field_path} · {item.code} · {item.message}</li>
                  ))}
                </ul>
              ) : null}
              {impact?.can_run ? <p className="rule-impact">影响预览 · 键合并 {impact.key_merge_risk_groups} 组 · {impact.key_merge_risk_rows} 行</p> : null}
              {ruleNotice ? <p role="note">{ruleNotice}</p> : null}
            </section>
          ) : null}

          {runOpen && center ? (
            <section id="panel-run" className="panel run-center" aria-label="运行中心">
              <div className="panel-head">
                <div className="panel-title">
                  <IconRun size={17} />
                  <h2>运行中心</h2>
                </div>
                <span className="panel-hint">受信适配器指纹核对、隔离执行与进程树回收</span>
              </div>
              <div className="run-grid">
                <p className="run-kv">{sideText("左侧", center.left)}</p>
                <p className="run-kv">{sideText("右侧", center.right)}</p>
                <p className="run-kv">种子 {center.seed_digest ?? "未选择"}</p>
                <p className="run-kv">状态 {center.run?.status ?? (center.active ? "running" : "尚未运行")} · 耗时 {center.duration_ms ?? 0} ms</p>
                <p className="run-kv full-span">
                  回收 {center.recycle || "没有活动任务"}
                  {center.hide_fake_diffs ? " · 单侧失败，未展示假差异" : ""}
                  {center.run?.show_diffs ? ` · 差异 ${center.run.total_diff_items ?? 0} 项` : ""}
                </p>
              </div>
              {selfCheck ? <p role="note">{selfCheck}</p> : null}
              {center.close_pending ? (
                <div className="close-prompt">
                  <p>活动任务尚未结束，可等待完成或取消</p>
                  <button disabled={busy} onClick={() => run(async () => {
                    const result = await dispatch<{ recycle: string }>("confirm_close", { action: "wait" });
                    setRunNotice(result.recycle);
                    await loadRunCenter();
                  })}>等待完成</button>
                  <button className="btn-danger" disabled={busy} onClick={() => run(async () => {
                    const result = await dispatch<{ recycle: string }>("confirm_close", { action: "cancel" });
                    setRunNotice(result.recycle);
                    await loadRunCenter();
                  })}>取消任务</button>
                </div>
              ) : null}
              <div className="actions">
                <button disabled={busy} onClick={() => run(async () => {
                  await dispatch("check_run_adapters", {});
                  setRunNotice("两侧指纹可复用");
                  await loadRunCenter();
                })}>核对指纹</button>
                <button disabled={busy || readonly} onClick={() => run(async () => {
                  const report = await dispatch<{ stable: boolean; reset_declared: boolean }>("start_self_check", { side: "left" });
                  setSelfCheck(`左侧自检 ${report.stable ? "稳定" : "不稳定"} · ${report.reset_declared ? "已声明重置" : "未声明重置"}`);
                })}>自检左侧</button>
                <button disabled={busy || readonly} onClick={() => run(async () => {
                  const report = await dispatch<{ stable: boolean; reset_declared: boolean }>("start_self_check", { side: "right" });
                  setSelfCheck(`右侧自检 ${report.stable ? "稳定" : "不稳定"} · ${report.reset_declared ? "已声明重置" : "未声明重置"}`);
                })}>自检右侧</button>
                <button className="btn-primary" disabled={busy || readonly} onClick={() => run(async () => {
                  const started = await dispatch<{ run_id: string }>("start_dual_run", {});
                  const feed = new RunFeed(started.run_id, () => undefined, error => {
                    throw error instanceof Error ? error : new Error("运行进度中断");
                  });
                  await feed.subscribe();
                  for (let i = 0; i < 400 && feed.exitCode === undefined; i++) {
                    await new Promise(resolve => setTimeout(resolve, 50));
                    await feed.refresh();
                  }
                  feed.close();
                  const next = await loadRunCenter();
                  setRunNotice(next.hide_fake_diffs ? "单侧失败，未展示假差异" : "运行结束");
                })}>开始运行</button>
                <button className="btn-danger" disabled={busy} onClick={() => run(async () => {
                  const result = await dispatch<{ recycle: string }>("cancel_compare", {});
                  setRunNotice(result.recycle);
                  await loadRunCenter();
                })}>取消运行</button>
                <button disabled={busy} onClick={() => run(async () => {
                  const result = await dispatch<{ hint: string }>("switch_offline", {});
                  setRunNotice(result.hint);
                })}>改走离线</button>
                <button disabled={busy} onClick={() => run(async () => {
                  const result = await dispatch<{ allow: boolean; prompt?: string; recycle?: string }>("prepare_close", {});
                  setRunNotice(result.allow ? (result.recycle ?? "可以关闭窗口") : (result.prompt ?? "活动任务尚未结束"));
                  await loadRunCenter();
                })}>尝试关闭</button>
                {center.run?.show_diffs ? (
                  <button className="btn-primary" disabled={busy} onClick={() => run(async () => {
                    await loadDiffPage(0, [null], "", "", "");
                  })}><IconDiff size={14} />打开差异工作台</button>
                ) : null}
              </div>
              {runNotice ? <p role="note">{runNotice}</p> : null}
            </section>
          ) : null}

          {diffOpen && diffPage ? (
            <section id="panel-diff" className="panel diff-workbench" aria-label="差异工作台">
              <div className="panel-head">
                <div className="panel-title">
                  <IconDiff size={17} />
                  <h2>差异工作台</h2>
                </div>
                <span className="panel-hint">跨页组合目标选择、来源证据与等宽货号复制</span>
              </div>
              <form className="filters" onSubmit={event => {
                event.preventDefault();
                void run(async () => {
                  await loadDiffPage(0, [null]);
                });
              }}>
                <label>
                  类别
                  <select value={diffKind} onChange={event => setDiffKind(event.target.value)}>
                    <option value="">全部</option>
                    <option value="missing">缺失</option>
                    <option value="added">新增</option>
                    <option value="modified">修改</option>
                    <option value="ambiguous_group">歧义组</option>
                  </select>
                </label>
                <label>
                  键
                  <input value={diffKey} onChange={event => setDiffKey(event.target.value)} />
                </label>
                <label>
                  字段
                  <input value={diffField} onChange={event => setDiffField(event.target.value)} />
                </label>
                <button disabled={busy} type="submit">筛选差异</button>
              </form>
              <p className="diff-summary-line">
                已选 {diffPage.selected_count} 项 · 隐藏 {diffPage.hidden_count} 项 · 匹配 {diffPage.total_matched} 项
              </p>
              <div
                className="diff-viewport"
                onScroll={event => setDiffScroll(event.currentTarget.scrollTop)}
              >
                <div style={{ height: diffPage.items.length * ROW_HEIGHT, position: "relative" }}>
                  {diffPage.items.map((item, index) => {
                    const top = index * ROW_HEIGHT;
                    const visible = top + ROW_HEIGHT >= diffScroll && top <= diffScroll + VIEWPORT;
                    if (!visible) return null;
                    return (
                      <label
                        key={item.diff_id}
                        className={item.selected ? "diff-row is-selected" : "diff-row"}
                        style={{ top }}
                      >
                        <input
                          type="checkbox"
                          checked={item.selected}
                          disabled={busy}
                          onChange={event => {
                            const selected = event.target.checked;
                            void run(async () => {
                              await dispatch("select_diff", { diff_id: item.diff_id, selected });
                              await loadDiffPage();
                            });
                          }}
                        />
                        <span className={`kind-chip ${item.kind}`}>{item.kind_label}</span>
                        <code className="sku-token">{item.key}</code>
                        {item.field ? <span>· {item.field}</span> : null}
                        <span>· 左 {item.left_label} · 右 {item.right_label}</span>
                        <button
                          type="button"
                          className="copy-sku"
                          disabled={busy}
                          onClick={event => {
                            event.preventDefault();
                            event.stopPropagation();
                            void (navigator.clipboard?.writeText(item.key).catch(() => undefined) ?? Promise.resolve());
                            setDiffNotice(`已复制货号 ${item.key}`);
                          }}
                        >
                          <IconCopy size={13} />复制货号
                        </button>
                      </label>
                    );
                  })}
                </div>
              </div>
              <div className="actions">
                <button disabled={busy || diffPageIndex === 0} onClick={() => run(async () => {
                  await loadDiffPage(diffPageIndex - 1);
                })}>上一页</button>
                <button disabled={busy || !diffPage.has_more} onClick={() => run(async () => {
                  const nextCursors = diffCursors.slice(0, diffPageIndex + 1);
                  nextCursors.push(diffPage.next_cursor ?? null);
                  await loadDiffPage(diffPageIndex + 1, nextCursors);
                })}>下一页</button>
                <button disabled={busy} onClick={() => run(async () => {
                  const preview = await dispatch<{ preview: string }>("preview_diff_target", {});
                  setDiffPreview(preview.preview);
                })}>预览目标</button>
                <button disabled={busy} onClick={() => run(async () => {
                  const first = diffPage.items.find(item => item.selected) ?? diffPage.items[0];
                  if (!first) throw new Error("没有可查看的差异");
                  const evidence = await dispatch<DiffEvidence>("load_diff_evidence", { diff_id: first.diff_id });
                  setDiffEvidence(`左 ${evidence.left.label} · ${evidence.left.reason}；右 ${evidence.right.label} · ${evidence.right.reason}`);
                })}>查看证据</button>
                <button className="btn-primary" disabled={busy} onClick={() => run(async () => {
                  const result = await dispatch<{ reason: string }>("start_replay", {});
                  setDiffNotice(result.reason);
                })}>启动重放</button>
              </div>
              {diffPage.replay_allowed && !diffPage.snapshot_blocks_replay ? (
                <div className="filters reduce-budget-bar">
                  <label>
                    候选预算
                    <input
                      value={reduceMaxCandidates}
                      onChange={event => setReduceMaxCandidates(event.target.value)}
                    />
                  </label>
                  <label>
                    时间预算(ms)
                    <input
                      value={reduceBudgetMs}
                      onChange={event => setReduceBudgetMs(event.target.value)}
                    />
                  </label>
                  <button className="btn-primary" disabled={busy || readonly} onClick={() => run(startReduceRun)}>开始约简</button>
                </div>
              ) : null}
              {diffPreview ? <p className="diff-preview">{diffPreview}</p> : null}
              {diffEvidence ? <p className="diff-evidence">{diffEvidence}</p> : null}
              {diffNotice ? <p role="note">{diffNotice}</p> : null}
            </section>
          ) : null}

          {reduceRunsOpen ? (
            <section id="panel-reduce-history" className="panel reduce-history" aria-label="约简历史">
              <div className="panel-head">
                <div className="panel-title">
                  <IconHistory size={17} />
                  <h2>约简历史与中断恢复</h2>
                </div>
                <span className="panel-hint">只读回看持久检查点与未确认项</span>
              </div>
              {reduceRuns.length ? (
                <ul>
                  {reduceRuns.map(item => (
                    <li key={item.run_id}>
                      <span>{item.run_id} · {item.status_label} · 最佳 {item.best_rows_count}/{item.original_rows} 行 · 判定 {item.judgments} 次</span>
                      <button
                        disabled={busy}
                        onClick={() => run(async () => { await reopenReduceRun(item.run_id); })}
                      >
                        重开回看
                      </button>
                    </li>
                  ))}
                </ul>
              ) : (
                <p>尚无历史约简记录</p>
              )}
            </section>
          ) : null}

          {reduceOpen && reduceState ? (
            <section id="panel-reduce" className="panel reduce-progress" aria-label="约简进度">
              <div className="panel-head">
                <div className="panel-title">
                  <IconReduce size={17} />
                  <h2>约简进度与候选明细</h2>
                </div>
                <span className="panel-hint">按判定序号追踪最佳行数，不虚构完成比例</span>
              </div>
              <p className="reduce-status">
                状态 {reduceState.status_label} · {reduceState.verified_label} · {reduceState.can_continue ? "可继续" : "不可继续"}
                {reduceState.parent_immutable ? " · 父运行只读保护" : ""}
                {reduceState.recovered_from_disk ? " · 已从持久记录恢复" : ""}
              </p>
              {reduceState.unverified_items?.length ? (
                <ul className="reduce-unverified" aria-label="未确认项">
                  {reduceState.unverified_items.map(item => (
                    <li key={item}>未确认项：{item}</li>
                  ))}
                </ul>
              ) : null}
              <div className="metric-strip">
                <div className="metric-box">
                  <span className="metric-label">原始行数</span>
                  <span className="metric-value">{reduceState.original_rows}</span>
                </div>
                <div className="metric-box">
                  <span className="metric-label">当前最佳保留</span>
                  <span className="metric-value">{reduceState.best_rows_count}</span>
                </div>
                <div className="metric-box">
                  <span className="metric-label">已判定候选</span>
                  <span className="metric-value">{reduceState.judgments}</span>
                </div>
                <div className="metric-box">
                  <span className="metric-label">未知次数</span>
                  <span className="metric-value">{reduceState.unknowns}</span>
                </div>
              </div>
              <p className="reduce-counts">
                原始 {reduceState.original_rows} 行 · 最佳 {reduceState.best_rows_count} 行 · 判定 {reduceState.judgments} 次 · 命中 {reduceState.hits} · 未命中 {reduceState.misses} · 未知 {reduceState.unknowns}
              </p>
              <p className="reduce-budget">
                已用预算 候选 {reduceState.used_candidates} / {reduceState.max_candidates}（剩余 {reduceState.remaining_candidates}） · 时间 {reduceState.elapsed_ms} / {reduceState.total_budget_ms} ms（剩余 {reduceState.remaining_ms} ms） · 缓存命中 {reduceState.cache_hits} · 进程启动 {reduceState.process_launches}
              </p>
              <p className="reduce-timings">
                耗时来源 · 试验 {reduceState.timings_ms.trial_ms} ms · 缓存 {reduceState.timings_ms.cache_ms} ms · 复验 {reduceState.timings_ms.verify_ms} ms · 清理 {reduceState.timings_ms.cleanup_ms} ms
              </p>
              <p className="reduce-recycle">回收 {reduceState.recycle_status}</p>
              <div className="reduce-curve">
                <h3>最佳行数变化曲线（横轴：判定序号 · 纵轴：最佳保留行数）</h3>
                {(() => {
                  const coords = buildCurveCoordinates(reduceState.curve, reduceState.original_rows, 760, 176, 42);
                  if (!coords.length) return <p>尚无候选判定点</p>;
                  const polyline = coords.map(item => `${item.x},${item.y}`).join(" ");
                  const areaPoints = `42,134 ${polyline} ${coords[coords.length - 1].x},134`;
                  return (
                    <>
                      <svg
                        role="img"
                        aria-label="最佳行数曲线"
                        width="760"
                        height="176"
                        viewBox="0 0 760 176"
                      >
                        <line x1="42" y1="42" x2="718" y2="42" stroke="#e2e8f0" strokeWidth="1" strokeDasharray="3 3" />
                        <line x1="42" y1="88" x2="718" y2="88" stroke="#e2e8f0" strokeWidth="1" strokeDasharray="3 3" />
                        <line x1="42" y1="134" x2="718" y2="134" stroke="#94a3b8" strokeWidth="1.2" />
                        <line x1="42" y1="42" x2="42" y2="134" stroke="#94a3b8" strokeWidth="1.2" />
                        <text x="34" y="46" fontSize="10" fill="#64748b" textAnchor="end">{reduceState.original_rows}</text>
                        <text x="34" y="138" fontSize="10" fill="#64748b" textAnchor="end">0</text>
                        <polygon fill="rgba(29, 78, 216, 0.08)" points={areaPoints} />
                        <polyline fill="none" stroke="#1d4ed8" strokeWidth="2.2" points={polyline} />
                        {coords.map(item => (
                          <circle
                            key={item.point.seq}
                            cx={item.x}
                            cy={item.y}
                            r="4"
                            fill="#1d4ed8"
                            stroke="#ffffff"
                            strokeWidth="1.5"
                            data-seq={item.point.seq}
                            data-judgment={item.point.judgment_index}
                            data-best={item.point.best_rows}
                          />
                        ))}
                      </svg>
                      <p className="curve-summary">
                        {reduceState.curve.map(point => `#${point.judgment_index}:${point.best_rows}行`).join(" → ")}
                      </p>
                    </>
                  );
                })()}
              </div>
              <div className="filters reduce-candidate-filters">
                <label>
                  候选筛选
                  <select
                    value={reduceFilter}
                    onChange={event => setReduceFilter(event.target.value as VerdictFilter)}
                  >
                    <option value="all">全部</option>
                    <option value="hit">命中</option>
                    <option value="miss">未命中</option>
                    <option value="unknown">未知</option>
                  </select>
                </label>
                <button
                  className="btn-danger"
                  disabled={busy || reduceState.cancel_requested || reduceState.terminal}
                  onClick={() => run(async () => {
                    const res = await dispatch<{ recycle_status: string }>("cancel_reduce", {
                      run_id: reduceState.run_id,
                    });
                    setReduceNotice(res.recycle_status);
                    await loadReduceProgress(reduceState.run_id);
                  })}
                >
                  取消约简
                </button>
                <button
                  disabled={busy}
                  onClick={() => run(async () => {
                    await loadReduceProgress(reduceState.run_id);
                  })}
                >
                  刷新约简进度
                </button>
                <button
                  disabled={busy}
                  onClick={() => {
                    setReduceOpen(false);
                  }}
                >
                  离开约简视图
                </button>
                {reduceState.can_continue && !readonly && (reduceState.terminal || reduceState.status === "interrupted" || reduceState.status === "cancelled") ? (
                  <button
                    className="btn-primary"
                    disabled={busy}
                    onClick={() => run(async () => {
                      const child = await dispatch<{
                        child_run_id: string;
                        best_rows_count: number;
                        parent_digest_unchanged: boolean;
                      }>("resume_reduce_from_checkpoint", {
                        parent_reduce_run_id: reduceState.run_id,
                      });
                      setReduceNotice(
                        `已建立恢复子任务 ${child.child_run_id}（保留 ${child.best_rows_count} 行 · 父运行未改）`,
                      );
                      await loadReduceRuns();
                    })}
                  >
                    从检查点恢复子任务
                  </button>
                ) : null}
                {reduceState.sample_artifact_id ? (
                  <button
                    disabled={busy}
                    onClick={() => run(async () => {
                      const sample = await dispatch<{
                        file_name: string;
                        digest: string;
                        data_row_count: number;
                        preview_lines: string[];
                      }>("open_reduce_sample", {
                        artifact_id: reduceState.sample_artifact_id,
                      });
                      setReduceSample(sample);
                    })}
                  >
                    查看已登记样本
                  </button>
                ) : null}
              </div>
              <ul className="reduce-candidates">
                {filterCandidates(reduceState.candidates, reduceFilter).map(item => (
                  <li key={item.seq}>
                    <button
                      type="button"
                      onClick={() => setExpandedSeq(current => (current === item.seq ? null : item.seq))}
                    >
                      {`判定 #${item.judgment_index} · ${item.verdict_label} · 保留 ${item.row_count} 行 · 最佳 ${item.best_rows_after} 行 · ${item.from_cache ? "缓存" : "试验"} ${item.cost_ms} ms`}
                    </button>
                    {expandedSeq === item.seq ? (
                      <div className="candidate-detail">
                        <p>删去区间：{item.removed_ranges.join("、")}</p>
                        <p>判定依据：{item.reason}</p>
                        <p>成本来源：{item.from_cache ? "缓存复用" : "双版本试验"} · {item.cost_ms} ms</p>
                      </div>
                    ) : null}
                  </li>
                ))}
              </ul>
              {reduceSample ? (
                <div className="reduce-sample">
                  <p>样本 {reduceSample.file_name} · 数据 {reduceSample.data_row_count} 行 · 摘要 {reduceSample.digest}</p>
                  <pre>{reduceSample.preview_lines.join("\n")}</pre>
                </div>
              ) : null}
              {reduceNotice ? <p role="note">{reduceNotice}</p> : null}
            </section>
          ) : null}

          {caseOpen && caseLib ? (
            <section id="panel-case" className="panel case-library" aria-label="案例库与修复对照">
              <div className="panel-head">
                <div className="panel-title">
                  <IconCase size={17} />
                  <h2>案例库与修复对照</h2>
                </div>
                <span className="panel-hint">区分精简快速验证与全量原表回归，绝不混淆结论</span>
              </div>
              <div className="filters">
                <label>
                  案例标识
                  <input
                    value={caseIdInput}
                    onChange={event => setCaseIdInput(event.target.value)}
                  />
                </label>
                <button
                  className="btn-primary"
                  disabled={busy || readonly || !caseLib.can_save_verified}
                  onClick={() => run(async () => {
                    const saved = await dispatch<{ case_id: string; positive_count: number }>("save_verified_case", {
                      case_id: caseIdInput.trim() || "s1_case",
                    });
                    setSelectedCaseId(saved.case_id);
                    setCaseNotice(`已保存已复验案例 ${saved.case_id}（正向预期 ${saved.positive_count} 项，缺陷版反证通过）`);
                    await loadCaseLibrary();
                  })}
                >
                  保存已复验案例
                </button>
              </div>
              <div className="case-original-bar">
                {caseLib.original_available ? (
                  <>
                    <p>原件已绑定：<code className="sku-token">{caseLib.original_name}</code> · {caseLib.original_digest}</p>
                    <div className="actions">
                      <button
                        disabled={busy}
                        onClick={() => run(async () => {
                          const res = await dispatch<{ hint: string }>("bind_case_original", { action: "clear" });
                          setCaseNotice(res.hint);
                          await loadCaseLibrary();
                        })}
                      >
                        模拟原件缺失
                      </button>
                      <button
                        disabled={busy}
                        onClick={() => run(async () => {
                          const picked = await dispatch<{ artifact_id: string; file_name: string }>("pick_input", {});
                          await dispatch("bind_case_original", { action: "artifact", artifact_id: picked.artifact_id });
                          setCaseNotice(`已重新绑定原件 ${picked.file_name}`);
                          await loadCaseLibrary();
                        })}
                      >
                        重选原件
                      </button>
                    </div>
                  </>
                ) : (
                  <>
                    <p className="case-missing-hint">{caseLib.missing_original_hint ?? "原件缺失，请重新绑定原件；当前仍可执行快速验证"}</p>
                    <div className="actions">
                      {caseLib.has_trial_original_backup ? (
                        <button
                          className="btn-primary"
                          disabled={busy}
                          onClick={() => run(async () => {
                            const res = await dispatch<{ original_name: string }>("bind_case_original", { action: "restore_trial" });
                            setCaseNotice(`已重新绑定原件 ${res.original_name}`);
                            await loadCaseLibrary();
                          })}
                        >
                          重新绑定原件
                        </button>
                      ) : null}
                      <button
                        disabled={busy}
                        onClick={() => run(async () => {
                          const picked = await dispatch<{ artifact_id: string; file_name: string }>("pick_input", {});
                          await dispatch("bind_case_original", { action: "artifact", artifact_id: picked.artifact_id });
                          setCaseNotice(`已重新绑定原件 ${picked.file_name}`);
                          await loadCaseLibrary();
                        })}
                      >
                        选择本地原件
                      </button>
                    </div>
                  </>
                )}
              </div>
              {caseLib.cases.length ? (
                <div className="filters case-verify-bar">
                  <label>
                    已发布案例
                    <select
                      value={selectedCaseId || caseLib.cases[0].case_id}
                      onChange={event => setSelectedCaseId(event.target.value)}
                    >
                      {caseLib.cases.map(item => (
                        <option key={item.case_id} value={item.case_id}>
                          {item.valid
                            ? `${item.case_id}（正向 ${item.positive_count} · 禁复发 ${item.forbidden_count}）`
                            : `${item.case_id}（校验失败）`}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label>
                    候选版本 C
                    <select
                      value={selectedCandidate}
                      onChange={event => setSelectedCandidate(event.target.value)}
                    >
                      {caseLib.candidates.map(item => (
                        <option key={item.key} value={item.key}>{item.label}</option>
                      ))}
                    </select>
                  </label>
                  <button
                    disabled={busy}
                    onClick={() => run(async () => {
                      const targetCase = selectedCaseId || caseLib.cases[0].case_id;
                      const result = await dispatch<CaseVerifyResult>("verify_case", {
                        case_id: targetCase,
                        candidate_key: selectedCandidate,
                        mode: "quick",
                      });
                      setVerifyResult(result);
                      setCaseNotice(`精简验证完成：${result.combined_label}`);
                    })}
                  >
                    精简快速验证
                  </button>
                  <button
                    className="btn-primary"
                    disabled={busy}
                    onClick={() => run(async () => {
                      const targetCase = selectedCaseId || caseLib.cases[0].case_id;
                      const result = await dispatch<CaseVerifyResult>("verify_case", {
                        case_id: targetCase,
                        candidate_key: selectedCandidate,
                        mode: "full",
                      });
                      setVerifyResult(result);
                      setCaseNotice(`修复对照完成：${result.combined_label}`);
                    })}
                  >
                    完整修复验证
                  </button>
                </div>
              ) : (
                <p>尚无已保存的正式案例，请先点击“保存已复验案例”</p>
              )}
              {verifyResult ? (
                <div className="case-verify-result">
                  <p className="verify-combined">
                    综合结论：{verifyResult.combined_label} · 候选 {verifyResult.candidate_label}
                  </p>
                  <p className="verify-quick">
                    精简样本：{verifyResult.quick_label} · 正向预期 {verifyResult.quick_positives_passed ? "通过" : "失败"} · 额外变化 {verifyResult.quick_extra_changes} · 规则失败 {verifyResult.quick_rule_failures}
                  </p>
                  <p className="verify-full">
                    全量原表：{verifyResult.full_label} · 全量已执行 {verifyResult.full_scope_executed ? "是" : "否"} · 额外变化 {verifyResult.full_extra_changes} · 规则失败 {verifyResult.full_rule_failures}
                  </p>
                  {verifyResult.missing_original_hint ? (
                    <p className="case-missing-hint">{verifyResult.missing_original_hint}</p>
                  ) : null}
                  <div className="verify-other-diffs">
                    <p>其他差异：{verifyResult.other_diff_keys.length ? `${verifyResult.other_diff_keys.length} 项` : "无其他差异"}</p>
                    {verifyResult.other_diff_keys.length ? (
                      <ul>
                        {verifyResult.other_diff_keys.map(key => (
                          <li key={key}>{key}</li>
                        ))}
                      </ul>
                    ) : null}
                  </div>
                </div>
              ) : null}
              {caseNotice ? <p role="note">{caseNotice}</p> : null}
            </section>
          ) : null}

          {reportOpen && reportCenter ? (
            <section id="panel-report" className="panel report-center" aria-label="历史报告与导出确认">
              <div className="panel-head">
                <div className="panel-title">
                  <IconReport size={17} />
                  <h2>历史报告与导出确认</h2>
                </div>
                <span className="panel-hint">默认遮盖敏感业务键与原值，离线 HTML / JSON 防覆盖导出</span>
              </div>
              {reportCenter.runs.length ? (
                <div className="filters">
                  <label>
                    历史运行
                    <select
                      value={reportCenter.selected_run_id ?? reportCenter.runs[0].run_id}
                      onChange={event => {
                        const nextId = event.target.value;
                        void run(async () => { await loadReportCenter(nextId); });
                      }}
                    >
                      {reportCenter.runs.map(item => (
                        <option key={item.run_id} value={item.run_id}>
                          {item.run_id} · {item.baseline_label}/{item.candidate_label} · {item.replay_label}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
              ) : (
                <p>尚无已完成的可导出运行</p>
              )}
              {reportCenter.detail ? (
                <>
                  <p className="report-scope">
                    报告范围：{reportCenter.detail.mode} · 状态 {reportCenter.detail.status} · 结论 {reportCenter.detail.outcome} · 差异 {reportCenter.detail.total_diff_items} 项（预览 {reportCenter.detail.shown_diff_items} 项）
                  </p>
                  <p className="report-replay">复跑状态：{reportCenter.detail.replay_label}</p>
                  <p className="report-sensitive-warning">{reportCenter.detail.sensitive_attachment_warning}</p>
                  <ul className="report-masked" aria-label="默认遮盖项">
                    {reportCenter.detail.masked_items.map(item => (
                      <li key={item}>默认遮盖：{item}</li>
                    ))}
                  </ul>
                  {reportCenter.detail.missing_artifacts.length ? (
                    <ul className="report-missing" aria-label="缺失制品定位">
                      {reportCenter.detail.missing_artifacts.map(item => (
                        <li key={`${item.kind}-${item.id}`}>{item.label} · {item.detail}</li>
                      ))}
                    </ul>
                  ) : null}
                  <div className="filters report-export-bar">
                    <label>
                      导出目录槽位
                      <input
                        value={reportSlot}
                        onChange={event => {
                          setReportDir(null);
                          setReportSlot(event.target.value);
                        }}
                      />
                    </label>
                    <label>
                      文件名
                      <input
                        value={reportStem}
                        onChange={event => setReportStem(event.target.value)}
                      />
                    </label>
                    <button
                      disabled={busy}
                      onClick={() => run(async () => {
                        const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
                        setReportDir(dir);
                        setReportNotice(`已选择外部导出目录 ${dir.dir_name}`);
                      })}
                    >
                      选择导出目录
                    </button>
                  </div>
                  <div className="filters">
                    <label>
                      <input
                        type="checkbox"
                        checked={includeRaw}
                        onChange={event => {
                          setIncludeRaw(event.target.checked);
                          if (!event.target.checked) setConfirmSensitive(false);
                        }}
                      />
                      包含字段原值（默认关闭）
                    </label>
                    {includeRaw ? (
                      <label>
                        <input
                          type="checkbox"
                          checked={confirmSensitive}
                          onChange={event => setConfirmSensitive(event.target.checked)}
                        />
                        已确认敏感数据风险
                      </label>
                    ) : null}
                  </div>
                  <div className="actions">
                    <button
                      className="btn-primary"
                      disabled={busy}
                      onClick={() => run(async () => {
                        const res = await dispatch<{
                          report_id: string;
                          dir_label: string;
                          file_stem: string;
                          masking_applied: boolean;
                          contains_attachments: boolean;
                        }>("export_report", {
                          run_id: reportCenter.detail!.run_id,
                          ...(reportDir ? { dir_id: reportDir.dir_id } : { slot: reportSlot.trim() || "export_a" }),
                          file_stem: reportStem.trim() || "s1_report",
                          format: "both",
                          include_raw_values: includeRaw,
                          confirm_sensitive: confirmSensitive,
                        });
                        setReportNotice(
                          `已导出离线报告 ${res.dir_label}/${res.file_stem}（${res.masking_applied ? "默认遮盖，不含原附件与原值" : "含显式确认原值"}）`,
                        );
                        await loadReportCenter(reportCenter.detail!.run_id);
                      })}
                    >
                      导出离线报告
                    </button>
                    {reportCenter.trial && !reportCenter.detail.has_missing_artifacts ? (
                      <button
                        disabled={busy}
                        onClick={() => run(async () => {
                          await dispatch("simulate_missing_artifact", {
                            run_id: reportCenter.detail!.run_id,
                            target: "diffs",
                          });
                          setReportNotice("已模拟差异制品缺失");
                          await loadReportCenter(reportCenter.detail!.run_id);
                        })}
                      >
                        模拟差异制品缺失
                      </button>
                    ) : null}
                  </div>
                </>
              ) : null}
              {reportCenter.exported_reports.length ? (
                <ul className="exported-reports" aria-label="已导出报告">
                  {reportCenter.exported_reports.map(item => (
                    <li key={item.report_id}>
                      <span>
                        {item.dir_label}/{item.file_stem} · {item.masking_applied ? "默认脱敏" : "含原值"} · HTML {item.has_html ? "就绪" : "缺失"} · JSON {item.has_json ? "就绪" : "缺失"}
                      </span>
                      <button
                        disabled={busy}
                        onClick={() => run(async () => {
                          const summary = await dispatch<LocalReportSummary>("open_local_report_summary", {
                            report_id: item.report_id,
                          });
                          setLocalSummary(summary);
                        })}
                      >
                        打开本地摘要
                      </button>
                    </li>
                  ))}
                </ul>
              ) : null}
              {localSummary ? (
                <div className="local-report-summary">
                  <p>
                    本地摘要：{localSummary.dir_label}/{localSummary.file_stem} · 运行 {localSummary.run_id} · {localSummary.masking_applied ? "已默认遮盖" : "含原值"} · HTML {localSummary.html_readable ? "可读" : "不可读"}
                  </p>
                  <p>差异总数 {localSummary.total_diff_items} 项 · JSON 摘要 {localSummary.json_digest}</p>
                </div>
              ) : null}
              {reportNotice ? <p role="note">{reportNotice}</p> : null}
            </section>
          ) : null}

          {sanitizeOpen && sanitizeCenter ? (
            <section id="panel-sanitize" className="panel sanitize-center" aria-label="脱敏副本与分享增强">
              <div className="panel-head">
                <div className="panel-title">
                  <IconShield size={17} />
                  <h2>脱敏副本预览与独立导出（M4 可选扩展）</h2>
                </div>
                <span className="panel-hint">禁止自动外发 · 不宣称完全匿名 · 两轮全新工作区独立复验</span>
              </div>
              <p className="sanitize-disclaimer">
                {sanitizeCenter.preview?.anonymization_disclaimer ?? "本工具默认不开启任何网络传输，禁止自动外发，且替换非关键列不能宣称已完全匿名。"}
              </p>
              <div className="filters">
                <label>
                  <input
                    type="checkbox"
                    checked={sanitizeCenter.extension_enabled}
                    disabled={busy}
                    onChange={event => {
                      const enabled = event.target.checked;
                      void run(async () => {
                        const updated = await dispatch<SanitizeCenterData>("toggle_share_extension", { enabled });
                        setSanitizeCenter(updated);
                        setSanitizeNotice(enabled ? "已启用 M4 样本脱敏替换扩展" : "已禁用分享增强扩展：将退化为不含样本的 V1 默认脱敏摘要");
                      });
                    }}
                  />
                  启用分享增强扩展（关闭后退化为 V1 普通无样本摘要）
                </label>
              </div>
              {!sanitizeCenter.ready ? (
                <p role="note">{sanitizeCenter.reason ?? "请先冻结目标后再执行脱敏副本预览"}</p>
              ) : sanitizeCenter.preview ? (
                <>
                  <p>
                    目标运行 <code className="sku-token">{sanitizeCenter.run_id}</code> · 样本 <code className="sku-token">{sanitizeCenter.sample_file_name}</code> · 可替换 {sanitizeCenter.preview.policy.replaceable_columns.length} 列 · 受保护 {sanitizeCenter.preview.policy.protected_columns.length} 列 · 未知 {sanitizeCenter.preview.policy.unknown_columns.length} 列
                  </p>
                  <ul className="sanitize-columns" aria-label="字段依赖保护清单">
                    {sanitizeCenter.preview.policy.columns.map(col => {
                      const checked = sanitizeSelected.includes(col.input_column);
                      const clsLabel = col.classification === "replaceable"
                        ? "可替换"
                        : col.classification === "protected"
                          ? "受保护"
                          : "未知列";
                      return (
                        <li key={col.input_column} className={`col-${col.classification}`}>
                          <label>
                            <input
                              type="checkbox"
                              checked={checked}
                              disabled={busy}
                              onChange={event => {
                                const next = event.target.checked
                                  ? [...sanitizeSelected, col.input_column]
                                  : sanitizeSelected.filter(item => item !== col.input_column);
                                setSanitizeSelected(next);
                              }}
                            />
                            {col.input_column}（{clsLabel}）— {col.impact_explanation}
                          </label>
                        </li>
                      );
                    })}
                  </ul>
                  <div className="filters">
                    <label>
                      导出槽位
                      <input value={sanitizeSlot} onChange={e => setSanitizeSlot(e.target.value)} />
                    </label>
                    <label>
                      文件前缀
                      <input value={sanitizeStem} onChange={e => setSanitizeStem(e.target.value)} />
                    </label>
                    <label>
                      <input
                        type="checkbox"
                        checked={sanitizeIncludeSample}
                        disabled={busy || !sanitizeCenter.extension_enabled}
                        onChange={e => setSanitizeIncludeSample(e.target.checked)}
                      />
                      附件范围：附带两轮复验通过的纯数据脱敏副本（默认仅摘要）
                    </label>
                  </div>
                  <div className="actions">
                    <button
                      disabled={busy}
                      onClick={() => run(async () => {
                        const res = await dispatch<{ preview: { selection_preview?: SanitizeRemainingPreview | null } }>(
                          "preview_sanitize_selection",
                          { run_id: sanitizeCenter.run_id, columns: sanitizeSelected },
                        );
                        setSanitizePreview(res.preview.selection_preview ?? null);
                        setSanitizeNotice(`已预演替换 ${sanitizeSelected.join(", ")}，请复核剩余敏感类别`);
                      })}
                    >
                      预演剩余敏感类别
                    </button>
                    <button
                      className="btn-primary"
                      disabled={busy}
                      onClick={() => run(async () => {
                        const res = await dispatch<{ export: SanitizeExportEntry; exports: SanitizeExportEntry[]; extension_enabled: boolean }>(
                          "export_sanitized_copy",
                          {
                            run_id: sanitizeCenter.run_id,
                            columns: sanitizeSelected,
                            slot: sanitizeSlot,
                            file_stem: sanitizeStem,
                            include_sample: sanitizeIncludeSample,
                          },
                        );
                        setSanitizeCenter(prev => prev ? { ...prev, exports: res.exports, extension_enabled: res.extension_enabled } : prev);
                        setSanitizeNotice(`${res.export.copy_usability_label}（附件范围：${res.export.attachment_scope}）`);
                      })}
                    >
                      复验并独立导出
                    </button>
                    <button
                      disabled={busy}
                      onClick={() => run(async () => {
                        await dispatch("export_sanitized_copy", {
                          run_id: sanitizeCenter.run_id,
                          columns: sanitizeSelected,
                          slot: sanitizeSlot,
                          file_stem: sanitizeStem,
                          include_sample: sanitizeIncludeSample,
                          cancel: true,
                        });
                      })}
                    >
                      取消导出
                    </button>
                  </div>
                  {sanitizePreview ? (
                    <div className="sanitize-remaining" aria-label="剩余敏感类别预演">
                      <p>{sanitizePreview.anonymization_disclaimer}</p>
                      <ul>
                        {sanitizePreview.remaining_columns.map(item => (
                          <li key={item.input_column}>
                            未替换列 {item.input_column} · {item.category_label} · {item.reason}
                          </li>
                        ))}
                      </ul>
                    </div>
                  ) : null}
                </>
              ) : null}
              {sanitizeCenter.exports.length ? (
                <ul className="sanitize-exports" aria-label="脱敏导出记录">
                  {sanitizeCenter.exports.map(item => (
                    <li key={item.export_id}>
                      {item.export_id} · {item.copy_usability_label} · 范围 {item.attachment_scope} · 文件 {item.exported_files.map(f => f.file_name).join(", ")}
                    </li>
                  ))}
                </ul>
              ) : null}
              {sanitizeNotice ? <p role="note">{sanitizeNotice}</p> : null}
            </section>
          ) : null}
        </div>
      </div>
    </main>
  );
}
