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

export async function smoke() {
  const [a, b] = await Promise.all([probe(), probe()]);
  if (a === b) throw new Error("运行 ID 冲突");
  document.documentElement.dataset.ipc = "ok";
}
