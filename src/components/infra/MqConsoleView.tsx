import { useCallback, useEffect, useState } from "react";
import { Bot, MessageSquare, Pencil, Plus, RefreshCw, Send, Trash2, X } from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { type BoundAction, useScopedAsync } from "../../lib/asyncScope";
import {
  devOpsIpc,
  type InfraConnection,
  type MqConsumerGroupInfo,
  type MqMessageItem,
  type MqOverview,
  type MqTopicInfo,
} from "../../lib/devOpsIpc";
import { useI18n } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";
import type { Host } from "../../lib/types";
import { useToastStore } from "../../stores/toast";
import { ConfirmDialog } from "../ConfirmDialog";
import { InfraConnectionModal, type InfraKindOption } from "./InfraConnectionModal";

interface BoundPublishPayload {
  connectionId: string;
  connectionName: string;
  envTag: string;
  topic: string;
  key: string | null;
  payload: string;
  message: string;
}

interface MqPublishModalProps {
  title: string;
  targetLabel: string;
  connectionName: string;
  isProd: boolean;
  topicLabel: string;
  keyLabel: string;
  payloadLabel: string;
  cancelLabel: string;
  closeLabel: string;
  sendLabel: string;
  topic: string;
  msgKey: string;
  payload: string;
  onChangeTopic: (value: string) => void;
  onChangeKey: (value: string) => void;
  onChangePayload: (value: string) => void;
  onSend: () => void;
  onClose: () => void;
}

function MqPublishModal({
  title,
  targetLabel,
  connectionName,
  isProd,
  topicLabel,
  keyLabel,
  payloadLabel,
  cancelLabel,
  closeLabel,
  sendLabel,
  topic,
  msgKey,
  payload,
  onChangeTopic,
  onChangeKey,
  onChangePayload,
  onSend,
  onClose,
}: MqPublishModalProps) {
  const dialogRef = useDialog(onClose);
  return (
    <div
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      className="fixed inset-0 z-50 grid place-items-center bg-black/70 p-4 backdrop-blur-[2px]"
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabIndex={-1}
        className="w-full max-w-lg rounded-xl border border-edge bg-panel p-4 text-xs shadow-2xl outline-none"
      >
        <div className="mb-3 flex items-center justify-between gap-2">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <span className="font-semibold text-neutral-100">{title}</span>
            <span className="inline-flex min-w-0 items-center gap-1.5 rounded border border-edge bg-bg px-2 py-0.5 font-mono text-[10.5px] text-weak">
              <span>{targetLabel}:</span>
              <span className="truncate text-neutral-200">{connectionName}</span>
              {isProd && (
                <span className="shrink-0 rounded border border-danger/40 bg-danger/10 px-1 text-[9px] font-medium text-danger">
                  PROD
                </span>
              )}
            </span>
          </div>
          <button
            type="button"
            tabIndex={-1}
            aria-label={closeLabel}
            onClick={onClose}
            className="ui-icon-btn ui-icon-btn-sm shrink-0"
          >
            <X size={13} aria-hidden="true" />
          </button>
        </div>
        <div className="space-y-2.5">
          <label className="block space-y-1">
            <span className="text-[11px] text-weak">{topicLabel}</span>
            <input
              aria-label={topicLabel}
              value={topic}
              onChange={(e) => onChangeTopic(e.target.value)}
              placeholder="Topic / Queue / Subject"
              className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
            />
          </label>
          <label className="block space-y-1">
            <span className="text-[11px] text-weak">{keyLabel}</span>
            <input
              aria-label={keyLabel}
              value={msgKey}
              onChange={(e) => onChangeKey(e.target.value)}
              placeholder="Key (optional)"
              className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
            />
          </label>
          <label className="block space-y-1">
            <span className="text-[11px] text-weak">{payloadLabel}</span>
            <textarea
              aria-label={payloadLabel}
              value={payload}
              onChange={(e) => onChangePayload(e.target.value)}
              rows={5}
              className="w-full rounded-md border border-edge bg-bg p-2.5 font-mono text-neutral-100"
            />
          </label>
        </div>
        <div className="mt-3 flex justify-end gap-2">
          <button
            type="button"
            onClick={onClose}
            className="rounded-md border border-edge px-3 py-1.5 text-weak hover:bg-raised"
          >
            {cancelLabel}
          </button>
          <button
            type="button"
            disabled={!topic.trim()}
            onClick={onSend}
            className="rounded-md border border-edge bg-raised px-3.5 py-1.5 font-medium text-neutral-100 disabled:opacity-40"
          >
            {sendLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

const MQ_KINDS: InfraKindOption[] = [
  { value: "kafka", label: "Kafka / Redpanda", defaultPort: 9092, endpointPlaceholder: "10.0.0.10:9092" },
  {
    value: "rabbitmq",
    label: "RabbitMQ Management",
    defaultPort: 15672,
    endpointPlaceholder: "http://10.0.0.11:15672",
    namespaceLabel: "VHost",
  },
  {
    value: "nats",
    label: "NATS / JetStream",
    defaultPort: 4222,
    endpointPlaceholder: "10.0.0.12:4222",
  },
];

interface Props {
  sshHosts: Host[];
}

export function MqConsoleView({ sshHosts }: Props) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [conns, setConns] = useState<InfraConnection[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [modalOpen, setModalOpen] = useState(false);
  const [editing, setEditing] = useState<InfraConnection | null>(null);

  const [subTab, setSubTab] = useState<"topics" | "groups" | "messages">("topics");
  const [overview, setOverview] = useState<MqOverview | null>(null);
  const [topics, setTopics] = useState<MqTopicInfo[]>([]);
  const [groups, setGroups] = useState<MqConsumerGroupInfo[]>([]);
  const [selectedTopic, setSelectedTopic] = useState("");
  const [messages, setMessages] = useState<MqMessageItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  // Publish drawer / modal
  const [pubOpen, setPubOpen] = useState(false);
  const [pubTopic, setPubTopic] = useState("");
  const [pubKey, setPubKey] = useState("");
  const [pubPayload, setPubPayload] = useState('{"event":"ping"}');
  const [pubConfirm, setPubConfirm] = useState<BoundAction<BoundPublishPayload> | null>(null);

  const active = conns.find((c) => c.id === activeId) ?? null;
  const connScope = useScopedAsync(activeId ?? "");
  const pubScope = useScopedAsync(
    `${activeId ?? ""}::${pubOpen ? "open" : "closed"}::${pubTopic.trim()}::${pubKey.trim()}::${pubPayload}`,
  );

  const loadConns = useCallback(async () => {
    try {
      const list = await devOpsIpc.infraConnectionList("mq");
      setConns(list);
      if (!activeId && list.length > 0) setActiveId(list[0].id);
    } catch {
      setConns([]);
    }
  }, [activeId]);

  useEffect(() => {
    void loadConns();
  }, [loadConns]);

  const [deleteTarget, setDeleteTarget] = useState<InfraConnection | null>(null);

  const refreshActive = useCallback(
    async (cid: string) => {
      const token = connScope.begin("refresh");
      setLoading(true);
      setError("");
      try {
        const [ov, tps, grps] = await Promise.all([
          devOpsIpc.mqOverview(cid),
          devOpsIpc.mqListTopics(cid),
          devOpsIpc.mqListGroups(cid).catch(() => [] as MqConsumerGroupInfo[]),
        ]);
        if (!connScope.isCurrent(token, "refresh")) return;
        setOverview(ov);
        setTopics(tps);
        setGroups(grps);
        setSelectedTopic((prev) =>
          prev && tps.some((item) => item.name === prev) ? prev : (tps[0]?.name ?? ""),
        );
      } catch (e) {
        if (!connScope.isCurrent(token, "refresh")) return;
        setOverview(null);
        setTopics([]);
        setGroups([]);
        setSelectedTopic("");
        setMessages([]);
        setError(String(e));
      } finally {
        if (connScope.isCurrent(token, "refresh")) setLoading(false);
      }
    },
    [connScope],
  );

  useEffect(() => {
    // Switching MQ connections immediately clears previous broker state & invalidates in-flight sampling/publish.
    setOverview(null);
    setTopics([]);
    setGroups([]);
    setSelectedTopic("");
    setMessages([]);
    setPubOpen(false);
    setPubConfirm(null);
    setError("");
    setLoading(false);
    if (activeId) void refreshActive(activeId);
  }, [activeId, refreshActive]);

  useEffect(() => {
    // Editing publish inputs or closing the publish dialog invalidates any pending confirmation.
    setPubConfirm(null);
  }, [pubOpen, pubTopic, pubKey, pubPayload, activeId]);

  async function sampleTopic(topicName: string) {
    if (!activeId || !topicName) return;
    const token = connScope.begin("sample");
    setSelectedTopic(topicName);
    setSubTab("messages");
    setMessages([]);
    setLoading(true);
    setError("");
    try {
      const rows = await devOpsIpc.mqSampleMessages(activeId, topicName, 0, 20);
      if (!connScope.isCurrent(token, "sample")) return;
      setMessages(rows);
    } catch (e) {
      if (!connScope.isCurrent(token, "sample")) return;
      setMessages([]);
      setError(String(e));
    } finally {
      if (connScope.isCurrent(token, "sample")) setLoading(false);
    }
  }

  function closePublishDialog() {
    pubScope.invalidate();
    setPubConfirm(null);
    setPubOpen(false);
  }

  async function doPublish(confirm: boolean, bound?: BoundAction<BoundPublishPayload>) {
    if (confirm) {
      if (!bound || !pubScope.isBoundValid(bound) || bound.payload.connectionId !== activeId) {
        setPubConfirm(null);
        return;
      }
    }
    const targetConnId = bound ? bound.payload.connectionId : activeId;
    const targetConnName = bound ? bound.payload.connectionName : (active?.name ?? "");
    const targetEnvTag = bound ? bound.payload.envTag : (active?.envTag ?? "");
    const targetTopic = bound ? bound.payload.topic : pubTopic.trim();
    const targetKey = bound ? bound.payload.key : pubKey.trim() || null;
    const targetPayload = bound ? bound.payload.payload : pubPayload;
    if (!targetConnId || !targetTopic) return;

    const captured =
      bound ??
      pubScope.bind<BoundPublishPayload>({
        connectionId: targetConnId,
        connectionName: targetConnName,
        envTag: targetEnvTag,
        topic: targetTopic,
        key: targetKey,
        payload: targetPayload,
        message: "",
      });

    try {
      const res = await devOpsIpc.mqPublishMessage(
        targetConnId,
        targetTopic,
        targetKey,
        targetPayload,
        confirm,
      );
      if (!pubScope.isBoundValid(captured)) return;
      setPubConfirm(null);
      setPubOpen(false);
      pushToast(res.ok ? "success" : "error", `${res.detail} (${res.elapsedMs}ms)`);
      if (selectedTopic === targetTopic) {
        void sampleTopic(targetTopic);
      }
    } catch (e) {
      if (!pubScope.isBoundValid(captured)) return;
      const msg = String(e);
      if (msg.includes("WRITE_GUARD_REQUIRED:")) {
        setPubConfirm({
          token: captured.token,
          payload: {
            ...captured.payload,
            message: msg.split("WRITE_GUARD_REQUIRED:")[1]?.trim() || t("mq.publishConfirm"),
          },
        });
      } else {
        pushToast("error", msg);
      }
    }
  }

  function handleAskAi() {
    if (!active) return;
    const summary = JSON.stringify(
      {
        connection: active.name,
        kind: active.kind,
        overview,
        topLagGroups: groups.slice(0, 15),
        topics: topics.slice(0, 15),
      },
      null,
      2,
    );
    askAi({
      prompt: `请分析消息队列「${active.name} (${active.kind})」的积压情况、消费者组 Lag 与可能根因：`,
      selection: summary.slice(0, 5000),
    });
  }

  return (
    <div className="flex min-h-0 flex-1 overflow-hidden">
      {/* Sidebar */}
      <aside className="flex w-60 shrink-0 flex-col border-r border-edge bg-sidebar">
        <div className="flex h-10 shrink-0 items-center justify-between border-b border-edge px-3">
          <span className="text-xs font-medium text-neutral-100">{t("infra.tabMq")}</span>
          {conns.length > 0 && (
            <button
              type="button"
              title={t("mq.newConn")}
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
                {c.envTag.toLowerCase() === "prod" && (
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

      {/* Main Content */}
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        {!active ? (
          <div className="ui-empty-state">
            <div className="ui-empty-icon">
              <MessageSquare size={20} aria-hidden="true" />
            </div>
            <div className="text-sm font-medium text-neutral-100">{t("infra.tabMq")}</div>
            <button
              type="button"
              onClick={() => {
                setEditing(null);
                setModalOpen(true);
              }}
              className="ui-btn ui-btn-primary mt-1"
            >
              <Plus size={13} aria-hidden="true" />
              {t("mq.newConn")}
            </button>
          </div>
        ) : (
          <>
            <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3.5 py-2 text-xs">
              <div className="ui-segmented">
                {(["topics", "groups", "messages"] as const).map((k) => (
                  <button
                    key={k}
                    type="button"
                    aria-pressed={subTab === k}
                    onClick={() => setSubTab(k)}
                    className="ui-segmented-item"
                  >
                    {k === "topics" ? t("mq.topics") : k === "groups" ? t("mq.groups") : t("mq.messages")}
                  </button>
                ))}
              </div>

              <div className="ml-auto flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={() => {
                    setPubTopic(selectedTopic || topics[0]?.name || "");
                    setPubOpen(true);
                  }}
                  className="ui-btn ui-btn-secondary ui-btn-sm"
                >
                  <Send size={11} aria-hidden="true" />
                  {t("mq.publish")}
                </button>
                <button type="button" onClick={handleAskAi} className="ui-btn ui-btn-ghost ui-btn-sm">
                  <Bot size={12} aria-hidden="true" />
                  {t("mq.askAi")}
                </button>
                <button
                  type="button"
                  disabled={loading}
                  onClick={() => void refreshActive(active.id)}
                  className="ui-btn ui-btn-ghost ui-btn-sm"
                >
                  <RefreshCw size={11} className={loading ? "animate-spin" : ""} aria-hidden="true" />
                  {t("hostOps.refresh")}
                </button>
              </div>
            </div>

            {overview && (
              <div className="grid grid-cols-2 gap-2 border-b border-edge bg-sidebar/70 px-3.5 py-2.5 sm:grid-cols-4">
                <div className="ui-stat-card">
                  <div className="ui-stat-label">{t("mq.cluster")}</div>
                  <div className="ui-stat-value truncate">{overview.clusterName || active.name}</div>
                </div>
                <div className="ui-stat-card">
                  <div className="ui-stat-label">{t("mq.version")}</div>
                  <div className="ui-stat-value truncate">
                    {/^\d/.test(overview.version) ? `v${overview.version}` : overview.version || "—"}
                  </div>
                </div>
                <div className="ui-stat-card">
                  <div className="ui-stat-label">{t("mq.topicsCount")}</div>
                  <div className="ui-stat-value">{overview.topicCount}</div>
                </div>
                <div className="ui-stat-card">
                  <div className="ui-stat-label">{t("mq.messagesCount")}</div>
                  <div className="ui-stat-value">{overview.messageTotal.toLocaleString()}</div>
                </div>
              </div>
            )}

            {error && (
              <div className="border-b border-danger/30 bg-danger/10 px-3 py-2 text-xs text-danger">
                {error}
              </div>
            )}

            <div className="min-h-0 flex-1 overflow-auto p-3">
              {subTab === "topics" && (
                <table className="w-full border-collapse text-left text-xs">
                  <thead>
                    <tr className="border-b border-edge text-[11px] text-weak">
                      <th className="py-1.5 pr-3">{t("mq.colName")}</th>
                      <th className="py-1.5 pr-3">{t("mq.colPartitions")}</th>
                      <th className="py-1.5 pr-3">{t("mq.colMessages")}</th>
                      <th className="py-1.5 pr-3">{t("mq.colConsumers")}</th>
                      <th className="py-1.5 pr-3">{t("mq.colDetail")}</th>
                      <th className="py-1.5 text-right">{t("mq.colAction")}</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-edge/50 font-mono text-[11px]">
                    {topics.map((tp) => (
                      <tr key={tp.name} className="hover:bg-panel/60">
                        <td className="py-1.5 pr-3 text-neutral-100">{tp.name}</td>
                        <td className="py-1.5 pr-3 text-neutral-300">{tp.partitions}</td>
                        <td className="py-1.5 pr-3 text-neutral-200">{tp.messages}</td>
                        <td className="py-1.5 pr-3 text-neutral-300">{tp.consumers}</td>
                        <td className="py-1.5 pr-3 text-weak">{tp.detail}</td>
                        <td className="py-1.5 text-right">
                          <button
                            type="button"
                            onClick={() => void sampleTopic(tp.name)}
                            className="rounded border border-edge bg-panel px-2 py-0.5 text-[10px] text-neutral-200 hover:bg-raised"
                          >
                            {t("mq.messages")}
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}

              {subTab === "groups" && (
                <table className="w-full border-collapse text-left text-xs">
                  <thead>
                    <tr className="border-b border-edge text-[11px] text-weak">
                      <th className="py-1.5 pr-3">{t("mq.colGroup")}</th>
                      <th className="py-1.5 pr-3">{t("mq.colTopic")}</th>
                      <th className="py-1.5 pr-3">{t("mq.colState")}</th>
                      <th className="py-1.5 pr-3">{t("mq.colLag")}</th>
                      <th className="py-1.5">{t("mq.colDetail")}</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-edge/50 font-mono text-[11px]">
                    {groups.map((g, idx) => (
                      <tr key={`${g.group}-${idx}`} className="hover:bg-panel/60">
                        <td className="py-1.5 pr-3 text-neutral-100">{g.group}</td>
                        <td className="py-1.5 pr-3 text-neutral-300">{g.topic}</td>
                        <td className="py-1.5 pr-3 text-weak">{g.state}</td>
                        <td
                          className={`py-1.5 pr-3 font-semibold ${
                            g.lag > 1000 ? "text-danger" : g.lag > 100 ? "text-warn" : "text-ok"
                          }`}
                        >
                          {g.lag}
                        </td>
                        <td className="py-1.5 text-weak">{g.detail}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}

              {subTab === "messages" && (
                <div className="space-y-2">
                  <div className="flex items-center gap-2">
                    <input
                      value={selectedTopic}
                      onChange={(e) => setSelectedTopic(e.target.value)}
                      placeholder="Topic / Queue / Stream"
                      className="w-64 rounded-md border border-edge bg-panel px-2.5 py-1 font-mono text-xs text-neutral-100"
                    />
                    <button
                      type="button"
                      onClick={() => void sampleTopic(selectedTopic)}
                      className="rounded-md border border-edge bg-raised px-3 py-1 text-xs text-neutral-100 hover:bg-neutral-700/60"
                    >
                      {t("mq.messages")}
                    </button>
                  </div>
                  {messages.map((m, idx) => (
                    <div
                      key={`${m.offset}-${idx}`}
                      className="rounded-lg border border-edge bg-panel p-2.5 font-mono text-[11px]"
                    >
                      <div className="mb-1 flex items-center gap-3 text-[10px] text-weak">
                        <span>
                          p{m.partition} · offset #{m.offset}
                        </span>
                        {m.key && <span className="text-neutral-300">key={m.key}</span>}
                        {m.timestamp && <span>ts={m.timestamp}</span>}
                      </div>
                      <pre className="whitespace-pre-wrap break-all text-neutral-100">{m.payload}</pre>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </>
        )}
      </div>

      {modalOpen && (
        <InfraConnectionModal
          category="mq"
          title={t("mq.newConn")}
          kindLabel={t("mq.kind")}
          kinds={MQ_KINDS}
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

      {pubOpen && active && (
        <MqPublishModal
          title={t("mq.publish")}
          targetLabel={t("mq.targetLabel")}
          connectionName={active.name}
          isProd={active.envTag.toLowerCase() === "prod"}
          topicLabel={t("mq.topicLabel")}
          keyLabel={t("mq.keyLabel")}
          payloadLabel={t("mq.payloadLabel")}
          cancelLabel={t("common.cancel")}
          closeLabel={t("common.close")}
          sendLabel={t("httpWb.send")}
          topic={pubTopic}
          msgKey={pubKey}
          payload={pubPayload}
          onChangeTopic={setPubTopic}
          onChangeKey={setPubKey}
          onChangePayload={setPubPayload}
          onSend={() => void doPublish(false)}
          onClose={closePublishDialog}
        />
      )}

      {pubConfirm && (
        <ConfirmDialog
          title={t("mq.publishConfirmTitle", { topic: pubConfirm.payload.topic })}
          message={`${pubConfirm.payload.envTag.toLowerCase() === "prod" ? "[PROD] " : ""}${pubConfirm.payload.connectionName} · ${pubConfirm.payload.topic}\n${pubConfirm.payload.message}`}
          confirmLabel={t("mq.publishConfirmBtn")}
          danger={pubConfirm.payload.envTag.toLowerCase() === "prod"}
          onConfirm={() => {
            const target = pubConfirm;
            setPubConfirm(null);
            void doPublish(true, target);
          }}
          onCancel={() => setPubConfirm(null)}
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
