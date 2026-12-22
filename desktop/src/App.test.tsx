// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { App } from "./App";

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
