import { useState } from "react";
import { dispatch } from "./progress";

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

const modeLabel = (mode?: string) =>
  mode === "dual_import" ? "双导入" : mode === "snapshot_only" ? "双快照" : "";

export function App() {
  const [status, setStatus] = useState("尚未打开项目");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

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
  }

  return (
    <main>
      <svg viewBox="0 0 88 72" width="88" height="72" aria-hidden="true">
        <path fill="#233d66" d="M4 4h36v12H4zM4 23h36v12H4zM4 42h36v12H4z" />
        <path fill="#008174" d="M48 4h36v12H48zM48 42h36v12H48zM48 60h36v12H48z" />
        <path fill="none" stroke="#008174" strokeWidth="2" strokeDasharray="4 3"
          d="M49 24h34v10H49z" />
      </svg>
      <h1>DataRepro</h1>
      <p role="status">{status}</p>
      {error ? <p role="alert">{error}</p> : null}
      <div className="actions">
        <button disabled={busy} onClick={() => run(async () => {
          show(await dispatch<ProjectMeta>("start_trial", {}), "试用");
        })}>试用示例</button>
        <button disabled={busy} onClick={() => run(async () => {
          const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
          show(await dispatch<ProjectMeta>("create_project", {
            dir_id: dir.dir_id, name: dir.dir_name, mode: "snapshot_only",
          }));
        })}>双快照</button>
        <button disabled={busy} onClick={() => run(async () => {
          const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
          show(await dispatch<ProjectMeta>("create_project", {
            dir_id: dir.dir_id, name: dir.dir_name, mode: "dual_import",
          }));
        })}>双导入</button>
        <button disabled={busy} onClick={() => run(async () => {
          const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
          await dispatch<ProjectMeta>("open_project", { dir_id: dir.dir_id, readonly: false });
          show(await dispatch<ProjectStatus>("project_status", {}));
        })}>打开项目</button>
        <button disabled={busy} onClick={() => run(async () => {
          const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
          await dispatch<ProjectMeta>("open_project", { dir_id: dir.dir_id, readonly: true });
          show(await dispatch<ProjectStatus>("project_status", {}));
        })}>只读打开</button>
      </div>
    </main>
  );
}
