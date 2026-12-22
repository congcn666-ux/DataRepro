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

const modeLabel = (mode?: string) =>
  mode === "dual_import" ? "双导入" : mode === "snapshot_only" ? "双快照" : "";

export function App() {
  const [status, setStatus] = useState("尚未打开项目");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [opened, setOpened] = useState(false);
  const [readonly, setReadonly] = useState(false);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [version, setVersion] = useState("");
  const [includeArchived, setIncludeArchived] = useState(false);
  const [selected, setSelected] = useState("");
  const [notice, setNotice] = useState("");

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
    setOpened(true);
    setReadonly(Boolean("readonly" in meta && meta.readonly));
  }

  async function loadHistory(nextVersion = version, archived = includeArchived) {
    const rows = await dispatch<HistoryEntry[]>("query_history", {
      ...(nextVersion.trim() ? { version_label: nextVersion.trim() } : {}),
      include_archived: archived,
    });
    setHistory(rows);
    setSelected(current => rows.some(row => row.run_id === current) ? current : (rows[0]?.run_id ?? ""));
  }

  async function openAndLoad(meta: ProjectMeta | ProjectStatus, extra = "") {
    show(meta, extra);
    setNotice("");
    await loadHistory("", false);
    setVersion("");
    setIncludeArchived(false);
  }

  const current = history.find(row => row.run_id === selected);

  return (
    <main className={opened ? "opened" : undefined}>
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
          await openAndLoad(await dispatch<ProjectMeta>("start_trial", {}), "试用");
        })}>试用示例</button>
        <button disabled={busy} onClick={() => run(async () => {
          const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
          await openAndLoad(await dispatch<ProjectMeta>("create_project", {
            dir_id: dir.dir_id, name: dir.dir_name, mode: "snapshot_only",
          }));
        })}>双快照</button>
        <button disabled={busy} onClick={() => run(async () => {
          const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
          await openAndLoad(await dispatch<ProjectMeta>("create_project", {
            dir_id: dir.dir_id, name: dir.dir_name, mode: "dual_import",
          }));
        })}>双导入</button>
        <button disabled={busy} onClick={() => run(async () => {
          const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
          await dispatch<ProjectMeta>("open_project", { dir_id: dir.dir_id, readonly: false });
          await openAndLoad(await dispatch<ProjectStatus>("project_status", {}));
        })}>打开项目</button>
        <button disabled={busy} onClick={() => run(async () => {
          const dir = await dispatch<{ dir_id: string; dir_name: string }>("pick_project_dir", {});
          await dispatch<ProjectMeta>("open_project", { dir_id: dir.dir_id, readonly: true });
          await openAndLoad(await dispatch<ProjectStatus>("project_status", {}));
        })}>只读打开</button>
      </div>
      {opened ? (
        <section className="history" aria-label="运行历史">
          <h2>运行历史</h2>
          <form className="filters" onSubmit={event => {
            event.preventDefault();
            void run(() => loadHistory());
          }}>
            <label>
              版本
              <input value={version} onChange={event => setVersion(event.target.value)} />
            </label>
            <label>
              <input type="checkbox" checked={includeArchived}
                onChange={event => setIncludeArchived(event.target.checked)} />
              包含已归档
            </label>
            <button disabled={busy} type="submit">筛选历史</button>
          </form>
          {history.length === 0 ? <p>没有匹配的运行</p> : (
            <ul>
              {history.map(row => (
                <li key={row.run_id}>
                  <label>
                    <input type="radio" name="run" checked={selected === row.run_id}
                      onChange={() => setSelected(row.run_id)} />
                    {row.baseline_label} / {row.candidate_label} · {row.status} · {row.outcome}
                    {row.archived ? " · 已归档" : ""}
                    {row.missing_inputs.length ? ` · 缺失附件 ${row.missing_inputs.length}` : ""}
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
                ? `已复制 ${cloned.source_run_id}，需重选 ${cloned.expired_input_ids.length} 个附件`
                : `已复制 ${cloned.source_run_id}，历史未改`);
            })}>复制运行</button>
            <button disabled={busy || readonly || !selected} onClick={() => run(async () => {
              await dispatch("archive_run", { run_id: selected });
              await loadHistory();
              setNotice("已归档所选运行");
            })}>归档运行</button>
            <button disabled={busy || !selected} onClick={() => run(async () => {
              const preview = await dispatch<CleanupPreview>("preview_cleanup", {
                action: "archive_run", run_id: selected,
              });
              setNotice(preview.blocked
                ? (preview.block_reason ?? "清理被阻止")
                : preview.deletes_files
                  ? `清理将删除文件，可回收 ${preview.reclaimable_bytes} 字节`
                  : "归档预览不删除文件");
            })}>预览清理</button>
          </div>
          {current?.missing_inputs.map(inputId => (
            <button key={inputId} disabled={busy || readonly} onClick={() => run(async () => {
              const file = await dispatch<{ artifact_id: string; file_name: string }>("pick_input", {});
              await dispatch("rebind_input", { input_id: inputId, artifact_id: file.artifact_id });
              await loadHistory();
              setNotice(`已重新绑定 ${file.file_name}`);
            })}>重新选择附件</button>
          ))}
          {notice ? <p role="note">{notice}</p> : null}
        </section>
      ) : null}
    </main>
  );
}
