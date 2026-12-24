import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Network, RefreshCw } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { TeamMember, TeamPage } from "../../lib/team";
import { useDialog } from "../../lib/useDialog";
import { Select } from "../Select";
import { KubernetesTeamAccess } from "./KubernetesTeamAccess";

export type TeamCluster = {
  id: string;
  kind: "cluster";
  name: string;
  revision: number;
  updated: number;
  data: { uid: string; namespace: string; notes: string };
};
type LocalCluster = { value: string; label: string; namespace: string };
const route = (id: string) => `/v1/resources/${id}`;
const field = "mt-1 w-full rounded border border-edge bg-bg px-2.5 py-1.5 text-xs";

export function KubernetesTeamClusters({
  clusters,
  active,
  identify,
  onOpen,
  onClose,
}: {
  clusters: LocalCluster[];
  active?: string;
  identify: (key: string) => Promise<string>;
  onOpen: (key: string, namespace: string) => void;
  onClose: () => void;
}) {
  const [records, setRecords] = useState<TeamCluster[]>();
  const [next, setNext] = useState<number | null>(null);
  const [writable, setWritable] = useState(false);
  const [admin, setAdmin] = useState(false);
  const [accessBusy, setAccessBusy] = useState(false);
  const [selected, setSelected] = useState<TeamCluster>();
  const [publish, setPublish] = useState(false);
  const [key, setKey] = useState(active ?? clusters[0]?.value ?? "");
  const [name, setName] = useState("");
  const [notes, setNotes] = useState("");
  const [revoke, setRevoke] = useState(false);
  const [directoryBusy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [status, setStatus] = useState("");
  const attempt = useRef<{ input: string; id: string } | undefined>(undefined);
  const busy = directoryBusy || accessBusy;
  const dialog = useDialog(onClose, busy);
  const local = clusters.find((cluster) => cluster.value === key);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError("");
    setStatus("");
    try {
      await action();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  async function load(after?: number) {
    if (!after) {
      setSelected(undefined);
      setRevoke(false);
      setRecords(undefined);
      setNext(null);
      setWritable(false);
      setAdmin(false);
      const me = await ipc.teamRequest<TeamMember>("GET", "/v1/me");
      setWritable(me.role !== "viewer");
      setAdmin(me.role === "admin");
    }
    const page = await ipc.teamRequest<TeamPage<TeamCluster>>(
      "GET",
      `/v1/resources?kind=cluster${after ? `&after=${after}` : ""}`,
    );
    setRecords((previous) => (after ? [...(previous ?? []), ...page.items] : page.items));
    setNext(page.next);
  }

  async function current(id: string) {
    const record = await ipc.teamRequest<TeamCluster>("GET", route(id));
    if (record.kind !== "cluster") throw new Error("共享条目已变化，请刷新团队目录。");
    return record;
  }

  async function share() {
    if (!local || !name.trim()) return;
    const uid = await identify(local.value);
    const payload = {
      kind: "cluster",
      name: name.trim(),
      data: { uid, namespace: local.namespace || "default", notes: notes.trim() },
    };
    const input = JSON.stringify(payload);
    if (attempt.current?.input !== input)
      attempt.current = { input, id: crypto.randomUUID().replace(/-/g, "") };
    const record = await ipc.teamRequest<TeamCluster>("POST", "/v1/resources", {
      ...payload,
      id: attempt.current.id,
    });
    attempt.current = undefined;
    setRecords((previous) => [...(previous ?? []).filter((item) => item.id !== record.id), record]);
    setSelected(record);
    setPublish(false);
    setStatus("集群已发布到团队目录。");
  }

  async function open() {
    if (!selected || !local) return;
    const uid = await identify(local.value);
    const fresh = await current(selected.id);
    if (uid !== fresh.data.uid) throw new Error("本机连接的集群 UID 与共享条目不一致。");
    onOpen(local.value, fresh.data.namespace);
    onClose();
  }

  async function match() {
    if (!selected) return;
    const { data } = await current(selected.id);
    let failed = false;
    for (let index = 0; index < clusters.length; index += 4) {
      const batch = clusters.slice(index, index + 4);
      const matches = await Promise.allSettled(batch.map((item) => identify(item.value)));
      const found = matches.findIndex((result) => result.status === "fulfilled" && result.value === data.uid);
      if (found >= 0) {
        setKey(batch[found].value);
        setStatus(`已匹配本机连接 · ${batch[found].label}`);
        return;
      }
      failed ||= matches.some((result) => result.status === "rejected");
    }
    throw new Error(
      failed ? "未找到匹配集群，部分本机连接无法读取集群 UID。" : "本机没有匹配此共享条目的集群。",
    );
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="团队集群目录"
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="flex items-center gap-2 border-b border-edge px-4 py-3">
          <Network size={16} className="text-accent" aria-hidden="true" />
          <h2 className="text-sm font-semibold">团队集群目录</h2>
        </header>
        <div className="min-h-0 space-y-3 overflow-auto p-4">
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              className="toolbar-button"
              disabled={busy}
              onClick={() => void run(() => load())}
            >
              <RefreshCw size={14} aria-hidden="true" />
              {records ? "刷新团队集群" : "读取团队集群"}
            </button>
            {writable && (
              <button
                type="button"
                className="toolbar-button"
                disabled={busy || !clusters.length}
                onClick={() => {
                  setPublish(true);
                  setSelected(undefined);
                  setRevoke(false);
                  setName(local?.label.slice(0, 80) ?? "");
                  setNotes("");
                  setError("");
                  setStatus("");
                }}
              >
                共享本机集群
              </button>
            )}
          </div>
          {error && (
            <p role="alert" className="break-words text-danger">
              {error}
            </p>
          )}
          {status && (
            <p role="status" className="text-ok">
              {status}
            </p>
          )}
          {records && (
            <div className="max-h-40 divide-y divide-edge overflow-auto rounded border border-edge">
              {records.length ? (
                records.map((record) => (
                  <button
                    type="button"
                    className="flex w-full items-center gap-2 px-3 py-2 text-left hover:bg-raised"
                    key={record.id}
                    disabled={busy}
                    aria-pressed={selected?.id === record.id}
                    onClick={() =>
                      void run(async () => {
                        setSelected(undefined);
                        setRevoke(false);
                        setPublish(false);
                        setSelected(await current(record.id));
                      })
                    }
                  >
                    <span className="min-w-0 flex-1 break-all font-medium">{record.name}</span>
                    <span className="truncate text-weak">{record.data.namespace}</span>
                  </button>
                ))
              ) : (
                <p className="px-3 py-2 text-weak">团队还没有共享集群。</p>
              )}
              {next !== null && (
                <button
                  type="button"
                  className="toolbar-button"
                  disabled={busy}
                  onClick={() => void run(() => load(next))}
                >
                  加载更多
                </button>
              )}
            </div>
          )}
          {(publish || selected) && (
            <section
              aria-label={publish ? "共享集群" : "共享集群详情"}
              className="space-y-3 border-t border-edge pt-3"
            >
              {selected && (
                <>
                  <h3 className="break-all text-sm font-medium">{selected.name}</h3>
                  <p className="break-all text-weak">命名空间 {selected.data.namespace}</p>
                  {selected.data.notes && (
                    <p className="whitespace-pre-wrap break-words rounded border border-edge bg-bg p-2">
                      {selected.data.notes}
                    </p>
                  )}
                </>
              )}
              <Select
                aria-label="本机集群连接"
                searchLabel="搜索本机集群"
                className="max-w-full"
                value={local?.value ?? ""}
                options={clusters}
                disabled={busy}
                onValueChange={(value) => {
                  setKey(value);
                  setError("");
                  if (publish)
                    setName(clusters.find((item) => item.value === value)?.label.slice(0, 80) ?? "");
                }}
              />
              {publish ? (
                <>
                  <label className="block">
                    共享名称
                    <input
                      className={field}
                      value={name}
                      maxLength={80}
                      disabled={busy}
                      onChange={(event) => setName(event.target.value)}
                    />
                  </label>
                  <label className="block">
                    共享备注
                    <textarea
                      className={field}
                      value={notes}
                      maxLength={1000}
                      rows={3}
                      disabled={busy}
                      onChange={(event) => setNotes(event.target.value)}
                    />
                  </label>
                  <p className="text-weak">
                    团队成员可看到共享名称、集群标识、命名空间和备注。打开集群时使用各自的本机权限。
                  </p>
                  <button
                    type="button"
                    className="toolbar-button bg-accent/15 text-accent"
                    disabled={busy || !local || !name.trim()}
                    onClick={() => void run(share)}
                  >
                    发布集群
                  </button>
                </>
              ) : (
                selected && (
                  <div className="flex flex-wrap gap-2">
                    <button
                      type="button"
                      className="toolbar-button"
                      disabled={busy || !clusters.length}
                      onClick={() => void run(match)}
                    >
                      匹配本机连接
                    </button>
                    <button
                      type="button"
                      className="toolbar-button bg-accent/15 text-accent"
                      disabled={busy || !local}
                      onClick={() => void run(open)}
                    >
                      核对并打开集群
                    </button>
                    {writable && (
                      <button
                        type="button"
                        className="toolbar-button text-danger"
                        disabled={busy}
                        onClick={() => {
                          if (!revoke) {
                            setRevoke(true);
                            return;
                          }
                          void run(async () => {
                            await ipc.teamRequest("DELETE", route(selected.id), {
                              revision: selected.revision,
                            });
                            setRecords((previous) => previous?.filter((item) => item.id !== selected.id));
                            setSelected(undefined);
                            setRevoke(false);
                            setStatus("已撤销集群共享。");
                          });
                        }}
                      >
                        {revoke ? "确认撤销共享" : "撤销共享"}
                      </button>
                    )}
                    {revoke && (
                      <button
                        type="button"
                        className="toolbar-button"
                        disabled={busy}
                        onClick={() => setRevoke(false)}
                      >
                        保留共享
                      </button>
                    )}
                  </div>
                )
              )}
              {!clusters.length && <p className="text-weak">使用本机连接打开工作台时需先添加集群。</p>}
              {selected && (
                <KubernetesTeamAccess
                  key={selected.id}
                  resource={selected.id}
                  admin={admin}
                  locked={directoryBusy}
                  onBusy={setAccessBusy}
                />
              )}
            </section>
          )}
          {busy && (
            <p role="status" className="text-weak">
              正在处理团队请求…
            </p>
          )}
        </div>
        <footer className="flex justify-end border-t border-edge bg-sidebar px-4 py-2">
          <button type="button" className="toolbar-button" disabled={busy} onClick={onClose}>
            关闭
          </button>
        </footer>
      </div>
    </div>,
    document.body,
  );
}
