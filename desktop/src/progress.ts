import { Channel, invoke } from "@tauri-apps/api/core";

type Version = { major: number; minor: number };
export type Progress = {
  protocol: Version;
  run_id: string;
  seq: number;
  event: string;
  stage: string;
  timestamp_utc: string;
  payload: { exit_code?: number };
};
type Message = { request_id: string; event: Progress };
export type Page = { run_id: string; last_seq: number; terminal: boolean; events: Progress[] };
type Response<T> = {
  protocol: Version; request_id: string; command: string; ok: boolean; summary: string; data?: T;
};

export async function dispatch<T>(
  operation: string,
  params: object,
  receive?: (event: Progress) => void,
): Promise<T> {
  const request_id = crypto.randomUUID();
  const channel = new Channel<Message>((message) => {
    if (message.request_id === request_id) receive?.(message.event);
  });
  const response = await invoke<Response<T>>("dispatch", {
    req: { protocol: 1, request_id, operation, params }, channel,
  });
  if (response.request_id !== request_id || response.protocol.major !== 1 || response.command !== operation)
    throw new Error("命令响应不匹配");
  if (!response.ok || !response.data) throw new Error(response.summary);
  return response.data;
}

type Read = (op: "subscribe" | "status", after: number, receive: (event: Progress) => void) => Promise<Page>;

export class RunFeed {
  private cursor = 0;
  private stopped = false;
  private queue = Promise.resolve();
  private timer?: ReturnType<typeof setTimeout>;
  private readonly read: Read;
  private result?: number;
  get exitCode() { return this.result; }
  get after() { return this.cursor; }

  constructor(
    private readonly run: string,
    private readonly apply: (event: Progress) => void,
    private readonly fail: (error: unknown) => void,
    read?: Read,
  ) {
    this.read = read ?? ((op, after, receive) =>
      dispatch<Page>(op, { run_id: run, after, limit: 100 }, receive));
  }

  close() {
    this.stopped = true;
    clearTimeout(this.timer);
  }

  private accept(event: Progress) {
    if (event.protocol.major !== 1 || event.run_id !== this.run ||
        !Number.isSafeInteger(event.seq) || event.seq !== this.cursor + 1)
      throw new Error("进度序号或运行标识异常");
    if (event.event === "terminal") {
      const code = event.payload.exit_code;
      if (code === undefined || !Number.isInteger(code) || code < 0 || code > 4)
        throw new Error("终态缺少有效退出码");
      this.result = code;
      this.close();
    }
    this.cursor = event.seq;
    this.apply(event);
  }

  private async sync(subscribe: boolean) {
    while (!this.stopped) {
      const page = await this.read(subscribe ? "subscribe" : "status", this.cursor,
        event => { void this.receive(event); });
      if (this.stopped) return;
      if (page.run_id !== this.run || !Number.isSafeInteger(page.last_seq) ||
          page.last_seq < this.cursor || page.events.length > 100 ||
          (!page.events.length && page.last_seq > this.cursor))
        throw new Error("进度页不连续");
      for (const event of page.events) {
        if (event.seq > page.last_seq ||
            (event.event === "terminal") !== (page.terminal && event.seq === page.last_seq))
          throw new Error("终态与持久记录不符");
        this.accept(event);
      }
      if (this.cursor === page.last_seq) return;
      subscribe = false;
    }
  }

  private enqueue(work: () => Promise<void>) {
    this.queue = this.queue.then(async () => {
      if (this.stopped) return;
      clearTimeout(this.timer);
      await work();
      // Channel 关闭或最后一个通知丢失时，仍从本机记录核对终态。
      if (!this.stopped) this.timer = setTimeout(() => void this.refresh(), 2000);
    }).catch(error => { this.close(); this.fail(error); });
    return this.queue;
  }

  subscribe() { return this.enqueue(() => this.sync(true)); }
  refresh() { return this.enqueue(() => this.sync(false)); }

  receive(event: Progress) {
    return this.enqueue(async () => {
      if (event.run_id !== this.run || event.seq <= this.cursor) return;
      if (event.seq !== this.cursor + 1) {
        await this.sync(false);
        if (event.seq > this.cursor) throw new Error("事件尚未持久化");
      } else this.accept(event);
    });
  }
}
