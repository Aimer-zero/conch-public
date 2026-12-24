import { Bot, Cpu, Loader2, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { errMsg } from "../../../lib/error";
import { useI18n } from "../../../lib/i18n";
import type { ipc } from "../../../lib/ipc";
import type { RemoteAssistNodeInfo } from "../../../lib/types";
import { parseHostDetails, type ParsedHostDetails } from "../remoteAssistParsers";

export function AssistHostPanel({
  active,
  callNode,
  userApproved,
  onAskAi,
  hostNode,
}: {
  active: boolean;
  callNode: typeof ipc.remoteAssistCallNode;
  userApproved: boolean;
  onAskAi: (prompt: string) => void;
  hostNode: RemoteAssistNodeInfo | null;
}) {
  const { t } = useI18n();
  // Host Details state
  const [hostLoading, setHostLoading] = useState(false);
  const [hostError, setHostError] = useState<string | null>(null);
  const [hostDetails, setHostDetails] = useState<ParsedHostDetails | null>(null);
  const hostLoadedPeerRef = useRef<number | null>(null);

  // Host details loader
  const loadHostDetails = useCallback(
    async (approved: boolean) => {
      if (!hostNode) return;
      setHostLoading(true);
      setHostError(null);
      try {
        const res = await callNode(hostNode.peerId, "probe_host_details", {}, approved);
        if (!res.ok || res.isError) {
          setHostError(res.content || "probe_host_details failed");
          setHostDetails(null);
        } else {
          setHostDetails(parseHostDetails(res.content));
        }
      } catch (error) {
        setHostError(errMsg(error));
      } finally {
        setHostLoading(false);
      }
    },
    [hostNode, callNode],
  );

  useEffect(() => {
    if (!active || !hostNode) return;
    if (hostLoadedPeerRef.current === hostNode.peerId) return;
    hostLoadedPeerRef.current = hostNode.peerId;
    void loadHostDetails(false);
  }, [active, hostNode, loadHostDetails]);

  if (!active) return null;
  return (
    <div className="min-h-0 flex-1 space-y-3 overflow-y-auto p-4">
      {hostNode && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-edge bg-panel px-3.5 py-2.5">
          <div className="flex items-center gap-2">
            <Cpu size={14} className="text-neutral-300" aria-hidden="true" />
            <h2 className="text-xs font-medium text-neutral-100">{t("assistWb.host.title")}</h2>
            <span className="rounded border border-edge bg-bg px-2 py-0.5 font-mono text-[11px] text-neutral-300">
              {hostNode.label} ({hostNode.hostname})
            </span>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={hostLoading}
              onClick={() => void loadHostDetails(userApproved)}
              className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-200 transition-colors hover:bg-raised disabled:opacity-40"
            >
              <RefreshCw size={12} className={hostLoading ? "animate-spin" : ""} aria-hidden="true" />
              <span>{t("assistWb.refresh")}</span>
            </button>
            <button
              type="button"
              onClick={() => {
                const snippet = hostDetails
                  ? hostDetails.rawFallback ||
                    [
                      `[Mounts]\n${hostDetails.mounts}`,
                      `[Top CPU]\n${hostDetails.topCpu}`,
                      `[Top Memory]\n${hostDetails.topMem}`,
                      `[Listening Ports]\n${hostDetails.listeningPorts}`,
                    ].join("\n\n")
                  : "(no details collected)";
                onAskAi(
                  t("assistWb.prompt.host", {
                    node: hostNode.label,
                    snippet: snippet.slice(0, 4000),
                  }),
                );
              }}
              className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg transition-colors hover:bg-white"
            >
              <Bot size={12} aria-hidden="true" />
              <span>{t("assistWb.host.askAi")}</span>
            </button>
          </div>
        </div>
      )}

      {hostError && (
        <p
          role="alert"
          className="rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
        >
          {hostError}
        </p>
      )}

      {hostDetails?.rawFallback ? (
        <pre className="rounded-lg border border-edge bg-panel p-3 font-mono text-[11px] text-neutral-200">
          {hostDetails.rawFallback}
        </pre>
      ) : hostDetails ? (
        <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
          <section className="rounded-lg border border-edge bg-panel p-3">
            <h3 className="mb-2 text-[11px] font-medium text-neutral-200">{t("assistWb.host.topCpu")}</h3>
            <pre className="max-h-56 overflow-auto whitespace-pre font-mono text-[11px] text-neutral-300 select-text">
              {hostDetails.topCpu || t("assistWb.noData")}
            </pre>
          </section>
          <section className="rounded-lg border border-edge bg-panel p-3">
            <h3 className="mb-2 text-[11px] font-medium text-neutral-200">{t("assistWb.host.topMem")}</h3>
            <pre className="max-h-56 overflow-auto whitespace-pre font-mono text-[11px] text-neutral-300 select-text">
              {hostDetails.topMem || t("assistWb.noData")}
            </pre>
          </section>
          <section className="rounded-lg border border-edge bg-panel p-3">
            <h3 className="mb-2 text-[11px] font-medium text-neutral-200">{t("assistWb.host.mounts")}</h3>
            <pre className="max-h-56 overflow-auto whitespace-pre font-mono text-[11px] text-neutral-300 select-text">
              {hostDetails.mounts || t("assistWb.noData")}
            </pre>
          </section>
          <section className="rounded-lg border border-edge bg-panel p-3">
            <h3 className="mb-2 text-[11px] font-medium text-neutral-200">
              {t("assistWb.host.listeningPorts")}
            </h3>
            <pre className="max-h-56 overflow-auto whitespace-pre font-mono text-[11px] text-neutral-300 select-text">
              {hostDetails.listeningPorts || t("assistWb.noData")}
            </pre>
          </section>
        </div>
      ) : (
        hostLoading && (
          <div className="flex items-center gap-2 text-xs text-weak">
            <Loader2 size={13} className="animate-spin" aria-hidden="true" />
            <span>{t("assistWb.loading")}</span>
          </div>
        )
      )}
    </div>
  );
}
