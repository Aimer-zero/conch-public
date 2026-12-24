import { useEffect, useState } from "react";
import { CheckCircle2, Terminal, Wrench, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";
import { shellParityIpc, type Osc7Diagnosis } from "../../lib/shellParityIpc";
import { useToastStore } from "../../stores/toast";

export function SftpOsc7WizardModal({ sid, onClose }: { sid: string; onClose: () => void }) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);
  const [diag, setDiag] = useState<Osc7Diagnosis | null>(null);
  const [loading, setLoading] = useState(true);
  const [installing, setInstalling] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  const diagnose = async () => {
    setLoading(true);
    setError("");
    try {
      const res = await shellParityIpc.sftpOsc7Diagnose(sid);
      setDiag(res);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void diagnose();
  }, [sid]);

  const handleInstall = async () => {
    setInstalling(true);
    setError("");
    try {
      const res = await shellParityIpc.sftpOsc7Install(sid);
      setNotice(res);
      useToastStore.getState().push("success", res);
      await diagnose();
    } catch (e) {
      setError(String(e));
    } finally {
      setInstalling(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("shellParity.sftpOsc7Wizard")}
        tabIndex={-1}
        className="flex w-[520px] max-w-full flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-2xl"
      >
        <div className="flex items-center justify-between border-b border-edge bg-sidebar px-4 py-3">
          <div className="flex items-center gap-2">
            <Terminal size={14} className="text-neutral-300" aria-hidden="true" />
            <h2 className="text-sm font-semibold text-neutral-100">{t("shellParity.sftpOsc7Wizard")}</h2>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label={t("common.close")}
            className="rounded-md p-1.5 text-weak hover:bg-raised hover:text-neutral-100"
          >
            <X size={14} />
          </button>
        </div>
        <div className="space-y-3 p-4">
          {loading ? (
            <p className="text-weak">{t("common.loading")}</p>
          ) : error ? (
            <p role="alert" className="rounded-md border border-danger/30 bg-danger/10 p-3 text-danger">
              {error}
            </p>
          ) : diag ? (
            <div className="space-y-2.5 rounded-lg border border-edge bg-bg p-3">
              <div className="flex items-center justify-between">
                <span className="font-mono text-neutral-200">{diag.shell}</span>
                <span
                  className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[10.5px] font-medium ${
                    diag.installed
                      ? "border border-ok/35 bg-ok/10 text-ok"
                      : "border border-warn/35 bg-warn/10 text-warn"
                  }`}
                >
                  {diag.installed && <CheckCircle2 size={11} />}
                  {diag.installed ? "OSC 7 OK" : "Not Installed"}
                </span>
              </div>
              <div className="font-mono text-[11px] text-weak">{diag.rcFile}</div>
              <p className="text-[11px] leading-relaxed text-neutral-300">{diag.summary}</p>
            </div>
          ) : null}

          {notice && (
            <p
              role="status"
              className="rounded-md border border-ok/30 bg-ok/10 px-3 py-2 text-[11px] text-ok"
            >
              {notice}
            </p>
          )}

          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={onClose}
              className="rounded-md border border-edge bg-bg px-3 py-1.5 text-neutral-300 hover:bg-raised"
            >
              {t("common.close")}
            </button>
            <button
              type="button"
              disabled={loading || installing}
              onClick={() => void handleInstall()}
              className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3.5 py-1.5 font-medium text-bg hover:bg-white disabled:opacity-40"
            >
              <Wrench size={12} />
              {t("shellParity.sftpOsc7Install")}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
