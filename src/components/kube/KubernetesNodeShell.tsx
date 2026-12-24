import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Channel } from "@tauri-apps/api/core";
import { TerminalSquare } from "lucide-react";
import type { KubeNodeShellPreview, KubeNodeShellStatus, KubePodRef, KubeScope } from "../../lib/kube";
import { ipc } from "../../lib/ipc";
import { readClusterPrefs, saveClusterPrefs } from "../../lib/kubeClusterPrefs";
import { Select } from "../Select";
import type { KubeNodeShellTransfer } from "../../lib/kubeWorkspace";
import { ContainerTerminal, TerminalMove, type TerminalDock } from "./KubernetesToolDock";

export function KubernetesNodeShell({
  scope,
  target,
  onJob,
  handoff,
  nodeShell,
  initialImage,
  onView,
  onHandoff,
  onMove,
  moving,
  shouldCloseTerminal,
}: {
  scope: KubeScope;
  target: KubePodRef;
  onJob: (job: KubePodRef & { namespace: string }) => void;
  nodeShell?: KubeNodeShellTransfer;
  initialImage?: string;
  onView?: (view: { namespace: string; image: string }) => void;
} & TerminalDock) {
  const [namespaces, setNamespaces] = useState<string[]>([]);
  const [namespace, setNamespace] = useState(scope.namespace || "default");
  const [image, setImage] = useState(
    nodeShell?.image ??
      initialImage ??
      readClusterPrefs(scope).nodeShellImage ??
      "docker.io/library/alpine:3.22",
  );
  useLayoutEffect(() => {
    onView?.({ namespace, image });
  }, [namespace, image, onView]);
  const [preview, setPreview] = useState<KubeNodeShellPreview>();
  const [accepted, setAccepted] = useState<number>();
  const [status, setStatus] = useState<KubeNodeShellStatus | undefined>(
    handoff && nodeShell
      ? {
          ...nodeShell.job,
          namespace: scope.namespace,
          phase: "connected",
          message: "正在接收原节点终端…",
        }
      : undefined,
  );
  const [transfer, setTransfer] = useState(handoff);
  const [sid, setSid] = useState<string>();
  const [moveError, setMoveError] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [namespaceRevision, setNamespaceRevision] = useState(0);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const { context, profile, connectionId } = scope;
  useEffect(() => {
    let active = true;
    void ipc.kubeNamespaces({ context, profile, connectionId, namespace: "" }).then(
      (values) => {
        if (active) setNamespaces(values);
      },
      (reason) => {
        if (active) setError(String(reason));
      },
    );
    return () => {
      active = false;
    };
  }, [context, profile, connectionId, namespaceRevision]);
  const start = useCallback(
    (sid: string) => {
      const channel = new Channel<KubeNodeShellStatus>();
      channel.onmessage = (value) => {
        if (mounted.current) setStatus(value);
      };
      return ipc.kubeNodeShellStart(accepted!, sid, channel);
    },
    [accepted],
  );
  async function prepare() {
    setBusy(true);
    setError("");
    setPreview(undefined);
    try {
      const result = await ipc.kubeNodeShellPrepare({ ...scope, namespace }, target, image.trim());
      saveClusterPrefs(scope, { nodeShellImage: image.trim() });
      if (mounted.current) setPreview(result);
    } catch (reason) {
      if (mounted.current) setError(String(reason));
    } finally {
      if (mounted.current) setBusy(false);
    }
  }
  const ended = status?.phase === "closed" || status?.phase === "cleanupFailed";
  return (
    <section className="flex h-full min-h-0 flex-col bg-panel text-xs" aria-label="节点 Shell">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-edge px-3 py-2">
        <TerminalSquare size={14} aria-hidden="true" />
        <strong className="break-all">{target.name}</strong>
        <span className="break-all text-weak">主机 Shell · {accepted || transfer ? namespace : "Linux"}</span>
        {status && (
          <p
            role="status"
            className={`min-w-0 flex-1 basis-64 break-words ${status.phase === "cleanupFailed" ? "text-warn" : "text-weak"}`}
          >
            {status.message}
          </p>
        )}
        {status?.uid && status.phase !== "closed" && (
          <button
            className="toolbar-button"
            onClick={() => onJob({ name: status.name, uid: status.uid, namespace: status.namespace })}
          >
            查看辅助任务
          </button>
        )}
        {onMove && (accepted || transfer) && (
          <TerminalMove
            disabled={!sid || !!moving || ended}
            onChoose={(destination) => {
              if (!sid) return;
              setMoveError("");
              void onMove(sid, destination).catch((reason) => setMoveError(String(reason)));
            }}
          />
        )}
      </div>
      {error && (
        <p role="alert" className="break-words px-3 py-2 text-danger">
          {error}
        </p>
      )}
      {moveError && (
        <p role="alert" className="break-words px-3 py-2 text-danger">
          {moveError}
        </p>
      )}
      {!accepted && !transfer ? (
        <div className="min-h-0 overflow-auto p-3">
          <p className="mb-3 text-weak">
            将在所选命名空间创建特权辅助任务，进入此节点的主机命名空间。终端内的命令具有主机 root
            权限。关闭会话会清理任务；意外退出时任务最多运行 30 分钟，结束后由集群回收。
          </p>
          <div className="flex flex-wrap items-end gap-3">
            <button
              className="toolbar-button"
              disabled={busy}
              onClick={() => {
                setError("");
                setNamespaceRevision((value) => value + 1);
              }}
            >
              刷新命名空间
            </button>
            <label className="grid gap-1">
              命名空间
              <Select
                aria-label="节点 Shell 命名空间"
                value={namespace}
                options={namespaces.map((value) => ({ value, label: value }))}
                onValueChange={(value) => {
                  setNamespace(value);
                  setPreview(undefined);
                }}
                searchLabel="搜索命名空间"
                disabled={busy}
              />
            </label>
            <label className="grid min-w-0 flex-1 basis-64 gap-1">
              辅助镜像
              <input
                aria-label="节点 Shell 镜像"
                className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5"
                value={image}
                disabled={busy}
                onChange={(event) => {
                  setImage(event.target.value);
                  setPreview(undefined);
                }}
              />
            </label>
            <button
              className="toolbar-button"
              disabled={busy || !namespaces.includes(namespace) || !image.trim()}
              onClick={() => void prepare()}
            >
              {busy ? "检查中…" : "预览并检查权限"}
            </button>
          </div>
          {preview && (
            <div className="mt-3">
              <p className="mb-2 text-weak">
                服务端试运行通过 · {namespace} / {preview.name} · 预览有效期 2 分钟
              </p>
              <details className="mb-3">
                <summary className="cursor-pointer text-accent">查看将创建的资源</summary>
                <pre className="mt-2 max-h-48 overflow-auto whitespace-pre bg-canvas p-2 font-mono select-text">
                  {preview.manifest}
                </pre>
              </details>
              <button
                className="toolbar-button text-accent"
                onClick={() => {
                  setError("");
                  setAccepted(preview.id);
                }}
              >
                创建特权任务并连接
              </button>
            </div>
          )}
        </div>
      ) : (
        <>
          <ContainerTerminal
            prefix="kube"
            start={start}
            label="节点终端"
            onStartError={(reason) => {
              setError(reason);
            }}
            handoff={transfer}
            onHandoff={(reason) => {
              if (!reason)
                setStatus((previous) =>
                  previous?.phase === "connected"
                    ? { ...previous, message: "已接收原节点终端；沿用原会话的 30 分钟期限。" }
                    : previous,
                );
              onHandoff?.(reason);
            }}
            onSession={setSid}
            shouldCloseTerminal={shouldCloseTerminal}
            onNodeShellStatus={setStatus}
          />
          {(ended || (error && !status)) && (
            <div className="shrink-0 border-t border-edge px-3 py-1.5">
              <button
                className="toolbar-button"
                onClick={() => {
                  setTransfer(undefined);
                  setAccepted(undefined);
                  setPreview(undefined);
                  setStatus(undefined);
                  setError("");
                  setMoveError("");
                }}
              >
                重新检查并连接
              </button>
            </div>
          )}
        </>
      )}
    </section>
  );
}
