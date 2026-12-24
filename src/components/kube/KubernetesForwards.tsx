import { useI18n } from "../../lib/i18n";
import { useEffect, useRef, useState } from "react";
import { Cable, Copy, ExternalLink, Pencil, Play, Plus, RefreshCw, Square, Trash2 } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubeForward, KubeScope } from "../../lib/kube";
import { Select } from "../Select";

type CreateTargetKind = "pod" | "service" | "deployment";

interface ForwardCandidate {
  value: string;
  label: string;
  name: string;
  uid: string;
  namespace: string;
  defaultPort?: number;
}

async function openForwardInBrowser(localPort: number, remotePort?: number) {
  const httpsPorts = new Set([443, 6443, 8443, 9443]);
  const scheme = remotePort && httpsPorts.has(remotePort) ? "https" : "http";
  const url = `${scheme}://127.0.0.1:${localPort}`;
  try {
    const opener = await import("@tauri-apps/plugin-opener");
    if (typeof opener.openUrl === "function") {
      await opener.openUrl(url);
      return;
    }
  } catch {
    // Fallback to browser window.open when running outside Tauri or in tests
  }
  window.open?.(url, "_blank", "noopener,noreferrer");
}

export function KubernetesForwards({
  scope,
  describe,
}: {
  scope: KubeScope;
  describe: (row: KubeForward) => string;
}) {
  const { t } = useI18n();
  const [rows, setRows] = useState<KubeForward[]>();
  const [pending, setPending] = useState<number>();
  const [batchStarting, setBatchStarting] = useState(false);
  const [revision, reload] = useState(0);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [readError, setReadError] = useState("");
  const [allClusters, setAllClusters] = useState(false);
  const [editing, setEditing] = useState<{ id: number; local: string; remote: string }>();

  // Inline "+ 新建转发" state
  const [creating, setCreating] = useState(false);
  const [targetKind, setTargetKind] = useState<CreateTargetKind>("service");
  const [candidates, setCandidates] = useState<ForwardCandidate[]>([]);
  const [candidatesLoading, setCandidatesLoading] = useState(false);
  const [selectedCandidate, setSelectedCandidate] = useState("");
  const [customTargetName, setCustomTargetName] = useState("");
  const [createLocalPort, setCreateLocalPort] = useState("0");
  const [createRemotePort, setCreateRemotePort] = useState("80");
  const [createBusy, setCreateBusy] = useState(false);
  const [rebindIds, setRebindIds] = useState<number[]>([]);

  const busy = useRef(false);
  const request = useRef(0);
  const candidateSeq = useRef(0);
  const scopeRef = useRef(scope);
  scopeRef.current = scope;
  const scopeKey = JSON.stringify([
    scope.context,
    scope.namespace,
    scope.profile ?? "",
    scope.connectionId ?? "",
  ]);

  const shown = rows?.filter(
    (row) =>
      allClusters ||
      (row.context === scope.context &&
        (row.profile ?? undefined) === scope.profile &&
        row.connectionId === scope.connectionId),
  );
  const stoppedShown = shown?.filter((row) => !row.active) ?? [];

  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      const ticket = ++request.current;
      try {
        const next = await ipc.kubePortForwards();
        if (active && ticket === request.current) {
          setRows(next);
          setReadError("");
        }
      } catch (reason) {
        if (active && ticket === request.current) setReadError(String(reason));
      } finally {
        if (active) timer = setTimeout(() => void read(), 2000);
      }
    }
    void read();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [revision]);

  useEffect(() => {
    if (!creating || !scope.context) return;
    let active = true;
    const seq = ++candidateSeq.current;
    setCandidatesLoading(true);
    setCandidates([]);
    setSelectedCandidate("");
    void (async () => {
      try {
        const currentScope = scopeRef.current;
        let list: ForwardCandidate[] = [];
        if (targetKind === "pod") {
          const page = await ipc.kubePods(currentScope);
          list = page.items
            .filter((p) => p.phase === "Running")
            .map((p) => ({
              value: `${p.namespace}/${p.name}/${p.uid}`,
              label: `${p.namespace ? `${p.namespace}/` : ""}${p.name}`,
              name: p.name,
              uid: p.uid,
              namespace: p.namespace || currentScope.namespace,
            }));
        } else if (targetKind === "service") {
          const page = await ipc.kubeResources(currentScope, "services");
          list = page.items.map((svc) => {
            const port = Number(/(\d+)\/TCP/.exec(svc.columns[2] ?? "")?.[1]) || undefined;
            return {
              value: `${svc.namespace}/${svc.name}/${svc.uid}`,
              label: `${svc.namespace ? `${svc.namespace}/` : ""}${svc.name}${port ? ` (:${port})` : ""}`,
              name: svc.name,
              uid: svc.uid,
              namespace: svc.namespace || currentScope.namespace,
              defaultPort: port,
            };
          });
        } else {
          const page = await ipc.kubeDeployments(currentScope);
          list = page.items.map((dep) => ({
            value: `${dep.namespace}/${dep.name}/${dep.uid}`,
            label: `${dep.namespace ? `${dep.namespace}/` : ""}${dep.name} (${dep.ready}/${dep.desired})`,
            name: dep.name,
            uid: dep.uid,
            namespace: dep.namespace || currentScope.namespace,
          }));
        }
        if (!active || seq !== candidateSeq.current) return;
        setCandidates(list);
        if (list.length > 0) {
          setSelectedCandidate(list[0].value);
          if (list[0].defaultPort) setCreateRemotePort(String(list[0].defaultPort));
        }
      } catch {
        if (active && seq === candidateSeq.current) setCandidates([]);
      } finally {
        if (active && seq === candidateSeq.current) setCandidatesLoading(false);
      }
    })();
    return () => {
      active = false;
    };
  }, [creating, targetKind, scopeKey]);

  async function change(row: KubeForward, action: "stop" | "start" | "remove") {
    if (busy.current) return;
    busy.current = true;
    request.current++;
    setPending(row.id);
    setNotice("");
    setError("");
    try {
      if (action === "stop") {
        await ipc.kubePortForwardStop(row.id);
        setNotice("转发已停止，配置已保留。");
      } else if (action === "remove") {
        await ipc.kubePortForwardRemove(row.id);
        if (editing?.id === row.id) setEditing(undefined);
        setNotice("转发配置已移除。");
      } else {
        const draft = editing?.id === row.id ? editing : undefined;
        await ipc.kubePortForwardRestart(
          row.id,
          draft ? Number(draft.local) : row.localPort,
          draft ? Number(draft.remote) : row.remotePort,
        );
        setEditing(undefined);
        setNotice("端口转发已启动。");
      }
    } catch (reason) {
      setError(String(reason));
    } finally {
      request.current++;
      reload((value) => value + 1);
      setPending(undefined);
      busy.current = false;
    }
  }

  async function startAllStopped() {
    if (busy.current || !stoppedShown.length) return;
    busy.current = true;
    request.current++;
    setBatchStarting(true);
    setNotice("");
    setError("");
    let started = 0;
    const failures: string[] = [];
    try {
      for (const row of stoppedShown) {
        try {
          await ipc.kubePortForwardRestart(row.id, row.localPort, row.remotePort);
          started++;
        } catch (reason) {
          failures.push(`${row.target}: ${String(reason)}`);
        }
      }
      if (started > 0) setNotice(`已启动 ${started} 条端口转发。`);
      if (failures.length > 0) setError(`部分转发启动失败：${failures.join("；")}`);
    } finally {
      request.current++;
      reload((value) => value + 1);
      setBatchStarting(false);
      busy.current = false;
    }
  }

  async function handleCreateSubmit(event: React.FormEvent) {
    event.preventDefault();
    if (createBusy || !valid(createLocalPort, 0) || !valid(createRemotePort, 1)) return;
    const picked = candidates.find((c) => c.value === selectedCandidate);
    const targetName = picked?.name ?? customTargetName.trim();
    if (!targetName) return;
    const targetNs = picked?.namespace || scope.namespace || "default";
    setCreateBusy(true);
    setError("");
    setNotice("");
    try {
      const targetScope: KubeScope = { ...scope, namespace: targetNs };
      let created: KubeForward;
      if (targetKind === "deployment") {
        created = await ipc.kubePortForward(
          targetScope,
          { name: targetName, uid: picked?.uid ?? "" },
          Number(createLocalPort) || 0,
          Number(createRemotePort),
          false,
          "deployment",
        );
        setRebindIds((prev) => (prev.includes(created.id) ? prev : [...prev, created.id]));
      } else {
        created = await ipc.kubePortForward(
          targetScope,
          { name: targetName, uid: picked?.uid ?? "" },
          Number(createLocalPort) || 0,
          Number(createRemotePort),
          targetKind === "service",
        );
      }
      setNotice(`已建立端口转发 127.0.0.1:${created.localPort} → ${created.remotePort}/TCP`);
      setCreating(false);
      setCustomTargetName("");
      request.current++;
      reload((v) => v + 1);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setCreateBusy(false);
    }
  }

  const valid = (value: string, min: number) =>
    /^\d{1,5}$/.test(value) && Number(value) >= min && Number(value) <= 65535;
  const anyBusy = pending !== undefined || batchStarting || createBusy;

  return (
    <section aria-label="端口转发管理" className="@container text-xs">
      <header className="flex flex-wrap items-center gap-2 border-b border-edge px-4 py-2.5">
        <Cable size={15} className="text-accent" />
        <h3 className="font-semibold">端口转发</h3>
        {!!shown?.length && (
          <span className="whitespace-nowrap tabular-nums text-weak">
            {t("kube.forward.running", {
              active: shown.filter((row) => row.active).length,
              total: shown.length,
            })}
          </span>
        )}
        <label className="ml-auto flex items-center gap-1.5 text-weak">
          <input
            type="checkbox"
            checked={allClusters}
            onChange={(event) => setAllClusters(event.target.checked)}
          />
          显示所有集群
        </label>
        <button
          type="button"
          className={`toolbar-button ${creating ? "bg-accent/15 text-accent" : "text-accent"}`}
          aria-expanded={creating}
          disabled={anyBusy}
          onClick={() => setCreating((v) => !v)}
        >
          <Plus size={14} aria-hidden="true" />
          新建转发
        </button>
        {stoppedShown.length > 0 && (
          <button
            type="button"
            className="toolbar-button text-ok"
            disabled={anyBusy}
            onClick={() => void startAllStopped()}
          >
            <Play size={13} aria-hidden="true" />
            {batchStarting ? "启动中…" : `全部启动 (${stoppedShown.length})`}
          </button>
        )}
        <button type="button" className="toolbar-button" onClick={() => reload((value) => value + 1)}>
          <RefreshCw size={14} />
          刷新
        </button>
      </header>

      {creating && (
        <form
          aria-label="新建端口转发表单"
          onSubmit={(event) => void handleCreateSubmit(event)}
          className="grid grid-cols-2 items-end gap-2.5 border-b border-edge px-4 py-3 @min-[490px]:grid-cols-[12rem_minmax(0,1fr)] @min-[746px]:grid-cols-[12rem_minmax(0,1fr)_7rem_7rem]"
        >
          <label className="col-span-full grid min-w-0 gap-1 @min-[490px]:col-span-1">
            <span className="text-[11px] text-weak">目标类型</span>
            <Select
              aria-label="转发目标类型"
              value={targetKind}
              disabled={createBusy}
              onValueChange={(value) => setTargetKind(value as CreateTargetKind)}
              options={[
                { value: "service", label: "Service（自动重绑）" },
                { value: "pod", label: "Pod" },
                { value: "deployment", label: "Deployment（自动重绑）" },
              ]}
            />
          </label>
          <label className="col-span-full grid min-w-0 gap-1 @min-[490px]:col-span-1">
            <span className="text-[11px] text-weak">
              目标资源 {candidatesLoading ? "（加载中…）" : `(${candidates.length})`}
            </span>
            {candidates.length > 0 ? (
              <Select
                aria-label="转发目标资源"
                searchLabel="搜索目标资源"
                value={selectedCandidate}
                disabled={createBusy}
                onValueChange={(value) => {
                  setSelectedCandidate(value);
                  const hit = candidates.find((c) => c.value === value);
                  if (hit?.defaultPort) setCreateRemotePort(String(hit.defaultPort));
                }}
                options={candidates.map((c) => ({ value: c.value, label: c.label }))}
              />
            ) : (
              <input
                aria-label="自定义目标名称"
                value={customTargetName}
                onChange={(e) => setCustomTargetName(e.currentTarget.value)}
                placeholder={`输入 ${targetKind} 名称`}
                disabled={createBusy}
                className="h-8 min-w-0 rounded border border-edge bg-raised px-2 font-mono text-xs outline-none focus:border-accent"
              />
            )}
          </label>
          <label className="grid gap-1">
            <span className="text-[11px] text-weak">目标端口</span>
            <input
              aria-label="新建目标端口"
              type="number"
              min={1}
              max={65535}
              required
              value={createRemotePort}
              disabled={createBusy}
              onChange={(e) => setCreateRemotePort(e.currentTarget.value)}
              className="h-8 w-full min-w-0 rounded border border-edge bg-raised px-2 font-mono text-xs"
            />
          </label>
          <label className="grid gap-1">
            <span className="text-[11px] text-weak">本机端口 (0 自动)</span>
            <input
              aria-label="新建本机端口"
              type="number"
              min={0}
              max={65535}
              required
              value={createLocalPort}
              disabled={createBusy}
              onChange={(e) => setCreateLocalPort(e.currentTarget.value)}
              className="h-8 w-full min-w-0 rounded border border-edge bg-raised px-2 font-mono text-xs"
            />
          </label>
          <div className="col-span-full flex flex-wrap items-center justify-end gap-2">
            <button
              type="submit"
              className="toolbar-button bg-accent/15 text-accent"
              disabled={
                createBusy ||
                !valid(createLocalPort, 0) ||
                !valid(createRemotePort, 1) ||
                (!selectedCandidate && !customTargetName.trim())
              }
            >
              <Play size={13} aria-hidden="true" />
              {createBusy ? "启动中…" : "创建并启动"}
            </button>
            <button
              type="button"
              className="toolbar-button"
              disabled={createBusy}
              onClick={() => setCreating(false)}
            >
              取消
            </button>
          </div>
        </form>
      )}

      {!!shown?.length && (
        <p className="border-b border-edge px-4 py-2 text-[11px] text-weak">
          {t("kube.forward.restartHint")}
        </p>
      )}
      {notice && (
        <p role="status" className="px-4 py-2 text-ok">
          {notice}
        </p>
      )}
      {(error || readError) && (
        <p role="alert" className="break-words px-4 py-2 text-danger">
          {error || readError}
        </p>
      )}
      {!rows && !error && !readError && (
        <p className="p-4 text-weak" role="status">
          读取端口转发…
        </p>
      )}
      {!creating && shown?.length === 0 && (
        <p className="p-4 text-weak">
          {rows?.length ? t("kube.forward.noInCluster") : t("kube.forward.empty")}
        </p>
      )}
      <ul className="divide-y divide-edge">
        {shown?.map((row) => {
          const connection = describe(row);
          const autoRebind = row.service || rebindIds.includes(row.id);
          return (
            <li key={row.id} className="flex flex-wrap items-center gap-3 px-4 py-3">
              <div className="min-w-32 flex-1 break-all">
                <div className="flex flex-wrap items-center gap-1.5">
                  <p className="font-medium">
                    {row.service ? "Service" : "Pod"} · {row.namespace}/{row.target}
                  </p>
                  {autoRebind && (
                    <span
                      className="rounded border border-accent/35 bg-accent/10 px-1.5 py-0.5 text-[10px] font-medium text-accent"
                      title="Service / Deployment 目标支持 Pod 重建后自动重绑"
                    >
                      自动重绑
                    </span>
                  )}
                </div>
                <p className="mt-1 truncate text-weak" title={connection}>
                  {connection}
                </p>
              </div>
              <span className={row.active ? "text-ok" : "text-weak"}>{row.active ? "运行中" : "已停止"}</span>
              <p className="break-all font-mono select-text">
                127.0.0.1:{row.localPort} → {row.remotePort}/TCP
              </p>
              <div className="ml-auto flex gap-1">
                {row.active && (
                  <button
                    type="button"
                    className="toolbar-button text-accent"
                    title={`在浏览器打开 http://127.0.0.1:${row.localPort}`}
                    aria-label={`在浏览器打开端口 ${row.localPort}`}
                    onClick={() => void openForwardInBrowser(row.localPort, row.remotePort)}
                  >
                    <ExternalLink size={13} aria-hidden="true" />
                    打开
                  </button>
                )}
                <button
                  type="button"
                  className="toolbar-button"
                  title="复制本地地址"
                  aria-label={`复制端口 ${row.localPort} 地址`}
                  onClick={() =>
                    void navigator.clipboard.writeText(`127.0.0.1:${row.localPort}`).then(
                      () => setNotice("本地地址已复制。"),
                      (reason) => setError(String(reason)),
                    )
                  }
                >
                  <Copy size={14} />
                </button>
                {row.active ? (
                  <button
                    type="button"
                    className="toolbar-button text-danger"
                    disabled={anyBusy}
                    onClick={() => void change(row, "stop")}
                    aria-label={`停止转发 ${row.localPort}`}
                  >
                    <Square size={13} />
                    停止
                  </button>
                ) : (
                  <>
                    <button
                      type="button"
                      className="toolbar-button text-accent"
                      disabled={anyBusy || editing?.id === row.id}
                      onClick={() => void change(row, "start")}
                      aria-label={`启动转发 ${row.localPort}`}
                    >
                      <Play size={13} />
                      启动
                    </button>
                    <button
                      type="button"
                      className="toolbar-button"
                      disabled={anyBusy}
                      onClick={() =>
                        setEditing({
                          id: row.id,
                          local: String(row.localPort),
                          remote: String(row.remotePort),
                        })
                      }
                      aria-label={`调整转发 ${row.localPort} 端口`}
                    >
                      <Pencil size={13} />
                    </button>
                    <button
                      type="button"
                      className="toolbar-button text-danger"
                      disabled={anyBusy}
                      onClick={() => void change(row, "remove")}
                      aria-label={`移除转发 ${row.localPort} 配置`}
                    >
                      <Trash2 size={13} />
                    </button>
                  </>
                )}
              </div>
              {!row.active && editing?.id === row.id && (
                <form
                  className="flex w-full flex-wrap items-end gap-3 border-t border-edge pt-3"
                  onSubmit={(event) => {
                    event.preventDefault();
                    if (valid(editing.local, 0) && valid(editing.remote, 1)) void change(row, "start");
                  }}
                >
                  <label className="grid gap-1 text-weak">
                    本机端口（0 为自动分配）
                    <input
                      type="number"
                      min={0}
                      max={65535}
                      required
                      value={editing.local}
                      disabled={anyBusy}
                      className="w-44 rounded border border-edge bg-raised px-2 py-1.5 text-inherit"
                      onChange={(event) => setEditing({ ...editing, local: event.target.value })}
                    />
                  </label>
                  <label className="grid gap-1 text-weak">
                    目标 TCP 端口
                    <input
                      type="number"
                      min={1}
                      max={65535}
                      required
                      value={editing.remote}
                      disabled={anyBusy}
                      className="w-36 rounded border border-edge bg-raised px-2 py-1.5 text-inherit"
                      onChange={(event) => setEditing({ ...editing, remote: event.target.value })}
                    />
                  </label>
                  <button
                    type="submit"
                    className="toolbar-button text-accent"
                    disabled={anyBusy || !valid(editing.local, 0) || !valid(editing.remote, 1)}
                  >
                    <Play size={13} />
                    保存并启动
                  </button>
                  <button
                    type="button"
                    className="toolbar-button"
                    disabled={anyBusy}
                    onClick={() => setEditing(undefined)}
                  >
                    取消
                  </button>
                </form>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
