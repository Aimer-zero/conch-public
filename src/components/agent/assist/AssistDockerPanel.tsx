import { Bot, Loader2, RefreshCw, Search, ServerCog, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import type { ipc } from "../../../lib/ipc";
import type { RemoteAssistNodeInfo } from "../../../lib/types";
import { Select } from "../../Select";
import {
  parseDockerCompose,
  parseDockerContainers,
  type ParsedDockerComposeRow,
  type ParsedDockerContainer,
} from "../remoteAssistParsers";

export function AssistDockerPanel({
  active,
  callNode,
  userApproved,
  onAskAi,
  dockerNode,
  setActiveTab,
}: {
  active: boolean;
  callNode: typeof ipc.remoteAssistCallNode;
  userApproved: boolean;
  onAskAi: (prompt: string) => void;
  dockerNode: RemoteAssistNodeInfo | null;
  setActiveTab: (tab: "services") => void;
}) {
  const { t } = useI18n();
  // Docker state
  const [dockerView, setDockerView] = useState<"containers" | "compose">("containers");
  const [dockerSearch, setDockerSearch] = useState("");
  const [dockerLoading, setDockerLoading] = useState(false);
  const [dockerError, setDockerError] = useState<string | null>(null);
  const [dockerContainers, setDockerContainers] = useState<ParsedDockerContainer[]>([]);
  const [dockerRawFallback, setDockerRawFallback] = useState<string | null>(null);
  const [dockerCompose, setDockerCompose] = useState<ParsedDockerComposeRow[]>([]);
  const [dockerComposeRaw, setDockerComposeRaw] = useState<string | null>(null);
  const [selectedContainer, setSelectedContainer] = useState<string | null>(null);
  const [dockerDetailTab, setDockerDetailTab] = useState<"logs" | "inspect">("logs");
  const [dockerLogTail, setDockerLogTail] = useState("200");
  const [dockerLogGrep, setDockerLogGrep] = useState("");
  const [dockerDetailLoading, setDockerDetailLoading] = useState(false);
  const [dockerDetailOutput, setDockerDetailOutput] = useState("");
  const dockerLoadedKeyRef = useRef<string | null>(null);
  const dockerListRequest = useRef(0);
  const dockerDetailRequest = useRef(0);

  // Invalidate both result streams before painting a different target or Docker view.
  useLayoutEffect(() => {
    dockerLoadedKeyRef.current = null;
    setDockerContainers([]);
    setDockerCompose([]);
    setDockerRawFallback(null);
    setDockerComposeRaw(null);
    setDockerError(null);
    setSelectedContainer(null);
    setDockerDetailOutput("");
    setDockerLoading(false);
    setDockerDetailLoading(false);
    return () => {
      dockerListRequest.current++;
      dockerDetailRequest.current++;
    };
  }, [dockerNode?.peerId, dockerNode?.connectedAtMs, dockerNode?.sasCode, dockerView]);

  // Docker loaders
  const loadDockerList = useCallback(
    async (view: "containers" | "compose", approved: boolean) => {
      if (!dockerNode) return;
      const request = ++dockerListRequest.current;
      setDockerLoading(true);
      setDockerError(null);
      try {
        if (view === "containers") {
          const [psRes, statsRes] = await Promise.all([
            callNode(dockerNode.peerId, "probe_docker_readonly", { action: "ps" }, approved),
            callNode(dockerNode.peerId, "probe_docker_readonly", { action: "stats" }, approved).catch(
              () => null,
            ),
          ]);
          if (request !== dockerListRequest.current) return;
          if (!psRes.ok || psRes.isError) {
            setDockerError(psRes.content || "docker ps failed");
            setDockerContainers([]);
            setDockerRawFallback(null);
          } else {
            const parsed = parseDockerContainers(
              psRes.content,
              statsRes && statsRes.ok && !statsRes.isError ? statsRes.content : undefined,
            );
            setDockerContainers(parsed.items);
            setDockerRawFallback(parsed.rawFallback);
          }
        } else {
          const composeRes = await callNode(
            dockerNode.peerId,
            "probe_docker_readonly",
            { action: "compose_ls" },
            approved,
          );
          if (request !== dockerListRequest.current) return;
          if (!composeRes.ok || composeRes.isError) {
            setDockerError(composeRes.content || "docker compose ls failed");
          } else {
            const parsed = parseDockerCompose(composeRes.content);
            setDockerCompose(parsed.items);
            setDockerComposeRaw(parsed.rawFallback);
          }
        }
      } catch (error) {
        if (request === dockerListRequest.current) setDockerError(errMsg(error));
      } finally {
        if (request === dockerListRequest.current) setDockerLoading(false);
      }
    },
    [dockerNode, callNode],
  );

  useEffect(() => {
    if (!active || !dockerNode) return;
    const key = `${dockerNode.peerId}:${dockerView}`;
    if (dockerLoadedKeyRef.current === key) return;
    dockerLoadedKeyRef.current = key;
    void loadDockerList(dockerView, false);
  }, [active, dockerNode, dockerView, loadDockerList]);

  const loadDockerDetail = useCallback(
    async (
      container: string,
      tab: "logs" | "inspect",
      tailStr: string,
      grepStr: string,
      approved: boolean,
    ) => {
      if (!dockerNode) return;
      const request = ++dockerDetailRequest.current;
      setDockerDetailOutput("");
      setDockerDetailLoading(true);
      try {
        const args: Record<string, unknown> =
          tab === "logs"
            ? {
                action: "logs",
                container,
                tail: Number(tailStr) || 200,
                ...(grepStr.trim() ? { grep: grepStr.trim() } : {}),
              }
            : { action: "inspect", container };
        const res = await callNode(dockerNode.peerId, "probe_docker_readonly", args, approved);
        if (request === dockerDetailRequest.current) setDockerDetailOutput(res.content || "");
      } catch (error) {
        if (request === dockerDetailRequest.current) setDockerDetailOutput(errMsg(error));
      } finally {
        if (request === dockerDetailRequest.current) setDockerDetailLoading(false);
      }
    },
    [dockerNode, callNode],
  );

  const filteredContainers = useMemo(() => {
    const q = dockerSearch.trim().toLowerCase();
    if (!q) return dockerContainers;
    return dockerContainers.filter(
      (c) =>
        c.name.toLowerCase().includes(q) ||
        c.image.toLowerCase().includes(q) ||
        c.status.toLowerCase().includes(q),
    );
  }, [dockerContainers, dockerSearch]);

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
      {!dockerNode ? (
        <div className="flex flex-1 items-center justify-center p-6">
          <div className="flex max-w-md flex-col items-center gap-3 rounded-lg border border-edge bg-panel px-5 py-5 text-center">
            <p className="text-xs leading-5 text-weak">{t("assistWb.docker.empty")}</p>
            <button
              type="button"
              onClick={() => setActiveTab("services")}
              className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-bg px-3 py-1.5 text-xs font-medium text-neutral-100 transition-colors hover:bg-raised"
            >
              <ServerCog size={13} aria-hidden="true" />
              <span>{t("assistWb.docker.goToServices")}</span>
            </button>
          </div>
        </div>
      ) : (
        <>
          <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-edge bg-panel px-4 py-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="rounded border border-edge bg-bg px-2 py-0.5 font-mono text-[11px] text-neutral-300">
                {t("assistWb.targetNodeBadge", { label: dockerNode.label })}
              </span>
              <div className="inline-flex rounded-md border border-edge bg-bg p-0.5">
                <button
                  type="button"
                  onClick={() => setDockerView("containers")}
                  className={`rounded px-2.5 py-0.5 text-[11px] transition-colors ${
                    dockerView === "containers"
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  {t("assistWb.docker.viewContainers")}
                </button>
                <button
                  type="button"
                  onClick={() => setDockerView("compose")}
                  className={`rounded px-2.5 py-0.5 text-[11px] transition-colors ${
                    dockerView === "compose"
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  {t("assistWb.docker.viewCompose")}
                </button>
              </div>
              {dockerView === "containers" && (
                <div className="relative flex items-center">
                  <Search
                    size={12}
                    className="pointer-events-none absolute left-2.5 text-weak"
                    aria-hidden="true"
                  />
                  <input
                    type="text"
                    value={dockerSearch}
                    onChange={(e) => setDockerSearch(e.target.value)}
                    placeholder={t("assistWb.docker.searchPlaceholder")}
                    className="w-56 rounded-md border border-edge bg-bg py-1 pl-7 pr-2.5 text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                  />
                </div>
              )}
            </div>
            <button
              type="button"
              disabled={dockerLoading}
              onClick={() => void loadDockerList(dockerView, userApproved)}
              className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:bg-raised disabled:opacity-40"
            >
              <RefreshCw size={12} className={dockerLoading ? "animate-spin" : ""} aria-hidden="true" />
              <span>{t("assistWb.refresh")}</span>
            </button>
          </div>

          {dockerError && (
            <p
              role="alert"
              className="mx-4 mt-3 rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
            >
              {dockerError}
            </p>
          )}

          <div className="flex min-h-0 flex-1 overflow-hidden">
            {/* Left / main table */}
            <div className="min-h-0 flex-1 overflow-auto p-4">
              {dockerView === "containers" ? (
                dockerRawFallback ? (
                  <pre className="rounded-md border border-edge bg-panel p-3 font-mono text-[11px] text-neutral-200">
                    {dockerRawFallback}
                  </pre>
                ) : filteredContainers.length === 0 && !dockerLoading ? (
                  <p className="rounded-md border border-edge bg-panel px-4 py-6 text-center text-xs text-weak">
                    {t("assistWb.docker.noContainers")}
                  </p>
                ) : (
                  <div className="overflow-x-auto rounded-lg border border-edge bg-panel">
                    <table className="w-full border-collapse text-left text-xs">
                      <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                        <tr>
                          <th className="px-3 py-2 font-medium">{t("assistWb.docker.colName")}</th>
                          <th className="px-3 py-2 font-medium">{t("assistWb.docker.colImage")}</th>
                          <th className="px-3 py-2 font-medium">{t("assistWb.docker.colStatus")}</th>
                          <th className="px-3 py-2 font-medium">{t("assistWb.docker.colCpu")}</th>
                          <th className="px-3 py-2 font-medium">{t("assistWb.docker.colMem")}</th>
                          <th className="px-3 py-2 font-medium">{t("assistWb.docker.colPorts")}</th>
                        </tr>
                      </thead>
                      <tbody className="divide-y divide-edge">
                        {filteredContainers.map((c) => {
                          const isRunning =
                            c.state.toLowerCase() === "running" || c.status.toLowerCase().startsWith("up");
                          const selected = selectedContainer === c.name;
                          return (
                            <tr
                              key={c.id || c.name}
                              onClick={() => {
                                setSelectedContainer(c.name);
                                setDockerDetailTab("logs");
                                void loadDockerDetail(
                                  c.name,
                                  "logs",
                                  dockerLogTail,
                                  dockerLogGrep,
                                  userApproved,
                                );
                              }}
                              className={`cursor-pointer transition-colors ${
                                selected ? "bg-raised" : "hover:bg-raised/40"
                              }`}
                            >
                              <td className="px-3 py-2 font-mono font-medium text-neutral-100">{c.name}</td>
                              <td className="max-w-[200px] truncate px-3 py-2 font-mono text-[11px] text-neutral-300">
                                {c.image}
                              </td>
                              <td className="px-3 py-2">
                                <span
                                  className={`inline-flex items-center gap-1 text-[11px] ${
                                    isRunning ? "text-ok" : "text-danger"
                                  }`}
                                >
                                  <span
                                    className={`h-1.5 w-1.5 rounded-full ${isRunning ? "bg-ok" : "bg-danger"}`}
                                    aria-hidden="true"
                                  />
                                  {c.status || c.state}
                                </span>
                              </td>
                              <td className="px-3 py-2 font-mono text-[11px] text-neutral-300">{c.cpuPct}</td>
                              <td className="px-3 py-2 font-mono text-[11px] text-neutral-300">
                                {c.memUsage}
                              </td>
                              <td className="max-w-[180px] truncate px-3 py-2 font-mono text-[10px] text-weak">
                                {c.ports || "-"}
                              </td>
                            </tr>
                          );
                        })}
                      </tbody>
                    </table>
                  </div>
                )
              ) : dockerComposeRaw ? (
                <pre className="rounded-md border border-edge bg-panel p-3 font-mono text-[11px] text-neutral-200">
                  {dockerComposeRaw}
                </pre>
              ) : (
                <div className="overflow-x-auto rounded-lg border border-edge bg-panel">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead className="border-b border-edge bg-sidebar text-[11px] text-weak">
                      <tr>
                        <th className="px-3 py-2 font-medium">{t("assistWb.docker.colName")}</th>
                        <th className="px-3 py-2 font-medium">{t("assistWb.docker.colStatus")}</th>
                        <th className="px-3 py-2 font-medium">Config</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-edge font-mono text-[11px]">
                      {dockerCompose.map((row) => (
                        <tr key={row.name} className="hover:bg-raised/40">
                          <td className="px-3 py-2 font-medium text-neutral-100">{row.name}</td>
                          <td className="px-3 py-2 text-neutral-300">{row.status}</td>
                          <td className="px-3 py-2 text-weak">{row.configFiles || "-"}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </div>

            {/* Right detail drawer */}
            {selectedContainer && dockerView === "containers" && (
              <aside className="flex w-[44%] min-w-[320px] max-w-[560px] flex-col border-l border-edge bg-sidebar">
                <div className="flex items-center justify-between gap-2 border-b border-edge px-3 py-2">
                  <span className="truncate font-mono text-xs font-medium text-neutral-100">
                    {selectedContainer}
                  </span>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() =>
                        onAskAi(
                          t("assistWb.prompt.docker", {
                            node: dockerNode.label,
                            container: selectedContainer,
                            snippet: dockerDetailOutput.slice(0, 4000) || "(no output)",
                          }),
                        )
                      }
                      className="inline-flex items-center gap-1 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg transition-colors hover:bg-white"
                    >
                      <Bot size={12} aria-hidden="true" />
                      <span>{t("assistWb.docker.askAi")}</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        dockerDetailRequest.current++;
                        setSelectedContainer(null);
                        setDockerDetailOutput("");
                        setDockerDetailLoading(false);
                      }}
                      aria-label={t("assist.close")}
                      className="rounded-md p-1 text-weak hover:bg-raised hover:text-neutral-100"
                    >
                      <X size={13} aria-hidden="true" />
                    </button>
                  </div>
                </div>

                <div className="flex items-center gap-1 border-b border-edge px-3">
                  <button
                    type="button"
                    onClick={() => {
                      setDockerDetailTab("logs");
                      void loadDockerDetail(
                        selectedContainer,
                        "logs",
                        dockerLogTail,
                        dockerLogGrep,
                        userApproved,
                      );
                    }}
                    className={`border-b-2 px-2.5 py-1.5 text-[11px] ${
                      dockerDetailTab === "logs"
                        ? "border-neutral-100 font-medium text-neutral-100"
                        : "border-transparent text-weak hover:text-neutral-200"
                    }`}
                  >
                    {t("assistWb.docker.tabLogs")}
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setDockerDetailTab("inspect");
                      void loadDockerDetail(
                        selectedContainer,
                        "inspect",
                        dockerLogTail,
                        dockerLogGrep,
                        userApproved,
                      );
                    }}
                    className={`border-b-2 px-2.5 py-1.5 text-[11px] ${
                      dockerDetailTab === "inspect"
                        ? "border-neutral-100 font-medium text-neutral-100"
                        : "border-transparent text-weak hover:text-neutral-200"
                    }`}
                  >
                    {t("assistWb.docker.tabInspect")}
                  </button>
                </div>

                {dockerDetailTab === "logs" && (
                  <div className="flex flex-wrap items-center gap-1.5 border-b border-edge bg-panel px-3 py-2">
                    <div className="w-28">
                      <Select
                        aria-label={t("assistWb.docker.tailAria")}
                        value={dockerLogTail}
                        options={tailSelectOptions}
                        onValueChange={(val) => {
                          setDockerLogTail(val);
                          void loadDockerDetail(selectedContainer, "logs", val, dockerLogGrep, userApproved);
                        }}
                        className="h-7 text-[11px]"
                      />
                    </div>
                    <input
                      type="text"
                      value={dockerLogGrep}
                      onChange={(e) => setDockerLogGrep(e.target.value)}
                      placeholder={t("assistWb.docker.grepPlaceholder")}
                      className="h-7 min-w-[120px] flex-1 rounded-md border border-edge bg-bg px-2 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                    />
                    <button
                      type="button"
                      disabled={dockerDetailLoading}
                      onClick={() =>
                        void loadDockerDetail(
                          selectedContainer,
                          "logs",
                          dockerLogTail,
                          dockerLogGrep,
                          userApproved,
                        )
                      }
                      className="inline-flex h-7 items-center gap-1 rounded-md border border-edge bg-bg px-2 text-[11px] text-neutral-200 hover:bg-raised"
                    >
                      <RefreshCw
                        size={11}
                        className={dockerDetailLoading ? "animate-spin" : ""}
                        aria-hidden="true"
                      />
                      <span>{t("assistWb.refresh")}</span>
                    </button>
                  </div>
                )}

                <div className="min-h-0 flex-1 overflow-auto bg-bg p-3">
                  {dockerDetailLoading ? (
                    <div className="flex items-center gap-2 text-xs text-weak">
                      <Loader2 size={13} className="animate-spin" aria-hidden="true" />
                      <span>{t("assistWb.loading")}</span>
                    </div>
                  ) : (
                    <pre
                      data-testid="docker-detail-output"
                      className="whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-neutral-200 select-text"
                    >
                      {dockerDetailOutput || t("assistWb.noData")}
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
