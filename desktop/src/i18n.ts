export type Locale = "zh-CN" | "en-US";
export type LocalePreference = "system" | Locale;
export type StatusExtraKey =
  | ""
  | "trial"
  | "run_trial"
  | "diff_trial"
  | "case_trial"
  | "snapshot_diff_trial"
  | "ambiguous_diff_trial";

export const LOCALE_STORAGE_KEY = "datarepro.locale_preference";

export function detectSystemLocaleTag(): string {
  try {
    if (typeof navigator !== "undefined") {
      if (Array.isArray(navigator.languages) && navigator.languages.length > 0) {
        const first = navigator.languages.find(item => typeof item === "string" && item.trim().length > 0);
        if (first) return first;
      }
      if (typeof navigator.language === "string" && navigator.language.trim().length > 0) {
        return navigator.language;
      }
    }
    if (typeof Intl !== "undefined" && typeof Intl.DateTimeFormat === "function") {
      const resolved = Intl.DateTimeFormat().resolvedOptions().locale;
      if (resolved) return resolved;
    }
  } catch {
    /* Fall back cleanly if navigator/Intl is restricted */
  }
  return "en-US";
}

export function detectSystemLocale(): Locale {
  const tag = detectSystemLocaleTag().toLowerCase();
  return tag.startsWith("zh") ? "zh-CN" : "en-US";
}

export function loadLocalePreference(): LocalePreference {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      const saved = window.localStorage.getItem(LOCALE_STORAGE_KEY);
      if (saved === "system" || saved === "zh-CN" || saved === "en-US") {
        return saved;
      }
    }
  } catch {
    /* Ignore storage access failures */
  }
  return "system";
}

export function saveLocalePreference(pref: LocalePreference): void {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(LOCALE_STORAGE_KEY, pref);
    }
  } catch {
    /* Ignore storage access failures */
  }
}

export function resolveLocale(pref: LocalePreference): Locale {
  return pref === "system" ? detectSystemLocale() : pref;
}

export interface Messages {
  docTitle: string;
  htmlLang: string;
  statusNotOpened: string;
  statusOpenedPrefix: string;
  unnamedProject: string;
  modeDualImport: string;
  modeSnapshotOnly: string;
  flagTrial: string;
  flagReadonly: string;
  extraLabels: Record<StatusExtraKey, string>;
  opFailed: string;

  // Settings modal
  settingsButton: string;
  settingsTitle: string;
  settingsClose: string;
  settingsLanguageTitle: string;
  settingsLanguageDesc: string;
  settingsSystemDetected: (localeName: string, rawTag: string) => string;
  settingsOptSystem: string;
  settingsOptSystemHint: (resolvedName: string) => string;
  settingsOptZh: string;
  settingsOptZhHint: string;
  settingsOptEn: string;
  settingsOptEnHint: string;
  settingsAboutTitle: string;
  settingsAboutValue: string;
  localeNameZh: string;
  localeNameEn: string;

  // Entry actions
  actionTrialSample: string;
  actionDualSnapshot: string;
  actionDualImport: string;
  actionOpenProject: string;
  actionOpenReadonly: string;
  actionTrialRun: string;
  actionTrialDiff: string;
  actionTrialCase: string;
  actionTrialSnapshotDiff: string;
  actionTrialAmbiguousDiff: string;

  // Welcome screen
  welcomeSubtitle: string;
  welcomeStage1: string;
  welcomeStage2: string;
  welcomeStage3: string;
  welcomeStage4: string;
  welcomeFootnote: string;
  welcomeHeading: string;
  welcomeDesc: string;

  // Sidebar & topbar
  navAria: string;
  sidebarWorkflowLabel: string;
  navHistory: string;
  navInspect: string;
  navRules: string;
  navRun: string;
  navDiff: string;
  navReduce: string;
  navCase: string;
  navReport: string;
  navSanitize: string;
  sidebarSwitcherLabel: string;
  topbarTrialBadge: string;
  topbarLocalBadge: string;
  topbarReadonlyBadge: string;
  topbarReduceHistory: string;
  topbarCaseLibrary: string;
  topbarReportCenter: string;
  topbarSanitizeCenter: string;
  topbarBackToReduce: string;

  // History panel
  historyTitle: string;
  historyHint: string;
  historyVersionLabel: string;
  historyIncludeArchived: string;
  historyFilterBtn: string;
  historyEmpty: string;
  historyArchivedTag: string;
  historyMissingInputs: (count: number) => string;
  historyCloneBtn: string;
  historyArchiveBtn: string;
  historyPreviewCleanupBtn: string;
  historyRebindBtn: string;
  historyClonedExpired: (id: string, count: number) => string;
  historyClonedClean: (id: string) => string;
  historyArchivedNotice: string;
  historyCleanupBlockedDefault: string;
  historyCleanupDeletes: (bytes: number) => string;
  historyCleanupSafe: string;
  historyReboundNotice: (fileName: string) => string;

  // Inspect panel
  inspectTitle: string;
  inspectHint: string;
  inspectPickBtn: string;
  inspectLeftSampleBtn: string;
  inspectRightSampleBtn: string;
  inspectDelimiterLabel: string;
  delimiterComma: string;
  delimiterSemicolon: string;
  delimiterTab: string;
  delimiterPipe: string;
  inspectCurrentInput: string;
  inspectNoInput: string;
  inspectSampleBtn: string;
  inspectFullScanBtn: string;
  inspectSelectInputFirst: string;
  inspectRunningFull: string;
  inspectRunningSample: string;
  inspectInterrupted: string;
  inspectTimedOut: string;
  inspectDone: string;
  inspectFailed: string;
  inspectSummaryLine: (sampled: boolean, rows: number, cols: number) => string;
  inspectMixedTypes: (row: number | null | undefined) => string;
  inspectLeadingZero: (row: number | null | undefined) => string;
  inspectAmbiguousDate: (row: number | null | undefined) => string;
  inspectPreviewRow: (logical: number, physical: number, kinds: string) => string;

  // Panel openers
  openRulesBtn: string;
  openRunCenterBtn: string;

  // Rules panel
  rulesTitle: string;
  rulesHintReviewing: (rev: number) => string;
  rulesHintDraft: string;
  rulesBannerReviewing: (rev: number, reason: string) => string;
  rulesBannerDraft: string;
  rulesLeftMap: string;
  rulesRightMap: string;
  rulesBusinessKeys: string;
  rulesScaleField: string;
  rulesScaleDecimals: string;
  rulesNullField: string;
  rulesNullMarkers: string;
  rulesIgnoreField: string;
  rulesIgnoreReason: string;
  rulesAllowField: string;
  rulesAllowReason: string;
  rulesNotLoaded: string;
  rulesNoReason: string;
  rulesDefaultDraftName: string;
  rulesSaveBeforeLeaveReason: string;
  rulesSaveDraftBtn: string;
  rulesSaveDraftManualReason: string;
  rulesSavedDraftNotice: string;
  rulesCheckConflictsBtn: string;
  rulesCanRunNotice: string;
  rulesConflictNotice: (code: string) => string;
  rulesPreviewImpactBtn: string;
  rulesImpactNotice: (groups: number | undefined, rows: number | undefined) => string;
  rulesSaveRevisionBtn: string;
  rulesSavedRevisionNotice: (rev: number) => string;
  rulesLeaveBtn: string;
  rulesConfirmLeave: string;
  rulesConfirmReview: string;
  rulesReviewRevBtn: (rev: number) => string;
  rulesReviewedRevNotice: (rev: number) => string;
  rulesBackToDraftBtn: string;
  rulesBackToDraftNotice: string;
  rulesImpactBanner: (groups: number | undefined, rows: number | undefined) => string;

  // Run center panel
  runTitle: string;
  runHint: string;
  sideLeft: string;
  sideRight: string;
  sideUnselected: (label: string) => string;
  sideBlocked: (label: string, alias: string, reason: string) => string;
  sideReady: (label: string, alias: string, rev: number, fp: string, resettable: boolean) => string;
  runSeed: (digest: string | null | undefined) => string;
  runStatusLine: (status: string, ms: number) => string;
  runNotStarted: string;
  runRecycleLine: (recycle: string, hideFake: boolean, showDiffs: boolean, total: number) => string;
  runNoActiveTask: string;
  runClosePrompt: string;
  runWaitBtn: string;
  runCancelTaskBtn: string;
  runCheckFpBtn: string;
  runFpReusableNotice: string;
  runSelfCheckLeftBtn: string;
  runSelfCheckRightBtn: string;
  runSelfCheckResult: (side: string, stable: boolean, resetDeclared: boolean) => string;
  runStartBtn: string;
  runInterruptedErr: string;
  runOneSideFailedNotice: string;
  runFinishedNotice: string;
  runCancelBtn: string;
  runSwitchOfflineBtn: string;
  runTryCloseBtn: string;
  runCanCloseFallback: string;
  runStillActiveFallback: string;
  runOpenDiffBtn: string;

  // Diff workbench panel
  diffTitle: string;
  diffHint: string;
  diffKindLabel: string;
  diffKindAll: string;
  diffKindMissing: string;
  diffKindAdded: string;
  diffKindModified: string;
  diffKindAmbiguous: string;
  diffKeyLabel: string;
  diffFieldLabel: string;
  diffFilterBtn: string;
  diffSummaryLine: (selected: number, hidden: number, matched: number) => string;
  diffLeftRight: (left: string, right: string) => string;
  diffCopySkuBtn: string;
  diffCopiedSkuNotice: (sku: string) => string;
  diffPrevPageBtn: string;
  diffNextPageBtn: string;
  diffPreviewTargetBtn: string;
  diffViewEvidenceBtn: string;
  diffNoDiffToInspect: string;
  diffEvidenceLine: (leftLabel: string, leftReason: string, rightLabel: string, rightReason: string) => string;
  diffStartReplayBtn: string;
  diffMaxCandidatesLabel: string;
  diffBudgetMsLabel: string;
  diffStartReduceBtn: string;
  reduceBadCandidateBudget: string;
  reduceBadTimeBudget: string;

  // Reduce history & progress panels
  reduceHistoryAria: string;
  reduceHistoryTitle: string;
  reduceHistoryHint: string;
  reduceHistoryItem: (runId: string, statusLabel: string, best: number, orig: number, judgments: number) => string;
  reduceReopenBtn: string;
  reduceHistoryEmpty: string;
  reduceAria: string;
  reduceTitle: string;
  reduceHint: string;
  reduceStatusLine: (
    statusLabel: string,
    verifiedLabel: string,
    canContinue: boolean,
    parentImmutable: boolean,
    recovered: boolean,
  ) => string;
  reduceUnverifiedAria: string;
  reduceUnverifiedPrefix: string;
  metricOriginalRows: string;
  metricBestRows: string;
  metricJudgments: string;
  metricUnknowns: string;
  reduceCountsLine: (orig: number, best: number, judgments: number, hits: number, misses: number, unknowns: number) => string;
  reduceBudgetLine: (
    used: number,
    max: number,
    remCand: number,
    elapsed: number,
    totalMs: number,
    remMs: number,
    cacheHits: number,
    launches: number,
  ) => string;
  reduceTimingsLine: (trial: number, cache: number, verify: number, cleanup: number) => string;
  reduceRecycleLine: (recycle: string) => string;
  reduceCurveTitle: string;
  reduceCurveEmpty: string;
  reduceCurveAria: string;
  reduceCurvePoint: (idx: number, best: number) => string;
  reduceFilterLabel: string;
  reduceFilterAll: string;
  reduceFilterHit: string;
  reduceFilterMiss: string;
  reduceFilterUnknown: string;
  reduceCancelBtn: string;
  reduceRefreshBtn: string;
  reduceLeaveBtn: string;
  reduceResumeBtn: string;
  reduceResumedNotice: (childId: string, best: number) => string;
  reduceOpenSampleBtn: string;
  reduceCandidateBtn: (idx: number, verdict: string, rows: number, best: number, fromCache: boolean, costMs: number) => string;
  reduceRemovedRanges: (ranges: string) => string;
  reduceJudgeReason: (reason: string) => string;
  reduceCostSource: (fromCache: boolean, costMs: number) => string;
  reduceSampleLine: (fileName: string, rows: number, digest: string) => string;

  // Case library panel
  caseTitle: string;
  caseHint: string;
  caseIdLabel: string;
  caseSaveBtn: string;
  caseSavedNotice: (caseId: string, positiveCount: number) => string;
  caseOriginalBound: string;
  caseSimulateMissingBtn: string;
  caseRepickOriginalBtn: string;
  caseReboundOriginalNotice: (name: string) => string;
  caseMissingDefaultHint: string;
  caseRebindOriginalBtn: string;
  casePickLocalOriginalBtn: string;
  casePublishedLabel: string;
  caseOptionValid: (id: string, pos: number | undefined, forb: number | undefined) => string;
  caseOptionInvalid: (id: string) => string;
  caseCandidateLabel: string;
  caseQuickVerifyBtn: string;
  caseQuickVerifyNotice: (label: string) => string;
  caseFullVerifyBtn: string;
  caseFullVerifyNotice: (label: string) => string;
  caseEmpty: string;
  caseVerifyCombined: (combined: string, candidate: string) => string;
  caseVerifyQuick: (label: string, passed: boolean, extra: number, ruleFails: number) => string;
  caseVerifyFull: (label: string, executed: boolean, extra: number, ruleFails: number) => string;
  caseVerifyOtherDiffs: (count: number) => string;

  // Report center panel
  reportTitle: string;
  reportHint: string;
  reportRunLabel: string;
  reportNoRuns: string;
  reportScopeLine: (mode: string, status: string, outcome: string, total: number, shown: number) => string;
  reportReplayLine: (label: string) => string;
  reportMaskedAria: string;
  reportMaskedPrefix: string;
  reportMissingAria: string;
  reportSlotLabel: string;
  reportStemLabel: string;
  reportPickDirBtn: string;
  reportPickedDirNotice: (dirName: string) => string;
  reportIncludeRawLabel: string;
  reportConfirmSensitiveLabel: string;
  reportExportBtn: string;
  reportExportedNotice: (dirLabel: string, stem: string, masked: boolean) => string;
  reportSimMissingBtn: string;
  reportSimMissingNotice: string;
  reportExportedListAria: string;
  reportExportedItem: (dirLabel: string, stem: string, masked: boolean, hasHtml: boolean, hasJson: boolean) => string;
  reportOpenSummaryBtn: string;
  reportLocalSummaryLine: (dirLabel: string, stem: string, runId: string, masked: boolean, htmlReadable: boolean) => string;
  reportLocalSummaryDigest: (total: number, digest: string) => string;

  // Sanitize center panel
  sanitizeAria: string;
  sanitizeTitle: string;
  sanitizeHint: string;
  sanitizeDefaultDisclaimer: string;
  sanitizeToggleLabel: string;
  sanitizeEnabledNotice: string;
  sanitizeDisabledNotice: string;
  sanitizeNotReadyFallback: string;
  sanitizeSummaryLine: (replaceable: number, protectedCount: number, unknownCount: number) => string;
  sanitizeTargetRun: string;
  sanitizeSampleLabel: string;
  sanitizeColumnsAria: string;
  sanitizeClsReplaceable: string;
  sanitizeClsProtected: string;
  sanitizeClsUnknown: string;
  sanitizeSlotLabel: string;
  sanitizeStemLabel: string;
  sanitizeIncludeSampleLabel: string;
  sanitizePreviewBtn: string;
  sanitizePreviewNotice: (cols: string) => string;
  sanitizeExportBtn: string;
  sanitizeExportNotice: (label: string, scope: string) => string;
  sanitizeCancelBtn: string;
  sanitizeRemainingAria: string;
  sanitizeRemainingItem: (col: string, category: string, reason: string) => string;
  sanitizeExportsAria: string;
  sanitizeExportItem: (id: string, label: string, scope: string, files: string) => string;
}

export const MESSAGES: Record<Locale, Messages> = {
  "zh-CN": {
    docTitle: "DataRepro · 跨版本数据比对与约简工作台",
    htmlLang: "zh-CN",
    statusNotOpened: "尚未打开项目",
    statusOpenedPrefix: "已打开",
    unnamedProject: "未命名项目",
    modeDualImport: "双导入",
    modeSnapshotOnly: "双快照",
    flagTrial: "试用",
    flagReadonly: "只读",
    extraLabels: {
      "": "",
      trial: "试用",
      run_trial: "运行试用",
      diff_trial: "差异试用",
      case_trial: "案例试用",
      snapshot_diff_trial: "快照差异试用",
      ambiguous_diff_trial: "歧义差异试用",
    },
    opFailed: "操作失败",

    settingsButton: "设置",
    settingsTitle: "应用设置",
    settingsClose: "关闭",
    settingsLanguageTitle: "界面语言",
    settingsLanguageDesc: "默认自动根据操作系统语言选择中文或英文，也可在此随时手动切换并持久化保存。",
    settingsSystemDetected: (localeName, rawTag) => `当前检测到的系统语言：${localeName}（${rawTag}）`,
    settingsOptSystem: "跟随系统（默认）",
    settingsOptSystemHint: resolvedName => `当前自动使用：${resolvedName}`,
    settingsOptZh: "简体中文",
    settingsOptZhHint: "始终显示中文界面",
    settingsOptEn: "English",
    settingsOptEnHint: "Always display the interface in English",
    settingsAboutTitle: "关于 DataRepro",
    settingsAboutValue: "v0.1.1 · 离线本地工作台 · MITNC-1.0",
    localeNameZh: "简体中文",
    localeNameEn: "English",

    actionTrialSample: "试用示例",
    actionDualSnapshot: "双快照",
    actionDualImport: "双导入",
    actionOpenProject: "打开项目",
    actionOpenReadonly: "只读打开",
    actionTrialRun: "试用运行",
    actionTrialDiff: "试用差异",
    actionTrialCase: "试用案例与修复",
    actionTrialSnapshotDiff: "试用快照差异",
    actionTrialAmbiguousDiff: "试用歧义差异",

    welcomeSubtitle:
      "面向结构化表格导入的跨版本结果比对、最小故障样本自动约简、回归修复对照与本地脱敏分享工作台。",
    welcomeStage1: "CSV / 纯值 XLSX 全量风险预检与声明式规则",
    welcomeStage2: "键序归并、歧义隔离与跨页组合差异定位",
    welcomeStage3: "预算可控分块约简、逐行复检与双轮独立重放",
    welcomeStage4: "默认遮盖脱敏报告与受保护字段替换复验",
    welcomeFootnote: "离线本机运行 · 无自动外发 · 原样本只读保护",
    welcomeHeading: "开始新的比对与回归任务",
    welcomeDesc: "选择新建或打开本地项目目录，或一键进入内置合成样例体验完整分析链路。",

    navAria: "工作台导航",
    sidebarWorkflowLabel: "工作流面板",
    navHistory: "运行历史",
    navInspect: "输入预检",
    navRules: "规则编辑",
    navRun: "运行中心",
    navDiff: "差异工作台",
    navReduce: "约简与恢复",
    navCase: "案例与修复",
    navReport: "历史报告",
    navSanitize: "脱敏与分享",
    sidebarSwitcherLabel: "切换项目或试验场景",
    topbarTrialBadge: "内置试验环境",
    topbarLocalBadge: "本地工作区",
    topbarReadonlyBadge: "只读模式",
    topbarReduceHistory: "约简历史与恢复",
    topbarCaseLibrary: "打开案例库",
    topbarReportCenter: "历史报告与导出",
    topbarSanitizeCenter: "脱敏副本与分享",
    topbarBackToReduce: "回到约简任务",

    historyTitle: "运行历史",
    historyHint: "按版本筛选、只读复制或预览清理范围",
    historyVersionLabel: "版本",
    historyIncludeArchived: "包含已归档",
    historyFilterBtn: "筛选历史",
    historyEmpty: "没有匹配的运行",
    historyArchivedTag: " · 已归档",
    historyMissingInputs: count => ` · 缺失附件 ${count}`,
    historyCloneBtn: "复制运行",
    historyArchiveBtn: "归档运行",
    historyPreviewCleanupBtn: "预览清理",
    historyRebindBtn: "重新选择附件",
    historyClonedExpired: (id, count) => `已复制 ${id}，需重选 ${count} 个附件`,
    historyClonedClean: id => `已复制 ${id}，历史未改`,
    historyArchivedNotice: "已归档所选运行",
    historyCleanupBlockedDefault: "清理被阻止",
    historyCleanupDeletes: bytes => `清理将删除文件，可回收 ${bytes} 字节`,
    historyCleanupSafe: "归档预览不删除文件",
    historyReboundNotice: fileName => `已重新绑定 ${fileName}`,

    inspectTitle: "输入预检",
    inspectHint: "采样与全量类型剖析，阻断公式、宏与前导零风险",
    inspectPickBtn: "选择输入",
    inspectLeftSampleBtn: "检查左侧样本",
    inspectRightSampleBtn: "检查右侧样本",
    inspectDelimiterLabel: "分隔符",
    delimiterComma: "逗号",
    delimiterSemicolon: "分号",
    delimiterTab: "制表符",
    delimiterPipe: "竖线",
    inspectCurrentInput: "当前输入",
    inspectNoInput: "尚未选择输入",
    inspectSampleBtn: "采样预览",
    inspectFullScanBtn: "全量扫描",
    inspectSelectInputFirst: "请先选择输入",
    inspectRunningFull: "正在全量扫描",
    inspectRunningSample: "正在采样预览",
    inspectInterrupted: "检查进度中断",
    inspectTimedOut: "检查未在时限内结束",
    inspectDone: "检查完成",
    inspectFailed: "检查未通过",
    inspectSummaryLine: (sampled, rows, cols) => `${sampled ? "采样预览" : "全量扫描"} · ${rows} 行 · ${cols} 列`,
    inspectMixedTypes: row => ` · 混合类型，首行 ${row}`,
    inspectLeadingZero: row => ` · 前导零，首行 ${row}`,
    inspectAmbiguousDate: row => ` · 歧义日期，首行 ${row}`,
    inspectPreviewRow: (logical, physical, kinds) => `逻辑行 ${logical} · 物理行 ${physical} · ${kinds}`,

    openRulesBtn: "打开规则",
    openRunCenterBtn: "打开运行中心",

    rulesTitle: "规则编辑",
    rulesHintReviewing: rev => `只读回看修订 ${rev}`,
    rulesHintDraft: "声明式比较契约与不可变修订管理",
    rulesBannerReviewing: (rev, reason) => `正在回看修订 ${rev} · ${reason}`,
    rulesBannerDraft: "当前草稿可编辑，历史修订只能新建",
    rulesLeftMap: "左侧映射",
    rulesRightMap: "右侧映射",
    rulesBusinessKeys: "业务键",
    rulesScaleField: "精度字段",
    rulesScaleDecimals: "小数位",
    rulesNullField: "空值字段",
    rulesNullMarkers: "空值标记",
    rulesIgnoreField: "忽略字段",
    rulesIgnoreReason: "忽略理由",
    rulesAllowField: "允许字段",
    rulesAllowReason: "允许理由",
    rulesNotLoaded: "尚未加载规则",
    rulesNoReason: "未填写理由",
    rulesDefaultDraftName: "规则草稿",
    rulesSaveBeforeLeaveReason: "离开前保留草稿",
    rulesSaveDraftBtn: "保存草稿",
    rulesSaveDraftManualReason: "手动保存草稿",
    rulesSavedDraftNotice: "已保留规则草稿",
    rulesCheckConflictsBtn: "检查冲突",
    rulesCanRunNotice: "规则可以运行",
    rulesConflictNotice: code => `冲突规则不能运行：${code}`,
    rulesPreviewImpactBtn: "预演影响",
    rulesImpactNotice: (groups, rows) => `键合并 ${groups} 组 ${rows} 行`,
    rulesSaveRevisionBtn: "保存新修订",
    rulesSavedRevisionNotice: rev => `已保存修订 ${rev}`,
    rulesLeaveBtn: "离开规则",
    rulesConfirmLeave: "规则尚未保存为修订。是否保留草稿并离开？",
    rulesConfirmReview: "规则尚未保存为修订。是否保留草稿并回看旧版？",
    rulesReviewRevBtn: rev => `回看修订 ${rev}`,
    rulesReviewedRevNotice: rev => `已回看修订 ${rev}`,
    rulesBackToDraftBtn: "回到草稿",
    rulesBackToDraftNotice: "已回到草稿，保存将新建修订",
    rulesImpactBanner: (groups, rows) => `影响预览 · 键合并 ${groups} 组 · ${rows} 行`,

    runTitle: "运行中心",
    runHint: "受信适配器指纹核对、隔离执行与进程树回收",
    sideLeft: "左侧",
    sideRight: "右侧",
    sideUnselected: label => `${label} 未选择`,
    sideBlocked: (label, alias, reason) => `${label} ${alias} · ${reason}`,
    sideReady: (label, alias, rev, fp, resettable) =>
      `${label} ${alias} 修订 ${rev} · 指纹 ${fp} · 重置 ${resettable ? "可重置" : "不可重置"}`,
    runSeed: digest => `种子 ${digest ?? "未选择"}`,
    runStatusLine: (status, ms) => `状态 ${status} · 耗时 ${ms} ms`,
    runNotStarted: "尚未运行",
    runRecycleLine: (recycle, hideFake, showDiffs, total) =>
      `回收 ${recycle}${hideFake ? " · 单侧失败，未展示假差异" : ""}${showDiffs ? ` · 差异 ${total} 项` : ""}`,
    runNoActiveTask: "没有活动任务",
    runClosePrompt: "活动任务尚未结束，可等待完成或取消",
    runWaitBtn: "等待完成",
    runCancelTaskBtn: "取消任务",
    runCheckFpBtn: "核对指纹",
    runFpReusableNotice: "两侧指纹可复用",
    runSelfCheckLeftBtn: "自检左侧",
    runSelfCheckRightBtn: "自检右侧",
    runSelfCheckResult: (side, stable, resetDeclared) =>
      `${side}自检 ${stable ? "稳定" : "不稳定"} · ${resetDeclared ? "已声明重置" : "未声明重置"}`,
    runStartBtn: "开始运行",
    runInterruptedErr: "运行进度中断",
    runOneSideFailedNotice: "单侧失败，未展示假差异",
    runFinishedNotice: "运行结束",
    runCancelBtn: "取消运行",
    runSwitchOfflineBtn: "改走离线",
    runTryCloseBtn: "尝试关闭",
    runCanCloseFallback: "可以关闭窗口",
    runStillActiveFallback: "活动任务尚未结束",
    runOpenDiffBtn: "打开差异工作台",

    diffTitle: "差异工作台",
    diffHint: "跨页组合目标选择、来源证据与等宽货号复制",
    diffKindLabel: "类别",
    diffKindAll: "全部",
    diffKindMissing: "缺失",
    diffKindAdded: "新增",
    diffKindModified: "修改",
    diffKindAmbiguous: "歧义组",
    diffKeyLabel: "键",
    diffFieldLabel: "字段",
    diffFilterBtn: "筛选差异",
    diffSummaryLine: (selected, hidden, matched) => `已选 ${selected} 项 · 隐藏 ${hidden} 项 · 匹配 ${matched} 项`,
    diffLeftRight: (left, right) => `· 左 ${left} · 右 ${right}`,
    diffCopySkuBtn: "复制货号",
    diffCopiedSkuNotice: sku => `已复制货号 ${sku}`,
    diffPrevPageBtn: "上一页",
    diffNextPageBtn: "下一页",
    diffPreviewTargetBtn: "预览目标",
    diffViewEvidenceBtn: "查看证据",
    diffNoDiffToInspect: "没有可查看的差异",
    diffEvidenceLine: (ll, lr, rl, rr) => `左 ${ll} · ${lr}；右 ${rl} · ${rr}`,
    diffStartReplayBtn: "启动重放",
    diffMaxCandidatesLabel: "候选预算",
    diffBudgetMsLabel: "时间预算(ms)",
    diffStartReduceBtn: "开始约简",
    reduceBadCandidateBudget: "候选预算必须为正整数",
    reduceBadTimeBudget: "时间预算必须为正整数毫秒",

    reduceHistoryAria: "约简历史",
    reduceHistoryTitle: "约简历史与中断恢复",
    reduceHistoryHint: "只读回看持久检查点与未确认项",
    reduceHistoryItem: (runId, statusLabel, best, orig, judgments) =>
      `${runId} · ${statusLabel} · 最佳 ${best}/${orig} 行 · 判定 ${judgments} 次`,
    reduceReopenBtn: "重开回看",
    reduceHistoryEmpty: "尚无历史约简记录",
    reduceAria: "约简进度",
    reduceTitle: "约简进度与候选明细",
    reduceHint: "按判定序号追踪最佳行数，不虚构完成比例",
    reduceStatusLine: (statusLabel, verifiedLabel, canContinue, parentImmutable, recovered) =>
      `状态 ${statusLabel} · ${verifiedLabel} · ${canContinue ? "可继续" : "不可继续"}${parentImmutable ? " · 父运行只读保护" : ""}${recovered ? " · 已从持久记录恢复" : ""}`,
    reduceUnverifiedAria: "未确认项",
    reduceUnverifiedPrefix: "未确认项：",
    metricOriginalRows: "原始行数",
    metricBestRows: "当前最佳保留",
    metricJudgments: "已判定候选",
    metricUnknowns: "未知次数",
    reduceCountsLine: (orig, best, judgments, hits, misses, unknowns) =>
      `原始 ${orig} 行 · 最佳 ${best} 行 · 判定 ${judgments} 次 · 命中 ${hits} · 未命中 ${misses} · 未知 ${unknowns}`,
    reduceBudgetLine: (used, max, remCand, elapsed, totalMs, remMs, cacheHits, launches) =>
      `已用预算 候选 ${used} / ${max}（剩余 ${remCand}） · 时间 ${elapsed} / ${totalMs} ms（剩余 ${remMs} ms） · 缓存命中 ${cacheHits} · 进程启动 ${launches}`,
    reduceTimingsLine: (trial, cache, verify, cleanup) =>
      `耗时来源 · 试验 ${trial} ms · 缓存 ${cache} ms · 复验 ${verify} ms · 清理 ${cleanup} ms`,
    reduceRecycleLine: recycle => `回收 ${recycle}`,
    reduceCurveTitle: "最佳行数变化曲线（横轴：判定序号 · 纵轴：最佳保留行数）",
    reduceCurveEmpty: "尚无候选判定点",
    reduceCurveAria: "最佳行数曲线",
    reduceCurvePoint: (idx, best) => `#${idx}:${best}行`,
    reduceFilterLabel: "候选筛选",
    reduceFilterAll: "全部",
    reduceFilterHit: "命中",
    reduceFilterMiss: "未命中",
    reduceFilterUnknown: "未知",
    reduceCancelBtn: "取消约简",
    reduceRefreshBtn: "刷新约简进度",
    reduceLeaveBtn: "离开约简视图",
    reduceResumeBtn: "从检查点恢复子任务",
    reduceResumedNotice: (childId, best) => `已建立恢复子任务 ${childId}（保留 ${best} 行 · 父运行未改）`,
    reduceOpenSampleBtn: "查看已登记样本",
    reduceCandidateBtn: (idx, verdict, rows, best, fromCache, costMs) =>
      `判定 #${idx} · ${verdict} · 保留 ${rows} 行 · 最佳 ${best} 行 · ${fromCache ? "缓存" : "试验"} ${costMs} ms`,
    reduceRemovedRanges: ranges => `删去区间：${ranges}`,
    reduceJudgeReason: reason => `判定依据：${reason}`,
    reduceCostSource: (fromCache, costMs) => `成本来源：${fromCache ? "缓存复用" : "双版本试验"} · ${costMs} ms`,
    reduceSampleLine: (fileName, rows, digest) => `样本 ${fileName} · 数据 ${rows} 行 · 摘要 ${digest}`,

    caseTitle: "案例库与修复对照",
    caseHint: "区分精简快速验证与全量原表回归，绝不混淆结论",
    caseIdLabel: "案例标识",
    caseSaveBtn: "保存已复验案例",
    caseSavedNotice: (caseId, pos) => `已保存已复验案例 ${caseId}（正向预期 ${pos} 项，缺陷版反证通过）`,
    caseOriginalBound: "原件已绑定：",
    caseSimulateMissingBtn: "模拟原件缺失",
    caseRepickOriginalBtn: "重选原件",
    caseReboundOriginalNotice: name => `已重新绑定原件 ${name}`,
    caseMissingDefaultHint: "原件缺失，请重新绑定原件；当前仍可执行快速验证",
    caseRebindOriginalBtn: "重新绑定原件",
    casePickLocalOriginalBtn: "选择本地原件",
    casePublishedLabel: "已发布案例",
    caseOptionValid: (id, pos, forb) => `${id}（正向 ${pos} · 禁复发 ${forb}）`,
    caseOptionInvalid: id => `${id}（校验失败）`,
    caseCandidateLabel: "候选版本 C",
    caseQuickVerifyBtn: "精简快速验证",
    caseQuickVerifyNotice: label => `精简验证完成：${label}`,
    caseFullVerifyBtn: "完整修复验证",
    caseFullVerifyNotice: label => `修复对照完成：${label}`,
    caseEmpty: "尚无已保存的正式案例，请先点击“保存已复验案例”",
    caseVerifyCombined: (combined, candidate) => `综合结论：${combined} · 候选 ${candidate}`,
    caseVerifyQuick: (label, passed, extra, ruleFails) =>
      `精简样本：${label} · 正向预期 ${passed ? "通过" : "失败"} · 额外变化 ${extra} · 规则失败 ${ruleFails}`,
    caseVerifyFull: (label, executed, extra, ruleFails) =>
      `全量原表：${label} · 全量已执行 ${executed ? "是" : "否"} · 额外变化 ${extra} · 规则失败 ${ruleFails}`,
    caseVerifyOtherDiffs: count => `其他差异：${count ? `${count} 项` : "无其他差异"}`,

    reportTitle: "历史报告与导出确认",
    reportHint: "默认遮盖敏感业务键与原值，离线 HTML / JSON 防覆盖导出",
    reportRunLabel: "历史运行",
    reportNoRuns: "尚无已完成的可导出运行",
    reportScopeLine: (mode, status, outcome, total, shown) =>
      `报告范围：${mode} · 状态 ${status} · 结论 ${outcome} · 差异 ${total} 项（预览 ${shown} 项）`,
    reportReplayLine: label => `复跑状态：${label}`,
    reportMaskedAria: "默认遮盖项",
    reportMaskedPrefix: "默认遮盖：",
    reportMissingAria: "缺失制品定位",
    reportSlotLabel: "导出目录槽位",
    reportStemLabel: "文件名",
    reportPickDirBtn: "选择导出目录",
    reportPickedDirNotice: dirName => `已选择外部导出目录 ${dirName}`,
    reportIncludeRawLabel: "包含字段原值（默认关闭）",
    reportConfirmSensitiveLabel: "已确认敏感数据风险",
    reportExportBtn: "导出离线报告",
    reportExportedNotice: (dirLabel, stem, masked) =>
      `已导出离线报告 ${dirLabel}/${stem}（${masked ? "默认遮盖，不含原附件与原值" : "含显式确认原值"}）`,
    reportSimMissingBtn: "模拟差异制品缺失",
    reportSimMissingNotice: "已模拟差异制品缺失",
    reportExportedListAria: "已导出报告",
    reportExportedItem: (dirLabel, stem, masked, hasHtml, hasJson) =>
      `${dirLabel}/${stem} · ${masked ? "默认脱敏" : "含原值"} · HTML ${hasHtml ? "就绪" : "缺失"} · JSON ${hasJson ? "就绪" : "缺失"}`,
    reportOpenSummaryBtn: "打开本地摘要",
    reportLocalSummaryLine: (dirLabel, stem, runId, masked, htmlReadable) =>
      `本地摘要：${dirLabel}/${stem} · 运行 ${runId} · ${masked ? "已默认遮盖" : "含原值"} · HTML ${htmlReadable ? "可读" : "不可读"}`,
    reportLocalSummaryDigest: (total, digest) => `差异总数 ${total} 项 · JSON 摘要 ${digest}`,

    sanitizeAria: "脱敏副本与分享增强",
    sanitizeTitle: "脱敏副本预览与独立导出（M4 可选扩展）",
    sanitizeHint: "禁止自动外发 · 不宣称完全匿名 · 两轮全新工作区独立复验",
    sanitizeDefaultDisclaimer: "本工具默认不开启任何网络传输，禁止自动外发，且替换非关键列不能宣称已完全匿名。",
    sanitizeToggleLabel: "启用分享增强扩展（关闭后退化为 V1 普通无样本摘要）",
    sanitizeEnabledNotice: "已启用 M4 样本脱敏替换扩展",
    sanitizeDisabledNotice: "已禁用分享增强扩展：将退化为不含样本的 V1 默认脱敏摘要",
    sanitizeNotReadyFallback: "请先冻结目标后再执行脱敏副本预览",
    sanitizeSummaryLine: (rep, prot, unk) => `可替换 ${rep} 列 · 受保护 ${prot} 列 · 未知 ${unk} 列`,
    sanitizeTargetRun: "目标运行",
    sanitizeSampleLabel: "样本",
    sanitizeColumnsAria: "字段依赖保护清单",
    sanitizeClsReplaceable: "可替换",
    sanitizeClsProtected: "受保护",
    sanitizeClsUnknown: "未知列",
    sanitizeSlotLabel: "导出槽位",
    sanitizeStemLabel: "文件前缀",
    sanitizeIncludeSampleLabel: "附件范围：附带两轮复验通过的纯数据脱敏副本（默认仅摘要）",
    sanitizePreviewBtn: "预演剩余敏感类别",
    sanitizePreviewNotice: cols => `已预演替换 ${cols}，请复核剩余敏感类别`,
    sanitizeExportBtn: "复验并独立导出",
    sanitizeExportNotice: (label, scope) => `${label}（附件范围：${scope}）`,
    sanitizeCancelBtn: "取消导出",
    sanitizeRemainingAria: "剩余敏感类别预演",
    sanitizeRemainingItem: (col, category, reason) => `未替换列 ${col} · ${category} · ${reason}`,
    sanitizeExportsAria: "脱敏导出记录",
    sanitizeExportItem: (id, label, scope, files) => `${id} · ${label} · 范围 ${scope} · 文件 ${files}`,
  },

  "en-US": {
    docTitle: "DataRepro · Cross-Version Data Diff & Reduction Workbench",
    htmlLang: "en",
    statusNotOpened: "No project opened",
    statusOpenedPrefix: "Opened",
    unnamedProject: "Untitled Project",
    modeDualImport: "Dual Import",
    modeSnapshotOnly: "Dual Snapshot",
    flagTrial: "Trial",
    flagReadonly: "Read-only",
    extraLabels: {
      "": "",
      trial: "Trial",
      run_trial: "Run Trial",
      diff_trial: "Diff Trial",
      case_trial: "Case Trial",
      snapshot_diff_trial: "Snapshot Diff Trial",
      ambiguous_diff_trial: "Ambiguity Diff Trial",
    },
    opFailed: "Operation failed",

    settingsButton: "Settings",
    settingsTitle: "Settings",
    settingsClose: "Close",
    settingsLanguageTitle: "Interface Language",
    settingsLanguageDesc:
      "Automatically follows your OS display language by default, or switch freely between English and Simplified Chinese at any time.",
    settingsSystemDetected: (localeName, rawTag) => `Detected system language: ${localeName} (${rawTag})`,
    settingsOptSystem: "Follow System (Default)",
    settingsOptSystemHint: resolvedName => `Currently resolves to: ${resolvedName}`,
    settingsOptZh: "简体中文",
    settingsOptZhHint: "Always display the interface in Simplified Chinese",
    settingsOptEn: "English",
    settingsOptEnHint: "Always display the interface in English",
    settingsAboutTitle: "About DataRepro",
    settingsAboutValue: "v0.1.1 · Offline Local Workbench · MITNC-1.0",
    localeNameZh: "Simplified Chinese",
    localeNameEn: "English",

    actionTrialSample: "Trial Sample",
    actionDualSnapshot: "Dual Snapshot",
    actionDualImport: "Dual Import",
    actionOpenProject: "Open Project",
    actionOpenReadonly: "Open Read-Only",
    actionTrialRun: "Trial Run",
    actionTrialDiff: "Trial Diff",
    actionTrialCase: "Trial Case & Fix",
    actionTrialSnapshotDiff: "Trial Snapshot Diff",
    actionTrialAmbiguousDiff: "Trial Ambiguity Diff",

    welcomeSubtitle:
      "Local workbench for cross-version CSV/Excel importer diffing, automated delta-debugging input reduction, regression fix verification, and masked offline sharing.",
    welcomeStage1: "Full-scan CSV / pure-value XLSX risk preflight & declarative rules",
    welcomeStage2: "Key-ordered merge, ambiguity isolation & cross-page target selection",
    welcomeStage3: "Budgeted chunk reduction, 1-minimal recheck & two-round replay",
    welcomeStage4: "Default-masked offline reports & dependency-protected copy sharing",
    welcomeFootnote: "100% Offline · Zero Auto-Upload · Read-Only Source Protection",
    welcomeHeading: "Start a Comparison or Regression Task",
    welcomeDesc:
      "Create or open a local project folder, or launch a built-in synthetic benchmark scenario in one click.",

    navAria: "Workbench Navigation",
    sidebarWorkflowLabel: "Workflow Panels",
    navHistory: "Run History",
    navInspect: "Input Preflight",
    navRules: "Rule Editor",
    navRun: "Run Center",
    navDiff: "Diff Workbench",
    navReduce: "Reduction & Recovery",
    navCase: "Cases & Fix Check",
    navReport: "Reports & Export",
    navSanitize: "Sanitize & Share",
    sidebarSwitcherLabel: "Switch Project or Trial",
    topbarTrialBadge: "Built-in Trial",
    topbarLocalBadge: "Local Workspace",
    topbarReadonlyBadge: "Read-Only",
    topbarReduceHistory: "Reduction History",
    topbarCaseLibrary: "Case Library",
    topbarReportCenter: "Reports & Export",
    topbarSanitizeCenter: "Sanitized Sharing",
    topbarBackToReduce: "Return to Reduction",

    historyTitle: "Run History",
    historyHint: "Filter by version, clone read-only runs, or preview cleanup impact",
    historyVersionLabel: "Version",
    historyIncludeArchived: "Include archived",
    historyFilterBtn: "Filter History",
    historyEmpty: "No matching runs found",
    historyArchivedTag: " · Archived",
    historyMissingInputs: count => ` · Missing inputs: ${count}`,
    historyCloneBtn: "Clone Run",
    historyArchiveBtn: "Archive Run",
    historyPreviewCleanupBtn: "Preview Cleanup",
    historyRebindBtn: "Rebind Input File",
    historyClonedExpired: (id, count) => `Cloned ${id}; ${count} input file(s) need rebinding`,
    historyClonedClean: id => `Cloned ${id}; historical run unchanged`,
    historyArchivedNotice: "Selected run archived",
    historyCleanupBlockedDefault: "Cleanup blocked",
    historyCleanupDeletes: bytes => `Cleanup will delete files and reclaim ${bytes} bytes`,
    historyCleanupSafe: "Archive preview deletes no files",
    historyReboundNotice: fileName => `Rebound input ${fileName}`,

    inspectTitle: "Input Preflight",
    inspectHint: "Sample and full-table type profiling blocking formulas, macros, and leading-zero loss",
    inspectPickBtn: "Choose Input",
    inspectLeftSampleBtn: "Inspect Left Sample",
    inspectRightSampleBtn: "Inspect Right Sample",
    inspectDelimiterLabel: "Delimiter",
    delimiterComma: "Comma (,)",
    delimiterSemicolon: "Semicolon (;)",
    delimiterTab: "Tab (\\t)",
    delimiterPipe: "Pipe (|)",
    inspectCurrentInput: "Current input",
    inspectNoInput: "No input selected yet",
    inspectSampleBtn: "Sample Preview",
    inspectFullScanBtn: "Full Scan",
    inspectSelectInputFirst: "Please choose an input file first",
    inspectRunningFull: "Running full scan...",
    inspectRunningSample: "Running sample preview...",
    inspectInterrupted: "Inspection progress interrupted",
    inspectTimedOut: "Inspection timed out",
    inspectDone: "Inspection complete",
    inspectFailed: "Inspection failed",
    inspectSummaryLine: (sampled, rows, cols) =>
      `${sampled ? "Sample Preview" : "Full Scan"} · ${rows} rows · ${cols} columns`,
    inspectMixedTypes: row => ` · Mixed types (first row ${row})`,
    inspectLeadingZero: row => ` · Leading zeros (first row ${row})`,
    inspectAmbiguousDate: row => ` · Ambiguous dates (first row ${row})`,
    inspectPreviewRow: (logical, physical, kinds) => `Logical row ${logical} · Physical row ${physical} · ${kinds}`,

    openRulesBtn: "Open Rules",
    openRunCenterBtn: "Open Run Center",

    rulesTitle: "Rule Editor",
    rulesHintReviewing: rev => `Read-only review of revision ${rev}`,
    rulesHintDraft: "Declarative comparison contracts & immutable revisions",
    rulesBannerReviewing: (rev, reason) => `Reviewing revision ${rev} · ${reason}`,
    rulesBannerDraft: "Draft is editable; historical revisions remain immutable",
    rulesLeftMap: "Left Mapping",
    rulesRightMap: "Right Mapping",
    rulesBusinessKeys: "Business Keys",
    rulesScaleField: "Precision Field",
    rulesScaleDecimals: "Decimal Scale",
    rulesNullField: "Null Field",
    rulesNullMarkers: "Null Markers",
    rulesIgnoreField: "Ignored Field",
    rulesIgnoreReason: "Ignore Reason",
    rulesAllowField: "Allowed Field",
    rulesAllowReason: "Allow Reason",
    rulesNotLoaded: "Rules have not been loaded yet",
    rulesNoReason: "No reason provided",
    rulesDefaultDraftName: "Rule Draft",
    rulesSaveBeforeLeaveReason: "Saved draft before leaving",
    rulesSaveDraftBtn: "Save Draft",
    rulesSaveDraftManualReason: "Manual draft save",
    rulesSavedDraftNotice: "Rule draft saved",
    rulesCheckConflictsBtn: "Check Conflicts",
    rulesCanRunNotice: "Rules validated and ready to run",
    rulesConflictNotice: code => `Conflicting rules cannot run: ${code}`,
    rulesPreviewImpactBtn: "Preview Impact",
    rulesImpactNotice: (groups, rows) => `Key merge risk: ${groups} group(s), ${rows} row(s)`,
    rulesSaveRevisionBtn: "Save New Revision",
    rulesSavedRevisionNotice: rev => `Saved revision ${rev}`,
    rulesLeaveBtn: "Leave Rules",
    rulesConfirmLeave: "Rules have unsaved changes. Save draft before leaving?",
    rulesConfirmReview: "Rules have unsaved changes. Save draft before viewing an older revision?",
    rulesReviewRevBtn: rev => `Review Rev ${rev}`,
    rulesReviewedRevNotice: rev => `Viewing revision ${rev}`,
    rulesBackToDraftBtn: "Return to Draft",
    rulesBackToDraftNotice: "Returned to draft; saving will create a new revision",
    rulesImpactBanner: (groups, rows) => `Impact Preview · Key merge risk: ${groups} group(s) · ${rows} row(s)`,

    runTitle: "Run Center",
    runHint: "Trusted adapter fingerprint checks, isolated execution & process-tree cleanup",
    sideLeft: "Left",
    sideRight: "Right",
    sideUnselected: label => `${label}: Not selected`,
    sideBlocked: (label, alias, reason) => `${label}: ${alias} · ${reason}`,
    sideReady: (label, alias, rev, fp, resettable) =>
      `${label}: ${alias} rev ${rev} · Fingerprint ${fp} · Reset: ${resettable ? "Resettable" : "Not resettable"}`,
    runSeed: digest => `Seed: ${digest ?? "Not selected"}`,
    runStatusLine: (status, ms) => `Status: ${status} · Elapsed: ${ms} ms`,
    runNotStarted: "Not started",
    runRecycleLine: (recycle, hideFake, showDiffs, total) =>
      `Cleanup: ${recycle}${hideFake ? " · One side failed; fake diffs suppressed" : ""}${showDiffs ? ` · ${total} diff item(s)` : ""}`,
    runNoActiveTask: "No active task",
    runClosePrompt: "An active task is still running. Wait for completion or cancel it.",
    runWaitBtn: "Wait for Completion",
    runCancelTaskBtn: "Cancel Task",
    runCheckFpBtn: "Verify Fingerprints",
    runFpReusableNotice: "Both adapter fingerprints verified and reusable",
    runSelfCheckLeftBtn: "Self-Check Left",
    runSelfCheckRightBtn: "Self-Check Right",
    runSelfCheckResult: (side, stable, resetDeclared) =>
      `${side} self-check: ${stable ? "Stable" : "Unstable"} · ${resetDeclared ? "Reset declared" : "Reset not declared"}`,
    runStartBtn: "Start Run",
    runInterruptedErr: "Run progress interrupted",
    runOneSideFailedNotice: "One side failed; fake diffs suppressed",
    runFinishedNotice: "Run finished",
    runCancelBtn: "Cancel Run",
    runSwitchOfflineBtn: "Switch to Offline",
    runTryCloseBtn: "Test Close Guard",
    runCanCloseFallback: "Window can be closed safely",
    runStillActiveFallback: "Active task is still running",
    runOpenDiffBtn: "Open Diff Workbench",

    diffTitle: "Diff Workbench",
    diffHint: "Cross-page target conjunction selection, source evidence & monospace SKU copy",
    diffKindLabel: "Category",
    diffKindAll: "All",
    diffKindMissing: "Missing",
    diffKindAdded: "Added",
    diffKindModified: "Modified",
    diffKindAmbiguous: "Ambiguous Group",
    diffKeyLabel: "Key",
    diffFieldLabel: "Field",
    diffFilterBtn: "Filter Diffs",
    diffSummaryLine: (selected, hidden, matched) =>
      `Selected ${selected} · Hidden ${hidden} · Matched ${matched}`,
    diffLeftRight: (left, right) => `· Left ${left} · Right ${right}`,
    diffCopySkuBtn: "Copy Key",
    diffCopiedSkuNotice: sku => `Copied key ${sku}`,
    diffPrevPageBtn: "Previous Page",
    diffNextPageBtn: "Next Page",
    diffPreviewTargetBtn: "Preview Target",
    diffViewEvidenceBtn: "Inspect Evidence",
    diffNoDiffToInspect: "No differences available to inspect",
    diffEvidenceLine: (ll, lr, rl, rr) => `Left ${ll} · ${lr}; Right ${rl} · ${rr}`,
    diffStartReplayBtn: "Start Replay",
    diffMaxCandidatesLabel: "Candidate Budget",
    diffBudgetMsLabel: "Time Budget (ms)",
    diffStartReduceBtn: "Start Reduction",
    reduceBadCandidateBudget: "Candidate budget must be a positive integer",
    reduceBadTimeBudget: "Time budget must be a positive integer (ms)",

    reduceHistoryAria: "Reduction History",
    reduceHistoryTitle: "Reduction History & Recovery",
    reduceHistoryHint: "Read-only inspection of persisted checkpoints & unverified items",
    reduceHistoryItem: (runId, statusLabel, best, orig, judgments) =>
      `${runId} · ${statusLabel} · Best ${best}/${orig} rows · ${judgments} judgments`,
    reduceReopenBtn: "Reopen",
    reduceHistoryEmpty: "No reduction history yet",
    reduceAria: "Reduction Progress",
    reduceTitle: "Reduction Progress & Candidate Details",
    reduceHint: "Tracks best retained rows by judgment index without fabricated completion %",
    reduceStatusLine: (statusLabel, verifiedLabel, canContinue, parentImmutable, recovered) =>
      `Status: ${statusLabel} · ${verifiedLabel} · ${canContinue ? "Resumable" : "Not resumable"}${parentImmutable ? " · Parent run read-only" : ""}${recovered ? " · Recovered from disk" : ""}`,
    reduceUnverifiedAria: "Unverified Items",
    reduceUnverifiedPrefix: "Unverified: ",
    metricOriginalRows: "Original Rows",
    metricBestRows: "Best Retained Rows",
    metricJudgments: "Judgments",
    metricUnknowns: "Unknowns",
    reduceCountsLine: (orig, best, judgments, hits, misses, unknowns) =>
      `Original ${orig} rows · Best ${best} rows · Judgments ${judgments} · Hits ${hits} · Misses ${misses} · Unknown ${unknowns}`,
    reduceBudgetLine: (used, max, remCand, elapsed, totalMs, remMs, cacheHits, launches) =>
      `Budget: Candidates ${used} / ${max} (${remCand} left) · Time ${elapsed} / ${totalMs} ms (${remMs} ms left) · Cache hits ${cacheHits} · Process launches ${launches}`,
    reduceTimingsLine: (trial, cache, verify, cleanup) =>
      `Time Breakdown · Trial ${trial} ms · Cache ${cache} ms · Verify ${verify} ms · Cleanup ${cleanup} ms`,
    reduceRecycleLine: recycle => `Cleanup: ${recycle}`,
    reduceCurveTitle: "Best Retained Rows Curve (X: Judgment # · Y: Best Retained Rows)",
    reduceCurveEmpty: "No candidate judgment points yet",
    reduceCurveAria: "Best Retained Rows Curve",
    reduceCurvePoint: (idx, best) => `#${idx}:${best} rows`,
    reduceFilterLabel: "Candidate Filter",
    reduceFilterAll: "All",
    reduceFilterHit: "Hit",
    reduceFilterMiss: "Miss",
    reduceFilterUnknown: "Unknown",
    reduceCancelBtn: "Cancel Reduction",
    reduceRefreshBtn: "Refresh Progress",
    reduceLeaveBtn: "Leave View",
    reduceResumeBtn: "Resume From Checkpoint",
    reduceResumedNotice: (childId, best) =>
      `Created resumed child run ${childId} (${best} retained rows · parent unchanged)`,
    reduceOpenSampleBtn: "Preview Registered Sample",
    reduceCandidateBtn: (idx, verdict, rows, best, fromCache, costMs) =>
      `Judgment #${idx} · ${verdict} · Kept ${rows} rows · Best ${best} rows · ${fromCache ? "Cache" : "Trial"} ${costMs} ms`,
    reduceRemovedRanges: ranges => `Removed ranges: ${ranges}`,
    reduceJudgeReason: reason => `Verdict reason: ${reason}`,
    reduceCostSource: (fromCache, costMs) =>
      `Cost source: ${fromCache ? "Cache reuse" : "Dual-version trial"} · ${costMs} ms`,
    reduceSampleLine: (fileName, rows, digest) => `Sample ${fileName} · ${rows} data rows · Digest ${digest}`,

    caseTitle: "Case Library & Fix Verification",
    caseHint: "Separates quick minimal-sample checks from full-table regression verification",
    caseIdLabel: "Case ID",
    caseSaveBtn: "Save Verified Case",
    caseSavedNotice: (caseId, pos) =>
      `Saved verified case ${caseId} (${pos} positive expectation(s), defect reverse-check passed)`,
    caseOriginalBound: "Original file bound: ",
    caseSimulateMissingBtn: "Simulate Missing Original",
    caseRepickOriginalBtn: "Change Original",
    caseReboundOriginalNotice: name => `Rebound original file ${name}`,
    caseMissingDefaultHint: "Original file is missing; please rebind it. Quick verification remains available.",
    caseRebindOriginalBtn: "Rebind Original",
    casePickLocalOriginalBtn: "Choose Local Original",
    casePublishedLabel: "Published Cases",
    caseOptionValid: (id, pos, forb) => `${id} (Positive ${pos} · Forbidden ${forb})`,
    caseOptionInvalid: id => `${id} (Validation failed)`,
    caseCandidateLabel: "Candidate Version C",
    caseQuickVerifyBtn: "Quick Sample Verify",
    caseQuickVerifyNotice: label => `Quick verification complete: ${label}`,
    caseFullVerifyBtn: "Full Fix Verification",
    caseFullVerifyNotice: label => `Fix verification complete: ${label}`,
    caseEmpty: "No saved formal cases yet. Click \"Save Verified Case\" first.",
    caseVerifyCombined: (combined, candidate) => `Overall Verdict: ${combined} · Candidate ${candidate}`,
    caseVerifyQuick: (label, passed, extra, ruleFails) =>
      `Minimal Sample: ${label} · Positive expectations ${passed ? "Passed" : "Failed"} · Extra changes ${extra} · Rule failures ${ruleFails}`,
    caseVerifyFull: (label, executed, extra, ruleFails) =>
      `Full Original Table: ${label} · Executed ${executed ? "Yes" : "No"} · Extra changes ${extra} · Rule failures ${ruleFails}`,
    caseVerifyOtherDiffs: count => `Other Differences: ${count ? `${count} item(s)` : "None"}`,

    reportTitle: "History Reports & Export Confirmation",
    reportHint: "Default-masked business keys & raw values with overwrite-safe offline HTML / JSON export",
    reportRunLabel: "Historical Run",
    reportNoRuns: "No completed runs available for export",
    reportScopeLine: (mode, status, outcome, total, shown) =>
      `Scope: ${mode} · Status ${status} · Outcome ${outcome} · ${total} diff item(s) (${shown} shown)`,
    reportReplayLine: label => `Replay Status: ${label}`,
    reportMaskedAria: "Default Masked Items",
    reportMaskedPrefix: "Masked by default: ",
    reportMissingAria: "Missing Artifacts",
    reportSlotLabel: "Export Directory Slot",
    reportStemLabel: "File Stem",
    reportPickDirBtn: "Choose Export Folder",
    reportPickedDirNotice: dirName => `Selected external export folder ${dirName}`,
    reportIncludeRawLabel: "Include raw field values (off by default)",
    reportConfirmSensitiveLabel: "I confirm the sensitive data exposure risk",
    reportExportBtn: "Export Offline Report",
    reportExportedNotice: (dirLabel, stem, masked) =>
      `Exported offline report ${dirLabel}/${stem} (${masked ? "masked by default, no attachments or raw values" : "includes confirmed raw values"})`,
    reportSimMissingBtn: "Simulate Missing Diff Artifact",
    reportSimMissingNotice: "Simulated missing diff artifact",
    reportExportedListAria: "Exported Reports",
    reportExportedItem: (dirLabel, stem, masked, hasHtml, hasJson) =>
      `${dirLabel}/${stem} · ${masked ? "Masked" : "Raw values"} · HTML ${hasHtml ? "Ready" : "Missing"} · JSON ${hasJson ? "Ready" : "Missing"}`,
    reportOpenSummaryBtn: "Open Local Summary",
    reportLocalSummaryLine: (dirLabel, stem, runId, masked, htmlReadable) =>
      `Local Summary: ${dirLabel}/${stem} · Run ${runId} · ${masked ? "Masked" : "Raw values"} · HTML ${htmlReadable ? "Readable" : "Unreadable"}`,
    reportLocalSummaryDigest: (total, digest) => `Total diffs: ${total} · JSON digest: ${digest}`,

    sanitizeAria: "Sanitized Copy & Sharing Enhancement",
    sanitizeTitle: "Sanitized Copy Preview & Isolated Export (M4 Optional Extension)",
    sanitizeHint: "Zero auto-upload · No full-anonymization claim · Two-round isolated re-verification",
    sanitizeDefaultDisclaimer:
      "Network transmission is disabled by default with zero auto-upload. Replacing non-critical columns does not claim full anonymization.",
    sanitizeToggleLabel: "Enable sharing enhancement extension (disabling degrades to V1 summary without sample)",
    sanitizeEnabledNotice: "Enabled M4 sanitized copy sharing extension",
    sanitizeDisabledNotice: "Disabled sharing extension: exports will degrade to V1 summary without sample",
    sanitizeNotReadyFallback: "Freeze a diff target before previewing sanitized copy columns",
    sanitizeSummaryLine: (rep, prot, unk) => `Replaceable ${rep} · Protected ${prot} · Unknown ${unk}`,
    sanitizeTargetRun: "Target run",
    sanitizeSampleLabel: "Sample",
    sanitizeColumnsAria: "Column Dependency Protection List",
    sanitizeClsReplaceable: "Replaceable",
    sanitizeClsProtected: "Protected",
    sanitizeClsUnknown: "Unknown",
    sanitizeSlotLabel: "Export Slot",
    sanitizeStemLabel: "File Prefix",
    sanitizeIncludeSampleLabel: "Attachment scope: include two-round verified sanitized copy (summary only by default)",
    sanitizePreviewBtn: "Preview Remaining Sensitivity",
    sanitizePreviewNotice: cols => `Previewed replacement for ${cols}; review remaining sensitive categories`,
    sanitizeExportBtn: "Re-Verify & Export",
    sanitizeExportNotice: (label, scope) => `${label} (Attachment scope: ${scope})`,
    sanitizeCancelBtn: "Cancel Export",
    sanitizeRemainingAria: "Remaining Sensitivity Preview",
    sanitizeRemainingItem: (col, category, reason) => `Unreplaced column ${col} · ${category} · ${reason}`,
    sanitizeExportsAria: "Sanitized Export Records",
    sanitizeExportItem: (id, label, scope, files) => `${id} · ${label} · Scope ${scope} · Files ${files}`,
  },
};

const BACKEND_PHRASE_MAP_EN: Record<string, string> = {
  "缺失": "Missing",
  "新增": "Added",
  "修改": "Modified",
  "歧义组": "Ambiguous Group",
  "命中": "Hit",
  "未命中": "Miss",
  "未知": "Unknown",
  "无删行": "No rows removed",
  "部分完成": "Partial Completion",
  "部分完成 · 候选次数预算耗尽": "Partial Completion · Candidate budget exhausted",
  "部分完成 · 总时间预算耗尽": "Partial Completion · Time budget exhausted",
  "约简运行中": "Reduction Running",
  "约简失败": "Reduction Failed",
  "已取消（保留最后命中检查点）": "Cancelled (last hit checkpoint preserved)",
  "约简完成（已独立复验）": "Reduction Complete (independently verified)",
  "已独立复验": "Independently verified",
  "尚未独立复验": "Not independently verified yet",
  "未独立复验": "Not independently verified",
  "未独立复验（仅最后命中检查点，不宣称逐行最小）":
    "Not independently re-verified (last hit checkpoint only; 1-minimal not claimed)",
  "未完成逐行复检，不能宣称逐行最小": "Row-wise 1-minimal recheck not completed; minimality not claimed",
  "部分完成 · 候选次数预算耗尽，尚未执行独立两轮重放复验":
    "Candidate budget exhausted; two-round independent replay verification not yet run",
  "部分完成 · 总时间预算耗尽，尚未执行独立两轮重放复验":
    "Time budget exhausted; two-round independent replay verification not yet run",
  "等待子进程回收，将保留最后命中检查点":
    "Waiting for subprocess cleanup; last hit checkpoint will be preserved",
  "子进程已回收": "Subprocesses cleaned up",
  "子进程已回收 · 已保留最后命中检查点": "Subprocesses cleaned up · Last hit checkpoint preserved",
  "制品完整，可复跑": "Artifacts intact · Replayable",
  "制品缺失，不可复跑": "Artifacts missing · Not replayable",
  "制品缺失，不可复跑（仅可查看摘要）": "Artifacts missing · Not replayable (summary only)",
  "快照模式，不可自动重放": "Snapshot mode · Auto-replay unavailable",
  "离线快照模式，不可自动重放": "Offline snapshot mode · Auto-replay unavailable",
  "敏感业务键（使用报告内临时编号 key_0001 等）":
    "Sensitive business keys (replaced with report-scoped tokens such as key_0001)",
  "字段原值（默认以 [MASKED] 遮盖）": "Raw field values (masked as [MASKED] by default)",
  "本机绝对路径与原始外部日志": "Local absolute paths and raw external logs",
  "原始输入附件与精简样本（默认不随报告导出）":
    "Original input files and reduced samples (excluded from report exports by default)",
  "默认导出仅包含脱敏后的离线 HTML 与 JSON 摘要，不含原附件与原值；若需包含字段原值须单独显式确认。":
    "Default export includes only masked offline HTML & JSON summaries without source files or raw values. Including raw field values requires explicit confirmation.",
  "缺失差异库制品": "Missing diff database artifact",
  "目标已冻结，约简进度在后续任务展示": "Target frozen; ready to start reduction",
  "尚未完成比较，不能打开差异工作台": "Cannot open Diff Workbench before a comparison run completes",
  "直接来源": "Direct source",
  "推断来源": "Inferred source",
  "未知来源": "Unknown source",
  "未命中，保留上一次最佳行集": "Miss — kept previous best row set",
  "命中目标，缩小最佳行集": "Target hit — shrank best row set",
  "命中目标": "Target hit",
  "无记录": "Missing record",
  "空值": "Null",
  "空串": "Empty string",
  "零": "Zero",
  "阻止复用": "Reuse blocked",
  "可复跑": "Replayable",
  "不可复跑": "Not replayable",
  "完整回归通过": "Full Regression Pass",
  "快速通过（全量未运行）": "Quick Pass (full table not executed)",
  "快速通过": "Quick Pass",
  "修复验证未通过": "Fix Verification Failed",
  "未运行": "Not executed",
  "可重放有效副本": "Verified Reproducible Copy",
  "不可用副本": "Unusable Copy",
  "仅摘要": "Summary only",
  "摘要 + 脱敏副本": "Summary + Sanitized Copy",
  "双导入": "Dual Import",
  "双快照": "Dual Snapshot",
  "试用示例": "Trial Sample",
  "试用差异": "Trial Diff",
  "试用运行": "Trial Run",
  "试用案例与修复": "Trial Case & Fix",
  "差异试用": "Diff Trial",
  "案例试用": "Case Trial",
  "运行试用": "Run Trial",
  "快照差异试用": "Snapshot Diff Trial",
  "歧义差异试用": "Ambiguity Diff Trial",
  "有记录": "Record present",
  "运行结束": "Run finished",
  "直接证据": "Direct evidence",
  "适配器提供来源映射": "Adapter provided source mapping",
  "该侧没有对应记录": "No matching record on this side",
  "两边提交有效且组合目标成立": "Both sides committed cleanly and the combined target matched",
  "两边提交有效，但至少一项冻结条件不成立": "Both sides committed cleanly, but at least one frozen target condition did not match",
  "左": "Left",
  "右": "Right",
};

export function translateBackendText(locale: Locale, text?: string | null): string {
  if (!text) return "";
  if (locale === "zh-CN") return text;
  if (BACKEND_PHRASE_MAP_EN[text]) return BACKEND_PHRASE_MAP_EN[text];
  let out = text;
  out = out.replace(/(\S+) 的 (\S+) 由 (\S+) 改为 (\S+)/g, "$1.$2 changed from $3 to $4");
  out = out.replace(/(\S+) 缺失/g, "$1 missing");
  out = out.replace(/(\S+) 新增/g, "$1 added");
  out = out.replace(/ 且 /g, " AND ");
  out = out.replace(/第 (\d+)–(\d+) 行/g, "rows $1–$2");
  out = out.replace(/第 (\d+)-(\d+) 行/g, "rows $1-$2");
  out = out.replace(/第 (\d+) 行/g, "row $1");
  out = out.replace(/删除 (\d+) 行/g, "removed $1 row(s)");
  out = out.replace(/剩余 (\d+) 行/g, "$1 row(s) retained");
  out = out.replace(/目标条件全部命中/g, "all target conditions matched");
  out = out.replace(/目标条件未全部命中/g, "not all target conditions matched");
  out = out.replace(/适配器直接提供来源物理行/g, "Adapter reported direct source physical row");
  out = out.replace(/按业务键精确匹配输入行/g, "Matched input row by exact business key");
  out = out.replace(/右侧无记录，无对应输出行/g, "No output record on candidate side");
  out = out.replace(/左侧无记录，无对应输出行/g, "No output record on baseline side");
  out = out.replace(/差异数据库文件不存在，无法从历史记录复跑或重建差异列表/g, "Diff database file is missing; cannot replay or rebuild diffs from history");
  out = out.replace(/已模拟差异制品缺失/g, "Simulated missing diff artifact");
  out = out.replace(/^左 /g, "Left ");
  out = out.replace(/；右 /g, "; Right ");
  out = out.replace(/直接证据/g, "Direct evidence");
  out = out.replace(/适配器提供来源映射/g, "Adapter provided source mapping");
  out = out.replace(/该侧没有对应记录/g, "No matching record on this side");
  out = out.replace(/两边提交有效且组合目标成立/g, "Both sides committed cleanly and the combined target matched");
  out = out.replace(/两边提交有效，但至少一项冻结条件不成立/g, "Both sides committed cleanly, but at least one frozen target condition did not match");
  out = out.replace(/已导出离线报告 (\S+)（默认遮盖，不含原附件与原值）/g, "Exported offline report $1 (masked by default, no attachments or raw values)");
  out = out.replace(/有记录/g, "Record present");
  out = out.replace(/未知/g, "Unknown");
  out = out.replace(/无记录/g, "Missing record");
  return out;
}
