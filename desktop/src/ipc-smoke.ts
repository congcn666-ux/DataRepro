import { Channel, invoke } from "@tauri-apps/api/core";
import { dispatch, RunFeed, type Progress } from "./progress";

async function probe() {
  const messages: Progress[] = [];
  const result = await dispatch<{ run_id: string }>("engine_info", {}, e => messages.push(e));
  for (let i = 0; i < 100 && messages.length < 2; i++)
    await new Promise(resolve => setTimeout(resolve, 50));
  if (messages.length !== 2 || messages.some((e, i) =>
    e.run_id !== result.run_id || e.seq !== i + 1 || e.protocol.major !== 1) ||
    messages[1].event !== "terminal" || messages[1].payload.exit_code !== 0)
    throw new Error("通道事件关联失败");
  const replay: Progress[] = [];
  const feed = new RunFeed(result.run_id, e => replay.push(e), console.error);
  await feed.subscribe();
  feed.close();
  if (feed.exitCode !== 0 || replay.length !== 2 ||
      replay.some((e, i) => e.seq !== messages[i].seq || e.timestamp_utc !== messages[i].timestamp_utc))
    throw new Error("进度重订阅失败");
  return result.run_id;
}

async function inspectSelected() {
  const request_id = "smoke-inspect";
  const channel = new Channel<{ request_id: string; event: Progress }>(() => {});
  const response = await invoke<{
    request_id: string; command: string; ok: boolean; summary: string; data?: { run_id: string };
  }>("smoke_inspect", { channel });
  if (response.request_id !== request_id || response.command !== "inspect" || !response.ok || !response.data)
    throw new Error(response.summary || "窗口检查未能启动");
  const feed = new RunFeed(response.data.run_id, () => {}, error => { throw error; });
  await feed.subscribe();
  for (let i = 0; i < 100 && feed.exitCode === undefined; i++) {
    await new Promise(resolve => setTimeout(resolve, 50));
    await feed.refresh();
  }
  feed.close();
  if (feed.exitCode !== 0) throw new Error("窗口检查未成功结束");
  const result = await dispatch<{ scanned_rows: number; column_count: number }>(
    "inspect_result", { run_id: response.data.run_id });
  if (result.scanned_rows !== 10 || result.column_count !== 6)
    throw new Error("窗口检查摘要与 S0 不符");
}

export async function smoke() {
  const [a, b] = await Promise.all([probe(), probe()]);
  if (a === b) throw new Error("运行 ID 冲突");
  await inspectSelected();
  document.documentElement.dataset.ipc = "ok";
}
