import { useCallback, useEffect, useState } from "react";
import { AlertTriangle, CheckCircle2, Download, Loader2, Terminal, Trash2 } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { clusterToolsIpc, type KubectlVersionsStatus } from "../../lib/clusterToolsIpc";

interface Props {
  serverVersion?: string;
}

export function KubeKubectlVersionCard({ serverVersion }: Props) {
  const { t } = useI18n();
  const [status, setStatus] = useState<KubectlVersionsStatus | null>(null);
  const [customVer, setCustomVer] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const refresh = useCallback(async () => {
    try {
      const res = await clusterToolsIpc.kubectlVersionsStatus(serverVersion);
      if (!res || !Array.isArray(res.cachedVersions)) {
        setStatus(null);
        return;
      }
      setStatus(res);
      if (res.recommendedDownload && !customVer) {
        setCustomVer(res.recommendedDownload);
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [serverVersion]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  async function handleDownload(target: string) {
    const clean = target.trim();
    if (!clean || busy) return;
    setBusy(true);
    setError("");
    try {
      const updated = await clusterToolsIpc.kubectlDownloadVersion(clean, serverVersion);
      setStatus(updated);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function handleDelete(version: string) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      const updated = await clusterToolsIpc.kubectlDeleteVersion(version, serverVersion);
      setStatus(updated);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  const sourceLabel =
    status?.activeSource === "managed"
      ? t("kubectlVer.sourceManaged")
      : status?.activeSource === "system"
        ? t("kubectlVer.sourceSystem")
        : t("kubectlVer.sourceMissing");

  return (
    <div className="col-span-full space-y-2.5 rounded-lg border border-edge bg-bg p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-xs font-medium text-neutral-100">
          <Terminal size={13} className="text-neutral-300" aria-hidden="true" />
          <span>{t("kubectlVer.title")}</span>
        </div>
        {status && status.skewStatus !== "unknown" && (
          <span
            className={`inline-flex items-center gap-1 rounded border px-1.5 py-0.5 text-[10px] font-medium ${
              status.skewStatus === "ok"
                ? "border-ok/30 bg-ok/10 text-ok"
                : "border-warn/30 bg-warn/10 text-warn"
            }`}
          >
            {status.skewStatus === "ok" ? (
              <CheckCircle2 size={10} aria-hidden="true" />
            ) : (
              <AlertTriangle size={10} aria-hidden="true" />
            )}
            {status.skewStatus === "ok" ? t("kubectlVer.skewOk") : t("kubectlVer.skewWarn")}
          </span>
        )}
      </div>

      {status && (
        <div className="grid gap-2 text-[11px] sm:grid-cols-3">
          <div className="rounded border border-edge bg-panel px-2.5 py-1.5">
            <div className="text-[10px] text-weak">{t("kubectlVer.active")}</div>
            <div className="mt-0.5 font-mono text-neutral-100">
              {status.activeVersion || "—"}
              <span className="ml-1.5 font-sans text-[10px] text-weak">({sourceLabel})</span>
            </div>
          </div>
          <div className="rounded border border-edge bg-panel px-2.5 py-1.5">
            <div className="text-[10px] text-weak">{t("kubectlVer.system")}</div>
            <div className="mt-0.5 font-mono text-neutral-300">{status.systemVersion || "—"}</div>
          </div>
          <div className="rounded border border-edge bg-panel px-2.5 py-1.5">
            <div className="text-[10px] text-weak">{t("kubectlVer.server")}</div>
            <div className="mt-0.5 font-mono text-neutral-300">{status.serverVersion || "—"}</div>
          </div>
        </div>
      )}

      <div className="flex flex-wrap items-center gap-2">
        <input
          type="text"
          aria-label={t("kubectlVer.customPlaceholder")}
          value={customVer}
          onChange={(e) => setCustomVer(e.target.value)}
          placeholder={t("kubectlVer.customPlaceholder")}
          className="min-w-[180px] flex-1 rounded border border-edge bg-panel px-2.5 py-1 font-mono text-xs text-neutral-100 placeholder:text-neutral-500 focus:border-neutral-400 focus:outline-none"
        />
        <button
          type="button"
          disabled={busy || !customVer.trim()}
          onClick={() => void handleDownload(customVer)}
          className="inline-flex items-center gap-1.5 rounded-md border border-neutral-300/20 bg-neutral-100 px-2.5 py-1 text-xs font-semibold text-neutral-950 transition-colors hover:bg-white disabled:opacity-40"
        >
          {busy ? (
            <Loader2 size={12} className="animate-spin" aria-hidden="true" />
          ) : (
            <Download size={12} aria-hidden="true" />
          )}
          {busy
            ? t("kubectlVer.downloading")
            : t("kubectlVer.downloadBtn", { version: customVer.trim() || "v1.31.2" })}
        </button>
      </div>

      {error && (
        <p role="alert" className="text-[11px] text-danger">
          {error}
        </p>
      )}

      <div className="space-y-1">
        <span className="text-[10px] font-medium uppercase tracking-wider text-weak">
          {t("kubectlVer.cachedList")}
        </span>
        {!status || status.cachedVersions.length === 0 ? (
          <p className="text-[11px] text-weak">{t("kubectlVer.noCached")}</p>
        ) : (
          <div className="flex flex-wrap gap-1.5">
            {status.cachedVersions.map((item) => (
              <span
                key={item.version}
                className="inline-flex items-center gap-1.5 rounded border border-edge bg-panel px-2 py-0.5 font-mono text-[11px] text-neutral-200"
              >
                <span>{item.version}</span>
                <span className="text-[10px] text-weak">
                  {(item.sizeBytes / (1024 * 1024)).toFixed(1)} MB
                </span>
                <button
                  type="button"
                  disabled={busy}
                  aria-label={`${t("kubectlVer.deleteBtn")} ${item.version}`}
                  onClick={() => void handleDelete(item.version)}
                  className="text-weak transition-colors hover:text-danger"
                >
                  <Trash2 size={11} aria-hidden="true" />
                </button>
              </span>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
