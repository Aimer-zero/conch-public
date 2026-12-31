import { listen } from "@tauri-apps/api/event";
import { Shield, ShieldCheck } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useI18n } from "../../lib/i18n";
import { jumpServer, jumpServerError, type JumpServerEnv } from "../../lib/jumpServer";
import { useDialog } from "../../lib/useDialog";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

interface Props {
  sid: string;
  title: string;
}

export function JumpServerAccess({ sid, title }: Props) {
  const { t } = useI18n();
  const [showDialog, setShowDialog] = useState(false);
  const [granted, setGranted] = useState<JumpServerEnv | null>(null);
  const [busy, setBusy] = useState(false);
  const [ready, setReady] = useState(false);
  const generation = useRef(0);
  const active = useRef(false);

  useEffect(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    void listen<string>("jumpserver-revoked", ({ payload }) => {
      if (disposed || payload !== sid) return;
      // 手工输入会在后端立即撤销授权；迟到的授权响应不得重新点亮指示器。
      generation.current++;
      active.current = false;
      setGranted(null);
      setShowDialog(false);
    })
      .then((unlisten) => {
        if (disposed) unlisten();
        else {
          off = unlisten;
          setReady(true);
        }
      })
      .catch(() => {
        if (!disposed) useToastStore.getState().push("error", t("jumpServer.eventError"));
      });
    return () => {
      disposed = true;
      generation.current++;
      off?.();
      if (active.current) void jumpServer.grant(sid, null).catch(() => {});
    };
  }, [sid]);

  async function changeAccess(env: JumpServerEnv | null) {
    if (!ready || busy) return;
    const request = generation.current;
    setBusy(true);
    try {
      await jumpServer.grant(sid, env);
      if (request !== generation.current) {
        if (env) await jumpServer.grant(sid, null);
        return;
      }
      active.current = env !== null;
      setGranted(env);
      setShowDialog(false);
    } catch (error) {
      useToastStore.getState().push("error", jumpServerError(error));
    } finally {
      setBusy(false);
    }
  }

  const label = granted ? t("jumpServer.revoke", { env: granted.toUpperCase() }) : t("jumpServer.authorize");
  return (
    <>
      <button
        type="button"
        className={`toolbar-button ${granted ? "text-ok" : ""}`}
        aria-label={label}
        aria-pressed={!!granted}
        title={label}
        disabled={busy || !ready}
        onClick={() => (granted ? void changeAccess(null) : setShowDialog(true))}
      >
        {granted ? <ShieldCheck size={13} aria-hidden /> : <Shield size={13} aria-hidden />}
        <span>{granted ? t("jumpServer.active") : "MCP"}</span>
      </button>
      {showDialog &&
        createPortal(
          <ConsentDialog
            title={title}
            busy={busy}
            onClose={() => setShowDialog(false)}
            onGrant={(env) => void changeAccess(env)}
          />,
          document.body,
        )}
    </>
  );
}

interface ConsentProps {
  title: string;
  busy: boolean;
  onClose: () => void;
  onGrant: (env: JumpServerEnv) => void;
}

function ConsentDialog({ title, busy, onClose, onGrant }: ConsentProps) {
  const { t } = useI18n();
  const dialog = useDialog(onClose, busy);
  const [env, setEnv] = useState<JumpServerEnv | "">("");
  const [confirmed, setConfirmed] = useState(false);
  return (
    <div
      role="dialog"
      aria-label={t("jumpServer.authorize")}
      aria-modal="true"
      tabIndex={-1}
      ref={dialog}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm"
    >
      <div className="conch-glass-modal max-h-[90vh] w-[456px] max-w-[95vw] overflow-auto rounded-xl text-sm">
        <div className="space-y-4 p-5">
          <h2 className="flex items-center gap-2 font-semibold text-neutral-100">
            <Shield size={16} aria-hidden />
            {t("jumpServer.authorize")}
          </h2>
          <p className="break-all rounded-md border border-edge bg-bg p-2 font-mono text-xs text-neutral-200">
            {title}
          </p>
          <p className="text-xs leading-5 text-neutral-300">{t("jumpServer.consentHint")}</p>
          <div>
            <p className="mb-1 text-xs text-weak">{t("jumpServer.environment")}</p>
            <Select
              aria-label={t("jumpServer.environment")}
              value={env}
              onValueChange={(value) => {
                setEnv(value as JumpServerEnv);
                setConfirmed(false);
              }}
              options={["dev", "staging", "prod"].map((value) => ({
                value,
                label: t(`jumpServer.env.${value}`),
              }))}
              disabled={busy}
              className="w-full"
            />
          </div>
          <label className="flex items-start gap-2 text-xs leading-5 text-neutral-200">
            <input
              type="checkbox"
              disabled={busy || !env}
              checked={confirmed}
              onChange={(e) => setConfirmed(e.target.checked)}
              className="mt-1 shrink-0"
            />
            {t("jumpServer.confirm")}
          </label>
        </div>
        <footer className="flex justify-end gap-2 border-t border-edge px-5 py-3">
          <button type="button" className="ui-btn" disabled={busy} onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button
            type="button"
            className="ui-btn ui-btn-primary"
            disabled={busy || !env || !confirmed}
            onClick={() => {
              if (env && confirmed) onGrant(env);
            }}
          >
            {t("jumpServer.grant")}
          </button>
        </footer>
      </div>
    </div>
  );
}
