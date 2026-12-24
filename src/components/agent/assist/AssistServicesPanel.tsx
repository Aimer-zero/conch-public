import { Bot, Loader2, RefreshCw, Search, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import type { ipc } from "../../../lib/ipc";
import type { RemoteAssistNodeInfo } from "../../../lib/types";
import { Select } from "../../Select";
import {
  parseJvmSummary,
  parseListeningPorts,
  parseOomEvents,
  parseProcessesList,
  parseServicesList,
  type ListeningPortRow,
  type ParsedJvmSummary,
  type ParsedOomEvents,
  type ParsedServicesList,
  type ProcessRow,
} from "../remoteAssistParsers";

const SERVICES_SUB_TABS = [
  { id: "units", labelKey: "assistWb.services.sub.units" },
  { id: "processes", labelKey: "assistWb.services.sub.processes" },
  { id: "ports", labelKey: "assistWb.services.sub.ports" },
  { id: "jvm_oom", labelKey: "assistWb.services.sub.jvmOom" },
] as const;

const RUNTIME_FILTERS = [
  { id: "all", labelKey: "assistWb.services.runtimeAll" },
  { id: "java", labelKey: "assistWb.services.runtimeJava" },
  { id: "node", labelKey: "assistWb.services.runtimeNode" },
  { id: "python", labelKey: "assistWb.services.runtimePython" },
  { id: "go", labelKey: "assistWb.services.runtimeGo" },
  { id: "nginx", labelKey: "assistWb.services.runtimeNginx" },
  { id: "db", labelKey: "assistWb.services.runtimeDb" },
] as const;

type ServicesSubView = "units" | "processes" | "ports" | "jvm_oom";
type RuntimeFilter = "all" | "java" | "node" | "python" | "go" | "nginx" | "db";

export function AssistServicesPanel({
  active,
  callNode,
  userApproved,
  onAskAi,
  servicesNode,
}: {
  active: boolean;
  callNode: typeof ipc.remoteAssistCallNode;
  userApproved: boolean;
  onAskAi: (prompt: string) => void;
  servicesNode: RemoteAssistNodeInfo;
}) {
  const { t } = useI18n();
  // Services & Processes state (Zero-Docker)
  const [servicesView, setServicesView] = useState<ServicesSubView>("units");
  const [servicesLoading, setServicesLoading] = useState(false);
  const [servicesError, setServicesError] = useState<string | null>(null);
  const [servicesList, setServicesList] = useState<ParsedServicesList | null>(null);
  const [servicesUnitFilter, setServicesUnitFilter] = useState<"all" | "abnormal">("all");
  const [servicesUnitSearch, setServicesUnitSearch] = useState("");
  const [selectedService, setSelectedService] = useState<string | null>(null);
  const [serviceLogTail, setServiceLogTail] = useState("200");
  const [serviceLogGrep, setServiceLogGrep] = useState("");
  const [serviceLogsLoading, setServiceLogsLoading] = useState(false);
  const [serviceLogsOutput, setServiceLogsOutput] = useState("");
  const [processesList, setProcessesList] = useState<ProcessRow[]>([]);
  const [processesSearch, setProcessesSearch] = useState("");
  const [processesRuntime, setProcessesRuntime] = useState<RuntimeFilter>("all");
  const [portsList, setPortsList] = useState<ListeningPortRow[]>([]);
  const [portsSearch, setPortsSearch] = useState("");
  const [jvmData, setJvmData] = useState<ParsedJvmSummary | null>(null);
  const [jvmPidDetail, setJvmPidDetail] = useState<ParsedJvmSummary | null>(null);
  const [selectedJvmPid, setSelectedJvmPid] = useState<number | null>(null);
  const [jvmDetailLoading, setJvmDetailLoading] = useState(false);
  const [oomData, setOomData] = useState<ParsedOomEvents | null>(null);
  const servicesLoadedKeyRef = useRef<string | null>(null);

  const listRequest = useRef(0);
  const logRequest = useRef(0);
  const jvmRequest = useRef(0);
  useLayoutEffect(() => {
    servicesLoadedKeyRef.current = null;
    setSelectedService(null);
    setServiceLogsOutput("");
    setServiceLogsLoading(false);
    setSelectedJvmPid(null);
    setJvmPidDetail(null);
    setJvmDetailLoading(false);
    setServicesError(null);
    return () => {
      listRequest.current++;
      logRequest.current++;
      jvmRequest.current++;
    };
  }, [servicesView]);

  // Services & Processes loaders (probe_services_ro)
  const loadServicesView = useCallback(
    async (view: ServicesSubView, approved: boolean) => {
      if (!servicesNode) return;
      const request = ++listRequest.current;
      setServicesLoading(true);
      setServicesError(null);
      try {
        if (view === "units") {
          const res = await callNode(
            servicesNode.peerId,
            "probe_services_ro",
            { action: "services" },
            approved,
          );
          if (request !== listRequest.current) return;
          if (!res.ok || res.isError) {
            setServicesError(res.content || "probe_services_ro(services) failed");
            setServicesList(null);
          } else {
            setServicesList(parseServicesList(res.content));
          }
        } else if (view === "processes") {
          const res = await callNode(
            servicesNode.peerId,
            "probe_services_ro",
            { action: "processes" },
            approved,
          );
          if (request !== listRequest.current) return;
          if (!res.ok || res.isError) {
            setServicesError(res.content || "probe_services_ro(processes) failed");
            setProcessesList([]);
          } else {
            setProcessesList(parseProcessesList(res.content));
          }
        } else if (view === "ports") {
          const res = await callNode(servicesNode.peerId, "probe_services_ro", { action: "ports" }, approved);
          if (request !== listRequest.current) return;
          if (!res.ok || res.isError) {
            setServicesError(res.content || "probe_services_ro(ports) failed");
            setPortsList([]);
          } else {
            setPortsList(parseListeningPorts(res.content));
          }
        } else {
          const [jvmRes, oomRes] = await Promise.all([
            callNode(servicesNode.peerId, "probe_services_ro", { action: "jvm" }, approved),
            callNode(servicesNode.peerId, "probe_services_ro", { action: "oom" }, approved),
          ]);
          if (request !== listRequest.current) return;
          const errs: string[] = [];
          if (!jvmRes.ok || jvmRes.isError) {
            errs.push(jvmRes.content || "probe_services_ro(jvm) failed");
            setJvmData(null);
          } else {
            setJvmData(parseJvmSummary(jvmRes.content));
          }
          if (!oomRes.ok || oomRes.isError) {
            errs.push(oomRes.content || "probe_services_ro(oom) failed");
            setOomData(null);
          } else {
            setOomData(parseOomEvents(oomRes.content));
          }
          if (errs.length > 0) setServicesError(errs.join(" | "));
        }
      } catch (error) {
        if (request === listRequest.current) setServicesError(errMsg(error));
      } finally {
        if (request === listRequest.current) setServicesLoading(false);
      }
    },
    [servicesNode, callNode],
  );

  useEffect(() => {
    if (!active || !servicesNode) return;
    const key = `${servicesNode.peerId}:${servicesView}`;
    if (servicesLoadedKeyRef.current === key) return;
    servicesLoadedKeyRef.current = key;
    void loadServicesView(servicesView, false);
  }, [active, servicesNode, servicesView, loadServicesView]);

  const loadServiceLogs = useCallback(
    async (service: string, tailStr: string, grepStr: string, approved: boolean) => {
      if (!servicesNode) return;
      const request = ++logRequest.current;
      setServiceLogsOutput("");
      setServiceLogsLoading(true);
      try {
        const args: Record<string, unknown> = {
          action: "service_logs",
          service,
          tail: Number(tailStr) || 200,
          ...(grepStr.trim() ? { grep: grepStr.trim() } : {}),
        };
        const res = await callNode(servicesNode.peerId, "probe_services_ro", args, approved);
        if (request === logRequest.current) setServiceLogsOutput(res.content || "");
      } catch (error) {
        if (request === logRequest.current) setServiceLogsOutput(errMsg(error));
      } finally {
        if (request === logRequest.current) setServiceLogsLoading(false);
      }
    },
    [servicesNode, callNode],
  );

  const loadJvmPidDetail = useCallback(
    async (pid: number, approved: boolean) => {
      if (!servicesNode) return;
      const request = ++jvmRequest.current;
      setJvmPidDetail(null);
      setServicesError(null);
      setSelectedJvmPid(pid);
      setJvmDetailLoading(true);
      try {
        const res = await callNode(
          servicesNode.peerId,
          "probe_services_ro",
          { action: "jvm", pid },
          approved,
        );
        if (request !== jvmRequest.current) return;
        if (!res.ok || res.isError) {
          setServicesError(res.content || "probe_services_ro(jvm) failed");
          setJvmPidDetail(null);
        } else {
          setJvmPidDetail(parseJvmSummary(res.content));
        }
      } catch (error) {
        if (request === jvmRequest.current) setServicesError(errMsg(error));
      } finally {
        if (request === jvmRequest.current) setJvmDetailLoading(false);
      }
    },
    [servicesNode, callNode],
  );

  const filteredServices = useMemo(() => {
    const items = servicesList?.items ?? [];
    const q = servicesUnitSearch.trim().toLowerCase();
    return items.filter((item) => {
      if (servicesUnitFilter === "abnormal") {
        const active = item.activeState.toLowerCase();
        const sub = item.subState.toLowerCase();
        const isNormal =
          (active === "active" || active === "running" || active === "online") &&
          sub !== "failed" &&
          sub !== "dead";
        if (isNormal) return false;
      }
      if (!q) return true;
      return (
        item.name.toLowerCase().includes(q) ||
        item.description.toLowerCase().includes(q) ||
        item.manager.toLowerCase().includes(q) ||
        item.activeState.toLowerCase().includes(q)
      );
    });
  }, [servicesList, servicesUnitFilter, servicesUnitSearch]);

  const filteredProcesses = useMemo(() => {
    const q = processesSearch.trim().toLowerCase();
    return processesList.filter((proc) => {
      if (processesRuntime !== "all") {
        const rt = proc.runtime.toLowerCase();
        if (processesRuntime === "db") {
          if (!["mysql", "postgres", "postgresql", "redis", "db", "mongodb"].includes(rt)) return false;
        } else if (rt !== processesRuntime) {
          return false;
        }
      }
      if (!q) return true;
      return (
        String(proc.pid).includes(q) ||
        proc.name.toLowerCase().includes(q) ||
        proc.user.toLowerCase().includes(q) ||
        proc.command.toLowerCase().includes(q) ||
        proc.runtime.toLowerCase().includes(q)
      );
    });
  }, [processesList, processesRuntime, processesSearch]);

  const filteredPorts = useMemo(() => {
    const q = portsSearch.trim().toLowerCase();
    if (!q) return portsList;
    return portsList.filter(
      (p) =>
        String(p.port).includes(q) ||
        p.bind.toLowerCase().includes(q) ||
        p.proto.toLowerCase().includes(q) ||
        p.process.toLowerCase().includes(q) ||
        (p.pid != null && String(p.pid).includes(q)),
    );
  }, [portsList, portsSearch]);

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
      {/* Sub-pill Toolbar */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-edge bg-panel px-4 py-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="rounded border border-edge bg-bg px-2 py-0.5 font-mono text-[11px] text-neutral-300">
            {t("assistWb.targetNodeBadge", { label: servicesNode.label })}
          </span>
          <div className="inline-flex rounded-md border border-edge bg-bg p-0.5">
            {SERVICES_SUB_TABS.map((sub) => (
              <button
                key={sub.id}
                type="button"
                onClick={() => setServicesView(sub.id)}
                className={`rounded px-2.5 py-0.5 text-[11px] transition-colors ${
                  servicesView === sub.id
                    ? "bg-raised font-medium text-neutral-100"
                    : "text-weak hover:text-neutral-200"
                }`}
              >
                {t(sub.labelKey)}
              </button>
            ))}
          </div>
        </div>

        <div className="flex items-center gap-2">
          {servicesView === "processes" && (
            <button
              type="button"
              onClick={() => {
                const snippet = filteredProcesses
                  .slice(0, 25)
                  .map(
                    (p) =>
                      `PID=${p.pid} [${p.runtime}] user=${p.user} cpu=${p.cpuPct}% mem=${p.memPct}% rss=${p.rssMb}MB cmd=${p.command || p.name}`,
                  )
                  .join("\n");
                onAskAi(
                  t("assistWb.prompt.processes", {
                    node: servicesNode.label,
                    snippet: snippet || "(no processes)",
                  }),
                );
              }}
              className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg transition-colors hover:bg-white"
            >
              <Bot size={12} aria-hidden="true" />
              <span>{t("assistWb.services.askAiProcs")}</span>
            </button>
          )}
          {servicesView === "jvm_oom" && (
            <button
              type="button"
              onClick={() => {
                const activeJvm = jvmPidDetail ?? jvmData;
                const parts: string[] = [];
                if (jvmData?.processes.length) {
                  parts.push(
                    `[JVM Processes]\n${jvmData.processes
                      .map((p) => `PID=${p.pid} ${p.mainClass}${p.gcUtil ? ` | ${p.gcUtil}` : ""}`)
                      .join("\n")}`,
                  );
                } else if (jvmData?.message) {
                  parts.push(`[JVM] ${jvmData.message}`);
                }
                if (activeJvm?.gcUtil) {
                  parts.push(`[jstat -gcutil]\n${activeJvm.gcUtil}`);
                }
                if (activeJvm?.threadSummary) {
                  const ts = activeJvm.threadSummary;
                  parts.push(
                    `[jstack Summary] total=${ts.total} runnable=${ts.runnable} blocked=${ts.blocked} waiting=${ts.waiting} timed_waiting=${ts.timedWaiting} deadlocks=${ts.deadlocks}`,
                  );
                }
                if (activeJvm?.blockedStack) {
                  parts.push(`[Blocked/Deadlock Stack]\n${activeJvm.blockedStack.slice(0, 2000)}`);
                }
                if (oomData) {
                  parts.push(
                    `[Kernel OOM Events: ${oomData.count}]\n${oomData.events.slice(0, 20).join("\n") || "(none)"}`,
                  );
                }
                onAskAi(
                  t("assistWb.prompt.jvmOom", {
                    node: servicesNode.label,
                    snippet: parts.join("\n\n").slice(0, 4000) || "(no data)",
                  }),
                );
              }}
              className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg transition-colors hover:bg-white"
            >
              <Bot size={12} aria-hidden="true" />
              <span>{t("assistWb.services.askAiJvmOom")}</span>
            </button>
          )}
          <button
            type="button"
            disabled={servicesLoading}
            onClick={() => void loadServicesView(servicesView, userApproved)}
            className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:bg-raised disabled:opacity-40"
          >
            <RefreshCw size={12} className={servicesLoading ? "animate-spin" : ""} aria-hidden="true" />
            <span>{t("assistWb.refresh")}</span>
          </button>
        </div>
      </div>

      {servicesError && (
        <p
          role="alert"
          className="mx-4 mt-3 shrink-0 rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
        >
          {servicesError}
        </p>
      )}

      {/* Sub-view 1: System Services (systemd / pm2 / supervisor) + journalctl */}
      {servicesView === "units" && (
        <div className="flex min-h-0 flex-1 overflow-hidden">
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden p-4">
            <div className="mb-3 flex shrink-0 flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <div className="inline-flex rounded-md border border-edge bg-panel p-0.5">
                  <button
                    type="button"
                    onClick={() => setServicesUnitFilter("all")}
                    className={`rounded px-2.5 py-0.5 text-[11px] transition-colors ${
                      servicesUnitFilter === "all"
                        ? "bg-raised font-medium text-neutral-100"
                        : "text-weak hover:text-neutral-200"
                    }`}
                  >
                    {t("assistWb.services.filterAll")}
                  </button>
                  <button
                    type="button"
                    onClick={() => setServicesUnitFilter("abnormal")}
                    className={`rounded px-2.5 py-0.5 text-[11px] transition-colors ${
                      servicesUnitFilter === "abnormal"
                        ? "bg-raised font-medium text-neutral-100"
                        : "text-weak hover:text-neutral-200"
                    }`}
                  >
                    {t("assistWb.services.filterAbnormal")}
                  </button>
                </div>

                <div className="relative flex items-center">
                  <Search
                    size={12}
                    className="pointer-events-none absolute left-2.5 text-weak"
                    aria-hidden="true"
                  />
                  <input
                    type="text"
                    value={servicesUnitSearch}
                    onChange={(e) => setServicesUnitSearch(e.target.value)}
                    placeholder={t("assistWb.services.searchUnitsPlaceholder")}
                    className="w-56 rounded-md border border-edge bg-panel py-1 pl-7 pr-2.5 text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                  />
                </div>
              </div>

              {servicesList && servicesList.managers.length > 0 && (
                <div className="flex flex-wrap items-center gap-1.5">
                  {servicesList.managers.map((mgr) => (
                    <span
                      key={mgr}
                      className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-neutral-300"
                    >
                      {mgr}
                    </span>
                  ))}
                </div>
              )}
            </div>

            <div className="min-h-0 flex-1 overflow-auto">
              {servicesList?.rawFallback ? (
                <pre className="rounded-md border border-edge bg-panel p-3 font-mono text-[11px] text-neutral-200">
                  {servicesList.rawFallback}
                </pre>
              ) : filteredServices.length === 0 && !servicesLoading ? (
                <p className="rounded-md border border-edge bg-panel px-4 py-6 text-center text-xs text-weak">
                  {t("assistWb.services.noUnits")}
                </p>
              ) : (
                <div className="overflow-x-auto rounded-lg border border-edge bg-panel">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                      <tr>
                        <th className="px-3 py-2 font-medium">{t("assistWb.services.colManager")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.services.colName")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.services.colState")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.services.colDesc")}</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-edge">
                      {filteredServices.map((svc) => {
                        const act = svc.activeState.toLowerCase();
                        const sub = svc.subState.toLowerCase();
                        const isFailed =
                          act === "failed" || act === "errored" || act === "fatal" || sub === "failed";
                        const isActivating =
                          act === "activating" || act === "reloading" || act === "deactivating";
                        const isActive =
                          !isFailed && (act === "active" || act === "running" || act === "online");
                        const stateColor = isFailed
                          ? "text-danger"
                          : isActivating
                            ? "text-warn"
                            : isActive
                              ? "text-ok"
                              : "text-weak";
                        const dotColor = isFailed
                          ? "bg-danger"
                          : isActivating
                            ? "bg-warn"
                            : isActive
                              ? "bg-ok"
                              : "bg-neutral-500";
                        const selected = selectedService === svc.name;
                        return (
                          <tr
                            key={`${svc.manager}:${svc.name}`}
                            onClick={() => {
                              setSelectedService(svc.name);
                              void loadServiceLogs(svc.name, serviceLogTail, serviceLogGrep, userApproved);
                            }}
                            className={`cursor-pointer transition-colors ${
                              selected ? "bg-raised" : "hover:bg-raised/40"
                            }`}
                          >
                            <td className="px-3 py-2">
                              <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
                                {svc.manager}
                              </span>
                            </td>
                            <td className="px-3 py-2 font-mono font-medium text-neutral-100">{svc.name}</td>
                            <td className="px-3 py-2 font-mono text-[11px]">
                              <span className={`inline-flex items-center gap-1.5 ${stateColor}`}>
                                <span className={`h-1.5 w-1.5 rounded-full ${dotColor}`} aria-hidden="true" />
                                <span>
                                  {svc.activeState}
                                  {svc.subState ? ` (${svc.subState})` : ""}
                                </span>
                              </span>
                            </td>
                            <td
                              className="max-w-[340px] truncate px-3 py-2 text-[11px] text-weak"
                              title={svc.description}
                            >
                              {svc.description || "-"}
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              )}
            </div>
          </div>

          {/* Right journalctl logs drawer */}
          {selectedService && (
            <aside className="flex w-[44%] min-w-[320px] max-w-[560px] flex-col border-l border-edge bg-sidebar">
              <div className="flex items-center justify-between gap-2 border-b border-edge px-3 py-2">
                <div className="min-w-0">
                  <div className="truncate font-mono text-xs font-medium text-neutral-100">
                    {selectedService}
                  </div>
                  <div className="text-[10px] text-weak">{t("assistWb.services.journalLogsTitle")}</div>
                </div>
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() =>
                      onAskAi(
                        t("assistWb.prompt.serviceLogs", {
                          node: servicesNode.label,
                          service: selectedService,
                          snippet: serviceLogsOutput.slice(0, 4000) || "(no logs)",
                        }),
                      )
                    }
                    className="inline-flex items-center gap-1 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg transition-colors hover:bg-white"
                  >
                    <Bot size={12} aria-hidden="true" />
                    <span>{t("assistWb.services.askAiService")}</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => setSelectedService(null)}
                    aria-label={t("assist.close")}
                    className="rounded-md p-1 text-weak hover:bg-raised hover:text-neutral-100"
                  >
                    <X size={13} aria-hidden="true" />
                  </button>
                </div>
              </div>

              <div className="flex flex-wrap items-center gap-1.5 border-b border-edge bg-panel px-3 py-2">
                <div className="w-28">
                  <Select
                    aria-label={t("assistWb.services.tailAria")}
                    value={serviceLogTail}
                    options={tailSelectOptions}
                    onValueChange={(val) => {
                      setServiceLogTail(val);
                      void loadServiceLogs(selectedService, val, serviceLogGrep, userApproved);
                    }}
                    className="h-7 text-[11px]"
                  />
                </div>
                <input
                  type="text"
                  value={serviceLogGrep}
                  onChange={(e) => setServiceLogGrep(e.target.value)}
                  placeholder={t("assistWb.services.grepPlaceholder")}
                  className="h-7 min-w-[120px] flex-1 rounded-md border border-edge bg-bg px-2 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                />
                <button
                  type="button"
                  disabled={serviceLogsLoading}
                  onClick={() =>
                    void loadServiceLogs(selectedService, serviceLogTail, serviceLogGrep, userApproved)
                  }
                  className="inline-flex h-7 items-center gap-1 rounded-md border border-edge bg-bg px-2 text-[11px] text-neutral-200 hover:bg-raised"
                >
                  <RefreshCw
                    size={11}
                    className={serviceLogsLoading ? "animate-spin" : ""}
                    aria-hidden="true"
                  />
                  <span>{t("assistWb.refresh")}</span>
                </button>
              </div>

              <div className="min-h-0 flex-1 overflow-auto bg-bg p-3">
                {serviceLogsLoading ? (
                  <div className="flex items-center gap-2 text-xs text-weak">
                    <Loader2 size={13} className="animate-spin" aria-hidden="true" />
                    <span>{t("assistWb.loading")}</span>
                  </div>
                ) : (
                  <pre
                    data-testid="service-logs-output"
                    className="whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-neutral-200 select-text"
                  >
                    {serviceLogsOutput || t("assistWb.noData")}
                  </pre>
                )}
              </div>
            </aside>
          )}
        </div>
      )}

      {/* Sub-view 2: Application Processes */}
      {servicesView === "processes" && (
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden p-4">
          <div className="mb-3 flex shrink-0 flex-wrap items-center gap-2">
            <div className="relative flex items-center">
              <Search
                size={12}
                className="pointer-events-none absolute left-2.5 text-weak"
                aria-hidden="true"
              />
              <input
                type="text"
                value={processesSearch}
                onChange={(e) => setProcessesSearch(e.target.value)}
                placeholder={t("assistWb.services.searchProcsPlaceholder")}
                className="w-64 rounded-md border border-edge bg-panel py-1 pl-7 pr-2.5 text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
              />
            </div>
            <div className="inline-flex flex-wrap rounded-md border border-edge bg-panel p-0.5">
              {RUNTIME_FILTERS.map((rt) => (
                <button
                  key={rt.id}
                  type="button"
                  onClick={() => setProcessesRuntime(rt.id)}
                  className={`rounded px-2 py-0.5 text-[11px] transition-colors ${
                    processesRuntime === rt.id
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  {t(rt.labelKey)}
                </button>
              ))}
            </div>
          </div>

          <div className="min-h-0 flex-1 overflow-auto">
            {filteredProcesses.length === 0 && !servicesLoading ? (
              <p className="rounded-md border border-edge bg-panel px-4 py-6 text-center text-xs text-weak">
                {t("assistWb.services.noProcesses")}
              </p>
            ) : (
              <div className="overflow-x-auto rounded-lg border border-edge bg-panel">
                <table className="w-full border-collapse text-left text-xs">
                  <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                    <tr>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colPid")}</th>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colRuntime")}</th>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colUser")}</th>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colCpu")}</th>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colMem")}</th>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colRss")}</th>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colCommand")}</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-edge font-mono text-[11px]">
                    {filteredProcesses.map((proc) => {
                      const cpuHigh = proc.cpuPct >= 80;
                      const cpuWarn = !cpuHigh && proc.cpuPct >= 50;
                      return (
                        <tr key={proc.pid} className="hover:bg-raised/40">
                          <td className="px-3 py-2 text-neutral-200">{proc.pid}</td>
                          <td className="px-3 py-2">
                            <span className="rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] uppercase text-neutral-300">
                              {proc.runtime}
                            </span>
                          </td>
                          <td className="px-3 py-2 text-weak">{proc.user}</td>
                          <td
                            className={`px-3 py-2 ${
                              cpuHigh
                                ? "font-semibold text-danger"
                                : cpuWarn
                                  ? "text-warn"
                                  : "text-neutral-200"
                            }`}
                          >
                            {proc.cpuPct.toFixed(1)}%
                          </td>
                          <td className="px-3 py-2 text-neutral-300">{proc.memPct.toFixed(1)}%</td>
                          <td className="px-3 py-2 text-weak">{proc.rssMb.toFixed(1)} MB</td>
                          <td
                            className="max-w-[420px] truncate px-3 py-2 text-neutral-200"
                            title={proc.command || proc.name}
                          >
                            {proc.command || proc.name}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      )}

      {/* Sub-view 3: Listening Ports */}
      {servicesView === "ports" && (
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden p-4">
          <div className="mb-3 flex shrink-0 flex-wrap items-center justify-between gap-2">
            <div className="relative flex items-center">
              <Search
                size={12}
                className="pointer-events-none absolute left-2.5 text-weak"
                aria-hidden="true"
              />
              <input
                type="text"
                value={portsSearch}
                onChange={(e) => setPortsSearch(e.target.value)}
                placeholder={t("assistWb.services.searchPortsPlaceholder")}
                className="w-64 rounded-md border border-edge bg-panel py-1 pl-7 pr-2.5 text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
              />
            </div>
            <span className="rounded border border-edge bg-panel px-2 py-0.5 font-mono text-[10px] text-weak">
              {t("assistWb.services.portsCount", { count: filteredPorts.length })}
            </span>
          </div>

          <div className="min-h-0 flex-1 overflow-auto">
            {filteredPorts.length === 0 && !servicesLoading ? (
              <p className="rounded-md border border-edge bg-panel px-4 py-6 text-center text-xs text-weak">
                {t("assistWb.services.noPorts")}
              </p>
            ) : (
              <div className="overflow-x-auto rounded-lg border border-edge bg-panel">
                <table className="w-full border-collapse text-left text-xs">
                  <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                    <tr>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colProto")}</th>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colBind")}</th>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colPort")}</th>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colPid")}</th>
                      <th className="px-3 py-2 font-medium">{t("assistWb.services.colProcess")}</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-edge font-mono text-[11px]">
                    {filteredPorts.map((item, idx) => (
                      <tr
                        key={`${item.proto}-${item.bind}-${item.port}-${idx}`}
                        className="hover:bg-raised/40"
                      >
                        <td className="px-3 py-2 uppercase text-weak">{item.proto}</td>
                        <td className="px-3 py-2 text-neutral-300">{item.bind}</td>
                        <td className="px-3 py-2 font-medium text-neutral-100">{item.port}</td>
                        <td className="px-3 py-2 text-weak">{item.pid ?? "-"}</td>
                        <td className="px-3 py-2 text-neutral-200">{item.process || "-"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      )}

      {/* Sub-view 4: JVM & OOM */}
      {servicesView === "jvm_oom" && (
        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
          {/* JVM Section */}
          <section className="space-y-3 rounded-lg border border-edge bg-panel p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h2 className="text-xs font-medium text-neutral-100">{t("assistWb.services.jvmTitle")}</h2>
              {jvmData?.available && jvmData.processes.length > 0 && (
                <span className="text-[11px] text-weak">{t("assistWb.services.jvmSelectHint")}</span>
              )}
            </div>

            {!jvmData ? (
              servicesLoading && (
                <div className="flex items-center gap-2 text-xs text-weak">
                  <Loader2 size={13} className="animate-spin" aria-hidden="true" />
                  <span>{t("assistWb.loading")}</span>
                </div>
              )
            ) : !jvmData.available ? (
              <p className="rounded-md border border-edge bg-bg px-3 py-4 text-xs text-weak">
                {jvmData.message || t("assistWb.services.jvmUnavailable")}
              </p>
            ) : (
              <div className="space-y-3">
                {jvmData.processes.length > 0 ? (
                  <div className="overflow-x-auto rounded-md border border-edge bg-bg">
                    <table className="w-full border-collapse text-left text-xs">
                      <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                        <tr>
                          <th className="px-3 py-2 font-medium">{t("assistWb.services.colPid")}</th>
                          <th className="px-3 py-2 font-medium">{t("assistWb.services.jvmColMainClass")}</th>
                          <th className="px-3 py-2 font-medium">{t("assistWb.services.jvmColGc")}</th>
                        </tr>
                      </thead>
                      <tbody className="divide-y divide-edge font-mono text-[11px]">
                        {jvmData.processes.map((proc) => {
                          const selected = selectedJvmPid === proc.pid;
                          return (
                            <tr
                              key={proc.pid}
                              onClick={() => void loadJvmPidDetail(proc.pid, userApproved)}
                              className={`cursor-pointer transition-colors ${
                                selected ? "bg-raised" : "hover:bg-raised/40"
                              }`}
                            >
                              <td className="px-3 py-2 font-medium text-neutral-100">{proc.pid}</td>
                              <td className="px-3 py-2 text-neutral-200">{proc.mainClass}</td>
                              <td className="max-w-[360px] truncate px-3 py-2 text-[10px] text-weak">
                                {proc.gcUtil ? proc.gcUtil.split(/\r?\n/).pop() : "-"}
                              </td>
                            </tr>
                          );
                        })}
                      </tbody>
                    </table>
                  </div>
                ) : (
                  <p className="rounded-md border border-edge bg-bg px-3 py-3 text-xs text-weak">
                    {t("assistWb.services.jvmUnavailable")}
                  </p>
                )}

                {jvmDetailLoading && (
                  <div className="flex items-center gap-2 text-xs text-weak">
                    <Loader2 size={13} className="animate-spin" aria-hidden="true" />
                    <span>{t("assistWb.loading")}</span>
                  </div>
                )}

                {(() => {
                  const detail =
                    jvmPidDetail ?? (jvmData.threadSummary || jvmData.blockedStack ? jvmData : null);
                  if (!detail) return null;
                  return (
                    <div
                      data-testid="jvm-detail-panel"
                      className="space-y-2.5 rounded-md border border-edge bg-bg p-3"
                    >
                      {detail.gcUtil && (
                        <div className="space-y-1">
                          <span className="block text-[11px] font-medium text-neutral-200">
                            {t("assistWb.services.jvmGcLabel")}
                          </span>
                          <pre className="overflow-x-auto whitespace-pre rounded border border-edge bg-panel px-2.5 py-2 font-mono text-[10px] text-neutral-200 select-text">
                            {detail.gcUtil}
                          </pre>
                        </div>
                      )}

                      {detail.threadSummary && (
                        <div className="space-y-1.5">
                          <span className="block text-[11px] font-medium text-neutral-200">
                            {t("assistWb.services.jvmThreadsLabel")}
                          </span>
                          {detail.threadSummary.error ? (
                            <p className="text-[11px] text-warn">{detail.threadSummary.error}</p>
                          ) : (
                            <div className="flex flex-wrap items-center gap-2 font-mono text-[11px]">
                              <span className="rounded border border-edge bg-panel px-2 py-0.5 text-neutral-200">
                                RUNNABLE: {detail.threadSummary.runnable}
                              </span>
                              <span
                                className={`rounded border px-2 py-0.5 ${
                                  detail.threadSummary.blocked > 0
                                    ? "border-danger/40 bg-danger/10 font-semibold text-danger"
                                    : "border-edge bg-panel text-neutral-300"
                                }`}
                              >
                                BLOCKED: {detail.threadSummary.blocked}
                              </span>
                              <span className="rounded border border-edge bg-panel px-2 py-0.5 text-weak">
                                WAITING: {detail.threadSummary.waiting}
                              </span>
                              <span className="rounded border border-edge bg-panel px-2 py-0.5 text-weak">
                                TIMED_WAITING: {detail.threadSummary.timedWaiting}
                              </span>
                              <span
                                className={`rounded border px-2 py-0.5 ${
                                  detail.threadSummary.deadlocks > 0
                                    ? "border-danger/40 bg-danger/10 font-semibold text-danger"
                                    : "border-ok/30 bg-ok/10 text-ok"
                                }`}
                              >
                                {t("assistWb.services.jvmDeadlocks", {
                                  count: detail.threadSummary.deadlocks,
                                })}
                              </span>
                            </div>
                          )}
                        </div>
                      )}

                      {detail.blockedStack ? (
                        <div className="space-y-1">
                          <span className="block text-[11px] font-medium text-neutral-200">
                            {t("assistWb.services.jvmBlockedStackLabel")}
                          </span>
                          <pre
                            data-testid="jvm-blocked-stack"
                            className="max-h-56 overflow-auto whitespace-pre-wrap break-words rounded border border-edge bg-panel p-2.5 font-mono text-[10px] leading-relaxed text-neutral-200 select-text"
                          >
                            {detail.blockedStack}
                          </pre>
                        </div>
                      ) : (
                        detail.threadSummary &&
                        !detail.threadSummary.error && (
                          <p className="text-[11px] text-weak">{t("assistWb.services.jvmNoBlocked")}</p>
                        )
                      )}
                    </div>
                  );
                })()}
              </div>
            )}
          </section>

          {/* Kernel OOM Section */}
          <section className="space-y-2.5 rounded-lg border border-edge bg-panel p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <h2 className="text-xs font-medium text-neutral-100">{t("assistWb.services.oomTitle")}</h2>
                {oomData && (
                  <span
                    className={`rounded border px-1.5 py-0.5 font-mono text-[10px] ${
                      oomData.count > 0
                        ? "border-danger/40 bg-danger/10 text-danger"
                        : "border-ok/30 bg-ok/10 text-ok"
                    }`}
                  >
                    {t("assistWb.services.oomCount", { count: oomData.count })}
                  </span>
                )}
                {oomData?.source && (
                  <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                    {oomData.source}
                  </span>
                )}
              </div>
            </div>

            {!oomData || oomData.events.length === 0 ? (
              <p className="rounded-md border border-edge bg-bg px-3 py-4 text-xs text-weak">
                {t("assistWb.services.oomEmpty")}
                {oomData?.note ? ` (${oomData.note})` : ""}
              </p>
            ) : (
              <div
                data-testid="oom-events-list"
                className="max-h-60 divide-y divide-edge overflow-y-auto rounded-md border border-edge bg-bg font-mono text-[11px]"
              >
                {oomData.events.map((line, idx) => (
                  <div
                    key={idx}
                    className="border-l-2 border-danger/60 px-3 py-1.5 text-neutral-200 select-text"
                  >
                    {line}
                  </div>
                ))}
              </div>
            )}
          </section>
        </div>
      )}
    </div>
  );
}
