import { useState } from "react";
import { createPortal } from "react-dom";
import type { LogComparisonReference } from "../../lib/kubeWorkspace";
import { useDialog } from "../../lib/useDialog";
import { Select } from "../Select";

const connectionStorageKey = "conch.kube.log-comparison.connections.v1";

function rememberedConnections(): [string, string][] {
  try {
    const entries: unknown = JSON.parse(localStorage.getItem(connectionStorageKey) ?? "[]");
    return Array.isArray(entries)
      ? entries
          .filter(
            (entry): entry is [string, string] =>
              Array.isArray(entry) && entry.length === 2 && entry.every((value) => typeof value === "string"),
          )
          .slice(0, 32)
      : [];
  } catch {
    return [];
  }
}

export function rememberLogComparisonConnection(clusterUid: string, connection: string) {
  const recent = rememberedConnections().filter(([uid]) => uid !== clusterUid);
  try {
    localStorage.setItem(
      connectionStorageKey,
      JSON.stringify([[clusterUid, connection], ...recent].slice(0, 32)),
    );
  } catch {
    /* Log review still works when WebView storage is unavailable. */
  }
}

type ComparisonConnection = { value: string; label: string; context: string };

export function KubernetesLogComparison({
  reference,
  connections,
  onOpen,
  onClose,
}: {
  reference: LogComparisonReference;
  connections: ComparisonConnection[];
  onOpen: (first: string, second: string) => void;
  onClose: () => void;
}) {
  const [remembered] = useState(rememberedConnections);
  function preferred(index: number) {
    const target = reference.targets[index];
    const saved = remembered.find(([uid]) => uid === target.clusterUid)?.[1];
    if (saved && connections.some((item) => item.value === saved)) return saved;
    const matches = connections.filter((item) => item.context === target.context);
    return matches.length === 1 ? matches[0].value : "";
  }
  const [first, setFirst] = useState<string>();
  const [second, setSecond] = useState<string>();
  const [error, setError] = useState("");
  const dialog = useDialog(onClose);
  const keys = [first ?? preferred(0), second ?? preferred(1)].map((key) =>
    connections.some((item) => item.value === key) ? key : "",
  );
  const ready = keys[0] !== keys[1];
  function open() {
    if (!ready) return;
    setError("");
    try {
      onOpen(keys[0], keys[1]);
      onClose();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  }
  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="跨集群日志复查"
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="border-b border-edge px-4 py-3">
          <h2 className="text-sm font-semibold">跨集群日志复查</h2>
        </header>
        <div className="min-h-0 space-y-3 overflow-auto px-4 py-3">
          <p className="text-weak">
            <time dateTime={reference.since}>{new Date(reference.since).toLocaleString()}</time> 至{" "}
            <time dateTime={reference.before}>{new Date(reference.before).toLocaleString()}</time>
            {reference.mode === "loki"
              ? " · 本机配置的 Loki"
              : reference.previous
                ? " · 节点保留 · 上一次实例"
                : " · 节点保留"}
          </p>
          {reference.keyword && (
            <p className="break-all">
              关键词 <code className="text-accent">{reference.keyword}</code>
            </p>
          )}
          {reference.targets.map(({ context, namespace, name, containers, clusterUid }, index) => {
            const label = index === 0 ? "原集群" : "对比集群";
            return (
              <section key={clusterUid} aria-label={label} className="space-y-2 border-t border-edge pt-3">
                <p className="break-all font-medium">
                  {label} · {namespace} / {name}
                </p>
                <p className="break-all text-weak">
                  原上下文 {context} · 容器 {containers.join("、")}
                </p>
                <Select
                  aria-label={label}
                  searchLabel="搜索本机集群"
                  className="max-w-full"
                  value={keys[index]}
                  options={[{ value: "", label: "选择本机连接" }, ...connections]}
                  onValueChange={(value) => {
                    (index === 0 ? setFirst : setSecond)(value);
                    setError("");
                  }}
                />
              </section>
            );
          })}
          {!connections.length && <p className="text-weak">请先在 Kubernetes 工作台添加集群连接。</p>}
          {keys[0] && keys[0] === keys[1] && <p className="text-warn">请选择两个不同的集群连接。</p>}
          {error && (
            <p role="alert" className="whitespace-pre-wrap break-words text-warn">
              {error}
            </p>
          )}
        </div>
        <footer className="flex justify-end gap-2 border-t border-edge bg-sidebar px-4 py-2">
          <button type="button" className="toolbar-button" onClick={onClose}>
            关闭
          </button>
          <button
            type="button"
            className="toolbar-button bg-accent/15 text-accent"
            disabled={!ready}
            onClick={open}
          >
            {ready && (!keys[0] || !keys[1]) ? "先复查所选集群" : "并排复查日志"}
          </button>
        </footer>
      </div>
    </div>,
    document.body,
  );
}

export function KubernetesLogComparisonSource({
  name,
  initialConnection,
  connections,
  checking,
  error,
  onCheck,
}: {
  name: string;
  initialConnection: string;
  connections: ComparisonConnection[];
  checking: boolean;
  error?: string;
  onCheck: (connection: string) => void;
}) {
  const [selected, setSelected] = useState(initialConnection);
  const value = connections.some((item) => item.value === selected) ? selected : "";
  return (
    <section aria-label={`${name}日志连接`} className="flex h-full flex-col overflow-auto bg-panel text-xs">
      <h3 className="shrink-0 border-b border-edge bg-sidebar px-3 py-2 font-semibold">{name}</h3>
      <div className="space-y-2 p-3">
        {checking ? (
          <p role="status" className="text-weak">
            正在核对集群连接…
          </p>
        ) : (
          <>
            {error && (
              <p role="alert" className="whitespace-pre-wrap break-words text-warn">
                {error}
              </p>
            )}
            <Select
              aria-label={`${name}本机连接`}
              searchLabel="搜索本机集群"
              className="max-w-full"
              value={value}
              options={[{ value: "", label: "选择本机连接" }, ...connections]}
              onValueChange={setSelected}
            />
            <button
              type="button"
              className="toolbar-button bg-accent/15 text-accent"
              disabled={!value}
              onClick={() => onCheck(value)}
            >
              {error && value === initialConnection ? "重试连接" : "核对并读取日志"}
            </button>
          </>
        )}
      </div>
    </section>
  );
}

export function KubernetesLogConnectionSwitch({
  current,
  connections,
  onSwitch,
}: {
  current?: string;
  connections: ComparisonConnection[];
  onSwitch: (connection: string) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [selected, setSelected] = useState("");
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState("");
  const alternatives = connections.filter((item) => item.value !== current);
  const value = alternatives.some((item) => item.value === selected) ? selected : "";
  async function apply() {
    if (!value || checking) return;
    setChecking(true);
    setError("");
    try {
      await onSwitch(value);
      setOpen(false);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setChecking(false);
    }
  }
  if (!open)
    return (
      <button type="button" className="toolbar-button" onClick={() => setOpen(true)}>
        更换连接
      </button>
    );
  return (
    <div
      role="group"
      aria-label="更换日志连接"
      className="order-last flex w-full min-w-0 flex-wrap items-center gap-2 border-t border-edge pt-1.5"
    >
      <Select
        aria-label="其他本机连接"
        searchLabel="搜索本机集群"
        className="max-w-full"
        value={value}
        disabled={checking}
        options={[{ value: "", label: "选择其他连接" }, ...alternatives]}
        onValueChange={(connection) => {
          setSelected(connection);
          setError("");
        }}
      />
      <button
        type="button"
        className="toolbar-button bg-accent/15 text-accent"
        disabled={!value || checking}
        onClick={() => void apply()}
      >
        核对并更换
      </button>
      <button
        type="button"
        className="toolbar-button"
        disabled={checking}
        onClick={() => {
          setOpen(false);
          setSelected("");
          setError("");
        }}
      >
        取消
      </button>
      {checking && (
        <span role="status" className="text-weak">
          正在核对集群…
        </span>
      )}
      {!alternatives.length && <span className="text-weak">请先从集群导航添加另一个连接。</span>}
      {error && (
        <p role="alert" className="max-h-20 w-full overflow-auto whitespace-pre-wrap break-words text-warn">
          {error}
        </p>
      )}
    </div>
  );
}
