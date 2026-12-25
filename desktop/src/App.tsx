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
  detectSystemLocale,
  detectSystemLocaleTag,
  loadLocalePreference,
  MESSAGES,
  resolveLocale,
  saveLocalePreference,
  translateBackendText,
  type Locale,
  type LocalePreference,
  type Messages,
  type StatusExtraKey,
} from "./i18n";
import {
  BrandMark,
  IconAlert,
  IconCase,
  IconClose,
  IconCopy,
  IconDiff,
  IconFolder,
  IconGlobe,
  IconHistory,
  IconInspect,
  IconReduce,
  IconReport,
  IconRules,
  IconRun,
  IconSettings,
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

type OpenedProjectState = {
  meta: ProjectMeta | ProjectStatus;
  extraKey: StatusExtraKey;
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

const ROW_HEIGHT = 48;
const VIEWPORT = 192;

const sideText = (label: string, side: RunSide | null | undefined, t: Messages, locale: Locale) => {
  if (!side) return t.sideUnselected(label);
  if (!side.reusable) {
    return t.sideBlocked(
      label,
      side.alias,
      translateBackendText(locale, side.block_reason ?? "阻止复用"),
    );
  }
  return t.sideReady(label, side.alias, side.revision, side.fingerprint, Boolean(side.supports_reset));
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
    /* Fallback to default editable template when draft is incomplete */
  }
  return fallback;
};

const modeLabel = (mode: string | undefined, t: Messages) =>
  mode === "dual_import" ? t.modeDualImport : mode === "snapshot_only" ? t.modeSnapshotOnly : "";

export function App() {
  const [localePreference, setLocalePreference] = useState<LocalePreference>(() => loadLocalePreference());
  const [systemLocale, setSystemLocale] = useState<Locale>(() => detectSystemLocale());
  const [systemTag, setSystemTag] = useState<string>(() => detectSystemLocaleTag());
  const [settingsOpen, setSettingsOpen] = useState(false);

  const locale: Locale = localePreference === "system" ? systemLocale : resolveLocale(localePreference);
  const t = MESSAGES[locale];

  const [projectState, setProjectState] = useState<OpenedProjectState | null>(null);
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
  const settingsDialogRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    document.documentElement.lang = t.htmlLang;
    document.title = t.docTitle;
  }, [t.htmlLang, t.docTitle]);

  useEffect(() => {
    const onLanguageChange = () => {
      setSystemLocale(detectSystemLocale());
      setSystemTag(detectSystemLocaleTag());
    };
    window.addEventListener("languagechange", onLanguageChange);
    return () => window.removeEventListener("languagechange", onLanguageChange);
  }, []);

  useEffect(() => {
    if (!settingsOpen) return;
    settingsDialogRef.current?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setSettingsOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [settingsOpen]);

  function updateLocalePreference(next: LocalePreference) {
    setLocalePreference(next);
    saveLocalePreference(next);
  }

  useEffect(() => {
    if (error && alertRef.current) {
      alertRef.current.focus();
      alertRef.current.scrollIntoView?.({ block: "nearest" });
    }
  }, [error]);

  const status = (() => {
    if (!projectState) return t.statusNotOpened;
    const { meta, extraKey } = projectState;
    const rawName = meta.name ?? t.unnamedProject;
    const name = translateBackendText(locale, rawName);
    const mode = modeLabel(meta.mode, t);
    const flags = [
      "trial" in meta && meta.trial ? t.flagTrial : "",
      "readonly" in meta && meta.readonly ? t.flagReadonly : "",
      t.extraLabels[extraKey],
    ].filter(Boolean);
    return `${t.statusOpenedPrefix} ${name}${mode ? ` · ${mode}` : ""}${flags.length ? ` · ${flags.join(" · ")}` : ""}`;
  })();

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError("");
    try {
      await action();
    } catch (err) {
      setError(err instanceof Error ? err.message : t.opFailed);
    } finally {
      setBusy(false);
    }
  }

  function show(meta: ProjectMeta | ProjectStatus, extraKey: StatusExtraKey = "") {
    setProjectState({ meta, extraKey });
    setOpened(true);
    setReadonly(Boolean("readonly" in meta && meta.readonly));
    setTrial(Boolean(("trial" in meta && meta.trial) || extraKey === "trial"));
  }

  async function loadHistory(nextVersion = version, archived = includeArchived) {
    const rows = await dispatch<HistoryEntry[]>("query_history", {
      ...(nextVersion.trim() ? { version_label: nextVersion.trim() } : {}),
      include_archived: archived,
    });
    setHistory(rows);
    setSelected(current => rows.some(row => row.run_id === current) ? current : (rows[0]?.run_id ?? ""));
  }

  async function openAndLoad(meta: ProjectMeta | ProjectStatus, extraKey: StatusExtraKey = "") {
    show(meta, extraKey);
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
    setReduceNotice(translateBackendText(locale, next.status_label));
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
      throw new Error(t.reduceBadCandidateBudget);
    }
    if (!Number.isInteger(totalBudgetMs) || totalBudgetMs < 1) {
      throw new Error(t.reduceBadTimeBudget);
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
    setReduceNotice(translateBackendText(locale, initial.status_label));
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
              setReduceNotice(translateBackendText(locale, next.status_label));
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
            setReduceNotice(translateBackendText(locale, next.status_label));
          }
        })
        .catch(() => undefined);
    }, 250);
    return () => {
      disposed = true;
      feed.close();
      window.clearInterval(timer);
    };
  }, [opened, activeReduceId, activeReduceTerminal, activeReduceStatus, locale]);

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
    if (!contract) throw new Error(t.rulesNotLoaded);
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
        ? [{ field: ignoreField.trim(), reason: ignoreReason.trim() || t.rulesNoReason }]
        : [],
      allowed_changes: allowField.trim()
        ? [{
            rule_id: "allow-1",
            field: allowField.trim(),
            reason: allowReason.trim() || t.rulesNoReason,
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

  async function saveDraft(reason = t.rulesSaveBeforeLeaveReason) {
    if (!draft || readonly) return;
    const saved = await dispatch<RuleDraft>("save_rule_draft", {
      draft_id: draft.draft_id || undefined,
      name: draft.name || t.rulesDefaultDraftName,
      config_json: JSON.stringify(currentContract()),
      edit_reason: reason,
      base_profile_id: draft.base_profile_id ?? revisions.at(-1)?.profile_id,
      base_revision: draft.base_revision ?? revisions.at(-1)?.revision,
    });
    setDraft(saved);
    setDirty(false);
    setRuleNotice(t.rulesSavedDraftNotice);
  }

  async function leaveRules() {
    if (dirty) {
      const keep = window.confirm(t.rulesConfirmLeave);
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
    if (!artifact) throw new Error(t.inspectSelectInputFirst);
    setInspect(null);
    setInspectProgress(full ? t.inspectRunningFull : t.inspectRunningSample);
    const started = await dispatch<{ run_id: string }>("inspect", {
      artifact_id: artifact.artifact_id, full_scan: full, delimiter,
    });
    const feed = new RunFeed(started.run_id, event => setInspectProgress(event.stage), error => {
      throw error instanceof Error ? error : new Error(t.inspectInterrupted);
    });
    await feed.subscribe();
    for (let i = 0; i < 200 && feed.exitCode === undefined; i++) {
      await new Promise(resolve => setTimeout(resolve, 50));
      await feed.refresh();
    }
    feed.close();
    if (feed.exitCode === undefined) throw new Error(t.inspectTimedOut);
    setInspect(await dispatch<InspectResult>("inspect_result", { run_id: started.run_id }));
    setInspectProgress(feed.exitCode === 0 ? t.inspectDone : t.inspectFailed);
  }

  function scrollToPanel(id: string) {
    window.requestAnimationFrame(() => {
      document.getElementById(id)?.scrollIntoView?.({ behavior: "smooth", block: "start" });
    });
  }

  function navClick(
    event: React.MouseEvent<HTMLAnchorElement>,
    targetId: string,
    loader?: () => Promise<unknown>,
  ) {
    event.preventDefault();
    if (busy) return;
    if (!loader) {
      scrollToPanel(targetId);
      return;
    }
    void run(async () => {
      await loader();
      scrollToPanel(targetId);
    });
  }

  const current = history.find(row => row.run_id === selected);

  const systemResolvedName = systemLocale === "zh-CN" ? t.localeNameZh : t.localeNameEn;

  const settingsModal = settingsOpen ? (
    <div className="settings-backdrop" onClick={() => setSettingsOpen(false)}>
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-dialog-title"
        className="settings-dialog"
        tabIndex={-1}
        ref={settingsDialogRef}
        onClick={event => event.stopPropagation()}
      >
        <div className="settings-dialog-head">
          <div className="settings-dialog-title">
            <IconSettings size={18} />
            <h2 id="settings-dialog-title">{t.settingsTitle}</h2>
          </div>
          <button type="button" onClick={() => setSettingsOpen(false)}>
            <IconClose size={14} />{t.settingsClose}
          </button>
        </div>

        <div className="settings-section">
          <div className="settings-section-head">
            <IconGlobe size={16} />
            <span>{t.settingsLanguageTitle}</span>
          </div>
          <p className="settings-desc">{t.settingsLanguageDesc}</p>
          <span className="settings-detected">{t.settingsSystemDetected(systemResolvedName, systemTag)}</span>

          <div className="settings-option-list" role="radiogroup" aria-label={t.settingsLanguageTitle}>
            <label className={localePreference === "system" ? "settings-option is-selected" : "settings-option"}>
              <input
                type="radio"
                name="app-locale"
                value="system"
                checked={localePreference === "system"}
                onChange={() => updateLocalePreference("system")}
              />
              <span className="settings-option-body">
                <span className="settings-option-title">{t.settingsOptSystem}</span>
                <span className="settings-option-hint">{t.settingsOptSystemHint(systemResolvedName)}</span>
              </span>
            </label>

            <label className={localePreference === "zh-CN" ? "settings-option is-selected" : "settings-option"}>
              <input
                type="radio"
                name="app-locale"
                value="zh-CN"
                checked={localePreference === "zh-CN"}
                onChange={() => updateLocalePreference("zh-CN")}
              />
              <span className="settings-option-body">
                <span className="settings-option-title">{t.settingsOptZh}</span>
                <span className="settings-option-hint">{t.settingsOptZhHint}</span>
              </span>
            </label>

            <label className={localePreference === "en-US" ? "settings-option is-selected" : "settings-option"}>
              <input
                type="radio"
                name="app-locale"
                value="en-US"
                checked={localePreference === "en-US"}
                onChange={() => updateLocalePreference("en-US")}
              />
              <span className="settings-option-body">
                <span className="settings-option-title">{t.settingsOptEn}</span>
                <span className="settings-option-hint">{t.settingsOptEnHint}</span>
              </span>
            </label>
          </div>
        </div>

        <div className="settings-about">
          <span>{t.settingsAboutTitle}</span>
          <span>{t.settingsAboutValue}</span>
        </div>
      </div>
    </div>
  ) : null;

  const entryActions = (
    <div className="actions">
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_trial", {}), "trial");
      })}><IconRun size={14} />{t.actionTrialSample}</button>
      <button disabled={busy} onClick={() => run(async () => {
        const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
        await openAndLoad(await dispatch<ProjectMeta>("create_project", {
          dir_id: dir.dir_id, name: dir.dir_name, mode: "snapshot_only",
        }));
      })}><IconDiff size={14} />{t.actionDualSnapshot}</button>
      <button disabled={busy} onClick={() => run(async () => {
        const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
        await openAndLoad(await dispatch<ProjectMeta>("create_project", {
          dir_id: dir.dir_id, name: dir.dir_name, mode: "dual_import",
        }));
      })}><IconReduce size={14} />{t.actionDualImport}</button>
      <button disabled={busy} onClick={() => run(async () => {
        const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
        await dispatch<ProjectMeta>("open_project", { dir_id: dir.dir_id, readonly: false });
        await openAndLoad(await dispatch<ProjectStatus>("project_status", {}));
      })}><IconFolder size={14} />{t.actionOpenProject}</button>
      <button disabled={busy} onClick={() => run(async () => {
        const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
        await dispatch<ProjectMeta>("open_project", { dir_id: dir.dir_id, readonly: true });
        await openAndLoad(await dispatch<ProjectStatus>("project_status", {}));
      })}><IconShield size={14} />{t.actionOpenReadonly}</button>
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_run_trial", {}), "run_trial");
        await loadRunCenter();
      })}>{t.actionTrialRun}</button>
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_diff_trial", {}), "diff_trial");
        await loadRunCenter();
      })}>{t.actionTrialDiff}</button>
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_case_trial", {}), "case_trial");
        await loadCaseLibrary();
      })}>{t.actionTrialCase}</button>
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_snapshot_diff_trial", {}), "snapshot_diff_trial");
        await loadDiffPage(0, [null], "", "", "");
      })}>{t.actionTrialSnapshotDiff}</button>
      <button disabled={busy} onClick={() => run(async () => {
        await openAndLoad(await dispatch<ProjectMeta>("start_ambiguous_diff_trial", {}), "ambiguous_diff_trial");
        await loadDiffPage(0, [null], "", "", "");
      })}>{t.actionTrialAmbiguousDiff}</button>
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
              <p className="welcome-subtitle">{t.welcomeSubtitle}</p>
              <ul className="welcome-stages">
                <li><IconInspect size={15} />{t.welcomeStage1}</li>
                <li><IconDiff size={15} />{t.welcomeStage2}</li>
                <li><IconReduce size={15} />{t.welcomeStage3}</li>
                <li><IconShield size={15} />{t.welcomeStage4}</li>
              </ul>
            </div>
            <p className="welcome-footnote">{t.welcomeFootnote}</p>
          </aside>
          <div className="welcome-panel">
            <div>
              <h2 className="welcome-heading">{t.welcomeHeading}</h2>
              <p className="welcome-desc">{t.welcomeDesc}</p>
            </div>
            {error ? (
              <p role="alert" ref={alertRef} tabIndex={-1}>
                <IconAlert size={16} />
                <span>{translateBackendText(locale, error)}</span>
              </p>
            ) : null}
            {entryActions}
            <div className="welcome-panel-footer">
              <span className="welcome-locale-indicator">
                <IconGlobe size={14} />
                {locale === "zh-CN" ? t.localeNameZh : t.localeNameEn}
              </span>
              <button
                type="button"
                className="settings-trigger"
                onClick={() => setSettingsOpen(true)}
              >
                <IconSettings size={14} />{t.settingsButton}
              </button>
            </div>
          </div>
        </div>
        {settingsModal}
      </main>
    );
  }

  return (
    <main className="opened">
      <aside className="sidebar" aria-label={t.navAria}>
        <div className="brand-lockup">
          <BrandMark size={30} />
          <h1>DataRepro</h1>
        </div>
        <p role="status" className="sidebar-status">{status}</p>
        <p className="sidebar-section-label">{t.sidebarWorkflowLabel}</p>
        <nav className="sidebar-nav">
          <a
            href="#panel-history"
            className={history.length ? "is-active" : undefined}
            onClick={event => navClick(event, "panel-history")}
          >
            <IconHistory size={15} />{t.navHistory}<span className={history.length ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a
            href="#panel-inspect"
            className={inspect ? "is-active" : undefined}
            onClick={event => navClick(event, "panel-inspect")}
          >
            <IconInspect size={15} />{t.navInspect}<span className={inspect ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a
            href="#panel-rules"
            className={rulesOpen ? "is-active" : undefined}
            onClick={event => navClick(event, "panel-rules", rulesOpen ? undefined : loadRules)}
          >
            <IconRules size={15} />{t.navRules}<span className={rulesOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a
            href="#panel-run"
            className={runOpen ? "is-active" : undefined}
            onClick={event => navClick(event, "panel-run", runOpen ? undefined : loadRunCenter)}
          >
            <IconRun size={15} />{t.navRun}<span className={runOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a
            href="#panel-diff"
            className={diffOpen ? "is-active" : undefined}
            onClick={event => navClick(event, "panel-diff", diffOpen ? undefined : () => loadDiffPage(0, [null], "", "", ""))}
          >
            <IconDiff size={15} />{t.navDiff}<span className={diffOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a
            href="#panel-reduce"
            className={reduceOpen || reduceRunsOpen ? "is-active" : undefined}
            onClick={event => {
              if (reduceOpen) {
                navClick(event, "panel-reduce");
              } else if (reduceState) {
                navClick(event, "panel-reduce", () => reopenReduceRun(reduceState.run_id));
              } else {
                navClick(event, "panel-reduce-history", loadReduceRuns);
              }
            }}
          >
            <IconReduce size={15} />{t.navReduce}<span className={reduceOpen || reduceRunsOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a
            href="#panel-case"
            className={caseOpen ? "is-active" : undefined}
            onClick={event => navClick(event, "panel-case", caseOpen ? undefined : loadCaseLibrary)}
          >
            <IconCase size={15} />{t.navCase}<span className={caseOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a
            href="#panel-report"
            className={reportOpen ? "is-active" : undefined}
            onClick={event => navClick(event, "panel-report", reportOpen ? undefined : () => loadReportCenter())}
          >
            <IconReport size={15} />{t.navReport}<span className={reportOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
          <a
            href="#panel-sanitize"
            className={sanitizeOpen ? "is-active" : undefined}
            onClick={event => navClick(event, "panel-sanitize", sanitizeOpen ? undefined : () => loadSanitizeCenter())}
          >
            <IconShield size={15} />{t.navSanitize}<span className={sanitizeOpen ? "sidebar-dot on" : "sidebar-dot"} />
          </a>
        </nav>
        <div className="sidebar-switcher">
          <p className="sidebar-section-label">{t.sidebarSwitcherLabel}</p>
          {entryActions}
        </div>
      </aside>
      <div className="workspace-main">
        <header className="workspace-topbar">
          <div className="topbar-meta">
            <span className="topbar-badge">{trial ? t.topbarTrialBadge : t.topbarLocalBadge}</span>
            {readonly ? <span className="topbar-badge warn">{t.topbarReadonlyBadge}</span> : null}
          </div>
          <div className="actions reduce-nav">
            <button disabled={busy} onClick={() => run(async () => { await loadReduceRuns(); })}><IconHistory size={14} />{t.topbarReduceHistory}</button>
            <button disabled={busy} onClick={() => run(async () => { await loadCaseLibrary(); })}><IconCase size={14} />{t.topbarCaseLibrary}</button>
            <button disabled={busy} onClick={() => run(async () => { await loadReportCenter(); })}><IconReport size={14} />{t.topbarReportCenter}</button>
            <button disabled={busy} onClick={() => run(async () => { await loadSanitizeCenter(); })}><IconShield size={14} />{t.topbarSanitizeCenter}</button>
            {reduceState && !reduceOpen ? (
              <button className="btn-primary" disabled={busy} onClick={() => run(async () => { await reopenReduceRun(reduceState.run_id); })}>{t.topbarBackToReduce}</button>
            ) : null}
            <button type="button" className="settings-trigger" onClick={() => setSettingsOpen(true)}>
              <IconSettings size={14} />{t.settingsButton}
            </button>
          </div>
        </header>
        <div className="workspace-content">
          {error ? (
            <p role="alert" ref={alertRef} tabIndex={-1}>
              <IconAlert size={16} />
              <span>{translateBackendText(locale, error)}</span>
            </p>
          ) : null}
          <section id="panel-history" className="panel history" aria-label={t.historyTitle}>
            <div className="panel-head">
              <div className="panel-title">
                <IconHistory size={17} />
                <h2>{t.historyTitle}</h2>
              </div>
              <span className="panel-hint">{t.historyHint}</span>
            </div>
            <form className="filters" onSubmit={event => {
              event.preventDefault();
              void run(() => loadHistory());
            }}>
              <label>
                {t.historyVersionLabel}
                <input value={version} onChange={event => setVersion(event.target.value)} />
              </label>
              <label>
                <input type="checkbox" checked={includeArchived}
                  onChange={event => setIncludeArchived(event.target.checked)} />
                {t.historyIncludeArchived}
              </label>
              <button disabled={busy} type="submit">{t.historyFilterBtn}</button>
            </form>
            {history.length === 0 ? <p>{t.historyEmpty}</p> : (
              <ul>
                {history.map(row => (
                  <li key={row.run_id}>
                    <label>
                      <input type="radio" name="run" checked={selected === row.run_id}
                        onChange={() => setSelected(row.run_id)} />
                      {translateBackendText(locale, row.baseline_label)} / {translateBackendText(locale, row.candidate_label)} · {row.status} · {row.outcome}
                      {row.archived ? t.historyArchivedTag : ""}
                      {row.missing_inputs.length ? t.historyMissingInputs(row.missing_inputs.length) : ""}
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
                  ? t.historyClonedExpired(cloned.source_run_id, cloned.expired_input_ids.length)
                  : t.historyClonedClean(cloned.source_run_id));
              })}>{t.historyCloneBtn}</button>
              <button disabled={busy || readonly || !selected} onClick={() => run(async () => {
                await dispatch("archive_run", { run_id: selected });
                await loadHistory();
                setNotice(t.historyArchivedNotice);
              })}>{t.historyArchiveBtn}</button>
              <button disabled={busy || !selected} onClick={() => run(async () => {
                const preview = await dispatch<CleanupPreview>("preview_cleanup", {
                  action: "archive_run", run_id: selected,
                });
                setNotice(preview.blocked
                  ? (preview.block_reason ?? t.historyCleanupBlockedDefault)
                  : preview.deletes_files
                    ? t.historyCleanupDeletes(preview.reclaimable_bytes)
                    : t.historyCleanupSafe);
              })}>{t.historyPreviewCleanupBtn}</button>
            </div>
            {current?.missing_inputs.map(inputId => (
              <div className="actions" key={inputId}>
                <button disabled={busy || readonly} onClick={() => run(async () => {
                  const file = await dispatch<{ artifact_id: string; file_name: string }>("pick_input", {});
                  await dispatch("rebind_input", { input_id: inputId, artifact_id: file.artifact_id });
                  await loadHistory();
                  setNotice(t.historyReboundNotice(file.file_name));
                })}>{t.historyRebindBtn}</button>
              </div>
            ))}
            {notice ? <p role="note">{translateBackendText(locale, notice)}</p> : null}
          </section>

          <section id="panel-inspect" className="panel inspect" aria-label={t.inspectTitle}>
            <div className="panel-head">
              <div className="panel-title">
                <IconInspect size={17} />
                <h2>{t.inspectTitle}</h2>
              </div>
              <span className="panel-hint">{t.inspectHint}</span>
            </div>
            <div className="filters">
              <button disabled={busy} onClick={() => run(async () => {
                await chooseInput(await dispatch("pick_input", {}));
              })}><IconFolder size={14} />{t.inspectPickBtn}</button>
              {trial ? (
                <>
                  <button disabled={busy} onClick={() => run(async () => {
                    await chooseInput(await dispatch("register_trial_input", { side: "left" }));
                  })}>{t.inspectLeftSampleBtn}</button>
                  <button disabled={busy} onClick={() => run(async () => {
                    await chooseInput(await dispatch("register_trial_input", { side: "right" }));
                  })}>{t.inspectRightSampleBtn}</button>
                </>
              ) : null}
              <label>
                {t.inspectDelimiterLabel}
                <select value={delimiter} onChange={event => setDelimiter(event.target.value)}>
                  <option value=",">{t.delimiterComma}</option>
                  <option value=";">{t.delimiterSemicolon}</option>
                  <option value="tab">{t.delimiterTab}</option>
                  <option value="|">{t.delimiterPipe}</option>
                </select>
              </label>
            </div>
            <div className="inspect-meta">
              {artifact ? <p>{t.inspectCurrentInput} <code className="sku-token">{artifact.file_name}</code></p> : <p>{t.inspectNoInput}</p>}
              <div className="actions" style={{ marginTop: 0 }}>
                <button disabled={busy || !artifact} onClick={() => run(() => runInspect(false))}>{t.inspectSampleBtn}</button>
                <button className="btn-primary" disabled={busy || !artifact} onClick={() => run(() => runInspect(true))}>{t.inspectFullScanBtn}</button>
              </div>
            </div>
            {inspectProgress ? <p className="inspect-progress">{translateBackendText(locale, inspectProgress)}</p> : null}
            {inspect ? (
              <div className="inspect-result">
                {inspect.ok === false ? (
                  <>
                    <p>{inspect.summary ? translateBackendText(locale, inspect.summary) : t.inspectFailed}</p>
                    <ul>
                      {(inspect.blockers ?? []).map(blocker => (
                        <li key={`${blocker.kind}-${blocker.location}`}>
                          {blocker.kind} · {blocker.location} · {translateBackendText(locale, blocker.detail)}
                        </li>
                      ))}
                    </ul>
                  </>
                ) : (
                  <>
                    <p>{t.inspectSummaryLine(Boolean(inspect.sampled), inspect.scanned_rows ?? 0, inspect.column_count ?? 0)}</p>
                    <ul>
                      {(inspect.columns ?? []).map(column => (
                        <li key={column.column_name}>
                          {column.column_name}
                          {column.has_mixed_types ? t.inspectMixedTypes(column.first_mixed_row) : ""}
                          {column.leading_zero_count ? t.inspectLeadingZero(column.first_leading_zero_row) : ""}
                          {column.ambiguous_date_count ? t.inspectAmbiguousDate(column.first_ambiguous_date_row) : ""}
                        </li>
                      ))}
                    </ul>
                    <ol>
                      {(inspect.preview_rows ?? []).map(row => (
                        <li key={row.logical_row}>
                          {t.inspectPreviewRow(row.logical_row, row.physical_start_row, row.kinds.join("/"))}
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
                <button disabled={busy} onClick={() => run(loadRules)}><IconRules size={14} />{t.openRulesBtn}</button>
              ) : null}
              {!runOpen ? (
                <button disabled={busy} onClick={() => run(async () => { await loadRunCenter(); })}><IconRun size={14} />{t.openRunCenterBtn}</button>
              ) : null}
            </div>
          ) : null}

          {rulesOpen && contract ? (
            <section id="panel-rules" className="panel rules" aria-label={t.rulesTitle}>
              <div className="panel-head">
                <div className="panel-title">
                  <IconRules size={17} />
                  <h2>{t.rulesTitle}</h2>
                </div>
                <span className="panel-hint">
                  {reviewing ? t.rulesHintReviewing(reviewing.revision) : t.rulesHintDraft}
                </span>
              </div>
              {reviewing ? <p>{t.rulesBannerReviewing(reviewing.revision, translateBackendText(locale, reviewing.edit_reason))}</p> : <p>{t.rulesBannerDraft}</p>}
              <div className="rules-grid">
                <label>
                  {t.rulesLeftMap}
                  <input value={leftMap} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setLeftMap(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  {t.rulesRightMap}
                  <input value={rightMap} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setRightMap(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  {t.rulesBusinessKeys}
                  <input value={keys} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setKeys(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  {t.rulesScaleField}
                  <input value={scaleField} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setScaleField(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  {t.rulesScaleDecimals}
                  <input value={scale} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setScale(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  {t.rulesNullField}
                  <input value={nullField} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setNullField(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  {t.rulesNullMarkers}
                  <input value={nullMarkers} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setNullMarkers(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  {t.rulesIgnoreField}
                  <input value={ignoreField} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setIgnoreField(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  {t.rulesIgnoreReason}
                  <input value={ignoreReason} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setIgnoreReason(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  {t.rulesAllowField}
                  <input value={allowField} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setAllowField(event.target.value); setDirty(true); }} />
                </label>
                <label>
                  {t.rulesAllowReason}
                  <input value={allowReason} disabled={Boolean(reviewing) || readonly}
                    onChange={event => { setAllowReason(event.target.value); setDirty(true); }} />
                </label>
              </div>
              <div className="actions">
                <button disabled={busy || readonly || Boolean(reviewing)} onClick={() => run(() => saveDraft(t.rulesSaveDraftManualReason))}>{t.rulesSaveDraftBtn}</button>
                <button disabled={busy || Boolean(reviewing)} onClick={() => run(async () => {
                  const compiled = await dispatch<RuleCompile>("compile_rule_draft", {
                    config_json: JSON.stringify(currentContract()),
                  });
                  setCompile(compiled);
                  setRuleNotice(compiled.can_run ? t.rulesCanRunNotice : t.rulesConflictNotice(compiled.violations?.[0]?.code ?? "RULE_CONFLICT"));
                })}>{t.rulesCheckConflictsBtn}</button>
                <button disabled={busy || Boolean(reviewing)} onClick={() => run(async () => {
                  const file = artifact ?? (trial
                    ? await dispatch<{ artifact_id: string; file_name: string }>("register_trial_input", { side: "left" })
                    : null);
                  if (!file) throw new Error(t.inspectSelectInputFirst);
                  if (!artifact) setArtifact(file);
                  const preview = await dispatch<RuleImpact>("preview_rule_impact", {
                    artifact_id: file.artifact_id,
                    config_json: JSON.stringify(currentContract()),
                    full_scan: true,
                  });
                  setImpact(preview);
                  setCompile(preview.compile ?? { can_run: preview.can_run });
                  setRuleNotice(preview.can_run
                    ? t.rulesImpactNotice(preview.key_merge_risk_groups, preview.key_merge_risk_rows)
                    : t.rulesConflictNotice(preview.compile?.violations?.[0]?.code ?? "RULE_CONFLICT"));
                })}>{t.rulesPreviewImpactBtn}</button>
                <button className="btn-primary" disabled={busy || readonly || Boolean(reviewing) || !draft?.draft_id} onClick={() => run(async () => {
                  await saveDraft(t.rulesSaveRevisionBtn);
                  const frozen = await dispatch<RuleRevision>("freeze_rule_revision", { draft_id: draft!.draft_id });
                  await loadRules();
                  setRuleNotice(t.rulesSavedRevisionNotice(frozen.revision));
                })}>{t.rulesSaveRevisionBtn}</button>
                <button disabled={busy} onClick={() => run(leaveRules)}>{t.rulesLeaveBtn}</button>
              </div>
              {revisions.length ? (
                <ul className="rule-revisions">
                  {revisions.map(item => (
                    <li key={`${item.profile_id}-${item.revision}`}>
                      <button disabled={busy} onClick={() => run(async () => {
                        if (dirty) {
                          const keep = window.confirm(t.rulesConfirmReview);
                          if (!keep) return;
                          await saveDraft();
                        }
                        const rev = await dispatch<RuleRevision>("get_rule_revision", {
                          profile_id: item.profile_id, revision: item.revision,
                        });
                        setReviewing(rev);
                        applyContract(parseContract(rev.config_json, contract));
                        setDirty(false);
                        setRuleNotice(t.rulesReviewedRevNotice(rev.revision));
                      })}>{t.rulesReviewRevBtn(item.revision)}</button>
                    </li>
                  ))}
                </ul>
              ) : null}
              {reviewing ? (
                <div className="actions">
                  <button disabled={busy || readonly} onClick={() => run(async () => {
                    setReviewing(null);
                    await loadRules();
                    setRuleNotice(t.rulesBackToDraftNotice);
                  })}>{t.rulesBackToDraftBtn}</button>
                </div>
              ) : null}
              {compile && !compile.can_run ? (
                <ul className="rule-conflicts">
                  {(compile.violations ?? []).map(item => (
                    <li key={`${item.field_path}-${item.code}`}>{item.field_path} · {item.code} · {translateBackendText(locale, item.message)}</li>
                  ))}
                </ul>
              ) : null}
              {impact?.can_run ? <p className="rule-impact">{t.rulesImpactBanner(impact.key_merge_risk_groups, impact.key_merge_risk_rows)}</p> : null}
              {ruleNotice ? <p role="note">{translateBackendText(locale, ruleNotice)}</p> : null}
            </section>
          ) : null}

          {runOpen && center ? (
            <section id="panel-run" className="panel run-center" aria-label={t.runTitle}>
              <div className="panel-head">
                <div className="panel-title">
                  <IconRun size={17} />
                  <h2>{t.runTitle}</h2>
                </div>
                <span className="panel-hint">{t.runHint}</span>
              </div>
              <div className="run-grid">
                <p className="run-kv">{sideText(t.sideLeft, center.left, t, locale)}</p>
                <p className="run-kv">{sideText(t.sideRight, center.right, t, locale)}</p>
                <p className="run-kv">{t.runSeed(center.seed_digest)}</p>
                <p className="run-kv">{t.runStatusLine(center.run?.status ?? (center.active ? "running" : t.runNotStarted), center.duration_ms ?? 0)}</p>
                <p className="run-kv full-span">
                  {t.runRecycleLine(
                    translateBackendText(locale, center.recycle) || t.runNoActiveTask,
                    Boolean(center.hide_fake_diffs),
                    Boolean(center.run?.show_diffs),
                    center.run?.total_diff_items ?? 0,
                  )}
                </p>
              </div>
              {selfCheck ? <p role="note">{selfCheck}</p> : null}
              {center.close_pending ? (
                <div className="close-prompt">
                  <p>{t.runClosePrompt}</p>
                  <button disabled={busy} onClick={() => run(async () => {
                    const result = await dispatch<{ recycle: string }>("confirm_close", { action: "wait" });
                    setRunNotice(translateBackendText(locale, result.recycle));
                    await loadRunCenter();
                  })}>{t.runWaitBtn}</button>
                  <button className="btn-danger" disabled={busy} onClick={() => run(async () => {
                    const result = await dispatch<{ recycle: string }>("confirm_close", { action: "cancel" });
                    setRunNotice(translateBackendText(locale, result.recycle));
                    await loadRunCenter();
                  })}>{t.runCancelTaskBtn}</button>
                </div>
              ) : null}
              <div className="actions">
                <button disabled={busy} onClick={() => run(async () => {
                  await dispatch("check_run_adapters", {});
                  setRunNotice(t.runFpReusableNotice);
                  await loadRunCenter();
                })}>{t.runCheckFpBtn}</button>
                <button disabled={busy || readonly} onClick={() => run(async () => {
                  const report = await dispatch<{ stable: boolean; reset_declared: boolean }>("start_self_check", { side: "left" });
                  setSelfCheck(t.runSelfCheckResult(t.sideLeft, report.stable, report.reset_declared));
                })}>{t.runSelfCheckLeftBtn}</button>
                <button disabled={busy || readonly} onClick={() => run(async () => {
                  const report = await dispatch<{ stable: boolean; reset_declared: boolean }>("start_self_check", { side: "right" });
                  setSelfCheck(t.runSelfCheckResult(t.sideRight, report.stable, report.reset_declared));
                })}>{t.runSelfCheckRightBtn}</button>
                <button className="btn-primary" disabled={busy || readonly} onClick={() => run(async () => {
                  const started = await dispatch<{ run_id: string }>("start_dual_run", {});
                  const feed = new RunFeed(started.run_id, () => undefined, error => {
                    throw error instanceof Error ? error : new Error(t.runInterruptedErr);
                  });
                  await feed.subscribe();
                  for (let i = 0; i < 400 && feed.exitCode === undefined; i++) {
                    await new Promise(resolve => setTimeout(resolve, 50));
                    await feed.refresh();
                  }
                  feed.close();
                  const next = await loadRunCenter();
                  setRunNotice(next.hide_fake_diffs ? t.runOneSideFailedNotice : t.runFinishedNotice);
                })}>{t.runStartBtn}</button>
                <button className="btn-danger" disabled={busy} onClick={() => run(async () => {
                  const result = await dispatch<{ recycle: string }>("cancel_compare", {});
                  setRunNotice(translateBackendText(locale, result.recycle));
                  await loadRunCenter();
                })}>{t.runCancelBtn}</button>
                <button disabled={busy} onClick={() => run(async () => {
                  const result = await dispatch<{ hint: string }>("switch_offline", {});
                  setRunNotice(translateBackendText(locale, result.hint));
                })}>{t.runSwitchOfflineBtn}</button>
                <button disabled={busy} onClick={() => run(async () => {
                  const result = await dispatch<{ allow: boolean; prompt?: string; recycle?: string }>("prepare_close", {});
                  setRunNotice(result.allow
                    ? (translateBackendText(locale, result.recycle) || t.runCanCloseFallback)
                    : (translateBackendText(locale, result.prompt) || t.runStillActiveFallback));
                  await loadRunCenter();
                })}>{t.runTryCloseBtn}</button>
                {center.run?.show_diffs ? (
                  <button className="btn-primary" disabled={busy} onClick={() => run(async () => {
                    await loadDiffPage(0, [null], "", "", "");
                  })}><IconDiff size={14} />{t.runOpenDiffBtn}</button>
                ) : null}
              </div>
              {runNotice ? <p role="note">{translateBackendText(locale, runNotice)}</p> : null}
            </section>
          ) : null}

          {diffOpen && diffPage ? (
            <section id="panel-diff" className="panel diff-workbench" aria-label={t.diffTitle}>
              <div className="panel-head">
                <div className="panel-title">
                  <IconDiff size={17} />
                  <h2>{t.diffTitle}</h2>
                </div>
                <span className="panel-hint">{t.diffHint}</span>
              </div>
              <form className="filters" onSubmit={event => {
                event.preventDefault();
                void run(async () => {
                  await loadDiffPage(0, [null]);
                });
              }}>
                <label>
                  {t.diffKindLabel}
                  <select value={diffKind} onChange={event => setDiffKind(event.target.value)}>
                    <option value="">{t.diffKindAll}</option>
                    <option value="missing">{t.diffKindMissing}</option>
                    <option value="added">{t.diffKindAdded}</option>
                    <option value="modified">{t.diffKindModified}</option>
                    <option value="ambiguous_group">{t.diffKindAmbiguous}</option>
                  </select>
                </label>
                <label>
                  {t.diffKeyLabel}
                  <input value={diffKey} onChange={event => setDiffKey(event.target.value)} />
                </label>
                <label>
                  {t.diffFieldLabel}
                  <input value={diffField} onChange={event => setDiffField(event.target.value)} />
                </label>
                <button disabled={busy} type="submit">{t.diffFilterBtn}</button>
              </form>
              <p className="diff-summary-line">
                {t.diffSummaryLine(diffPage.selected_count, diffPage.hidden_count, diffPage.total_matched)}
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
                        <span className={`kind-chip ${item.kind}`}>{translateBackendText(locale, item.kind_label)}</span>
                        <code className="sku-token">{item.key}</code>
                        {item.field ? <span>· {item.field}</span> : null}
                        <span>{t.diffLeftRight(translateBackendText(locale, item.left_label), translateBackendText(locale, item.right_label))}</span>
                        <button
                          type="button"
                          className="copy-sku"
                          disabled={busy}
                          onClick={event => {
                            event.preventDefault();
                            event.stopPropagation();
                            void (navigator.clipboard?.writeText(item.key).catch(() => undefined) ?? Promise.resolve());
                            setDiffNotice(t.diffCopiedSkuNotice(item.key));
                          }}
                        >
                          <IconCopy size={13} />{t.diffCopySkuBtn}
                        </button>
                      </label>
                    );
                  })}
                </div>
              </div>
              <div className="actions">
                <button disabled={busy || diffPageIndex === 0} onClick={() => run(async () => {
                  await loadDiffPage(diffPageIndex - 1);
                })}>{t.diffPrevPageBtn}</button>
                <button disabled={busy || !diffPage.has_more} onClick={() => run(async () => {
                  const nextCursors = diffCursors.slice(0, diffPageIndex + 1);
                  nextCursors.push(diffPage.next_cursor ?? null);
                  await loadDiffPage(diffPageIndex + 1, nextCursors);
                })}>{t.diffNextPageBtn}</button>
                <button disabled={busy} onClick={() => run(async () => {
                  const preview = await dispatch<{ preview: string }>("preview_diff_target", {});
                  setDiffPreview(preview.preview);
                })}>{t.diffPreviewTargetBtn}</button>
                <button disabled={busy} onClick={() => run(async () => {
                  const first = diffPage.items.find(item => item.selected) ?? diffPage.items[0];
                  if (!first) throw new Error(t.diffNoDiffToInspect);
                  const evidence = await dispatch<DiffEvidence>("load_diff_evidence", { diff_id: first.diff_id });
                  setDiffEvidence(t.diffEvidenceLine(
                    translateBackendText(locale, evidence.left.label),
                    evidence.left.reason,
                    translateBackendText(locale, evidence.right.label),
                    evidence.right.reason,
                  ));
                })}>{t.diffViewEvidenceBtn}</button>
                <button className="btn-primary" disabled={busy} onClick={() => run(async () => {
                  const result = await dispatch<{ reason: string }>("start_replay", {});
                  setDiffNotice(result.reason);
                })}>{t.diffStartReplayBtn}</button>
              </div>
              {diffPage.replay_allowed && !diffPage.snapshot_blocks_replay ? (
                <div className="filters reduce-budget-bar">
                  <label>
                    {t.diffMaxCandidatesLabel}
                    <input
                      value={reduceMaxCandidates}
                      onChange={event => setReduceMaxCandidates(event.target.value)}
                    />
                  </label>
                  <label>
                    {t.diffBudgetMsLabel}
                    <input
                      value={reduceBudgetMs}
                      onChange={event => setReduceBudgetMs(event.target.value)}
                    />
                  </label>
                  <button className="btn-primary" disabled={busy || readonly} onClick={() => run(startReduceRun)}>{t.diffStartReduceBtn}</button>
                </div>
              ) : null}
              {diffPreview ? <p className="diff-preview">{translateBackendText(locale, diffPreview)}</p> : null}
              {diffEvidence ? <p className="diff-evidence">{translateBackendText(locale, diffEvidence)}</p> : null}
              {diffNotice ? <p role="note">{translateBackendText(locale, diffNotice)}</p> : null}
            </section>
          ) : null}

          {reduceRunsOpen ? (
            <section id="panel-reduce-history" className="panel reduce-history" aria-label={t.reduceHistoryAria}>
              <div className="panel-head">
                <div className="panel-title">
                  <IconHistory size={17} />
                  <h2>{t.reduceHistoryTitle}</h2>
                </div>
                <span className="panel-hint">{t.reduceHistoryHint}</span>
              </div>
              {reduceRuns.length ? (
                <ul>
                  {reduceRuns.map(item => (
                    <li key={item.run_id}>
                      <span>{t.reduceHistoryItem(item.run_id, translateBackendText(locale, item.status_label), item.best_rows_count, item.original_rows, item.judgments)}</span>
                      <button
                        disabled={busy}
                        onClick={() => run(async () => { await reopenReduceRun(item.run_id); })}
                      >
                        {t.reduceReopenBtn}
                      </button>
                    </li>
                  ))}
                </ul>
              ) : (
                <p>{t.reduceHistoryEmpty}</p>
              )}
            </section>
          ) : null}

          {reduceOpen && reduceState ? (
            <section id="panel-reduce" className="panel reduce-progress" aria-label={t.reduceAria}>
              <div className="panel-head">
                <div className="panel-title">
                  <IconReduce size={17} />
                  <h2>{t.reduceTitle}</h2>
                </div>
                <span className="panel-hint">{t.reduceHint}</span>
              </div>
              <p className="reduce-status">
                {t.reduceStatusLine(
                  translateBackendText(locale, reduceState.status_label),
                  translateBackendText(locale, reduceState.verified_label),
                  reduceState.can_continue,
                  Boolean(reduceState.parent_immutable),
                  Boolean(reduceState.recovered_from_disk),
                )}
              </p>
              {reduceState.unverified_items?.length ? (
                <ul className="reduce-unverified" aria-label={t.reduceUnverifiedAria}>
                  {reduceState.unverified_items.map(item => (
                    <li key={item}>{t.reduceUnverifiedPrefix}{translateBackendText(locale, item)}</li>
                  ))}
                </ul>
              ) : null}
              <div className="metric-strip">
                <div className="metric-box">
                  <span className="metric-label">{t.metricOriginalRows}</span>
                  <span className="metric-value">{reduceState.original_rows}</span>
                </div>
                <div className="metric-box">
                  <span className="metric-label">{t.metricBestRows}</span>
                  <span className="metric-value">{reduceState.best_rows_count}</span>
                </div>
                <div className="metric-box">
                  <span className="metric-label">{t.metricJudgments}</span>
                  <span className="metric-value">{reduceState.judgments}</span>
                </div>
                <div className="metric-box">
                  <span className="metric-label">{t.metricUnknowns}</span>
                  <span className="metric-value">{reduceState.unknowns}</span>
                </div>
              </div>
              <p className="reduce-counts">
                {t.reduceCountsLine(reduceState.original_rows, reduceState.best_rows_count, reduceState.judgments, reduceState.hits, reduceState.misses, reduceState.unknowns)}
              </p>
              <p className="reduce-budget">
                {t.reduceBudgetLine(
                  reduceState.used_candidates,
                  reduceState.max_candidates,
                  reduceState.remaining_candidates,
                  reduceState.elapsed_ms,
                  reduceState.total_budget_ms,
                  reduceState.remaining_ms,
                  reduceState.cache_hits,
                  reduceState.process_launches,
                )}
              </p>
              <p className="reduce-timings">
                {t.reduceTimingsLine(
                  reduceState.timings_ms.trial_ms,
                  reduceState.timings_ms.cache_ms,
                  reduceState.timings_ms.verify_ms,
                  reduceState.timings_ms.cleanup_ms,
                )}
              </p>
              <p className="reduce-recycle">{t.reduceRecycleLine(translateBackendText(locale, reduceState.recycle_status))}</p>
              <div className="reduce-curve">
                <h3>{t.reduceCurveTitle}</h3>
                {(() => {
                  const coords = buildCurveCoordinates(reduceState.curve, reduceState.original_rows, 760, 176, 42);
                  if (!coords.length) return <p>{t.reduceCurveEmpty}</p>;
                  const polyline = coords.map(item => `${item.x},${item.y}`).join(" ");
                  const areaPoints = `42,134 ${polyline} ${coords[coords.length - 1].x},134`;
                  return (
                    <>
                      <svg
                        role="img"
                        aria-label={t.reduceCurveAria}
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
                        {reduceState.curve.map(point => t.reduceCurvePoint(point.judgment_index, point.best_rows)).join(" → ")}
                      </p>
                    </>
                  );
                })()}
              </div>
              <div className="filters reduce-candidate-filters">
                <label>
                  {t.reduceFilterLabel}
                  <select
                    value={reduceFilter}
                    onChange={event => setReduceFilter(event.target.value as VerdictFilter)}
                  >
                    <option value="all">{t.reduceFilterAll}</option>
                    <option value="hit">{t.reduceFilterHit}</option>
                    <option value="miss">{t.reduceFilterMiss}</option>
                    <option value="unknown">{t.reduceFilterUnknown}</option>
                  </select>
                </label>
                <button
                  className="btn-danger"
                  disabled={busy || reduceState.cancel_requested || reduceState.terminal}
                  onClick={() => run(async () => {
                    const res = await dispatch<{ recycle_status: string }>("cancel_reduce", {
                      run_id: reduceState.run_id,
                    });
                    setReduceNotice(translateBackendText(locale, res.recycle_status));
                    await loadReduceProgress(reduceState.run_id);
                  })}
                >
                  {t.reduceCancelBtn}
                </button>
                <button
                  disabled={busy}
                  onClick={() => run(async () => {
                    await loadReduceProgress(reduceState.run_id);
                  })}
                >
                  {t.reduceRefreshBtn}
                </button>
                <button
                  disabled={busy}
                  onClick={() => {
                    setReduceOpen(false);
                  }}
                >
                  {t.reduceLeaveBtn}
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
                      setReduceNotice(t.reduceResumedNotice(child.child_run_id, child.best_rows_count));
                      await loadReduceRuns();
                    })}
                  >
                    {t.reduceResumeBtn}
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
                    {t.reduceOpenSampleBtn}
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
                      {t.reduceCandidateBtn(
                        item.judgment_index,
                        translateBackendText(locale, item.verdict_label),
                        item.row_count,
                        item.best_rows_after,
                        item.from_cache,
                        item.cost_ms,
                      )}
                    </button>
                    {expandedSeq === item.seq ? (
                      <div className="candidate-detail">
                        <p>{t.reduceRemovedRanges(item.removed_ranges.map(r => translateBackendText(locale, r)).join(locale === "zh-CN" ? "、" : ", "))}</p>
                        <p>{t.reduceJudgeReason(translateBackendText(locale, item.reason))}</p>
                        <p>{t.reduceCostSource(item.from_cache, item.cost_ms)}</p>
                      </div>
                    ) : null}
                  </li>
                ))}
              </ul>
              {reduceSample ? (
                <div className="reduce-sample">
                  <p>{t.reduceSampleLine(reduceSample.file_name, reduceSample.data_row_count, reduceSample.digest)}</p>
                  <pre>{reduceSample.preview_lines.join("\n")}</pre>
                </div>
              ) : null}
              {reduceNotice ? <p role="note">{translateBackendText(locale, reduceNotice)}</p> : null}
            </section>
          ) : null}

          {caseOpen && caseLib ? (
            <section id="panel-case" className="panel case-library" aria-label={t.caseTitle}>
              <div className="panel-head">
                <div className="panel-title">
                  <IconCase size={17} />
                  <h2>{t.caseTitle}</h2>
                </div>
                <span className="panel-hint">{t.caseHint}</span>
              </div>
              <div className="filters">
                <label>
                  {t.caseIdLabel}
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
                    setCaseNotice(t.caseSavedNotice(saved.case_id, saved.positive_count));
                    await loadCaseLibrary();
                  })}
                >
                  {t.caseSaveBtn}
                </button>
              </div>
              <div className="case-original-bar">
                {caseLib.original_available ? (
                  <>
                    <p>{t.caseOriginalBound}<code className="sku-token">{caseLib.original_name}</code> · {caseLib.original_digest}</p>
                    <div className="actions">
                      <button
                        disabled={busy}
                        onClick={() => run(async () => {
                          const res = await dispatch<{ hint: string }>("bind_case_original", { action: "clear" });
                          setCaseNotice(res.hint);
                          await loadCaseLibrary();
                        })}
                      >
                        {t.caseSimulateMissingBtn}
                      </button>
                      <button
                        disabled={busy}
                        onClick={() => run(async () => {
                          const picked = await dispatch<{ artifact_id: string; file_name: string }>("pick_input", {});
                          await dispatch("bind_case_original", { action: "artifact", artifact_id: picked.artifact_id });
                          setCaseNotice(t.caseReboundOriginalNotice(picked.file_name));
                          await loadCaseLibrary();
                        })}
                      >
                        {t.caseRepickOriginalBtn}
                      </button>
                    </div>
                  </>
                ) : (
                  <>
                    <p className="case-missing-hint">{caseLib.missing_original_hint ? translateBackendText(locale, caseLib.missing_original_hint) : t.caseMissingDefaultHint}</p>
                    <div className="actions">
                      {caseLib.has_trial_original_backup ? (
                        <button
                          className="btn-primary"
                          disabled={busy}
                          onClick={() => run(async () => {
                            const res = await dispatch<{ original_name: string }>("bind_case_original", { action: "restore_trial" });
                            setCaseNotice(t.caseReboundOriginalNotice(res.original_name));
                            await loadCaseLibrary();
                          })}
                        >
                          {t.caseRebindOriginalBtn}
                        </button>
                      ) : null}
                      <button
                        disabled={busy}
                        onClick={() => run(async () => {
                          const picked = await dispatch<{ artifact_id: string; file_name: string }>("pick_input", {});
                          await dispatch("bind_case_original", { action: "artifact", artifact_id: picked.artifact_id });
                          setCaseNotice(t.caseReboundOriginalNotice(picked.file_name));
                          await loadCaseLibrary();
                        })}
                      >
                        {t.casePickLocalOriginalBtn}
                      </button>
                    </div>
                  </>
                )}
              </div>
              {caseLib.cases.length ? (
                <div className="filters case-verify-bar">
                  <label>
                    {t.casePublishedLabel}
                    <select
                      value={selectedCaseId || caseLib.cases[0].case_id}
                      onChange={event => setSelectedCaseId(event.target.value)}
                    >
                      {caseLib.cases.map(item => (
                        <option key={item.case_id} value={item.case_id}>
                          {item.valid
                            ? t.caseOptionValid(item.case_id, item.positive_count, item.forbidden_count)
                            : t.caseOptionInvalid(item.case_id)}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label>
                    {t.caseCandidateLabel}
                    <select
                      value={selectedCandidate}
                      onChange={event => setSelectedCandidate(event.target.value)}
                    >
                      {caseLib.candidates.map(item => (
                        <option key={item.key} value={item.key}>{translateBackendText(locale, item.label)}</option>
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
                      setCaseNotice(t.caseQuickVerifyNotice(translateBackendText(locale, result.combined_label)));
                    })}
                  >
                    {t.caseQuickVerifyBtn}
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
                      setCaseNotice(t.caseFullVerifyNotice(translateBackendText(locale, result.combined_label)));
                    })}
                  >
                    {t.caseFullVerifyBtn}
                  </button>
                </div>
              ) : (
                <p>{t.caseEmpty}</p>
              )}
              {verifyResult ? (
                <div className="case-verify-result">
                  <p className="verify-combined">
                    {t.caseVerifyCombined(
                      translateBackendText(locale, verifyResult.combined_label),
                      translateBackendText(locale, verifyResult.candidate_label),
                    )}
                  </p>
                  <p className="verify-quick">
                    {t.caseVerifyQuick(
                      translateBackendText(locale, verifyResult.quick_label),
                      verifyResult.quick_positives_passed,
                      verifyResult.quick_extra_changes,
                      verifyResult.quick_rule_failures,
                    )}
                  </p>
                  <p className="verify-full">
                    {t.caseVerifyFull(
                      translateBackendText(locale, verifyResult.full_label),
                      verifyResult.full_scope_executed,
                      verifyResult.full_extra_changes,
                      verifyResult.full_rule_failures,
                    )}
                  </p>
                  {verifyResult.missing_original_hint ? (
                    <p className="case-missing-hint">{translateBackendText(locale, verifyResult.missing_original_hint)}</p>
                  ) : null}
                  <div className="verify-other-diffs">
                    <p>{t.caseVerifyOtherDiffs(verifyResult.other_diff_keys.length)}</p>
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
              {caseNotice ? <p role="note">{translateBackendText(locale, caseNotice)}</p> : null}
            </section>
          ) : null}

          {reportOpen && reportCenter ? (
            <section id="panel-report" className="panel report-center" aria-label={t.reportTitle}>
              <div className="panel-head">
                <div className="panel-title">
                  <IconReport size={17} />
                  <h2>{t.reportTitle}</h2>
                </div>
                <span className="panel-hint">{t.reportHint}</span>
              </div>
              {reportCenter.runs.length ? (
                <div className="filters">
                  <label>
                    {t.reportRunLabel}
                    <select
                      value={reportCenter.selected_run_id ?? reportCenter.runs[0].run_id}
                      onChange={event => {
                        const nextId = event.target.value;
                        void run(async () => { await loadReportCenter(nextId); });
                      }}
                    >
                      {reportCenter.runs.map(item => (
                        <option key={item.run_id} value={item.run_id}>
                          {item.run_id} · {translateBackendText(locale, item.baseline_label)}/{translateBackendText(locale, item.candidate_label)} · {translateBackendText(locale, item.replay_label)}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
              ) : (
                <p>{t.reportNoRuns}</p>
              )}
              {reportCenter.detail ? (
                <>
                  <p className="report-scope">
                    {t.reportScopeLine(
                      reportCenter.detail.mode,
                      reportCenter.detail.status,
                      reportCenter.detail.outcome,
                      reportCenter.detail.total_diff_items,
                      reportCenter.detail.shown_diff_items,
                    )}
                  </p>
                  <p className="report-replay">{t.reportReplayLine(translateBackendText(locale, reportCenter.detail.replay_label))}</p>
                  <p className="report-sensitive-warning">{translateBackendText(locale, reportCenter.detail.sensitive_attachment_warning)}</p>
                  <ul className="report-masked" aria-label={t.reportMaskedAria}>
                    {reportCenter.detail.masked_items.map(item => (
                      <li key={item}>{t.reportMaskedPrefix}{translateBackendText(locale, item)}</li>
                    ))}
                  </ul>
                  {reportCenter.detail.missing_artifacts.length ? (
                    <ul className="report-missing" aria-label={t.reportMissingAria}>
                      {reportCenter.detail.missing_artifacts.map(item => (
                        <li key={`${item.kind}-${item.id}`}>{translateBackendText(locale, item.label)} · {translateBackendText(locale, item.detail)}</li>
                      ))}
                    </ul>
                  ) : null}
                  <div className="filters report-export-bar">
                    <label>
                      {t.reportSlotLabel}
                      <input
                        value={reportSlot}
                        onChange={event => {
                          setReportDir(null);
                          setReportSlot(event.target.value);
                        }}
                      />
                    </label>
                    <label>
                      {t.reportStemLabel}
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
                        setReportNotice(t.reportPickedDirNotice(dir.dir_name));
                      })}
                    >
                      {t.reportPickDirBtn}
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
                      {t.reportIncludeRawLabel}
                    </label>
                    {includeRaw ? (
                      <label>
                        <input
                          type="checkbox"
                          checked={confirmSensitive}
                          onChange={event => setConfirmSensitive(event.target.checked)}
                        />
                        {t.reportConfirmSensitiveLabel}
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
                        setReportNotice(t.reportExportedNotice(res.dir_label, res.file_stem, res.masking_applied));
                        await loadReportCenter(reportCenter.detail!.run_id);
                      })}
                    >
                      {t.reportExportBtn}
                    </button>
                    {reportCenter.trial && !reportCenter.detail.has_missing_artifacts ? (
                      <button
                        disabled={busy}
                        onClick={() => run(async () => {
                          await dispatch("simulate_missing_artifact", {
                            run_id: reportCenter.detail!.run_id,
                            target: "diffs",
                          });
                          setReportNotice(t.reportSimMissingNotice);
                          await loadReportCenter(reportCenter.detail!.run_id);
                        })}
                      >
                        {t.reportSimMissingBtn}
                      </button>
                    ) : null}
                  </div>
                </>
              ) : null}
              {reportCenter.exported_reports.length ? (
                <ul className="exported-reports" aria-label={t.reportExportedListAria}>
                  {reportCenter.exported_reports.map(item => (
                    <li key={item.report_id}>
                      <span>
                        {t.reportExportedItem(item.dir_label, item.file_stem, item.masking_applied, item.has_html, item.has_json)}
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
                        {t.reportOpenSummaryBtn}
                      </button>
                    </li>
                  ))}
                </ul>
              ) : null}
              {localSummary ? (
                <div className="local-report-summary">
                  <p>
                    {t.reportLocalSummaryLine(
                      localSummary.dir_label,
                      localSummary.file_stem,
                      localSummary.run_id,
                      localSummary.masking_applied,
                      localSummary.html_readable,
                    )}
                  </p>
                  <p>{t.reportLocalSummaryDigest(localSummary.total_diff_items, localSummary.json_digest)}</p>
                </div>
              ) : null}
              {reportNotice ? <p role="note">{translateBackendText(locale, reportNotice)}</p> : null}
            </section>
          ) : null}

          {sanitizeOpen && sanitizeCenter ? (
            <section id="panel-sanitize" className="panel sanitize-center" aria-label={t.sanitizeAria}>
              <div className="panel-head">
                <div className="panel-title">
                  <IconShield size={17} />
                  <h2>{t.sanitizeTitle}</h2>
                </div>
                <span className="panel-hint">{t.sanitizeHint}</span>
              </div>
              <p className="sanitize-disclaimer">
                {locale === "zh-CN"
                  ? (sanitizeCenter.preview?.anonymization_disclaimer ?? t.sanitizeDefaultDisclaimer)
                  : t.sanitizeDefaultDisclaimer}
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
                        setSanitizeNotice(enabled ? t.sanitizeEnabledNotice : t.sanitizeDisabledNotice);
                      });
                    }}
                  />
                  {t.sanitizeToggleLabel}
                </label>
              </div>
              {!sanitizeCenter.ready ? (
                <p role="note">{sanitizeCenter.reason ? translateBackendText(locale, sanitizeCenter.reason) : t.sanitizeNotReadyFallback}</p>
              ) : sanitizeCenter.preview ? (
                <>
                  <p>
                    {t.sanitizeTargetRun} <code className="sku-token">{sanitizeCenter.run_id}</code> · {t.sanitizeSampleLabel} <code className="sku-token">{sanitizeCenter.sample_file_name}</code> · {t.sanitizeSummaryLine(
                      sanitizeCenter.preview.policy.replaceable_columns.length,
                      sanitizeCenter.preview.policy.protected_columns.length,
                      sanitizeCenter.preview.policy.unknown_columns.length,
                    )}
                  </p>
                  <ul className="sanitize-columns" aria-label={t.sanitizeColumnsAria}>
                    {sanitizeCenter.preview.policy.columns.map(col => {
                      const checked = sanitizeSelected.includes(col.input_column);
                      const clsLabel = col.classification === "replaceable"
                        ? t.sanitizeClsReplaceable
                        : col.classification === "protected"
                          ? t.sanitizeClsProtected
                          : t.sanitizeClsUnknown;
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
                            {locale === "zh-CN"
                              ? `${col.input_column}（${clsLabel}）— ${col.impact_explanation}`
                              : `${col.input_column} (${clsLabel}) — ${translateBackendText(locale, col.impact_explanation)}`}
                          </label>
                        </li>
                      );
                    })}
                  </ul>
                  <div className="filters">
                    <label>
                      {t.sanitizeSlotLabel}
                      <input value={sanitizeSlot} onChange={e => setSanitizeSlot(e.target.value)} />
                    </label>
                    <label>
                      {t.sanitizeStemLabel}
                      <input value={sanitizeStem} onChange={e => setSanitizeStem(e.target.value)} />
                    </label>
                    <label>
                      <input
                        type="checkbox"
                        checked={sanitizeIncludeSample}
                        disabled={busy || !sanitizeCenter.extension_enabled}
                        onChange={e => setSanitizeIncludeSample(e.target.checked)}
                      />
                      {t.sanitizeIncludeSampleLabel}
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
                        setSanitizeNotice(t.sanitizePreviewNotice(sanitizeSelected.join(", ")));
                      })}
                    >
                      {t.sanitizePreviewBtn}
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
                        setSanitizeNotice(t.sanitizeExportNotice(
                          translateBackendText(locale, res.export.copy_usability_label),
                          translateBackendText(locale, res.export.attachment_scope),
                        ));
                      })}
                    >
                      {t.sanitizeExportBtn}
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
                      {t.sanitizeCancelBtn}
                    </button>
                  </div>
                  {sanitizePreview ? (
                    <div className="sanitize-remaining" aria-label={t.sanitizeRemainingAria}>
                      <p>{locale === "zh-CN" ? sanitizePreview.anonymization_disclaimer : t.sanitizeDefaultDisclaimer}</p>
                      <ul>
                        {sanitizePreview.remaining_columns.map(item => (
                          <li key={item.input_column}>
                            {t.sanitizeRemainingItem(
                              item.input_column,
                              translateBackendText(locale, item.category_label),
                              translateBackendText(locale, item.reason),
                            )}
                          </li>
                        ))}
                      </ul>
                    </div>
                  ) : null}
                </>
              ) : null}
              {sanitizeCenter.exports.length ? (
                <ul className="sanitize-exports" aria-label={t.sanitizeExportsAria}>
                  {sanitizeCenter.exports.map(item => (
                    <li key={item.export_id}>
                      {t.sanitizeExportItem(
                        item.export_id,
                        translateBackendText(locale, item.copy_usability_label),
                        translateBackendText(locale, item.attachment_scope),
                        item.exported_files.map(f => f.file_name).join(", "),
                      )}
                    </li>
                  ))}
                </ul>
              ) : null}
              {sanitizeNotice ? <p role="note">{translateBackendText(locale, sanitizeNotice)}</p> : null}
            </section>
          ) : null}
        </div>
      </div>
      {settingsModal}
    </main>
  );
}
