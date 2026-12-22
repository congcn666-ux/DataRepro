import { expect, it, vi } from "vitest";
import { RunFeed, type Progress } from "./progress";

const event = (seq: number, code?: number, run_id = "a"): Progress => ({
  protocol: { major: 1, minor: 0 }, run_id, seq, timestamp_utc: "2026-12-22T00:00:00Z",
  stage: "test", event: code === undefined ? "started" : "terminal", payload: { exit_code: code },
});

it("交错通知隔离，重复事件不重放，缺号按页补读", async () => {
  const seen: number[] = [];
  const fail = vi.fn();
  const feed = new RunFeed("a", e => seen.push(e.seq), fail, async (_, after) => ({
    run_id: "a", last_seq: 3, terminal: true, events: [after === 1 ? event(2) : event(3, 3)],
  }));
  const other = new RunFeed("b", vi.fn(), fail);
  await Promise.all([feed.receive(event(1)), other.receive(event(1, 0, "b")),
    feed.receive(event(1, 0, "b")), feed.receive(event(1)), feed.receive(event(3, 3))]);
  expect(seen).toEqual([1, 2, 3]);
  expect(other.exitCode).toBe(0);
  expect(feed.exitCode).toBe(3);
  expect(fail).not.toHaveBeenCalled();
});

it("通道静默不代表成功，按游标恢复取消终态", async () => {
  vi.useFakeTimers();
  const read = vi.fn(async (_op: string, after: number) => ({
    run_id: "a", last_seq: after + 1, terminal: after > 0,
    events: [after ? event(2, 4) : event(1)],
  }));
  const feed = new RunFeed("a", vi.fn(), vi.fn(), read);
  try {
    await feed.subscribe();
    expect(feed.exitCode).toBeUndefined();
    await vi.advanceTimersByTimeAsync(2000);
    expect(feed.exitCode).toBe(4);
    expect(read.mock.calls.map(([op, after]) => [op, after])).toEqual([["subscribe", 0], ["status", 1]]);
  } finally { feed.close(); vi.useRealTimers(); }
});

it("持久记录缺页或无效终态不能报告通过", async () => {
  for (const events of [[], [event(1, 9)]]) {
    const fail = vi.fn();
    const feed = new RunFeed("a", vi.fn(), fail, async () =>
      ({ run_id: "a", last_seq: 1, terminal: true, events }));
    await feed.subscribe();
    expect(fail).toHaveBeenCalledOnce();
    expect(feed.exitCode).toBeUndefined();
  }
});
