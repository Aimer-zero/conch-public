import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ScrollText, X } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../../lib/ipc";
import { useDialog } from "../../lib/useDialog";
import type { KubeScope } from "../../lib/kube";
import { kubeWindowId, type SharedLogTime } from "../../lib/kubeWorkspace";
import { Select } from "../Select";

export function useSharedLogTime(enabled: boolean) {
  const [time, setTime] = useState<SharedLogTime>();
  const read = useRef<(acknowledged?: number) => void>(() => {});
  const dismissed = useRef(-1);
  useEffect(() => {
    if (!enabled) return;
    const id = kubeWindowId();
    let active = true;
    let revision = 0;
    let dispose: (() => void) | undefined;
    const refresh = (acknowledged?: number) => {
      const request = ++revision;
      void ipc
        .kubeSharedLogTime(acknowledged)
        .then((next) => {
          if (active && revision === request) setTime(next && next.id > dismissed.current ? next : undefined);
        })
        .catch(() => {});
    };
    read.current = refresh;
    void listen("kube-log-time-shared", () => refresh(), { target: id ? `kube-view-${id}` : "main" })
      .then((unlisten) => {
        if (active) {
          dispose = unlisten;
          refresh();
        } else unlisten();
      })
      .catch(() => {
        if (active) refresh();
      });
    return () => {
      active = false;
      dispose?.();
    };
  }, [enabled]);

  function dismiss(id: number) {
    dismissed.current = Math.max(dismissed.current, id);
    setTime((current) => (current?.id === id ? undefined : current));
    read.current(id);
  }

  return { time, dismiss };
}

export function KubernetesSharedLogTime({
  time,
  target,
  matching,
  disabled,
  onQuery,
  onSelect,
  onChooseScope,
  onDismiss,
}: {
  time: SharedLogTime;
  target?: { cluster: string; namespace: string; name: string };
  matching: boolean;
  disabled: boolean;
  onQuery: () => void;
  onSelect?: () => void;
  onChooseScope?: () => void;
  onDismiss: () => void;
}) {
  const action = matching ? "查询同名资源" : time.keyword ? "用此时段和关键词查询" : "用此时段查日志";
  const destination = target && `${target.cluster} / ${target.namespace} / ${target.name}`;
  return (
    <div
      role="group"
      aria-label="收到日志查询"
      className="flex shrink-0 flex-wrap items-center gap-x-2 gap-y-1 border-b border-edge bg-sidebar px-3 py-1.5 text-xs"
    >
      <ScrollText size={14} className="shrink-0 text-accent" aria-hidden="true" />
      <span role="status" className="min-w-0 flex-1 break-words text-weak">
        <span className="font-medium text-neutral-100">收到日志查询</span>
        {" · "}
        {new Date(time.since).toLocaleString()} 至 {new Date(time.before).toLocaleString()}
        {time.mode && <span className="ml-2">{time.mode === "loki" ? "长期日志 · Loki" : "节点保留"}</span>}
        {time.archive && (
          <span className="ml-2" title={time.archive.uid}>
            实例归档
          </span>
        )}
        {time.keyword && <span className="ml-2 font-mono text-accent">{time.keyword}</span>}
        {time.filters && (
          <span className="ml-2">
            {time.filters.container ? `容器 ${time.filters.container}` : "全部容器"}
            {time.filters.previous && " · 上一次实例"}
          </span>
        )}
        {!target && !onChooseScope && !time.archive && (
          <span className="ml-2">可在目标 Pod 或工作负载行直接查询。</span>
        )}
      </span>
      {target ? (
        <button
          type="button"
          className="toolbar-button text-accent"
          disabled={disabled}
          onClick={onQuery}
          aria-label={action}
          aria-description={destination}
          title={`在 ${destination} 查询`}
        >
          {action}
          <span className="max-w-40 truncate text-weak">
            {target.namespace} / {target.name}
          </span>
        </button>
      ) : null}
      {onSelect && (!target || matching) && (
        <button type="button" className="toolbar-button" disabled={disabled} onClick={onSelect}>
          {time.target ? "选择资源" : "选择 Pod"}
        </button>
      )}
      {onChooseScope && (
        <button
          type="button"
          className={`toolbar-button ${target ? "" : "text-accent"}`}
          onClick={onChooseScope}
        >
          选择查询范围
        </button>
      )}
      <button type="button" className="toolbar-button" aria-label="忽略分享的日志查询" onClick={onDismiss}>
        <X size={14} aria-hidden="true" />
      </button>
    </div>
  );
}

export type SharedLogDestination = { cluster: string; namespace: string };
type LogCluster = { value: string; label: string; scope: KubeScope };

function useLogDestination(
  clusters: LogCluster[],
  initial: string,
  sourceNamespace: string,
  fixed: boolean,
  enabled = true,
) {
  const [cluster, setCluster] = useState(initial);
  const [namespace, setNamespace] = useState("");
  const [directory, setDirectory] = useState<{ cluster: string; names: string[]; restricted?: boolean }>();
  const selected = clusters.find((item) => item.value === cluster);
  const { context, namespace: preferred, connectionId, profile } = selected?.scope ?? {};
  useEffect(() => {
    if (!enabled || fixed || !context || !connectionId) return;
    let active = true;
    void ipc.kubeNamespaces({ context, namespace: "", connectionId, profile }).then(
      (names) => {
        if (active) setDirectory({ cluster, names });
      },
      () => {
        const names = [...new Set([preferred, sourceNamespace].filter((value): value is string => !!value))];
        if (active) setDirectory({ cluster, names, restricted: true });
      },
    );
    return () => {
      active = false;
    };
  }, [enabled, cluster, context, connectionId, profile, preferred, sourceNamespace, fixed]);
  const current = selected && directory?.cluster === cluster ? directory : undefined;
  const names = fixed ? [sourceNamespace] : (current?.names ?? []);
  const chosen =
    [namespace, preferred, sourceNamespace, names.length === 1 ? names[0] : undefined].find(
      (name) => name !== undefined && names.includes(name),
    ) ?? "";
  return {
    cluster,
    selected,
    current,
    names,
    chosen,
    setNamespace,
    chooseCluster: (value: string) => {
      if (cluster === value) return;
      setCluster(value);
      setNamespace("");
      setDirectory(undefined);
    },
  };
}

export function KubernetesSharedLogDestination({
  clusters,
  initial,
  target,
  fixedNamespace = false,
  onQuery,
  onClose,
}: {
  clusters: LogCluster[];
  initial?: string;
  target: NonNullable<SharedLogTime["target"]>;
  fixedNamespace?: boolean;
  onQuery: (first: SharedLogDestination, second?: SharedLogDestination) => Promise<void>;
  onClose: () => void;
}) {
  const [compare, setCompare] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const dialog = useDialog(onClose, busy);
  const first = useLogDestination(
    clusters,
    initial ?? (clusters.length === 1 ? clusters[0].value : ""),
    target.namespace,
    fixedNamespace,
  );
  const second = useLogDestination(clusters, "", target.namespace, false, compare);
  const ready =
    first.selected &&
    first.chosen &&
    (!compare || (second.selected && second.chosen && second.cluster !== first.cluster));

  async function submit() {
    if (busy || !ready) return;
    setBusy(true);
    setError("");
    try {
      await onQuery(
        { cluster: first.cluster, namespace: first.chosen },
        compare ? { cluster: second.cluster, namespace: second.chosen } : undefined,
      );
      onClose();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(false);
    }
  }

  function fields(value: typeof first, label: string, options: LogCluster[], fixed: boolean) {
    return (
      <>
        <div className="grid gap-2 sm:grid-cols-2">
          <Select
            aria-label={`${label}集群`}
            searchLabel={`搜索${label}集群`}
            value={value.cluster}
            options={options}
            disabled={busy}
            onValueChange={(key) => {
              value.chooseCluster(key);
              setError("");
            }}
          />
          <Select
            aria-label={`${label}命名空间`}
            searchLabel={`搜索${label}命名空间`}
            value={value.chosen}
            disabled={busy || fixed || !value.names.length}
            options={value.names.map((name) => ({ value: name, label: name }))}
            onValueChange={(name) => {
              value.setNamespace(name);
              setError("");
            }}
          />
        </div>
        {value.selected && !fixed && !value.current && (
          <p role="status" className="text-weak">
            正在读取{label}集群的命名空间…
          </p>
        )}
        {value.current?.restricted && (
          <p role="status" className="text-weak">
            无法列出命名空间，可从上下文默认值或链接中的命名空间选择。
          </p>
        )}
        {value.current && !value.names.length && (
          <p role="status" className="text-weak">
            这个集群没有可选的命名空间。
          </p>
        )}
      </>
    );
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="选择日志查询范围"
        tabIndex={-1}
        className="w-full max-w-lg rounded border border-edge bg-panel shadow-xl"
      >
        <form
          className="flex max-h-[90vh] flex-col"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <div className="min-h-0 space-y-2 overflow-y-auto p-3 text-xs">
            <h2 className="text-sm font-semibold">选择日志查询范围</h2>
            <p className="break-all text-weak">
              {fixedNamespace ? "在原集群查询实例归档" : "查询同名资源"}{" "}
              <span className="font-mono text-neutral-100">{target.name}</span>
            </p>
            {fields(
              first,
              "目标",
              compare ? clusters.filter((item) => item.value !== second.cluster) : clusters,
              fixedNamespace,
            )}
            {!fixedNamespace && clusters.length > 1 && (
              <label className="flex items-center gap-2 text-weak">
                <input
                  type="checkbox"
                  disabled={busy}
                  checked={compare}
                  onChange={(event) => {
                    const enabled = event.target.checked;
                    const others = clusters.filter((item) => item.value !== first.cluster);
                    if (enabled && !second.cluster && others.length === 1)
                      second.chooseCluster(others[0].value);
                    setCompare(enabled);
                    if (!enabled) second.chooseCluster("");
                    setError("");
                  }}
                />
                并排比较两个集群
              </label>
            )}
            {compare &&
              fields(
                second,
                "对比",
                clusters.filter((item) => item.value !== first.cluster),
                false,
              )}
            {error && (
              <p role="alert" className="break-words text-warn">
                {error}
              </p>
            )}
          </div>
          <div className="flex shrink-0 justify-end gap-2 border-t border-edge px-3 py-2 text-xs">
            <button type="button" className="toolbar-button" disabled={busy} onClick={onClose}>
              取消
            </button>
            <button type="submit" className="toolbar-button text-accent" disabled={busy || !ready}>
              {busy ? "正在核对查询范围…" : compare ? "并排查询日志" : "查询日志"}
            </button>
          </div>
        </form>
      </div>
    </div>,
    document.body,
  );
}

export function KubernetesLogQueryImport({ onClose }: { onClose: () => void }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const dialog = useDialog(onClose, busy);

  async function apply() {
    if (busy || !text.trim()) return;
    setBusy(true);
    setError("");
    try {
      await ipc.kubeImportLogQuery(text);
      onClose();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="导入日志查询"
        tabIndex={-1}
        className="w-full max-w-lg rounded border border-edge bg-panel shadow-xl"
      >
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void apply();
          }}
        >
          <div className="space-y-2 p-3 text-xs">
            <h2 className="text-sm font-semibold">导入日志查询</h2>
            <label className="block">
              从 Conch 复制的查询条件或链接
              <textarea
                className="mt-1.5 w-full resize-y rounded border border-edge bg-raised px-2 py-1.5 font-mono"
                rows={5}
                aria-label="日志查询条件"
                autoComplete="off"
                spellCheck={false}
                disabled={busy}
                value={text}
                onChange={(event) => setText(event.target.value)}
                aria-invalid={!!error}
              />
            </label>
            <p className="text-weak">导入后可选择目标集群，再用本机连接查询。</p>
            {error && (
              <p role="alert" className="break-words text-warn">
                {error}
              </p>
            )}
          </div>
          <div className="flex justify-end gap-2 border-t border-edge px-3 py-2 text-xs">
            <button type="button" className="toolbar-button" disabled={busy} onClick={onClose}>
              取消
            </button>
            <button type="submit" className="toolbar-button text-accent" disabled={busy || !text.trim()}>
              {busy ? "正在导入…" : "导入查询"}
            </button>
          </div>
        </form>
      </div>
    </div>,
    document.body,
  );
}
