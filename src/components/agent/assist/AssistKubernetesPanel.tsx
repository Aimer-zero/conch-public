import { Bot, Loader2, RefreshCw, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import type { ipc } from "../../../lib/ipc";
import type { RemoteAssistNodeInfo } from "../../../lib/types";
import { Select } from "../../Select";
import {
  parseKubeDeployments,
  parseKubeEvents,
  parseKubeNamespaces,
  parseKubeNodes,
  parseKubePods,
  type ParsedKubeDeployment,
  type ParsedKubeEvent,
  type ParsedKubeNode,
  type ParsedKubePod,
} from "../remoteAssistParsers";

type KubeKind = "pods" | "deployments" | "nodes" | "events";

const KUBE_KINDS = ["pods", "deployments", "nodes", "events"] as const;

export function AssistKubernetesPanel({
  active,
  callNode,
  userApproved,
  onAskAi,
  kubeNode,
}: {
  active: boolean;
  callNode: typeof ipc.remoteAssistCallNode;
  userApproved: boolean;
  onAskAi: (prompt: string) => void;
  kubeNode: RemoteAssistNodeInfo | null;
}) {
  const { t } = useI18n();
  // Kube state
  const [kubeNamespaces, setKubeNamespaces] = useState<string[]>([]);
  const [kubeNamespace, setKubeNamespace] = useState("__all__");
  const [kubeKind, setKubeKind] = useState<KubeKind>("pods");
  const [kubeLoading, setKubeLoading] = useState(false);
  const [kubeError, setKubeError] = useState<string | null>(null);
  const [kubePods, setKubePods] = useState<ParsedKubePod[]>([]);
  const [kubeDeployments, setKubeDeployments] = useState<ParsedKubeDeployment[]>([]);
  const [kubeNodes, setKubeNodes] = useState<ParsedKubeNode[]>([]);
  const [kubeEvents, setKubeEvents] = useState<ParsedKubeEvent[]>([]);
  const [kubeRawFallback, setKubeRawFallback] = useState<string | null>(null);
  const [selectedKubeItem, setSelectedKubeItem] = useState<{
    kind: KubeKind;
    name: string;
    namespace: string;
  } | null>(null);
  const [kubeDetailTab, setKubeDetailTab] = useState<"logs" | "describe">("logs");
  const [kubeLogPrevious, setKubeLogPrevious] = useState(false);
  const [kubeLogTail, setKubeLogTail] = useState("200");
  const [kubeLogContainer, setKubeLogContainer] = useState("");
  const [kubeDetailLoading, setKubeDetailLoading] = useState(false);
  const [kubeDetailOutput, setKubeDetailOutput] = useState("");
  const kubeLoadedKeyRef = useRef<string | null>(null);

  const kubeListRequest = useRef(0);
  const kubeDetailRequest = useRef(0);

  // Filter changes must invalidate old results before the new selection is painted.
  useLayoutEffect(() => {
    kubeLoadedKeyRef.current = null;
    setKubePods([]);
    setKubeDeployments([]);
    setKubeNodes([]);
    setKubeEvents([]);
    setKubeRawFallback(null);
    setKubeError(null);
    setSelectedKubeItem(null);
    setKubeDetailOutput("");
    setKubeDetailLoading(false);
    return () => {
      kubeListRequest.current++;
      kubeDetailRequest.current++;
    };
  }, [kubeKind, kubeNamespace]);

  // Kube loaders
  const loadKubeData = useCallback(
    async (kind: KubeKind, ns: string, fetchNs: boolean, approved: boolean) => {
      if (!kubeNode) return;
      const request = ++kubeListRequest.current;
      setKubeLoading(true);
      setKubeError(null);
      try {
        const args: Record<string, unknown> = { action: kind };
        if (kind !== "nodes") {
          if (ns === "__all__") args.all_namespaces = true;
          else args.namespace = ns;
        }
        const [nsRes, listRes] = await Promise.all([
          fetchNs
            ? callNode(kubeNode.peerId, "probe_kube_readonly", { action: "namespaces" }, approved).catch(
                () => null,
              )
            : Promise.resolve(null),
          callNode(kubeNode.peerId, "probe_kube_readonly", args, approved),
        ]);
        if (request !== kubeListRequest.current) return;
        if (nsRes && nsRes.ok && !nsRes.isError) {
          setKubeNamespaces(parseKubeNamespaces(nsRes.content));
        }
        if (!listRes.ok || listRes.isError) {
          setKubeError(listRes.content || "kubectl failed");
          setKubeRawFallback(null);
        } else if (kind === "pods") {
          const parsed = parseKubePods(listRes.content);
          setKubePods(parsed.items);
          setKubeRawFallback(parsed.rawFallback);
        } else if (kind === "deployments") {
          const parsed = parseKubeDeployments(listRes.content);
          setKubeDeployments(parsed.items);
          setKubeRawFallback(parsed.rawFallback);
        } else if (kind === "nodes") {
          const parsed = parseKubeNodes(listRes.content);
          setKubeNodes(parsed.items);
          setKubeRawFallback(parsed.rawFallback);
        } else {
          const parsed = parseKubeEvents(listRes.content);
          setKubeEvents(parsed.items);
          setKubeRawFallback(parsed.rawFallback);
        }
      } catch (error) {
        if (request === kubeListRequest.current) setKubeError(errMsg(error));
      } finally {
        if (request === kubeListRequest.current) setKubeLoading(false);
      }
    },
    [kubeNode, callNode],
  );

  useEffect(() => {
    if (!active || !kubeNode) return;
    const key = `${kubeNode.peerId}:${kubeKind}:${kubeNamespace}`;
    if (kubeLoadedKeyRef.current === key) return;
    const needNamespaces = kubeNamespaces.length === 0;
    kubeLoadedKeyRef.current = key;
    void loadKubeData(kubeKind, kubeNamespace, needNamespaces, false);
  }, [active, kubeNode, kubeKind, kubeNamespace, kubeNamespaces.length, loadKubeData]);

  const loadKubeDetail = useCallback(
    async (
      item: { kind: KubeKind; name: string; namespace: string },
      tab: "logs" | "describe",
      previous: boolean,
      tailStr: string,
      containerStr: string,
      approved: boolean,
    ) => {
      if (!kubeNode) return;
      const request = ++kubeDetailRequest.current;
      setKubeDetailOutput("");
      setKubeDetailLoading(true);
      try {
        const resourceKind =
          item.kind === "pods"
            ? "pod"
            : item.kind === "deployments"
              ? "deployment"
              : item.kind === "nodes"
                ? "node"
                : "event";
        const args: Record<string, unknown> =
          tab === "logs" && item.kind === "pods"
            ? {
                action: "logs",
                resource: item.name,
                ...(item.namespace ? { namespace: item.namespace } : {}),
                tail: Number(tailStr) || 200,
                previous,
                ...(containerStr.trim() ? { container: containerStr.trim() } : {}),
              }
            : {
                action: "describe",
                resource: resourceKind,
                name: item.name,
                ...(item.namespace ? { namespace: item.namespace } : {}),
              };
        const res = await callNode(kubeNode.peerId, "probe_kube_readonly", args, approved);
        if (request === kubeDetailRequest.current) setKubeDetailOutput(res.content || "");
      } catch (error) {
        if (request === kubeDetailRequest.current) setKubeDetailOutput(errMsg(error));
      } finally {
        if (request === kubeDetailRequest.current) setKubeDetailLoading(false);
      }
    },
    [kubeNode, callNode],
  );

  const kubeNsOptions = useMemo(
    () => [
      { value: "__all__", label: t("assistWb.kube.allNamespaces") },
      ...kubeNamespaces.map((ns) => ({ value: ns, label: ns })),
    ],
    [kubeNamespaces, t],
  );

  const tailSelectOptions = useMemo(
    () => [
      { value: "100", label: t("assistWb.docker.tailLines", { lines: 100 }) },
      { value: "200", label: t("assistWb.docker.tailLines", { lines: 200 }) },
      { value: "500", label: t("assistWb.docker.tailLines", { lines: 500 }) },
    ],
    [t],
  );

  if (!active) return null;
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {!kubeNode ? (
        <div className="flex flex-1 items-center justify-center p-6">
          <p className="max-w-md rounded-lg border border-edge bg-panel px-4 py-5 text-center text-xs leading-5 text-weak">
            {t("assistWb.kube.empty")}
          </p>
        </div>
      ) : (
        <>
          <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-edge bg-panel px-4 py-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="rounded border border-edge bg-bg px-2 py-0.5 font-mono text-[11px] text-neutral-300">
                {t("assistWb.targetNodeBadge", { label: kubeNode.label })}
              </span>
              <div className="w-44">
                <Select
                  aria-label={t("assistWb.kube.namespaceAria")}
                  value={kubeNamespace}
                  options={kubeNsOptions}
                  onValueChange={(val) => setKubeNamespace(val)}
                  className="h-7 text-[11px]"
                />
              </div>
              <div className="inline-flex rounded-md border border-edge bg-bg p-0.5">
                {KUBE_KINDS.map((kind) => (
                  <button
                    key={kind}
                    type="button"
                    onClick={() => {
                      setKubeKind(kind);
                      setSelectedKubeItem(null);
                    }}
                    className={`rounded px-2.5 py-0.5 text-[11px] transition-colors ${
                      kubeKind === kind
                        ? "bg-raised font-medium text-neutral-100"
                        : "text-weak hover:text-neutral-200"
                    }`}
                  >
                    {t(`assistWb.kube.kind.${kind}`)}
                  </button>
                ))}
              </div>
            </div>

            <button
              type="button"
              disabled={kubeLoading}
              onClick={() => void loadKubeData(kubeKind, kubeNamespace, true, userApproved)}
              className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:bg-raised disabled:opacity-40"
            >
              <RefreshCw size={12} className={kubeLoading ? "animate-spin" : ""} aria-hidden="true" />
              <span>{t("assistWb.refresh")}</span>
            </button>
          </div>

          {kubeError && (
            <p
              role="alert"
              className="mx-4 mt-3 rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
            >
              {kubeError}
            </p>
          )}

          <div className="flex min-h-0 flex-1 overflow-hidden">
            <div className="min-h-0 flex-1 overflow-auto p-4">
              {kubeRawFallback ? (
                <pre className="rounded-md border border-edge bg-panel p-3 font-mono text-[11px] text-neutral-200">
                  {kubeRawFallback}
                </pre>
              ) : kubeKind === "pods" ? (
                <div className="overflow-x-auto rounded-lg border border-edge bg-panel">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                      <tr>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colName")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colNamespace")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colPhaseReady")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colRestarts")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colNode")}</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-edge">
                      {kubePods.map((pod) => {
                        const healthy = pod.phase === "Running" && pod.restarts === 0;
                        const selected =
                          selectedKubeItem?.name === pod.name &&
                          selectedKubeItem?.namespace === pod.namespace;
                        return (
                          <tr
                            key={`${pod.namespace}/${pod.name}`}
                            onClick={() => {
                              const item = {
                                kind: "pods" as const,
                                name: pod.name,
                                namespace: pod.namespace,
                              };
                              setSelectedKubeItem(item);
                              setKubeDetailTab("logs");
                              void loadKubeDetail(
                                item,
                                "logs",
                                kubeLogPrevious,
                                kubeLogTail,
                                kubeLogContainer,
                                userApproved,
                              );
                            }}
                            className={`cursor-pointer transition-colors ${
                              selected ? "bg-raised" : "hover:bg-raised/40"
                            }`}
                          >
                            <td className="px-3 py-2 font-mono font-medium text-neutral-100">{pod.name}</td>
                            <td className="px-3 py-2 font-mono text-[11px] text-weak">{pod.namespace}</td>
                            <td className="px-3 py-2 font-mono text-[11px]">
                              <span className={healthy ? "text-ok" : "text-warn"}>
                                {pod.phase} ({pod.ready})
                              </span>
                            </td>
                            <td
                              className={`px-3 py-2 font-mono text-[11px] ${
                                pod.restarts > 0 ? "font-semibold text-warn" : "text-neutral-300"
                              }`}
                            >
                              {pod.restarts}
                            </td>
                            <td className="px-3 py-2 font-mono text-[11px] text-weak">{pod.node || "-"}</td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              ) : kubeKind === "deployments" ? (
                <div className="overflow-x-auto rounded-lg border border-edge bg-panel">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                      <tr>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colName")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colNamespace")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colReplicas")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colAvailable")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colUpdated")}</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-edge font-mono text-[11px]">
                      {kubeDeployments.map((dep) => {
                        const degraded = dep.readyReplicas < dep.replicas;
                        return (
                          <tr
                            key={`${dep.namespace}/${dep.name}`}
                            onClick={() => {
                              const item = {
                                kind: "deployments" as const,
                                name: dep.name,
                                namespace: dep.namespace,
                              };
                              setSelectedKubeItem(item);
                              setKubeDetailTab("describe");
                              void loadKubeDetail(item, "describe", false, kubeLogTail, "", userApproved);
                            }}
                            className="cursor-pointer hover:bg-raised/40"
                          >
                            <td className="px-3 py-2 font-medium text-neutral-100">{dep.name}</td>
                            <td className="px-3 py-2 text-weak">{dep.namespace}</td>
                            <td className={`px-3 py-2 ${degraded ? "text-warn" : "text-ok"}`}>
                              {dep.readyReplicas}/{dep.replicas}
                            </td>
                            <td className="px-3 py-2 text-neutral-300">{dep.availableReplicas}</td>
                            <td className="px-3 py-2 text-neutral-300">{dep.updatedReplicas}</td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              ) : kubeKind === "nodes" ? (
                <div className="overflow-x-auto rounded-lg border border-edge bg-panel">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                      <tr>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colName")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colReady")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colVersion")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colIp")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colCapacity")}</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-edge font-mono text-[11px]">
                      {kubeNodes.map((kn) => (
                        <tr
                          key={kn.name}
                          onClick={() => {
                            const item = { kind: "nodes" as const, name: kn.name, namespace: "" };
                            setSelectedKubeItem(item);
                            setKubeDetailTab("describe");
                            void loadKubeDetail(item, "describe", false, kubeLogTail, "", userApproved);
                          }}
                          className="cursor-pointer hover:bg-raised/40"
                        >
                          <td className="px-3 py-2 font-medium text-neutral-100">{kn.name}</td>
                          <td className={`px-3 py-2 ${kn.ready ? "text-ok" : "text-danger"}`}>
                            {kn.ready ? "Ready" : "NotReady"}
                          </td>
                          <td className="px-3 py-2 text-neutral-300">{kn.version}</td>
                          <td className="px-3 py-2 text-weak">{kn.internalIp}</td>
                          <td className="px-3 py-2 text-weak">
                            {kn.cpu} / {kn.memory}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              ) : (
                <div className="overflow-x-auto rounded-lg border border-edge bg-panel">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                      <tr>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colEventType")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colReason")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colObject")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colMessage")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.kube.colCount")}</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-edge text-[11px]">
                      {kubeEvents.map((ev, idx) => {
                        const isWarn = ev.type.toLowerCase() === "warning";
                        return (
                          <tr key={`${ev.object}-${ev.reason}-${idx}`} className="hover:bg-raised/40">
                            <td className={`px-3 py-2 font-medium ${isWarn ? "text-warn" : "text-weak"}`}>
                              {ev.type}
                            </td>
                            <td className="px-3 py-2 font-mono text-neutral-200">{ev.reason}</td>
                            <td className="px-3 py-2 font-mono text-neutral-300">{ev.object}</td>
                            <td className="max-w-[360px] truncate px-3 py-2 text-weak" title={ev.message}>
                              {ev.message}
                            </td>
                            <td className="px-3 py-2 font-mono text-weak">{ev.count}</td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              )}
            </div>

            {/* Kube detail panel */}
            {selectedKubeItem && (
              <aside className="flex w-[44%] min-w-[320px] max-w-[560px] flex-col border-l border-edge bg-sidebar">
                <div className="flex items-center justify-between gap-2 border-b border-edge px-3 py-2">
                  <div className="min-w-0">
                    <div className="truncate font-mono text-xs font-medium text-neutral-100">
                      {selectedKubeItem.name}
                    </div>
                    {selectedKubeItem.namespace && (
                      <div className="font-mono text-[10px] text-weak">{selectedKubeItem.namespace}</div>
                    )}
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() =>
                        onAskAi(
                          t("assistWb.prompt.kube", {
                            node: kubeNode.label,
                            resource: selectedKubeItem.name,
                            namespace: selectedKubeItem.namespace || "-",
                            snippet: kubeDetailOutput.slice(0, 4000) || "(no output)",
                          }),
                        )
                      }
                      className="inline-flex items-center gap-1 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg transition-colors hover:bg-white"
                    >
                      <Bot size={12} aria-hidden="true" />
                      <span>{t("assistWb.kube.askAi")}</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => setSelectedKubeItem(null)}
                      aria-label={t("assist.close")}
                      className="rounded-md p-1 text-weak hover:bg-raised hover:text-neutral-100"
                    >
                      <X size={13} aria-hidden="true" />
                    </button>
                  </div>
                </div>

                <div className="flex items-center gap-1 border-b border-edge px-3">
                  {selectedKubeItem.kind === "pods" && (
                    <button
                      type="button"
                      onClick={() => {
                        setKubeDetailTab("logs");
                        void loadKubeDetail(
                          selectedKubeItem,
                          "logs",
                          kubeLogPrevious,
                          kubeLogTail,
                          kubeLogContainer,
                          userApproved,
                        );
                      }}
                      className={`border-b-2 px-2.5 py-1.5 text-[11px] ${
                        kubeDetailTab === "logs"
                          ? "border-neutral-100 font-medium text-neutral-100"
                          : "border-transparent text-weak hover:text-neutral-200"
                      }`}
                    >
                      {t("assistWb.kube.tabLogs")}
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => {
                      setKubeDetailTab("describe");
                      void loadKubeDetail(selectedKubeItem, "describe", false, kubeLogTail, "", userApproved);
                    }}
                    className={`border-b-2 px-2.5 py-1.5 text-[11px] ${
                      kubeDetailTab === "describe"
                        ? "border-neutral-100 font-medium text-neutral-100"
                        : "border-transparent text-weak hover:text-neutral-200"
                    }`}
                  >
                    {t("assistWb.kube.tabDescribe")}
                  </button>
                </div>

                {kubeDetailTab === "logs" && selectedKubeItem.kind === "pods" && (
                  <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3 py-2">
                    <label className="flex cursor-pointer items-center gap-1.5 text-[11px] text-neutral-200">
                      <input
                        type="checkbox"
                        checked={kubeLogPrevious}
                        onChange={(e) => {
                          setKubeLogPrevious(e.target.checked);
                          void loadKubeDetail(
                            selectedKubeItem,
                            "logs",
                            e.target.checked,
                            kubeLogTail,
                            kubeLogContainer,
                            userApproved,
                          );
                        }}
                        className="h-3.5 w-3.5 rounded border-edge bg-bg accent-neutral-200"
                      />
                      <span>{t("assistWb.kube.previousLogs")}</span>
                    </label>
                    <div className="w-28">
                      <Select
                        aria-label={t("assistWb.docker.tailAria")}
                        value={kubeLogTail}
                        options={tailSelectOptions}
                        onValueChange={(val) => {
                          setKubeLogTail(val);
                          void loadKubeDetail(
                            selectedKubeItem,
                            "logs",
                            kubeLogPrevious,
                            val,
                            kubeLogContainer,
                            userApproved,
                          );
                        }}
                        className="h-7 text-[11px]"
                      />
                    </div>
                    <input
                      type="text"
                      value={kubeLogContainer}
                      onChange={(e) => setKubeLogContainer(e.target.value)}
                      placeholder={t("assistWb.kube.containerPlaceholder")}
                      className="h-7 w-28 rounded-md border border-edge bg-bg px-2 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                    />
                  </div>
                )}

                <div className="min-h-0 flex-1 overflow-auto bg-bg p-3">
                  {kubeDetailLoading ? (
                    <div className="flex items-center gap-2 text-xs text-weak">
                      <Loader2 size={13} className="animate-spin" aria-hidden="true" />
                      <span>{t("assistWb.loading")}</span>
                    </div>
                  ) : (
                    <pre
                      data-testid="kube-detail-output"
                      className="whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-neutral-200 select-text"
                    >
                      {kubeDetailOutput || t("assistWb.noData")}
                    </pre>
                  )}
                </div>
              </aside>
            )}
          </div>
        </>
      )}
    </div>
  );
}
