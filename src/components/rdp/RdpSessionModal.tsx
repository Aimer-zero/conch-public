import { useCallback, useEffect, useRef, useState } from "react";
import { Activity, Monitor, Play, Square, X } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { useI18n } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";
import type { Host } from "../../lib/types";
import { ultimateParityIpc, type RdpClientDetection, type RdpSessionInfo } from "../../lib/ultimateParityIpc";
import { useToastStore } from "../../stores/toast";
import { SessionDiagnosticsDialog } from "../terminal/SessionDiagnosticsDialog";

interface Props {
  host: Host;
  onClose: () => void;
}

export function RdpSessionModal({ host, onClose }: Props) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const [clients, setClients] = useState<RdpClientDetection | null>(null);
  const [session, setSession] = useState<RdpSessionInfo | null>(null);
  const [launching, setLaunching] = useState(false);
  const [exitNote, setExitNote] = useState("");
  const [diagOpen, setDiagOpen] = useState(false);
  const sessionRef = useRef<RdpSessionInfo | null>(null);
  const pendingSidRef = useRef<string>("");

  const handleClose = useCallback(() => {
    const activeSid = sessionRef.current?.sessionId || pendingSidRef.current;
    if (activeSid) {
      sessionRef.current = null;
      pendingSidRef.current = "";
      void ultimateParityIpc.disconnectRdp(activeSid).catch(() => {});
    }
    onClose();
  }, [onClose]);

  const dialogRef = useDialog(handleClose);

  useEffect(() => {
    void ultimateParityIpc
      .rdpDetectClients()
      .then(setClients)
      .catch(() => {});
  }, []);

  // Register listener once on mount BEFORE launch() so fast-fail exits (<50ms) are never missed
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<{
      sessionId: string;
      exitCode: number | null;
      userCancelled: boolean;
      fastFail: boolean;
      diagnostic: string;
    }>("rdp:process-exit", (ev) => {
      const targetSid = sessionRef.current?.sessionId || pendingSidRef.current;
      if (!targetSid || ev.payload.sessionId !== targetSid) return;
      const reason = ev.payload.userCancelled
        ? "Disconnected"
        : ev.payload.diagnostic || `Exit code ${ev.payload.exitCode ?? "?"}`;
      setExitNote(reason);
      sessionRef.current = null;
      pendingSidRef.current = "";
      setSession(null);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => unlisten?.();
  }, []);

  async function launch() {
    setLaunching(true);
    setExitNote("");
    const clientSid = `rdp-${host.id}-${Date.now()}`;
    pendingSidRef.current = clientSid;
    try {
      const info = await ultimateParityIpc.connectRdp(host.id, clientSid);
      sessionRef.current = info;
      setSession(info);
      pushToast("success", `${t("remote.rdp")} · ${host.alias}`);
    } catch (e) {
      pendingSidRef.current = "";
      setExitNote(String(e));
      pushToast("error", String(e));
    } finally {
      setLaunching(false);
    }
  }

  async function stop() {
    const sid = sessionRef.current?.sessionId;
    if (!sid) return;
    sessionRef.current = null;
    pendingSidRef.current = "";
    await ultimateParityIpc.disconnectRdp(sid);
    setSession(null);
  }

  useEffect(() => {
    void launch();
    return () => {
      const sid = sessionRef.current?.sessionId || pendingSidRef.current;
      if (sid) {
        sessionRef.current = null;
        pendingSidRef.current = "";
        void ultimateParityIpc.disconnectRdp(sid).catch(() => {});
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [host.id]);

  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/70 p-4">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={`${t("remote.rdp")} · ${host.alias}`}
        tabIndex={-1}
        className="w-full max-w-md rounded-xl border border-edge bg-panel p-5 text-xs shadow-2xl outline-none"
      >
        <div className="mb-3 flex items-center justify-between">
          <div className="flex items-center gap-2">
            <Monitor size={15} className="text-neutral-300" />
            <h3 className="text-sm font-semibold text-neutral-100">
              {t("remote.rdp")} · {host.alias}
            </h3>
          </div>
          <button
            type="button"
            onClick={handleClose}
            className="toolbar-button"
            aria-label={t("common.close")}
          >
            <X size={14} />
          </button>
        </div>

        <div className="space-y-3">
          <div className="rounded-lg border border-edge bg-bg p-3 font-mono text-[11px] text-neutral-300">
            <div>
              {host.username ? `${host.username}@` : ""}
              {host.host}:{host.port || 3389}
            </div>
            {clients && (
              <div className="mt-1.5 font-sans text-[11px] text-weak">
                {clients.freerdpBin
                  ? t("remote.rdpClientDetected", { client: clients.freerdpBin })
                  : clients.macosRdpApp
                    ? t("remote.rdpClientDetected", { client: clients.macosRdpApp })
                    : t("remote.rdpClientMissing")}
              </div>
            )}
          </div>

          {session && (
            <div className="rounded-lg border border-ok/30 bg-ok/10 px-3 py-2 text-ok">
              {session.pid
                ? t("remote.rdpRunning", { pid: session.pid })
                : `${t("remote.rdp")} (${session.clientKind})`}
            </div>
          )}

          {exitNote && (
            <div className="rounded-lg border border-warn/30 bg-warn/10 px-3 py-2 whitespace-pre-wrap break-words text-warn">
              {t("remote.rdpExited", { reason: exitNote })}
            </div>
          )}

          <div className="flex flex-wrap items-center justify-end gap-2 pt-2">
            {session && (
              <>
                <button type="button" onClick={() => setDiagOpen(true)} className="toolbar-button">
                  <Activity size={12} />
                  {t("diag.viewButton")}
                </button>
                <button
                  type="button"
                  onClick={() => void stop()}
                  className="flex items-center gap-1 rounded-md border border-danger/40 bg-danger/10 px-3 py-1.5 text-danger hover:bg-danger/20"
                >
                  <Square size={11} />
                  {t("remote.rdpDisconnect")}
                </button>
              </>
            )}
            <button
              type="button"
              disabled={launching}
              onClick={() => void launch()}
              className="flex items-center gap-1 rounded-md border border-edge bg-raised px-3 py-1.5 font-medium text-neutral-100 hover:bg-neutral-700/60 disabled:opacity-40"
            >
              <Play size={11} />
              {t("remote.rdpLaunch")}
            </button>
          </div>
        </div>
      </div>

      {diagOpen && session && (
        <SessionDiagnosticsDialog
          sessionId={session.sessionId}
          hostId={host.id}
          title={host.alias}
          onClose={() => setDiagOpen(false)}
        />
      )}
    </div>
  );
}
