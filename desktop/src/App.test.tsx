// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { App } from "./App";
import { dispatch } from "./progress";

vi.mock("./progress", () => ({ dispatch: vi.fn() }));

it("启动时显示空项目状态，关闭后释放内容", () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<App />));
  expect(host.querySelector("h1")?.textContent).toBe("DataRepro");
  expect(host.querySelector('[role="status"]')?.textContent).toBe("尚未打开项目");
  expect([...host.querySelectorAll("button")].map(button => button.textContent)).toEqual([
    "试用示例", "双快照", "双导入", "打开项目", "只读打开",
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
