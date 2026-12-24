import { useCallback, useEffect, useRef, useState } from "react";
import { ChevronDown, ChevronRight, Database, Plus, RefreshCw, Trash2 } from "lucide-react";
import { ipc, type HelmRepo } from "../../lib/ipc";
import { useToastStore } from "../../stores/toast";

export function KubeHelmRepoManager({ onReposChanged }: { onReposChanged?: () => void }) {
  const [open, setOpen] = useState(false);
  const [repos, setRepos] = useState<HelmRepo[]>([]);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const requestSeqRef = useRef(0);
  const mountedRef = useRef(true);
  const pushToast = useToastStore((s) => s.push);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const loadRepos = useCallback(async () => {
    const seq = ++requestSeqRef.current;
    setLoading(true);
    setError("");
    try {
      const list = await ipc.helmRepoList();
      if (mountedRef.current && seq === requestSeqRef.current) {
        setRepos(Array.isArray(list) ? list : []);
      }
    } catch (reason) {
      if (mountedRef.current && seq === requestSeqRef.current) {
        setError(String(reason));
      }
    } finally {
      if (mountedRef.current && seq === requestSeqRef.current) {
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    if (open) void loadRepos();
  }, [open, loadRepos]);

  async function handleAdd(event: React.FormEvent) {
    event.preventDefault();
    const trimmedName = name.trim();
    const trimmedUrl = url.trim();
    if (!trimmedName || !trimmedUrl) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const output = await ipc.helmRepoAdd(trimmedName, trimmedUrl);
      if (!mountedRef.current) return;
      setNotice(output || `已添加 Helm 仓库 ${trimmedName}`);
      pushToast("success", `已添加 Helm 仓库 ${trimmedName}`);
      setName("");
      setUrl("");
      setAdding(false);
      await loadRepos();
      onReposChanged?.();
    } catch (reason) {
      if (mountedRef.current) setError(String(reason));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleUpdateAll() {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const output = await ipc.helmRepoUpdate();
      if (!mountedRef.current) return;
      const summary = output?.split("\n").filter(Boolean).pop() || "Helm 仓库索引已更新";
      setNotice(summary);
      pushToast("success", "Helm 仓库索引更新完成");
      await loadRepos();
      onReposChanged?.();
    } catch (reason) {
      if (mountedRef.current) setError(String(reason));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleRemove(repoName: string) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const output = await ipc.helmRepoRemove(repoName);
      if (!mountedRef.current) return;
      setConfirmRemove(null);
      setNotice(output || `已移除 Helm 仓库 ${repoName}`);
      pushToast("success", `已移除 Helm 仓库 ${repoName}`);
      await loadRepos();
      onReposChanged?.();
    } catch (reason) {
      if (mountedRef.current) setError(String(reason));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  return (
    <section aria-label="Helm 仓库管理" className="border-b border-edge bg-sidebar/60 px-4 py-2 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen((v) => !v)}
          className="inline-flex items-center gap-1.5 font-medium text-neutral-100 hover:text-accent"
        >
          {open ? (
            <ChevronDown size={13} aria-hidden="true" />
          ) : (
            <ChevronRight size={13} aria-hidden="true" />
          )}
          <Database size={13} className="text-accent" aria-hidden="true" />
          <span>Helm 仓库管理</span>
          {open && (
            <span className="rounded bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak">
              {repos.length}
            </span>
          )}
        </button>
        {open && (
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              className="toolbar-button text-accent"
              disabled={busy}
              onClick={() => setAdding((v) => !v)}
            >
              <Plus size={13} aria-hidden="true" />
              添加仓库
            </button>
            <button
              type="button"
              className="toolbar-button"
              disabled={busy || loading}
              onClick={() => void handleUpdateAll()}
            >
              <RefreshCw size={13} className={busy ? "animate-spin" : ""} aria-hidden="true" />
              更新索引
            </button>
          </div>
        )}
      </div>

      {open && (
        <div className="mt-2.5 space-y-2">
          {adding && (
            <form
              onSubmit={(event) => void handleAdd(event)}
              className="flex flex-wrap items-end gap-2 rounded border border-edge bg-panel p-2.5"
            >
              <label className="grid gap-1">
                <span className="text-[11px] text-weak">仓库名称</span>
                <input
                  aria-label="Helm 仓库名称"
                  value={name}
                  onChange={(e) => setName(e.currentTarget.value)}
                  placeholder="例如 bitnami"
                  required
                  disabled={busy}
                  className="h-7 w-40 rounded border border-edge bg-raised px-2 font-mono text-xs outline-none focus:border-accent"
                />
              </label>
              <label className="grid min-w-0 flex-1 basis-56 gap-1">
                <span className="text-[11px] text-weak">仓库 URL</span>
                <input
                  aria-label="Helm 仓库地址"
                  value={url}
                  onChange={(e) => setUrl(e.currentTarget.value)}
                  placeholder="https://charts.bitnami.com/bitnami"
                  required
                  disabled={busy}
                  className="h-7 min-w-0 rounded border border-edge bg-raised px-2 font-mono text-xs outline-none focus:border-accent"
                />
              </label>
              <button
                type="submit"
                className="toolbar-button bg-accent/15 text-accent"
                disabled={busy || !name.trim() || !url.trim()}
              >
                {busy ? "添加中…" : "确认添加"}
              </button>
              <button
                type="button"
                className="toolbar-button"
                disabled={busy}
                onClick={() => setAdding(false)}
              >
                取消
              </button>
            </form>
          )}

          {error && (
            <p role="alert" className="break-words text-danger">
              {error}
            </p>
          )}
          {notice && (
            <p role="status" className="break-words text-ok">
              {notice}
            </p>
          )}

          {loading && !repos.length ? (
            <p className="text-weak">正在读取 Helm 仓库列表…</p>
          ) : repos.length === 0 ? (
            <p className="text-weak">
              尚未配置本机 Helm 仓库，可点击“添加仓库”或在安装时直接使用 oci:// 地址。
            </p>
          ) : (
            <ul className="divide-y divide-edge rounded border border-edge bg-panel">
              {repos.map((repo) => (
                <li key={repo.name} className="flex flex-wrap items-center justify-between gap-2 px-3 py-1.5">
                  <div className="min-w-0 flex-1">
                    <span className="font-mono font-medium text-neutral-100">{repo.name}</span>
                    <span className="ml-2 break-all font-mono text-[11px] text-weak">{repo.url}</span>
                  </div>
                  {confirmRemove === repo.name ? (
                    <div className="flex shrink-0 items-center gap-1">
                      <span className="text-[11px] text-warn">确认移除？</span>
                      <button
                        type="button"
                        className="toolbar-button text-danger"
                        disabled={busy}
                        onClick={() => void handleRemove(repo.name)}
                      >
                        确认移除
                      </button>
                      <button
                        type="button"
                        className="toolbar-button"
                        disabled={busy}
                        onClick={() => setConfirmRemove(null)}
                      >
                        取消
                      </button>
                    </div>
                  ) : (
                    <button
                      type="button"
                      className="toolbar-button shrink-0 text-danger"
                      aria-label={`移除仓库 ${repo.name}`}
                      disabled={busy}
                      onClick={() => setConfirmRemove(repo.name)}
                    >
                      <Trash2 size={12} aria-hidden="true" />
                      移除
                    </button>
                  )}
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </section>
  );
}
