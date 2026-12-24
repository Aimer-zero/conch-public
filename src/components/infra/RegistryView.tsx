import { useCallback, useEffect, useRef, useState } from "react";
import { Bot, History, Pencil, Plus, RefreshCw, Save, SlidersHorizontal, Trash2 } from "lucide-react";
import { Select } from "../Select";
import { askAi } from "../../lib/agent/askAi";
import {
  devOpsIpc,
  type InfraConnection,
  type RegistryHistoryItem,
  type RegistryKeyItem,
  type RegistryServiceInstance,
} from "../../lib/devOpsIpc";
import { useI18n } from "../../lib/i18n";
import type { Host } from "../../lib/types";
import { useToastStore } from "../../stores/toast";
import { ConfirmDialog } from "../ConfirmDialog";
import { InfraConnectionModal, type InfraKindOption } from "./InfraConnectionModal";

const REGISTRY_KINDS: InfraKindOption[] = [
  {
    value: "etcd",
    label: "etcd v3 (HTTP Gateway)",
    defaultPort: 2379,
    endpointPlaceholder: "http://10.0.0.30:2379",
  },
  {
    value: "nacos",
    label: "Nacos",
    defaultPort: 8848,
    endpointPlaceholder: "http://10.0.0.31:8848",
    namespaceLabel: "Tenant / Namespace",
  },
  { value: "consul", label: "Consul", defaultPort: 8500, endpointPlaceholder: "http://10.0.0.32:8500" },
];

interface Props {
  sshHosts: Host[];
}

export function RegistryView({ sshHosts }: Props) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [conns, setConns] = useState<InfraConnection[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [modalOpen, setModalOpen] = useState(false);
  const [editing, setEditing] = useState<InfraConnection | null>(null);

  const [subTab, setSubTab] = useState<"keys" | "services">("keys");
  const [prefix, setPrefix] = useState("");
  const [keys, setKeys] = useState<RegistryKeyItem[]>([]);
  const [services, setServices] = useState<RegistryServiceInstance[]>([]);
  const [selectedKey, setSelectedKey] = useState<RegistryKeyItem | null>(null);
  const [editKey, setEditKey] = useState("");
  const [editGroup, setEditGroup] = useState("DEFAULT_GROUP");
  const [editValue, setEditValue] = useState("");
  const [history, setHistory] = useState<RegistryHistoryItem[]>([]);
  const [diffItem, setDiffItem] = useState<RegistryHistoryItem | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [guardConfirm, setGuardConfirm] = useState<{
    action: "put" | "delete";
    message: string;
    connectionId: string;
    key: string;
    group: string | null;
    value: string;
    connEpoch: number;
    mutationEpoch: number;
  } | null>(null);

  const active = conns.find((c) => c.id === activeId) ?? null;

  const loadConns = useCallback(async () => {
    try {
      const list = await devOpsIpc.infraConnectionList("registry");
      setConns(list);
      if (!activeId && list.length > 0) setActiveId(list[0].id);
    } catch {
      setConns([]);
    }
  }, [activeId]);

  useEffect(() => {
    void loadConns();
  }, [loadConns]);

  const connEpochRef = useRef(0);
  const mutationEpochRef = useRef(0);
  const reqSeqRef = useRef(0);
  const historySeqRef = useRef(0);
  const [deleteTarget, setDeleteTarget] = useState<InfraConnection | null>(null);

  const refreshActive = useCallback(
    async (cid: string, pfx = prefix) => {
      const seq = ++reqSeqRef.current;
      setLoading(true);
      setError("");
      try {
        const [kList, sList] = await Promise.all([
          devOpsIpc.registryListKeys(cid, pfx || null),
          devOpsIpc.registryListServices(cid).catch(() => [] as RegistryServiceInstance[]),
        ]);
        if (reqSeqRef.current !== seq) return;
        setKeys(kList);
        setServices(sList);
        if (kList.length > 0) {
          setSelectedKey(kList[0]);
          setEditKey(kList[0].key);
          setEditGroup(kList[0].group);
          setEditValue(kList[0].value);
        } else {
          setSelectedKey(null);
          setEditKey("");
          setEditGroup("");
          setEditValue("");
        }
      } catch (e) {
        if (reqSeqRef.current !== seq) return;
        setKeys([]);
        setServices([]);
        setSelectedKey(null);
        setEditKey("");
        setEditGroup("");
        setEditValue("");
        setError(String(e));
      } finally {
        if (reqSeqRef.current === seq) setLoading(false);
      }
    },
    [prefix],
  );

  useEffect(() => {
    // Switching registry connections immediately clears previous keys/editor/confirmations
    // so a failed or empty load NEVER leaves an older environment's key loaded for write/delete.
    connEpochRef.current += 1;
    mutationEpochRef.current += 1;
    reqSeqRef.current += 1;
    historySeqRef.current += 1;
    setPrefix("");
    setKeys([]);
    setServices([]);
    setSelectedKey(null);
    setEditKey("");
    setEditGroup("");
    setEditValue("");
    setHistory([]);
    setDiffItem(null);
    setGuardConfirm(null);
    setError("");
    setLoading(false);
    if (activeId) void refreshActive(activeId, "");
  }, [activeId]);

  async function selectKey(item: RegistryKeyItem) {
    mutationEpochRef.current += 1;
    const seq = ++historySeqRef.current;
    setSelectedKey(item);
    setEditKey(item.key);
    setEditGroup(item.group);
    setEditValue(item.value);
    setDiffItem(null);
    setGuardConfirm(null);
    if (active?.kind === "nacos") {
      try {
        const rows = await devOpsIpc.registryGetHistory(active.id, item.key, item.group);
        if (historySeqRef.current === seq) setHistory(rows);
      } catch {
        if (historySeqRef.current === seq) setHistory([]);
      }
    } else {
      setHistory([]);
    }
  }

  async function doPut(
    confirm: boolean,
    bound?: {
      connectionId: string;
      key: string;
      group: string | null;
      value: string;
      connEpoch: number;
      mutationEpoch: number;
    },
  ) {
    if (confirm && bound) {
      if (
        connEpochRef.current !== bound.connEpoch ||
        mutationEpochRef.current !== bound.mutationEpoch ||
        active?.id !== bound.connectionId
      ) {
        setGuardConfirm(null);
        return;
      }
    }
    const targetConnId = bound ? bound.connectionId : active?.id;
    const targetKey = bound ? bound.key : editKey.trim();
    const targetGroup = bound ? bound.group : editGroup.trim() || null;
    const targetValue = bound ? bound.value : editValue;
    if (!targetConnId || !targetKey) return;
    const startConnEpoch = bound ? bound.connEpoch : connEpochRef.current;
    const startMutationEpoch = bound ? bound.mutationEpoch : mutationEpochRef.current;
    const startPrefix = prefix;
    try {
      const res = await devOpsIpc.registryPutKey(targetConnId, targetKey, targetGroup, targetValue, confirm);
      if (connEpochRef.current !== startConnEpoch) return;
      setGuardConfirm(null);
      pushToast("success", `${res.detail} (${res.elapsedMs}ms)`);
      void refreshActive(targetConnId, startPrefix);
    } catch (e) {
      if (connEpochRef.current !== startConnEpoch || mutationEpochRef.current !== startMutationEpoch) {
        return;
      }
      const msg = String(e);
      if (msg.includes("WRITE_GUARD_REQUIRED:")) {
        setGuardConfirm({
          action: "put",
          message: msg.split("WRITE_GUARD_REQUIRED:")[1]?.trim() || msg,
          connectionId: targetConnId,
          key: targetKey,
          group: targetGroup,
          value: targetValue,
          connEpoch: startConnEpoch,
          mutationEpoch: startMutationEpoch,
        });
      } else {
        pushToast("error", msg);
      }
    }
  }

  async function doDelete(
    confirm: boolean,
    bound?: {
      connectionId: string;
      key: string;
      group: string | null;
      value: string;
      connEpoch: number;
      mutationEpoch: number;
    },
  ) {
    if (confirm && bound) {
      if (
        connEpochRef.current !== bound.connEpoch ||
        mutationEpochRef.current !== bound.mutationEpoch ||
        active?.id !== bound.connectionId
      ) {
        setGuardConfirm(null);
        return;
      }
    }
    const targetConnId = bound ? bound.connectionId : active?.id;
    const targetKey = bound ? bound.key : editKey.trim();
    const targetGroup = bound ? bound.group : editGroup.trim() || null;
    const targetValue = bound ? bound.value : editValue;
    if (!targetConnId || !targetKey) return;
    const startConnEpoch = bound ? bound.connEpoch : connEpochRef.current;
    const startMutationEpoch = bound ? bound.mutationEpoch : mutationEpochRef.current;
    const startPrefix = prefix;
    try {
      const res = await devOpsIpc.registryDeleteKey(targetConnId, targetKey, targetGroup, confirm);
      if (connEpochRef.current !== startConnEpoch) return;
      setGuardConfirm(null);
      pushToast("success", res.detail);
      setSelectedKey(null);
      setEditKey("");
      setEditValue("");
      void refreshActive(targetConnId, startPrefix);
    } catch (e) {
      if (connEpochRef.current !== startConnEpoch || mutationEpochRef.current !== startMutationEpoch) {
        return;
      }
      const msg = String(e);
      if (msg.includes("WRITE_GUARD_REQUIRED:")) {
        setGuardConfirm({
          action: "delete",
          message: msg.split("WRITE_GUARD_REQUIRED:")[1]?.trim() || msg,
          connectionId: targetConnId,
          key: targetKey,
          group: targetGroup,
          value: targetValue,
          connEpoch: startConnEpoch,
          mutationEpoch: startMutationEpoch,
        });
      } else {
        pushToast("error", msg);
      }
    }
  }

  function handleAskAi() {
    if (!active) return;
    askAi({
      prompt: `请审查配置中心「${active.name} (${active.kind})」的当前配置与服务实例状态，检查潜在配置错误或异常实例：`,
      selection: JSON.stringify(
        {
          selectedKey: editKey,
          valuePreview: editValue.slice(0, 2500),
          unhealthyInstances: services.filter((s) => !s.healthy),
          totalServices: services.length,
        },
        null,
        2,
      ),
    });
  }

  return (
    <div className="flex min-h-0 flex-1 overflow-hidden">
      <aside className="hidden lg:flex w-52 xl:w-60 shrink-0 flex-col border-r border-edge bg-sidebar">
        <div className="flex h-10 shrink-0 items-center justify-between border-b border-edge px-3">
          <span className="text-xs font-medium text-neutral-100">{t("infra.tabRegistry")}</span>
          {conns.length > 0 && (
            <button
              type="button"
              title={t("reg.newConn")}
              onClick={() => {
                setEditing(null);
                setModalOpen(true);
              }}
              className="ui-icon-btn ui-icon-btn-sm"
            >
              <Plus size={13} aria-hidden="true" />
            </button>
          )}
        </div>
        <div className="min-h-0 flex-1 space-y-1 overflow-y-auto p-2">
          {conns.map((c) => (
            <div key={c.id} data-active={activeId === c.id} className="ui-sidebar-item group">
              <button
                type="button"
                onClick={() => {
                  if (c.id === activeId) return;
                  setActiveId(c.id);
                }}
                className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
              >
                <span className="shrink-0 rounded border border-edge bg-panel px-1 py-0.5 font-mono text-[9px] uppercase text-weak">
                  {c.kind}
                </span>
                <span className="truncate">{c.name}</span>
                {(c.envTag ?? "").toLowerCase() === "prod" && (
                  <span className="rounded border border-danger/40 bg-danger/10 px-1 text-[9px] font-medium text-danger">
                    PROD
                  </span>
                )}
              </button>
              <button
                type="button"
                onClick={() => {
                  setEditing(c);
                  setModalOpen(true);
                }}
                className="opacity-0 text-weak transition-opacity hover:text-neutral-100 group-hover:opacity-100"
              >
                <Pencil size={11} aria-hidden="true" />
              </button>
              <button
                type="button"
                aria-label={t("common.delete")}
                onClick={() => setDeleteTarget(c)}
                className="opacity-0 text-weak transition-opacity hover:text-danger group-hover:opacity-100"
              >
                <Trash2 size={11} aria-hidden="true" />
              </button>
            </div>
          ))}
          {conns.length === 0 && <div className="px-2 py-6 text-center text-[11px] text-weak">—</div>}
        </div>
      </aside>

      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        {!active ? (
          <div className="ui-empty-state">
            <div className="ui-empty-icon">
              <SlidersHorizontal size={20} aria-hidden="true" />
            </div>
            <div className="text-sm font-medium text-neutral-100">{t("infra.tabRegistry")}</div>
            <button
              type="button"
              onClick={() => {
                setEditing(null);
                setModalOpen(true);
              }}
              className="ui-btn ui-btn-primary mt-1"
            >
              <Plus size={13} aria-hidden="true" />
              {t("reg.newConn")}
            </button>
          </div>
        ) : (
          <>
            <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3.5 py-2 text-xs">
              <div className="flex min-w-0 flex-1 items-center gap-1.5 sm:flex-initial lg:hidden">
                <div
                  className="min-w-[180px] max-w-[280px] flex-1 sm:w-60 sm:flex-initial"
                  title={`${active.name} (${active.kind.toUpperCase()})`}
                >
                  <Select
                    aria-label={t("infra.tabRegistry")}
                    value={active.id}
                    className="w-full !h-7 !min-h-0 !py-0.5 !text-xs"
                    options={conns.map((c) => ({
                      value: c.id,
                      label: `${c.name} · ${c.kind.toUpperCase()}`,
                    }))}
                    onValueChange={(id) => {
                      if (id && id !== activeId) setActiveId(id);
                    }}
                  />
                </div>
                {(active.envTag ?? "").toLowerCase() === "prod" && (
                  <span className="shrink-0 rounded border border-danger/40 bg-danger/10 px-1 py-0.5 font-mono text-[9.5px] font-medium text-danger">
                    PROD
                  </span>
                )}
                <button
                  type="button"
                  title={t("reg.newConn")}
                  aria-label={t("reg.newConn")}
                  onClick={() => {
                    setEditing(null);
                    setModalOpen(true);
                  }}
                  className="ui-icon-btn ui-icon-btn-sm shrink-0"
                >
                  <Plus size={12} aria-hidden="true" />
                </button>
              </div>
              <div className="ui-segmented">
                <button
                  type="button"
                  aria-pressed={subTab === "keys"}
                  onClick={() => setSubTab("keys")}
                  className="ui-segmented-item"
                >
                  {t("reg.keys")} ({keys.length})
                </button>
                <button
                  type="button"
                  aria-pressed={subTab === "services"}
                  onClick={() => setSubTab("services")}
                  className="ui-segmented-item"
                >
                  {t("reg.services")} ({services.length})
                </button>
              </div>

              {subTab === "keys" && (
                <input
                  value={prefix}
                  onChange={(e) => setPrefix(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void refreshActive(active.id, prefix);
                  }}
                  placeholder={t("reg.prefixPlaceholder")}
                  aria-label={t("reg.prefixPlaceholder")}
                  className="ui-input w-44 sm:w-48 px-2.5 py-1 font-mono text-[11px]"
                />
              )}

              <div className="ml-auto flex items-center gap-1.5">
                <button type="button" onClick={handleAskAi} className="ui-btn ui-btn-ghost ui-btn-sm">
                  <Bot size={12} aria-hidden="true" />
                  {t("httpWb.askAi")}
                </button>
                <button
                  type="button"
                  disabled={loading}
                  onClick={() => void refreshActive(active.id, prefix)}
                  className="ui-btn ui-btn-ghost ui-btn-sm"
                >
                  <RefreshCw size={11} className={loading ? "animate-spin" : ""} aria-hidden="true" />
                  {t("hostOps.refresh")}
                </button>
              </div>
            </div>

            {error && (
              <div className="border-b border-danger/30 bg-danger/10 px-3 py-2 text-xs text-danger">
                {error}
              </div>
            )}

            {subTab === "keys" ? (
              <div className="grid min-h-0 flex-1 grid-cols-1 divide-y divide-edge lg:grid-cols-[260px_1fr] lg:divide-x lg:divide-y-0">
                <div className="min-h-0 overflow-y-auto p-2 space-y-1">
                  {keys.map((item) => (
                    <button
                      key={`${item.group}:${item.key}`}
                      type="button"
                      onClick={() => void selectKey(item)}
                      className={`flex w-full flex-col rounded-md px-2.5 py-1.5 text-left font-mono text-[11px] ${
                        selectedKey?.key === item.key && selectedKey?.group === item.group
                          ? "bg-raised text-neutral-100"
                          : "text-neutral-400 hover:bg-raised/40"
                      }`}
                    >
                      <span className="truncate">{item.key}</span>
                      <span className="text-[10px] text-weak">
                        {item.group} · {item.version}
                      </span>
                    </button>
                  ))}
                </div>

                <div className="flex min-h-0 flex-col gap-3 overflow-auto p-3.5">
                  <div className="flex flex-wrap items-end gap-2">
                    <label className="min-w-[160px] flex-1">
                      <span className="mb-1 block text-[11px] font-medium text-weak">
                        {t("reg.keyLabel")}
                      </span>
                      <input
                        aria-label={t("reg.keyLabel")}
                        value={editKey}
                        onChange={(e) => setEditKey(e.target.value)}
                        placeholder="/app/config or app.yaml"
                        className="ui-input h-8 w-full px-2.5 font-mono text-xs"
                      />
                    </label>
                    {active.kind === "nacos" && (
                      <label className="w-36 shrink-0">
                        <span className="mb-1 block text-[11px] font-medium text-weak">
                          {t("reg.groupLabel")}
                        </span>
                        <input
                          aria-label={t("reg.groupLabel")}
                          value={editGroup}
                          onChange={(e) => setEditGroup(e.target.value)}
                          placeholder="DEFAULT_GROUP"
                          className="ui-input h-8 w-full px-2.5 font-mono text-xs"
                        />
                      </label>
                    )}
                    <button
                      type="button"
                      onClick={() => void doPut(false)}
                      className="ui-btn ui-btn-primary h-8"
                    >
                      <Save size={12} aria-hidden="true" />
                      {t("reg.saveKey")}
                    </button>
                    <button
                      type="button"
                      aria-label={t("common.delete")}
                      title={t("common.delete")}
                      onClick={() => void doDelete(false)}
                      className="ui-btn ui-btn-danger ml-auto h-8"
                    >
                      <Trash2 size={12} aria-hidden="true" />
                    </button>
                  </div>

                  <label className="flex min-h-0 flex-1 flex-col">
                    <span className="mb-1 block text-[11px] font-medium text-weak">
                      {t("reg.valueLabel")}
                    </span>
                    <textarea
                      aria-label={t("reg.valueLabel")}
                      value={editValue}
                      onChange={(e) => setEditValue(e.target.value)}
                      rows={12}
                      spellCheck={false}
                      className="ui-input min-h-[220px] w-full flex-1 resize-none p-2.5 font-mono text-xs leading-relaxed"
                    />
                  </label>

                  {history.length > 0 && (
                    <div className="rounded-lg border border-edge bg-panel p-2.5">
                      <div className="mb-1.5 flex items-center gap-1.5 text-[11px] font-medium text-neutral-200">
                        <History size={11} />
                        {t("reg.history")}
                      </div>
                      <div className="flex flex-wrap gap-1.5">
                        {history.map((h) => (
                          <button
                            key={h.id}
                            type="button"
                            onClick={() => setDiffItem(diffItem?.id === h.id ? null : h)}
                            className={`rounded border px-2 py-0.5 font-mono text-[10px] ${
                              diffItem?.id === h.id
                                ? "border-neutral-400 bg-raised text-neutral-100"
                                : "border-edge text-weak hover:text-neutral-200"
                            }`}
                          >
                            {h.version} · {h.updatedAt}
                          </button>
                        ))}
                      </div>
                      {diffItem && (
                        <div className="mt-2 grid grid-cols-2 gap-2 font-mono text-[11px]">
                          <pre className="max-h-40 overflow-auto rounded border border-edge bg-bg p-2 text-weak">
                            {`--- Historical (${diffItem.version})\n${diffItem.content}`}
                          </pre>
                          <pre className="max-h-40 overflow-auto rounded border border-edge bg-bg p-2 text-neutral-100">
                            {`+++ Current\n${editValue}`}
                          </pre>
                        </div>
                      )}
                    </div>
                  )}
                </div>
              </div>
            ) : (
              <div className="min-h-0 flex-1 overflow-auto p-3">
                <table className="w-full border-collapse text-left text-xs">
                  <thead>
                    <tr className="border-b border-edge text-[11px] text-weak">
                      <th className="py-1.5 pr-3">Service</th>
                      <th className="py-1.5 pr-3">Instance</th>
                      <th className="py-1.5 pr-3">Endpoint</th>
                      <th className="py-1.5 pr-3">Health</th>
                      <th className="py-1.5">Metadata</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-edge/50 font-mono text-[11px]">
                    {services.map((s, idx) => (
                      <tr key={`${s.service}-${s.instanceId}-${idx}`} className="hover:bg-panel/60">
                        <td className="py-1.5 pr-3 text-neutral-100">{s.service}</td>
                        <td className="py-1.5 pr-3 text-neutral-300">{s.instanceId}</td>
                        <td className="py-1.5 pr-3 text-neutral-200">
                          {s.address}:{s.port}
                        </td>
                        <td className={`py-1.5 pr-3 ${s.healthy ? "text-ok" : "text-danger"}`}>
                          {s.healthy ? "healthy" : "unhealthy"}
                        </td>
                        <td className="py-1.5 text-weak">{s.metadata}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </>
        )}
      </div>

      {modalOpen && (
        <InfraConnectionModal
          category="registry"
          title={t("reg.newConn")}
          kindLabel={t("reg.kind")}
          kinds={REGISTRY_KINDS}
          sshHosts={sshHosts}
          initial={editing}
          onClose={() => setModalOpen(false)}
          onSaved={(saved) => {
            setModalOpen(false);
            setActiveId(saved.id);
            void loadConns();
          }}
        />
      )}

      {guardConfirm && (
        <ConfirmDialog
          title={
            guardConfirm.action === "delete"
              ? t("reg.deleteConfirmTitle", { key: guardConfirm.key })
              : t("db.writeGuardTitle")
          }
          message={guardConfirm.message}
          confirmLabel={guardConfirm.action === "delete" ? t("common.delete") : t("db.writeGuardConfirm")}
          danger={guardConfirm.action === "delete"}
          onConfirm={() => {
            const target = guardConfirm;
            setGuardConfirm(null);
            void (target.action === "put" ? doPut(true, target) : doDelete(true, target));
          }}
          onCancel={() => setGuardConfirm(null)}
        />
      )}

      {deleteTarget && (
        <ConfirmDialog
          title={t("common.delete")}
          message={`${deleteTarget.envTag.toLowerCase() === "prod" ? "[PROD] " : ""}${deleteTarget.name} (${deleteTarget.kind})`}
          confirmLabel={t("common.delete")}
          danger
          onConfirm={() => {
            const target = deleteTarget;
            setDeleteTarget(null);
            void devOpsIpc
              .infraConnectionDelete(target.id)
              .then(() => {
                if (activeId === target.id) setActiveId(null);
                void loadConns();
              })
              .catch((e) => pushToast("error", String(e)));
          }}
          onCancel={() => setDeleteTarget(null)}
        />
      )}
    </div>
  );
}
