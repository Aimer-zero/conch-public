import { useEffect, useRef, useState } from "react";
import { Select } from "../Select";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type { Host } from "../../lib/types";
import { useSessionStore, type Tab } from "../../stores/sessions";
import { RemoteNetDiagPanel } from "./RemoteNetDiagPanel";
export interface TunnelInfo {
  id: string;
  sid: string;
  localPort: number;
  target: string;
  targetPort: number;
  active: boolean;
  connections: number;
  lastError: string | null;
}
const input = "min-w-0 rounded border border-edge bg-bg px-2 py-1";
export function NetworkPanel({
  tab,
  visible = true,
  section,
  onActiveTunnels,
}: {
  tab: Tab;
  visible?: boolean;
  section?: "jump" | "tunnels";
  onActiveTunnels?: (count: number) => void;
}) {
  const { t } = useI18n();
  const [diagMode, setDiagMode] = useState(false);
  const [hosts, setHosts] = useState<Host[]>([]);
  const [targetId, setTargetId] = useState("");
  const [tunnels, setTunnels] = useState<TunnelInfo[]>([]);
  const [local, setLocal] = useState("0");
  const [host, setHost] = useState("127.0.0.1");
  const [port, setPort] = useState("5432");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const lock = useRef(false);
  const revision = useRef(0);
  useEffect(() => {
    let alive = true;
    void ipc
      .hostList()
      .then((v) => {
        if (alive) setHosts(v);
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, []);
  useEffect(() => {
    if (tab.kind !== "ssh") return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      const version = revision.current;
      try {
        const v = await ipc.tunnelList(tab.sessionId);
        if (!disposed && !lock.current && version === revision.current) setTunnels(v);
      } catch (e) {
        if (!disposed) setError(String(e));
      }
      if (!disposed) timer = setTimeout(poll, 1500);
    }
    void poll();
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [tab.sessionId, tab.kind]);
  useEffect(() => {
    onActiveTunnels?.(tunnels.filter((t) => t.active).length);
  }, [tunnels, onActiveTunnels]);
  async function run(job: () => Promise<void>) {
    if (lock.current) return;
    lock.current = true;
    revision.current++;
    setBusy(true);
    setError("");
    try {
      await job();
    } catch (e) {
      setError(String(e));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }
  if (!visible) return null;
  if (tab.kind !== "ssh")
    return <p className="p-3 text-xs text-neutral-400">需先连接 SSH 主机后才能创建隧道或作为跳板。</p>;
  const connected = tab.status === "open";
  return (
    <section aria-label="复杂网络连接" className="min-h-0 overflow-auto p-3 text-xs">
      <div className="mb-3 flex items-center gap-1 border-b border-edge pb-2">
        <button
          type="button"
          onClick={() => setDiagMode(false)}
          className={`rounded-md px-2 py-1 text-[11px] ${
            !diagMode ? "bg-raised font-medium text-neutral-100" : "text-weak hover:text-neutral-200"
          }`}
        >
          {section === "jump" ? "Jump" : section === "tunnels" ? "Tunnels" : "Jump & Tunnels"}
        </button>
        <button
          type="button"
          onClick={() => setDiagMode(true)}
          className={`rounded-md px-2 py-1 text-[11px] ${
            diagMode ? "bg-raised font-medium text-neutral-100" : "text-weak hover:text-neutral-200"
          }`}
        >
          {t("netDiag.remoteTab")}
        </button>
      </div>
      {diagMode ? (
        <RemoteNetDiagPanel sid={tab.sessionId} hostLabel={tab.title} connected={connected} />
      ) : (
        <>
          {section !== "tunnels" && (
            <>
              <h3 className="font-medium" title="目标地址由跳板访问，指纹独立确认；跳板断开时不回退直连。">
                通过 {tab.title} 跳转到目标主机
              </h3>
              <form
                className="my-2 flex flex-wrap gap-2"
                onSubmit={(e) => {
                  e.preventDefault();
                  const h = hosts.find((h) => h.id === Number(targetId));
                  if (h)
                    void run(async () => {
                      await useSessionStore.getState().openSshTab(h, tab.sessionId);
                    });
                }}
              >
                <Select
                  className="flex-1"
                  aria-label="跳板目标主机"
                  value={targetId}
                  onValueChange={setTargetId}
                  options={[
                    { value: "", label: "选择已保存主机" },
                    ...hosts
                      .filter((h) => h.id !== tab.hostId)
                      .map((h) => ({ value: String(h.id), label: `${h.alias} (${h.host}:${h.port})` })),
                  ]}
                />
                <button
                  className="rounded border border-edge px-3 py-1 disabled:opacity-40"
                  disabled={!connected || busy || !targetId}
                >
                  通过跳板连接
                </button>
              </form>
            </>
          )}
          {section !== "jump" && (
            <>
              <h3
                className="mt-4 mb-2 font-medium"
                title="仅监听 127.0.0.1；目标地址相对于当前 SSH 主机。关闭面板不停止隧道。"
              >
                本地端口转发
              </h3>
              <form
                className="flex flex-wrap items-end gap-2"
                onSubmit={(e) => {
                  e.preventDefault();
                  void run(async () => {
                    await ipc.tunnelStart(tab.sessionId, Number(local), host.trim(), Number(port));
                    setTunnels(await ipc.tunnelList(tab.sessionId));
                  });
                }}
              >
                <label className="flex flex-col gap-1">
                  本地端口（0 自动）
                  <input
                    className={`${input} w-28`}
                    type="number"
                    min="0"
                    max="65535"
                    required
                    value={local}
                    onChange={(e) => setLocal(e.target.value)}
                  />
                </label>
                <label className="flex min-w-0 flex-1 flex-col gap-1">
                  目标主机
                  <input
                    className={input}
                    required
                    maxLength={253}
                    value={host}
                    onChange={(e) => setHost(e.target.value)}
                  />
                </label>
                <label className="flex flex-col gap-1">
                  目标端口
                  <input
                    className={`${input} w-24`}
                    type="number"
                    min="1"
                    max="65535"
                    required
                    value={port}
                    onChange={(e) => setPort(e.target.value)}
                  />
                </label>
                <button
                  className="rounded border border-edge px-3 py-1 disabled:opacity-40"
                  disabled={!connected || busy}
                >
                  {busy ? "处理中…" : "创建隧道"}
                </button>
              </form>
              <div className="mt-2">
                {tunnels.length === 0 ? (
                  <p className="py-2 text-neutral-400">没有隧道</p>
                ) : (
                  tunnels.map((t) => (
                    <div key={t.id} className="border-t border-edge py-2">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <code>
                          127.0.0.1:{t.localPort} → {t.target}:{t.targetPort}
                        </code>
                        <button
                          className="rounded border border-edge px-2 py-1"
                          disabled={busy}
                          onClick={() =>
                            void run(async () => {
                              await ipc.tunnelStop(t.id);
                              setTunnels(await ipc.tunnelList(tab.sessionId));
                            })
                          }
                        >
                          {t.active ? "停止并移除" : "移除"}
                        </button>
                      </div>
                      <p className="text-neutral-400">
                        {t.active ? "监听中（目标按需连接）" : "已停止"} · 已建立 {t.connections} 次转发连接
                      </p>
                      {t.lastError && <p className="text-danger">最近错误：{t.lastError}</p>}
                    </div>
                  ))
                )}
              </div>
            </>
          )}
          {error && (
            <p role="alert" className="mt-2 text-danger">
              {error}
            </p>
          )}
        </>
      )}
    </section>
  );
}
