// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, expect, it, vi } from "vitest";
import { App } from "./App";
import { LOCALE_STORAGE_KEY } from "./i18n";
import { dispatch } from "./progress";

function mockNavigatorLocale(lang: string, langs: string[] = [lang]) {
  Object.defineProperty(window.navigator, "language", { value: lang, configurable: true });
  Object.defineProperty(window.navigator, "languages", { value: langs, configurable: true });
}

beforeEach(() => {
  window.localStorage.clear();
  mockNavigatorLocale("zh-CN", ["zh-CN", "zh"]);
});

vi.mock("./progress", () => ({
  dispatch: vi.fn(),
  RunFeed: class {
    exitCode = 0;
    subscribe() { return Promise.resolve(); }
    refresh() { return Promise.resolve(); }
    close() {}
  },
}));

const sampleContract = {
  protocol: 1,
  input_mapping: { sku: "sku", amount: "amount" },
  left_mapping: { sku: "sku", amount: "amount" },
  right_mapping: { sku: "sku", amount: "amount" },
  fields: [
    { canonical_name: "sku", field_type: "text" },
    { canonical_name: "amount", field_type: "decimal", decimal: { scale: 2, rounding: "half_up" } },
  ],
  business_keys: ["sku"],
  ignored_fields: [] as { field: string; reason: string }[],
  allowed_changes: [] as { rule_id: string; field: string; reason: string; revision: number }[],
};

function ruleEditor() {
  return {
    draft: {
      draft_id: "dft_trial",
      name: "试用规则",
      config_json: JSON.stringify(sampleContract),
      edit_reason: "试用示例",
      base_profile_id: "prf_trial",
      base_revision: 1,
    },
    revisions: [{
      profile_id: "prf_trial",
      revision: 1,
      name: "试用规则",
      config_json: JSON.stringify(sampleContract),
      edit_reason: "试用示例",
    }],
    latest_revision: {
      profile_id: "prf_trial",
      revision: 1,
      name: "试用规则",
      config_json: JSON.stringify(sampleContract),
      edit_reason: "试用示例",
    },
    default_contract: sampleContract,
  };
}

it("启动时显示空项目状态，关闭后释放内容", () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  expect(host.querySelector("h1")?.textContent).toBe("DataRepro");
  expect(host.querySelector('[role="status"]')?.textContent).toBe("尚未打开项目");
  expect([...host.querySelectorAll("button")].map(button => button.textContent)).toEqual([
    "试用示例", "双快照", "双导入", "打开项目", "只读打开", "试用运行", "试用差异", "试用案例与修复", "试用快照差异", "试用歧义差异", "设置",
  ]);
  act(() => root.unmount());
  expect(host.childElementCount).toBe(0);
});

it("试用后可筛选历史、复制运行并预览清理", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const rows = [{
    run_id: "run_trial",
    baseline_label: "左",
    candidate_label: "右",
    status: "queued",
    outcome: "not_executed",
    archived: false,
    missing_inputs: [] as string[],
  }];
  vi.mocked(dispatch).mockImplementation(async (operation, params) => {
    if (operation === "start_trial")
      return { project_id: "prj_trial", name: "试用示例", mode: "snapshot_only" };
    if (operation === "query_history") {
      const label = (params as { version_label?: string }).version_label;
      return label && label !== "左" ? [] : rows;
    }
    if (operation === "clone_run")
      return { source_run_id: "run_trial", expired_input_ids: [], draft: { draft_id: "dft_1" } };
    if (operation === "preview_cleanup")
      return { deletes_files: false, reclaimable_bytes: 0, blocked: false };
    if (operation === "load_rule_editor") return ruleEditor();
    throw new Error(operation);
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  await act(async () => {
    host.querySelector("button")?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector('[role="status"]')?.textContent).toContain("试用示例");
  expect(host.querySelector(".history")?.textContent).toContain("左 / 右");
  const version = host.querySelector(".filters input") as HTMLInputElement;
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  await act(async () => {
    setValue?.call(version, "不存在");
    version.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => {
    host.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });
  expect(host.textContent).toContain("没有匹配的运行");
  await act(async () => {
    setValue?.call(version, "左");
    version.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => {
    host.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });
  expect(host.querySelector(".history")?.textContent).toContain("左 / 右");
  const clone = [...host.querySelectorAll("button")].find(button => button.textContent === "复制运行");
  await act(async () => {
    clone?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector('[role="note"]')?.textContent).toContain("历史未改");
  const preview = [...host.querySelectorAll("button")].find(button => button.textContent === "预览清理");
  await act(async () => {
    preview?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector('[role="note"]')?.textContent).toBe("归档预览不删除文件");
  act(() => root.unmount());
});

it("换文件后旧剖析结果不残留，预览标明采样", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.mocked(dispatch).mockImplementation(async (operation, params) => {
    if (operation === "start_trial")
      return { project_id: "prj_trial", name: "试用示例", mode: "snapshot_only" };
    if (operation === "query_history") return [];
    if (operation === "register_trial_input") {
      const side = (params as { side: string }).side;
      return { artifact_id: `art_${side}`, file_name: side === "left" ? "s0_left.csv" : "s0_right_reordered.csv" };
    }
    if (operation === "inspect") return { run_id: "run_inspect" };
    if (operation === "inspect_result") {
      return {
        ok: true, sampled: true, scanned_rows: 10, column_count: 6,
        columns: [{ column_name: "sku", has_mixed_types: false, leading_zero_count: 0, ambiguous_date_count: 0 }],
        preview_rows: [{ logical_row: 1, physical_start_row: 2, kinds: ["text"] }],
        blockers: [],
      };
    }
    if (operation === "load_rule_editor") return ruleEditor();
    throw new Error(operation);
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  await act(async () => {
    host.querySelector("button")?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  const left = [...host.querySelectorAll("button")].find(button => button.textContent === "检查左侧样本");
  await act(async () => {
    left?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.textContent).toContain("当前输入 s0_left.csv");
  const preview = [...host.querySelectorAll("button")].find(button => button.textContent === "采样预览");
  await act(async () => {
    preview?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector('[role="alert"]')?.textContent ?? "").toBe("");
  expect(host.querySelector(".inspect-result")?.textContent).toContain("采样预览");
  expect(host.querySelector(".inspect-result")?.textContent).toContain("逻辑行 1");
  const right = [...host.querySelectorAll("button")].find(button => button.textContent === "检查右侧样本");
  await act(async () => {
    right?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.textContent).toContain("当前输入 s0_right_reordered.csv");
  expect(host.querySelector(".inspect-result")).toBeNull();
  act(() => root.unmount());
});

it("冲突规则不能运行，纠正后可保存新修订并回看旧版", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(true);
  let saved = JSON.stringify(sampleContract);
  vi.mocked(dispatch).mockImplementation(async (operation, params) => {
    if (operation === "start_trial")
      return { project_id: "prj_trial", name: "试用示例", mode: "snapshot_only" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "save_rule_draft") {
      saved = (params as { config_json: string }).config_json;
      return { ...ruleEditor().draft, config_json: saved };
    }
    if (operation === "compile_rule_draft") {
      const config = JSON.parse((params as { config_json: string }).config_json) as typeof sampleContract;
      const blocked = config.ignored_fields.some(item => item.field === "sku");
      return blocked
        ? { can_run: false, violations: [{ field_path: "ignored_fields[0].field", code: "IGNORE_BUSINESS_KEY_FORBIDDEN", message: "禁止忽略业务键字段 `sku`" }] }
        : { can_run: true, violations: [] };
    }
    if (operation === "register_trial_input")
      return { artifact_id: "art_left", file_name: "s0_left.csv" };
    if (operation === "preview_rule_impact") {
      const config = JSON.parse((params as { config_json: string }).config_json) as typeof sampleContract;
      if (config.ignored_fields.some(item => item.field === "sku"))
        return { can_run: false, compile: { can_run: false, violations: [{ field_path: "ignored_fields[0].field", code: "IGNORE_BUSINESS_KEY_FORBIDDEN", message: "禁止忽略业务键" }] } };
      return { can_run: true, key_merge_risk_groups: 0, key_merge_risk_rows: 0, compile: { can_run: true, violations: [] } };
    }
    if (operation === "freeze_rule_revision")
      return { profile_id: "prf_trial", revision: 2, name: "试用规则", config_json: saved, edit_reason: "保存新修订" };
    if (operation === "get_rule_revision")
      return ruleEditor().revisions[0];
    throw new Error(operation);
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  await act(async () => {
    host.querySelector("button")?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector(".rules")?.textContent).toContain("规则编辑");
  const ignore = [...host.querySelectorAll(".rules label")].find(label => label.textContent?.includes("忽略字段"))?.querySelector("input") as HTMLInputElement;
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  await act(async () => {
    setValue?.call(ignore, "sku");
    ignore.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const check = [...host.querySelectorAll("button")].find(button => button.textContent === "检查冲突");
  await act(async () => {
    check?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.textContent).toContain("冲突规则不能运行");
  expect(host.textContent).toContain("IGNORE_BUSINESS_KEY_FORBIDDEN");
  await act(async () => {
    setValue?.call(ignore, "");
    ignore.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const preview = [...host.querySelectorAll("button")].find(button => button.textContent === "预演影响");
  await act(async () => {
    preview?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector(".rule-impact")?.textContent).toContain("键合并 0 组");
  const leave = [...host.querySelectorAll("button")].find(button => button.textContent === "离开规则");
  await act(async () => {
    setValue?.call(ignore, "amount");
    ignore.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => {
    leave?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(confirm).toHaveBeenCalled();
  expect(host.querySelector(".rules")).toBeNull();
  const reopen = [...host.querySelectorAll("button")].find(button => button.textContent === "打开规则");
  await act(async () => {
    reopen?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  const freeze = [...host.querySelectorAll("button")].find(button => button.textContent === "保存新修订");
  await act(async () => {
    freeze?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.textContent).toContain("已保存修订 2");
  const review = [...host.querySelectorAll("button")].find(button => button.textContent === "回看修订 1");
  await act(async () => {
    review?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.textContent).toContain("正在回看修订 1");
  confirm.mockRestore();
  act(() => root.unmount());
});

it("运行中心显示指纹，单侧失败不展示假差异", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  let failed = false;
  vi.mocked(dispatch).mockImplementation(async (operation) => {
    if (operation === "start_run_trial")
      return { project_id: "prj_run", name: "运行试用", mode: "dual_import" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_run_center") {
      return {
        mode: "dual_import",
        left: { alias: "sample-a", revision: 1, fingerprint: "sha256:aaa", supports_reset: true, reusable: true },
        right: { alias: "sample-b", revision: 1, fingerprint: "sha256:bbb", supports_reset: true, reusable: true },
        seed_digest: "sha256:seed",
        duration_ms: failed ? 12 : 0,
        recycle: failed ? "子进程已回收" : "没有活动任务",
        hide_fake_diffs: failed,
        run: failed
          ? { status: "failed", show_diffs: false, total_diff_items: 0, summary: "导入失败，已停止比较且未生成假缺失" }
          : null,
      };
    }
    if (operation === "start_dual_run") {
      failed = true;
      return { run_id: "run_dual" };
    }
    if (operation === "switch_offline")
      return { hint: "请改走双快照入口，导入两份结果表后比对" };
    throw new Error(operation);
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  const trial = [...host.querySelectorAll("button")].find(button => button.textContent === "试用运行");
  await act(async () => {
    trial?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector(".run-center")?.textContent).toContain("指纹 sha256:aaa");
  expect(host.querySelector(".run-center")?.textContent).toContain("可重置");
  expect(host.querySelector(".run-center")?.textContent).toContain("种子 sha256:seed");
  const start = [...host.querySelectorAll("button")].find(button => button.textContent === "开始运行");
  await act(async () => {
    start?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.textContent).toContain("单侧失败，未展示假差异");
  expect(host.textContent).not.toContain("差异 ");
  const offline = [...host.querySelectorAll("button")].find(button => button.textContent === "改走离线");
  await act(async () => {
    offline?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector('[role="note"]')?.textContent).toContain("双快照");
  act(() => root.unmount());
});

it("差异工作台跨页保留选择，筛选后显示隐藏计数", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const pages: Record<string, { items: { diff_id: string; kind_label: string; key: string; field?: string; left_label: string; right_label: string }[]; next_cursor?: string; has_more: boolean; total_matched: number }> = {
    start: {
      items: [
        { diff_id: "d1", kind_label: "缺失", key: "00123", left_label: "Item-00123", right_label: "无记录" },
        { diff_id: "d2", kind_label: "修改", key: "123", field: "product_name", left_label: "Item-123-Plain", right_label: "Item-00123-LeadingZero" },
      ],
      next_cursor: "c1",
      has_more: true,
      total_matched: 5,
    },
    c1: {
      items: [
        { diff_id: "d3", kind_label: "修改", key: "123", field: "qty", left_label: "10", right_label: "25" },
        { diff_id: "d4", kind_label: "修改", key: "123", field: "unit_price", left_label: "12.50", right_label: "19.80" },
      ],
      next_cursor: "c2",
      has_more: true,
      total_matched: 5,
    },
    c2: {
      items: [
        { diff_id: "d5", kind_label: "修改", key: "123", field: "amount", left_label: "125.00", right_label: "495.00" },
      ],
      has_more: false,
      total_matched: 5,
    },
  };
  const selected = new Set<string>();
  vi.mocked(dispatch).mockImplementation(async (operation, params) => {
    if (operation === "start_diff_trial")
      return { project_id: "prj_diff", name: "差异试用", mode: "dual_import" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_run_center") {
      return {
        mode: "dual_import",
        left: { alias: "sample-a", revision: 1, fingerprint: "sha256:aaa", supports_reset: true, reusable: true },
        right: { alias: "sample-b", revision: 1, fingerprint: "sha256:bbb", supports_reset: true, reusable: true },
        seed_digest: "sha256:seed",
        duration_ms: 12,
        recycle: "子进程已回收",
        hide_fake_diffs: false,
        run: { status: "completed", show_diffs: true, total_diff_items: 5 },
      };
    }
    if (operation === "load_diff_workbench") {
      const query = params as { cursor?: string; key_query?: string };
      const page = query.key_query === "00123" ? {
        items: [pages.start.items[0]],
        has_more: false,
        total_matched: 1,
      } : pages[query.cursor ?? "start"];
      const hidden = [...selected].filter(id => !page.items.some(item => item.diff_id === id)).length;
      return {
        run_id: "run_s1",
        mode: "dual_import",
        page_size: 2,
        selected_ids: [...selected],
        selected_count: selected.size,
        hidden_count: query.key_query === "00123" ? selected.size - (selected.has("d1") ? 1 : 0) : hidden,
        replay_allowed: true,
        snapshot_blocks_replay: false,
        ...page,
        items: page.items.map(item => ({ ...item, kind: "modified", selected: selected.has(item.diff_id) })),
      };
    }
    if (operation === "select_diff") {
      const body = params as { diff_id: string; selected: boolean };
      if (body.selected) selected.add(body.diff_id);
      else selected.delete(body.diff_id);
      return { selected_ids: [...selected], selected_count: selected.size };
    }
    if (operation === "preview_diff_target")
      return { preview: "00123 缺失 且 123 的 amount 由 125.00 改为 495.00" };
    if (operation === "start_replay")
      return { reason: "目标已冻结，约简进度在后续任务展示" };
    throw new Error(operation);
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  const trial = [...host.querySelectorAll("button")].find(button => button.textContent === "试用差异");
  await act(async () => {
    trial?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  const open = [...host.querySelectorAll("button")].find(button => button.textContent === "打开差异工作台");
  await act(async () => {
    open?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector(".diff-workbench")?.textContent).toContain("00123");
  const check = (id: string) => {
    const box = host.querySelector(`input[type="checkbox"]`) as HTMLInputElement | null;
    const row = [...host.querySelectorAll(".diff-row")].find(item => item.textContent?.includes(id === "d1" ? "00123" : id === "d5" ? "amount" : "qty"));
    const input = (row?.querySelector("input") ?? box) as HTMLInputElement;
    input.click();
  };
  await act(async () => { check("d1"); });
  const next = [...host.querySelectorAll("button")].find(button => button.textContent === "下一页");
  await act(async () => { next?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  await act(async () => { check("d3"); });
  await act(async () => { next?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  await act(async () => { check("d5"); });
  expect(host.querySelector(".diff-workbench")?.textContent).toContain("已选 3 项");
  const key = host.querySelector(".diff-workbench input:not([type])") as HTMLInputElement;
  await act(async () => {
    key.value = "00123";
    key.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const filter = [...host.querySelectorAll("button")].find(button => button.textContent === "筛选差异");
  await act(async () => {
    filter?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector(".diff-workbench")?.textContent).toContain("隐藏 2 项");
  const preview = [...host.querySelectorAll("button")].find(button => button.textContent === "预览目标");
  await act(async () => {
    preview?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector(".diff-preview")?.textContent).toContain("00123 缺失 且 123 的 amount");
  act(() => root.unmount());
});

it("快照模式启动重放会被拒绝", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.mocked(dispatch).mockImplementation(async (operation) => {
    if (operation === "start_snapshot_diff_trial")
      return { project_id: "prj_snap", name: "快照差异试用", mode: "snapshot_only" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_diff_workbench") {
      return {
        run_id: "run_snap",
        mode: "snapshot_only",
        page_size: 2,
        total_matched: 1,
        has_more: false,
        items: [{ diff_id: "s1", kind: "missing", kind_label: "缺失", key: "gone", left_label: "x", right_label: "无记录", selected: false }],
        selected_ids: [],
        selected_count: 0,
        hidden_count: 0,
        replay_allowed: false,
        snapshot_blocks_replay: true,
      };
    }
    if (operation === "start_replay") throw new Error("快照模式不能启动重放");
    throw new Error(operation);
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  const trial = [...host.querySelectorAll("button")].find(button => button.textContent === "试用快照差异");
  await act(async () => {
    trial?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector(".diff-workbench")?.textContent).toContain("无记录");
  const replay = [...host.querySelectorAll("button")].find(button => button.textContent === "启动重放");
  await act(async () => {
    replay?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("快照模式不能启动重放");
  act(() => root.unmount());
});

it("约简进度展示曲线、候选筛选展开、超时部分完成且不虚构百分比", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.mocked(dispatch).mockImplementation(async (operation) => {
    if (operation === "start_diff_trial")
      return { project_id: "prj_red", name: "差异试用", mode: "dual_import" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_run_center") {
      return {
        mode: "dual_import",
        left: { alias: "sample-a", revision: 1, fingerprint: "sha256:aaa", supports_reset: true, reusable: true },
        right: { alias: "sample-b", revision: 1, fingerprint: "sha256:bbb", supports_reset: true, reusable: true },
        seed_digest: "sha256:seed",
        duration_ms: 10,
        recycle: "子进程已回收",
        hide_fake_diffs: false,
        run: { status: "completed", show_diffs: true, total_diff_items: 2 },
      };
    }
    if (operation === "load_diff_workbench") {
      return {
        run_id: "run_s1",
        mode: "dual_import",
        page_size: 2,
        total_matched: 2,
        has_more: false,
        items: [{ diff_id: "d1", kind: "missing", kind_label: "缺失", key: "00123", left_label: "x", right_label: "无记录", selected: true }],
        selected_ids: ["d1"],
        selected_count: 1,
        hidden_count: 0,
        replay_allowed: true,
        snapshot_blocks_replay: false,
      };
    }
    if (operation === "start_reduce") return { run_id: "run_red_1" };
    if (operation === "load_reduce_progress") {
      return {
        run_id: "run_red_1",
        parent_run_id: "run_s1",
        status: "partial",
        status_label: "部分完成 · 总时间预算耗尽",
        stop_reason: "time_exhausted",
        original_rows: 1000,
        best_rows_count: 500,
        best_rows: [44, 799],
        judgments: 3,
        hits: 1,
        misses: 1,
        unknowns: 1,
        cache_enabled: true,
        cache_hits: 1,
        process_launches: 4,
        max_candidates: 50,
        used_candidates: 3,
        remaining_candidates: 47,
        total_budget_ms: 100,
        elapsed_ms: 105,
        remaining_ms: 0,
        side_timeout_ms: 30000,
        timings_ms: { trial_ms: 80, cache_ms: 2, verify_ms: 0, cleanup_ms: 5, total_ms: 105 },
        independently_rechecked: false,
        row_minimal: false,
        stability: null,
        verified_label: "未独立复验（仅最后命中检查点，不宣称逐行最小）",
        can_continue: true,
        cancel_requested: false,
        recycle_status: "子进程已回收 · 已保留最后命中检查点",
        sample_artifact_id: "sample_1",
        sample_digest: "sha256:abc",
        last_seq: 4,
        terminal: true,
        curve: [
          { seq: 2, judgment_index: 1, best_rows: 500 },
          { seq: 2, judgment_index: 1, best_rows: 500 },
          { seq: 3, judgment_index: 2, best_rows: 800 },
          { seq: 4, judgment_index: 3, best_rows: 500 },
        ],
        candidates: [
          {
            seq: 2,
            judgment_index: 1,
            row_count: 500,
            removed_ranges: ["第 501-1000 行"],
            verdict: "hit",
            verdict_label: "命中",
            accepted: true,
            reason: "命中冻结组合目标",
            cost_ms: 40,
            from_cache: false,
            best_rows_after: 500,
          },
          {
            seq: 3,
            judgment_index: 2,
            row_count: 800,
            removed_ranges: ["第 801-1000 行"],
            verdict: "miss",
            verdict_label: "未命中",
            accepted: false,
            reason: "复用同作用域候选缓存判定",
            cost_ms: 2,
            from_cache: true,
            best_rows_after: 800,
          },
          {
            seq: 4,
            judgment_index: 3,
            row_count: 250,
            removed_ranges: ["第 251-500 行"],
            verdict: "unknown",
            verdict_label: "未知",
            accepted: false,
            reason: "单侧导入超时记未知",
            cost_ms: 40,
            from_cache: false,
            best_rows_after: 500,
          },
        ],
      };
    }
    if (operation === "open_reduce_sample") {
      return {
        artifact_id: "sample_1",
        file_name: "checkpoint_best.csv",
        digest: "sha256:abc",
        line_count: 3,
        data_row_count: 2,
        preview_lines: ["sku,amount", "00123,10", "123,20"],
      };
    }
    throw new Error(operation);
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  const trial = [...host.querySelectorAll("button")].find(button => button.textContent === "试用差异");
  await act(async () => { trial?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const openDiff = [...host.querySelectorAll("button")].find(button => button.textContent === "打开差异工作台");
  await act(async () => { openDiff?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const startReduce = [...host.querySelectorAll("button")].find(button => button.textContent === "开始约简");
  await act(async () => { startReduce?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const panel = host.querySelector(".reduce-progress");
  expect(panel?.textContent).toContain("部分完成 · 总时间预算耗尽");
  expect(panel?.textContent).toContain("未独立复验");
  expect(panel?.textContent).toContain("未知 1");
  expect(panel?.textContent).toContain("试验 80 ms · 缓存 2 ms · 复验 0 ms · 清理 5 ms");
  expect(panel?.textContent).not.toContain("%");
  const points = [...host.querySelectorAll(".reduce-curve circle")];
  expect(points).toHaveLength(3);
  expect(points.map(el => el.getAttribute("data-best"))).toEqual(["500", "500", "500"]);
  const filterSelect = host.querySelector(".reduce-candidate-filters select") as HTMLSelectElement;
  await act(async () => {
    filterSelect.value = "unknown";
    filterSelect.dispatchEvent(new Event("change", { bubbles: true }));
  });
  const candidateButtons = [...host.querySelectorAll(".reduce-candidates button")];
  expect(candidateButtons).toHaveLength(1);
  expect(candidateButtons[0].textContent).toContain("未知");
  await act(async () => { candidateButtons[0].dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".candidate-detail")?.textContent).toContain("第 251-500 行");
  expect(host.querySelector(".candidate-detail")?.textContent).toContain("单侧导入超时记未知");
  const openSample = [...host.querySelectorAll("button")].find(button => button.textContent === "查看已登记样本");
  await act(async () => { openSample?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".reduce-sample")?.textContent).toContain("checkpoint_best.csv");
  act(() => root.unmount());
});

it("D6-10: 中途离开与回到任务、取消防重、重开恢复与异版本检查点拒绝", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  let cancelled = false;
  let resumeCalls = 0;
  vi.mocked(dispatch).mockImplementation(async (operation) => {
    if (operation === "start_diff_trial")
      return { project_id: "prj_rec", name: "恢复试用", mode: "dual_import" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_run_center") {
      return {
        mode: "dual_import",
        left: { alias: "sample-a", revision: 1, fingerprint: "sha256:aaa", supports_reset: true, reusable: true },
        right: { alias: "sample-b", revision: 1, fingerprint: "sha256:bbb", supports_reset: true, reusable: true },
        seed_digest: "sha256:seed",
        duration_ms: 10,
        recycle: "子进程已回收",
        hide_fake_diffs: false,
        run: { status: "completed", show_diffs: true, total_diff_items: 2 },
      };
    }
    if (operation === "load_diff_workbench") {
      return {
        run_id: "run_s1",
        mode: "dual_import",
        page_size: 2,
        total_matched: 1,
        has_more: false,
        items: [{ diff_id: "d1", kind: "missing", kind_label: "缺失", key: "00123", left_label: "x", right_label: "无记录", selected: true }],
        selected_ids: ["d1"],
        selected_count: 1,
        hidden_count: 0,
        replay_allowed: true,
        snapshot_blocks_replay: false,
      };
    }
    if (operation === "start_reduce") return { run_id: "run_reduce_live" };
    if (operation === "cancel_reduce") {
      cancelled = true;
      return {
        run_id: "run_reduce_live",
        cancel_requested: true,
        duplicate_ignored: false,
        terminal: true,
        recycle_status: "子进程已回收 · 已保留最后命中检查点",
        best_rows_count: 2,
      };
    }
    if (operation === "load_reduce_progress" || operation === "reopen_reduce_run") {
      return {
        run_id: "run_reduce_live",
        parent_run_id: "run_s1",
        status: cancelled ? "cancelled" : "running",
        status_label: cancelled ? "已取消（重开已恢复最后命中检查点）" : "约简运行中",
        stop_reason: cancelled ? "cancelled" : null,
        original_rows: 1000,
        best_rows_count: 2,
        best_rows: [44, 799],
        judgments: 4,
        hits: 2,
        misses: 2,
        unknowns: 0,
        cache_enabled: true,
        cache_hits: 0,
        process_launches: 8,
        max_candidates: 20,
        used_candidates: 4,
        remaining_candidates: 16,
        total_budget_ms: 60000,
        elapsed_ms: 400,
        remaining_ms: 59600,
        side_timeout_ms: 30000,
        timings_ms: { trial_ms: 380, cache_ms: 0, verify_ms: 0, cleanup_ms: 20, total_ms: 400 },
        independently_rechecked: false,
        row_minimal: false,
        stability: null,
        verified_label: "未独立复验（仅最后命中检查点，不宣称逐行最小）",
        can_continue: true,
        cancel_requested: cancelled,
        recycle_status: cancelled ? "重开恢复 · 无活动子进程 · 父运行只读保护" : "约简运行中",
        sample_artifact_id: "sample_cp",
        sample_digest: "sha256:cp",
        last_seq: 5,
        terminal: cancelled,
        curve: [{ seq: 2, judgment_index: 1, best_rows: 2 }],
        candidates: [],
        unverified_items: ["取消前未完成独立两轮重放复验", "未完成逐行复检，不能宣称逐行最小"],
        recovered_from_disk: operation === "reopen_reduce_run",
        parent_immutable: true,
      };
    }
    if (operation === "list_reduce_runs") {
      return {
        runs: [{
          run_id: "run_reduce_live",
          parent_run_id: "run_s1",
          status: "cancelled",
          status_label: "已取消（重开已恢复最后命中检查点）",
          best_rows_count: 2,
          original_rows: 1000,
          judgments: 4,
          independently_rechecked: false,
          can_continue: true,
          has_checkpoint: true,
        }],
      };
    }
    if (operation === "resume_reduce_from_checkpoint") {
      resumeCalls += 1;
      if (resumeCalls === 1) {
        throw new Error("构建已变化，拒绝沿用检查点，请回到原件重新约简");
      }
      return {
        child_run_id: "run_reduce_child_1",
        parent_reduce_run_id: "run_reduce_live",
        best_rows_count: 2,
        remaining_candidates: 16,
        parent_digest_unchanged: true,
      };
    }
    throw new Error(operation);
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  const trial = [...host.querySelectorAll("button")].find(b => b.textContent === "试用差异");
  await act(async () => { trial?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const openDiff = [...host.querySelectorAll("button")].find(b => b.textContent === "打开差异工作台");
  await act(async () => { openDiff?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const startReduce = [...host.querySelectorAll("button")].find(b => b.textContent === "开始约简");
  await act(async () => { startReduce?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const leave = [...host.querySelectorAll("button")].find(b => b.textContent === "离开约简视图");
  await act(async () => { leave?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".reduce-progress")).toBeNull();
  const back = [...host.querySelectorAll("button")].find(b => b.textContent === "回到约简任务");
  await act(async () => { back?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".reduce-progress")?.textContent).toContain("已从持久记录恢复");
  const cancelBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "取消约简") as HTMLButtonElement;
  await act(async () => { cancelBtn.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const cancelBtnAfter = [...host.querySelectorAll("button")].find(b => b.textContent === "取消约简") as HTMLButtonElement;
  expect(cancelBtnAfter.disabled).toBe(true);
  expect(host.querySelector(".reduce-unverified")?.textContent).toContain("未完成独立两轮重放复验");
  const historyBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "约简历史与恢复");
  await act(async () => { historyBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".reduce-history")?.textContent).toContain("run_reduce_live");
  const resumeBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "从检查点恢复子任务");
  await act(async () => { resumeBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("构建已变化");
  await act(async () => { resumeBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".reduce-progress [role='note']")?.textContent).toContain("run_reduce_child_1");
  expect(host.querySelector(".reduce-progress [role='note']")?.textContent).toContain("父运行未改");
  act(() => root.unmount());
});

it("D6-11: 案例库保存已复验案例并分别区分 B、全修复 C、局部修复 C 与缺原件快速通过", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  let saved = false;
  let originalAvailable = true;
  vi.mocked(dispatch).mockImplementation(async (operation, params) => {
    if (operation === "start_case_trial")
      return { project_id: "prj_case", name: "案例修复试用", mode: "dual_import" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_case_library") {
      return {
        cases: saved ? [{ case_id: "s1_case", positive_count: 2, forbidden_count: 2, valid: true }] : [],
        candidates: [
          { key: "defect_b", label: "缺陷版 B（sample-b）", alias: "sample-b", fingerprint: "sha256:b" },
          { key: "fixed_c", label: "全修复 C（sample-c）", alias: "sample-c", fingerprint: "sha256:c" },
          { key: "partial_c", label: "局部修复 C（sample-c-new-error）", alias: "sample-c-new-error", fingerprint: "sha256:p" },
        ],
        original_available: originalAvailable,
        original_name: originalAvailable ? "s1_input.csv" : null,
        original_digest: originalAvailable ? "sha256:orig" : null,
        has_trial_original_backup: true,
        missing_original_hint: originalAvailable ? null : "原件缺失或未绑定，请重新绑定原件；当前仍可执行精简样本快速验证",
        can_save_verified: true,
        readonly: false,
      };
    }
    if (operation === "save_verified_case") {
      saved = true;
      return { case_id: "s1_case", positive_count: 2, target_hit: true };
    }
    if (operation === "bind_case_original") {
      const action = (params as { action: string }).action;
      originalAvailable = action !== "clear";
      return { original_available: originalAvailable, hint: "原件已移除，可先执行精简样本快速验证或重新绑定原件", original_name: "s1_input.csv" };
    }
    if (operation === "verify_case") {
      const body = params as { candidate_key: string; mode: string };
      if (body.candidate_key === "defect_b") {
        return {
          case_id: "s1_case", candidate_key: "defect_b", candidate_label: "缺陷版 B（sample-b）", mode: "full",
          quick_conclusion: "original_issue_remains", quick_label: "原问题仍在", quick_positives_passed: false, quick_extra_changes: 2, quick_rule_failures: 0,
          full_scope_executed: true, full_conclusion: "original_issue_remains", full_label: "全量原问题仍在",
          combined_conclusion: "original_issue_remains", combined_label: "原问题仍在", full_pass: false,
          other_diff_keys: ["00123", "123"], full_extra_changes: 2, full_rule_failures: 0, original_available: true,
        };
      }
      if (body.candidate_key === "partial_c") {
        return {
          case_id: "s1_case", candidate_key: "partial_c", candidate_label: "局部修复 C（sample-c-new-error）", mode: "full",
          quick_conclusion: "quick_pass", quick_label: "快速通过", quick_positives_passed: true, quick_extra_changes: 0, quick_rule_failures: 0,
          full_scope_executed: true, full_conclusion: "new_errors", full_label: "全量发现新错误",
          combined_conclusion: "new_errors", combined_label: "全量发现新错误（精简通过但原表失败）", full_pass: false,
          other_diff_keys: ["1;T:6:P00001"], full_extra_changes: 1, full_rule_failures: 0, original_available: true,
        };
      }
      if (body.mode === "quick" || !originalAvailable) {
        return {
          case_id: "s1_case", candidate_key: "fixed_c", candidate_label: "全修复 C（sample-c）", mode: body.mode,
          quick_conclusion: "quick_pass", quick_label: "快速通过", quick_positives_passed: true, quick_extra_changes: 0, quick_rule_failures: 0,
          full_scope_executed: false, full_conclusion: "missing_original", full_label: "原件缺失（全量未运行）",
          combined_conclusion: "quick_pass_only", combined_label: "快速通过（全量未运行）", full_pass: false,
          other_diff_keys: [], full_extra_changes: 0, full_rule_failures: 0, original_available: false,
          missing_original_hint: "原件缺失，已允许精简快速验证；重新绑定原件后可执行全量验证",
        };
      }
      return {
        case_id: "s1_case", candidate_key: "fixed_c", candidate_label: "全修复 C（sample-c）", mode: "full",
        quick_conclusion: "quick_pass", quick_label: "快速通过", quick_positives_passed: true, quick_extra_changes: 0, quick_rule_failures: 0,
        full_scope_executed: true, full_conclusion: "full_item_pass", full_label: "全量对照通过",
        combined_conclusion: "full_pass", combined_label: "完整回归通过", full_pass: true,
        other_diff_keys: [], full_extra_changes: 0, full_rule_failures: 0, original_available: true,
      };
    }
    throw new Error(operation);
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  const openTrial = [...host.querySelectorAll("button")].find(b => b.textContent === "试用案例与修复");
  await act(async () => { openTrial?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const saveBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "保存已复验案例");
  await act(async () => { saveBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const selects = host.querySelectorAll(".case-verify-bar select");
  const candidateSelect = selects[1] as HTMLSelectElement;
  const fullBtn = () => [...host.querySelectorAll("button")].find(b => b.textContent === "完整修复验证");
  const quickBtn = () => [...host.querySelectorAll("button")].find(b => b.textContent === "精简快速验证");

  // B -> 原问题仍在
  await act(async () => {
    candidateSelect.value = "defect_b";
    candidateSelect.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await act(async () => { fullBtn()?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".verify-combined")?.textContent).toContain("原问题仍在");

  // 局部修复 C -> 精简通过但全量新错误并显示其他差异
  await act(async () => {
    candidateSelect.value = "partial_c";
    candidateSelect.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await act(async () => { fullBtn()?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".verify-quick")?.textContent).toContain("快速通过");
  expect(host.querySelector(".verify-full")?.textContent).toContain("全量发现新错误");
  expect(host.querySelector(".verify-other-diffs")?.textContent).toContain("P00001");

  // 全修复 C -> 完整回归通过
  await act(async () => {
    candidateSelect.value = "fixed_c";
    candidateSelect.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await act(async () => { fullBtn()?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".verify-combined")?.textContent).toContain("完整回归通过");

  // 模拟缺原件 -> 引导重新绑定，快速通过不出现“完整通过”/“完整回归通过”
  const clearBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "模拟原件缺失");
  await act(async () => { clearBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".case-missing-hint")?.textContent).toContain("重新绑定原件");
  await act(async () => { quickBtn()?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const resultText = host.querySelector(".case-verify-result")?.textContent ?? "";
  expect(resultText).toContain("快速通过（全量未运行）");
  expect(resultText).not.toContain("完整通过");
  expect(resultText).not.toContain("完整回归通过");
  act(() => root.unmount());
});

it("D6-12: 历史报告展示范围与遮盖提示、冲突拒覆盖、换目录重导两份可读、缺制品不可复跑", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const exported: { report_id: string; run_id: string; dir_label: string; file_stem: string; includes_raw_values: boolean; masking_applied: boolean; has_html: boolean; has_json: boolean; generated_at: string }[] = [];
  let missing = false;
  vi.mocked(dispatch).mockImplementation(async (operation, params) => {
    if (operation === "start_case_trial")
      return { project_id: "prj_rep", name: "报告试用", mode: "dual_import" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_case_library") {
      return {
        cases: [], candidates: [], original_available: true, has_trial_original_backup: true,
        can_save_verified: true, readonly: false,
      };
    }
    if (operation === "load_report_center") {
      return {
        runs: [{
          run_id: "run_s1", mode: "dual_import", status: "completed", outcome: "diffs_found",
          baseline_label: "sample-a", candidate_label: "sample-b", total_diff_items: 5,
          missing_count: missing ? 1 : 0, replayable: !missing,
          replay_label: missing ? "制品缺失，不可复跑" : "制品完整，可复跑",
        }],
        selected_run_id: "run_s1",
        detail: {
          run_id: "run_s1", mode: "dual_import", status: "completed", outcome: "diffs_found",
          total_diff_items: 5, shown_diff_items: 5, truncated: false,
          unexecuted_steps: [], limitations: [],
          missing_artifacts: missing ? [{ kind: "diffs_db", id: "runs/run_s1/diffs.sqlite", label: "缺失差异库制品（runs/run_s1/diffs.sqlite）", detail: "仅保留运行清单摘要，无法展示完整明细或复跑" }] : [],
          has_missing_artifacts: missing, replayable: !missing,
          replay_label: missing ? "制品缺失，不可复跑（仅可查看摘要）" : "制品完整，可复跑",
          masked_items: ["敏感业务键（使用报告内临时编号 key_0001 等）", "字段原值（默认以 [MASKED] 遮盖）"],
          sensitive_attachment_warning: "默认导出仅包含脱敏后的离线 HTML 与 JSON 摘要，不含原附件与原值；若需包含字段原值须单独显式确认。",
        },
        exported_reports: exported,
        trial: true,
      };
    }
    if (operation === "export_report") {
      const body = params as { slot?: string; file_stem?: string };
      const dirLabel = `exports/${body.slot ?? "export_a"}`;
      const stem = body.file_stem ?? "s1_report";
      if (exported.some(item => item.dir_label === dirLabel && item.file_stem === stem)) {
        throw new Error("目标报告文件已存在，拒绝覆盖以保护历史原件");
      }
      const id = `rpt_${exported.length + 1}`;
      exported.push({
        report_id: id, run_id: "run_s1", dir_label: dirLabel, file_stem: stem,
        includes_raw_values: false, masking_applied: true, has_html: true, has_json: true, generated_at: "2026-12-25T00:00:00Z",
      });
      return { report_id: id, dir_label: dirLabel, file_stem: stem, masking_applied: true, contains_attachments: false };
    }
    if (operation === "open_local_report_summary") {
      const id = (params as { report_id: string }).report_id;
      const hit = exported.find(item => item.report_id === id)!;
      return {
        report_id: id, dir_label: hit.dir_label, file_stem: hit.file_stem, run_id: "run_s1",
        mode: "dual_import", outcome: "diffs_found", masking_applied: true, includes_raw_values: false,
        total_diff_items: 5, shown_diff_items: 5, json_digest: `sha256:${id}`, html_readable: true,
      };
    }
    if (operation === "simulate_missing_artifact") {
      missing = true;
      return { removed: "runs/run_s1/diffs.sqlite" };
    }
    throw new Error(operation);
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  const openTrial = [...host.querySelectorAll("button")].find(b => b.textContent === "试用案例与修复");
  await act(async () => { openTrial?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const openReport = [...host.querySelectorAll("button")].find(b => b.textContent === "历史报告与导出");
  await act(async () => { openReport?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".report-sensitive-warning")?.textContent).toContain("不含原附件与原值");
  expect(host.querySelector(".report-masked")?.textContent).toContain("默认遮盖");

  const exportBtn = () => [...host.querySelectorAll("button")].find(b => b.textContent === "导出离线报告");
  await act(async () => { exportBtn()?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".exported-reports")?.textContent).toContain("exports/export_a/s1_report");

  // 重复导出同目录触发冲突保护
  await act(async () => { exportBtn()?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("拒绝覆盖");

  // 换目录槽位重导后两份均可读
  const slotInput = host.querySelector(".report-export-bar input") as HTMLInputElement;
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  await act(async () => {
    setValue?.call(slotInput, "export_b");
    slotInput.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => { exportBtn()?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const openBtns = [...host.querySelectorAll(".exported-reports button")];
  expect(openBtns).toHaveLength(2);
  await act(async () => { openBtns[0].dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".local-report-summary")?.textContent).toContain("exports/export_a");
  await act(async () => { openBtns[1].dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".local-report-summary")?.textContent).toContain("exports/export_b");

  // 模拟缺制品 -> 定位缺失制品且不显示“可复跑”
  const simMissing = [...host.querySelectorAll("button")].find(b => b.textContent === "模拟差异制品缺失");
  await act(async () => { simMissing?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".report-missing")?.textContent).toContain("缺失差异库制品");
  const replayText = host.querySelector(".report-replay")?.textContent ?? "";
  expect(replayText).toContain("不可复跑");
  expect(replayText).not.toContain("制品完整，可复跑");
  act(() => root.unmount());
});

it("D6-14: 错误提示自动定位焦点且差异行支持复制长货号", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.mocked(dispatch).mockImplementation(async (operation) => {
    if (operation === "start_snapshot_diff_trial")
      return { project_id: "prj_a11y", name: "无障碍试用", mode: "snapshot_only" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_diff_workbench") {
      return {
        run_id: "run_a11y",
        mode: "snapshot_only",
        page_size: 2,
        total_matched: 1,
        has_more: false,
        items: [{
          diff_id: "long_1",
          kind: "missing",
          kind_label: "缺失",
          key: "000012345678901234567890",
          left_label: "长货号原值",
          right_label: "无记录",
          selected: true,
        }],
        selected_ids: ["long_1"],
        selected_count: 1,
        hidden_count: 0,
        replay_allowed: false,
        snapshot_blocks_replay: true,
      };
    }
    if (operation === "start_replay") throw new Error("快照模式不能启动重放");
    throw new Error(operation);
  });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(<App />));
  const trial = [...host.querySelectorAll("button")].find(b => b.textContent === "试用快照差异");
  await act(async () => { trial?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const copyBtn = host.querySelector(".copy-sku") as HTMLButtonElement;
  await act(async () => { copyBtn.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector('.diff-workbench [role="note"]')?.textContent).toContain("已复制货号 000012345678901234567890");
  const replay = [...host.querySelectorAll("button")].find(b => b.textContent === "启动重放");
  await act(async () => { replay?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const alertEl = host.querySelector('[role="alert"]');
  expect(alertEl?.textContent).toContain("快照模式不能启动重放");
  expect(document.activeElement).toBe(alertEl);
  act(() => root.unmount());
  host.remove();
});

it("D7-04 脱敏副本预览展示保护列、剩余敏感类别、复验导出与扩展禁用退化", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  let extensionEnabled = true;
  vi.mocked(dispatch).mockImplementation(async (operation, params) => {
    if (operation === "start_trial")
      return { project_id: "prj_san", name: "脱敏测试", mode: "dual_import" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_sanitize_center" || operation === "toggle_share_extension") {
      if (operation === "toggle_share_extension") {
        extensionEnabled = Boolean((params as { enabled?: boolean })?.enabled);
      }
      return {
        ready: true,
        run_id: "run_s1",
        extension_enabled: extensionEnabled,
        sample_file_name: "final.csv",
        preview: {
          policy: {
            columns: [
              { input_column: "sku", canonical_name: "sku", classification: "protected", impact_explanation: "业务键禁止替换" },
              { input_column: "product_name", canonical_name: "product_name", classification: "replaceable", impact_explanation: "非关键列可替换" },
            ],
            replaceable_columns: ["product_name"],
            protected_columns: ["sku"],
            unknown_columns: [],
          },
          anonymization_disclaimer: "不能宣称已完全匿名，禁止自动外发",
          network_transmission_enabled: false,
        },
        exports: [],
        network_transmission_enabled: false,
        claims_full_anonymization: false,
      };
    }
    if (operation === "preview_sanitize_selection") {
      const cols = (params as { columns?: string[] })?.columns ?? [];
      if (cols.includes("sku")) throw new Error("所选列被依赖保护拦截：sku（protected）：业务键");
      return {
        run_id: "run_s1",
        preview: {
          selection_preview: {
            selected_columns: cols,
            remaining_columns: [
              { input_column: "sku", classification: "protected", category_label: "业务键原值", reason: "用于对齐" },
            ],
            anonymization_disclaimer: "不能宣称已完全匿名",
          },
        },
      };
    }
    if (operation === "export_sanitized_copy") {
      const degraded = !extensionEnabled;
      const entry = {
        export_id: degraded ? "san_v1" : "san_ok",
        extension_enabled: extensionEnabled,
        degraded_to_v1_summary: degraded,
        reproducible_copy_ready: !degraded,
        copy_usability_label: degraded ? "分享增强扩展已禁用：仅导出 V1 默认脱敏摘要" : "可重放有效副本（两轮稳定命中）",
        attachment_scope: degraded ? "v1_summary_only" : "sanitized_copy_and_summary",
        exported_files: degraded
          ? [{ file_name: "share_bundle.json", kind: "v1_summary_json", sha256: "sha256:v1" }]
          : [{ file_name: "share_bundle_sanitized.csv", kind: "sanitized_copy_csv", sha256: "sha256:c1" }],
        anonymization_disclaimer: "不能宣称已完全匿名",
        network_transmission_enabled: false,
        claims_full_anonymization: false,
        mapping_exported: false,
      };
      return { export: entry, exports: [entry], extension_enabled: extensionEnabled };
    }
    throw new Error(operation);
  });

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(<App />));

  await act(async () => {
    host.querySelector("button")?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  const openBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "脱敏副本与分享");
  await act(async () => { openBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".sanitize-center")?.textContent).toContain("不能宣称已完全匿名");

  // 选中可替换列 product_name 并预演剩余敏感类别 + 导出
  const boxes = [...host.querySelectorAll(".sanitize-columns input[type='checkbox']")] as HTMLInputElement[];
  await act(async () => { boxes[1].click(); });
  const prevBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "预演剩余敏感类别");
  await act(async () => { prevBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".sanitize-remaining")?.textContent).toContain("未替换列 sku");

  const expBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "复验并独立导出");
  await act(async () => { expBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".sanitize-exports")?.textContent).toContain("可重放有效副本");

  // 关闭分享增强扩展并再次导出，验证退化为 V1 无样本摘要
  const toggleBox = host.querySelector(".sanitize-center input[type='checkbox']") as HTMLInputElement;
  await act(async () => { toggleBox.click(); });
  await act(async () => { expBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector(".sanitize-exports")?.textContent).toContain("v1_summary_only");

  act(() => root.unmount());
  host.remove();
});

it("根据系统语言自动默认显示英文或中文（非中文系统回退英文）", () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

  // 1. 英文系统 -> 默认英文
  mockNavigatorLocale("en-US", ["en-US", "en"]);
  const enHost = document.createElement("div");
  const enRoot = createRoot(enHost);
  act(() => enRoot.render(<App />));
  expect(enHost.querySelector('[role="status"]')?.textContent).toBe("No project opened");
  expect(document.documentElement.lang).toBe("en");
  expect(document.title).toContain("Cross-Version Data Diff");
  expect([...enHost.querySelectorAll("button")].map(b => b.textContent)).toContain("Trial Sample");
  expect([...enHost.querySelectorAll("button")].map(b => b.textContent)).toContain("Settings");
  act(() => enRoot.unmount());

  // 2. 其他非中文系统（如法语）-> 默认英文
  mockNavigatorLocale("fr-FR", ["fr-FR"]);
  const frHost = document.createElement("div");
  const frRoot = createRoot(frHost);
  act(() => frRoot.render(<App />));
  expect(frHost.querySelector('[role="status"]')?.textContent).toBe("No project opened");
  act(() => frRoot.unmount());

  // 3. 繁体中文系统 -> 默认中文
  mockNavigatorLocale("zh-TW", ["zh-TW"]);
  const twHost = document.createElement("div");
  const twRoot = createRoot(twHost);
  act(() => twRoot.render(<App />));
  expect(twHost.querySelector('[role="status"]')?.textContent).toBe("尚未打开项目");
  expect(document.documentElement.lang).toBe("zh-CN");
  act(() => twRoot.unmount());
});

it("在设置中可自由切换中英文与跟随系统，实时生效并持久化保存", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  mockNavigatorLocale("zh-CN", ["zh-CN"]);
  vi.mocked(dispatch).mockImplementation(async operation => {
    if (operation === "start_trial")
      return { project_id: "prj_trial", name: "试用示例", mode: "snapshot_only" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    throw new Error(operation);
  });

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(<App />));

  // 打开欢迎页设置并切换为英文
  const openSettingsBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "设置");
  expect(openSettingsBtn).toBeTruthy();
  act(() => { openSettingsBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const dialog = host.querySelector('[role="dialog"]');
  expect(dialog?.textContent).toContain("界面语言");

  const enRadio = host.querySelector('input[name="app-locale"][value="en-US"]') as HTMLInputElement;
  expect(enRadio).toBeTruthy();
  act(() => { enRadio.click(); });
  expect(host.querySelector('[role="status"]')?.textContent).toBe("No project opened");
  expect(window.localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("en-US");
  expect(document.documentElement.lang).toBe("en");

  // 按 Escape 关闭设置弹窗
  act(() => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
  expect(host.querySelector('[role="dialog"]')).toBeNull();

  // 重新挂载验证持久化记住英文
  act(() => root.unmount());
  const root2 = createRoot(host);
  act(() => root2.render(<App />));
  expect(host.querySelector('[role="status"]')?.textContent).toBe("No project opened");

  // 打开试用项目后在工作台顶栏设置中切回“跟随系统”（zh-CN）
  const trialBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "Trial Sample");
  await act(async () => { trialBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  expect(host.querySelector('[role="status"]')?.textContent).toContain("Opened Trial Sample");
  expect(host.querySelector(".history h2")?.textContent).toBe("Run History");

  const topSettings = [...host.querySelectorAll("button")].find(b => b.textContent === "Settings");
  act(() => { topSettings?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  const sysRadio = host.querySelector('input[name="app-locale"][value="system"]') as HTMLInputElement;
  act(() => { sysRadio.click(); });
  expect(window.localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("system");
  expect(host.querySelector('[role="status"]')?.textContent).toContain("已打开 试用示例");
  expect(host.querySelector(".history h2")?.textContent).toBe("运行历史");

  act(() => root2.unmount());
  host.remove();
});

it("左侧工作流导航各项均可点击并自动打开对应面板", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.mocked(dispatch).mockImplementation(async operation => {
    if (operation === "start_trial")
      return { project_id: "prj_trial", name: "试用示例", mode: "snapshot_only" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_run_center")
      return { mode: "snapshot_only", left: null, right: null, recycle: "没有活动任务" };
    if (operation === "list_reduce_runs") return { runs: [] };
    if (operation === "load_case_library")
      return {
        cases: [],
        candidates: [],
        original_available: false,
        has_trial_original_backup: false,
        can_save_verified: false,
        readonly: false,
      };
    if (operation === "load_report_center")
      return { runs: [], exported_reports: [], trial: true };
    if (operation === "load_sanitize_center")
      return {
        ready: false,
        extension_enabled: true,
        reason: "请先冻结目标",
        exports: [],
        network_transmission_enabled: false,
        claims_full_anonymization: false,
      };
    if (operation === "load_diff_workbench")
      throw new Error("尚未完成比较，不能打开差异工作台");
    throw new Error(operation);
  });

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(<App />));

  await act(async () => {
    host.querySelector("button")?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });

  const clickNav = async (label: string) => {
    const link = [...host.querySelectorAll(".sidebar-nav a")].find(a => a.textContent?.includes(label));
    expect(link, `missing sidebar link: ${label}`).toBeTruthy();
    await act(async () => { link?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  };

  await clickNav("运行中心");
  expect(host.querySelector(".run-center")).toBeTruthy();

  await clickNav("约简与恢复");
  expect(host.querySelector(".reduce-history")).toBeTruthy();

  await clickNav("案例与修复");
  expect(host.querySelector(".case-library")).toBeTruthy();

  await clickNav("历史报告");
  expect(host.querySelector(".report-center")).toBeTruthy();

  await clickNav("脱敏与分享");
  expect(host.querySelector(".sanitize-center")).toBeTruthy();

  await clickNav("差异工作台");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("尚未完成比较，不能打开差异工作台");

  act(() => root.unmount());
  host.remove();
});

it("英文模式下所有面板与后端提示均完整英文呈现，无中文残留", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  mockNavigatorLocale("en-US", ["en-US", "en"]);
  vi.mocked(dispatch).mockImplementation(async operation => {
    if (operation === "start_trial")
      return { project_id: "prj_trial", name: "试用示例", mode: "snapshot_only" };
    if (operation === "query_history") return [];
    if (operation === "load_rule_editor") return ruleEditor();
    if (operation === "load_run_center")
      return {
        mode: "dual_import",
        left: { alias: "sample-a", revision: 1, fingerprint: "sha256:a", reusable: false, block_reason: "版本被替换，阻止复用" },
        right: null,
        recycle: "没有活动任务",
      };
    if (operation === "list_reduce_runs") return { runs: [] };
    if (operation === "load_case_library")
      return {
        cases: [{ case_id: "s1_case", valid: true, positive_count: 2, forbidden_count: 2 }],
        candidates: [
          { key: "defect_b", label: "缺陷版 B（sample-b）", alias: "sample-b", fingerprint: "sha256:b" },
          { key: "fixed_c", label: "全修复 C（sample-c）", alias: "sample-c", fingerprint: "sha256:c" },
        ],
        original_available: false,
        has_trial_original_backup: false,
        missing_original_hint: "原件缺失或未绑定，请重新绑定原件；当前仍可执行精简样本快速验证",
        can_save_verified: false,
        readonly: false,
      };
    if (operation === "load_report_center")
      return {
        runs: [{
          run_id: "run_1",
          mode: "dual_import",
          status: "completed",
          outcome: "unapproved_differences",
          baseline_label: "左",
          candidate_label: "右",
          total_diff_items: 2,
          missing_count: 0,
          replayable: true,
          replay_label: "制品完整，可复跑",
        }],
        selected_run_id: "run_1",
        detail: {
          run_id: "run_1",
          mode: "dual_import",
          status: "completed",
          outcome: "unapproved_differences",
          total_diff_items: 2,
          shown_diff_items: 2,
          truncated: false,
          unexecuted_steps: [],
          limitations: [],
          missing_artifacts: [],
          has_missing_artifacts: false,
          replayable: true,
          replay_label: "制品完整，可复跑",
          masked_items: ["敏感业务键（使用报告内临时编号 key_0001 等）", "字段原值（默认以 [MASKED] 遮盖）"],
          sensitive_attachment_warning: "默认导出仅包含脱敏后的离线 HTML 与 JSON 摘要，不含原附件与原值；若需包含字段原值须单独显式确认。",
        },
        exported_reports: [],
        trial: true,
      };
    if (operation === "load_sanitize_center")
      return {
        ready: false,
        extension_enabled: true,
        reason: "请先在差异工作台冻结目标并完成约简或准备双导入运行，再预览可替换列与脱敏副本导出。",
        exports: [],
        network_transmission_enabled: false,
        claims_full_anonymization: false,
      };
    if (operation === "load_diff_workbench")
      throw new Error("尚未完成比较，不能打开差异工作台");
    throw new Error(operation);
  });

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(<App />));

  const trialBtn = [...host.querySelectorAll("button")].find(b => b.textContent === "Trial Sample");
  await act(async () => { trialBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });

  const clickNav = async (label: string) => {
    const link = [...host.querySelectorAll(".sidebar-nav a")].find(a => a.textContent?.includes(label));
    expect(link, `missing sidebar link: ${label}`).toBeTruthy();
    await act(async () => { link?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  };

  await clickNav("Run Center");
  await clickNav("Reduction & Recovery");
  await clickNav("Cases & Fix Check");
  await clickNav("Reports & Export");
  await clickNav("Sanitize & Share");
  await clickNav("Diff Workbench");

  // 断言整个打开后的工作台文本中不含任何残留中文字符
  const visibleText = host.textContent ?? "";
  expect(visibleText).toContain("Original input file is missing or unbound");
  expect(visibleText).toContain("Freeze a diff target in Diff Workbench");
  expect(visibleText).toContain("Cannot open Diff Workbench before a comparison run completes");
  expect(visibleText).toContain("Defect Version B (sample-b)");
  expect(visibleText).not.toMatch(/[\u4e00-\u9fff]/);

  act(() => root.unmount());
  host.remove();
});
