import { useState } from "react";
import { CheckCircle2, Download, FileSpreadsheet, Package, ShieldCheck, Upload } from "lucide-react";
import { autopilotIpc, type TeamBundleImportPreview } from "../../lib/autopilotIpc";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

export function OfflineTeamBundleCard() {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [groupFilter, setGroupFilter] = useState("");
  const [includePlaybooks, setIncludePlaybooks] = useState(true);
  const [includeJobs, setIncludeJobs] = useState(true);
  const [busyExport, setBusyExport] = useState(false);

  const [rawImport, setRawImport] = useState("");
  const [preview, setPreview] = useState<TeamBundleImportPreview | null>(null);
  const [busyImport, setBusyImport] = useState(false);
  const [importError, setImportError] = useState("");

  const [auditFormat, setAuditFormat] = useState<"csv" | "markdown">("csv");
  const [busyAudit, setBusyAudit] = useState(false);

  async function handleExportBundle() {
    setBusyExport(true);
    try {
      const res = await autopilotIpc.exportTeamBundle({
        groupFilter: groupFilter.trim() || undefined,
        includePlaybooks,
        includeJobs,
      });
      const defaultName = `conch-team-bundle-${new Date().toISOString().slice(0, 10)}.json`;
      await ipc.exportTextFile(defaultName, res.json);
      pushToast(
        "success",
        t("teamBundle.exportedToast", {
          hosts: res.hostCount,
          playbooks: res.playbookCount,
        }),
      );
    } catch (err) {
      pushToast("error", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyExport(false);
    }
  }

  async function handlePreviewImport() {
    if (!rawImport.trim()) return;
    setBusyImport(true);
    setImportError("");
    try {
      const res = await autopilotIpc.previewTeamBundle(rawImport);
      setPreview(res);
    } catch (err) {
      setPreview(null);
      setImportError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyImport(false);
    }
  }

  async function handleApplyImport() {
    if (!rawImport.trim() || !preview?.valid) return;
    setBusyImport(true);
    setImportError("");
    try {
      const res = await autopilotIpc.applyTeamBundle(rawImport);
      if (res.importedHosts > 0) {
        window.dispatchEvent(new Event("conch-hosts-changed"));
      }
      pushToast(
        "success",
        t("teamBundle.appliedToast", {
          hosts: res.importedHosts,
          playbooks: res.importedPlaybooks,
        }),
      );
      setRawImport("");
      setPreview(null);
    } catch (err) {
      setImportError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyImport(false);
    }
  }

  async function handleExportAudit() {
    setBusyAudit(true);
    try {
      const res = await autopilotIpc.exportAuditReport(auditFormat, 500);
      const ext = auditFormat === "csv" ? "csv" : "md";
      const defaultName = `conch-audit-report-${new Date().toISOString().slice(0, 10)}.${ext}`;
      await ipc.exportTextFile(defaultName, res.content);
      pushToast("success", t("teamBundle.auditExportedToast", { rows: res.rowCount }));
    } catch (err) {
      pushToast("error", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyAudit(false);
    }
  }

  return (
    <section
      aria-label={t("teamBundle.sectionTitle")}
      className="divide-y divide-edge overflow-hidden ui-card"
    >
      {/* Header + Export Sanitized Bundle */}
      <div className="space-y-3.5 p-4">
        <div className="flex items-center gap-2" title={t("teamBundle.sectionDesc")}>
          <Package size={14} className="shrink-0 text-neutral-300" aria-hidden="true" />
          <h4 className="text-xs font-semibold text-neutral-100">{t("teamBundle.sectionTitle")}</h4>
        </div>

        <div className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-end">
          <div className="space-y-2">
            <label className="block">
              <span className="block text-[11px] font-medium text-neutral-300">
                {t("teamBundle.groupFilter")}
              </span>
              <input
                type="text"
                value={groupFilter}
                onChange={(e) => setGroupFilter(e.target.value)}
                placeholder="prod"
                className="conch-input-glass mt-1 w-full rounded-md px-3 py-1.5 text-xs text-neutral-100"
              />
            </label>
            <div className="flex flex-wrap items-center gap-4 text-[11px] text-neutral-300">
              <label className="inline-flex cursor-pointer items-center gap-1.5">
                <input
                  type="checkbox"
                  checked={includePlaybooks}
                  onChange={(e) => setIncludePlaybooks(e.target.checked)}
                  className="accent-neutral-200"
                />
                <span>{t("teamBundle.includePlaybooks")}</span>
              </label>
              <label className="inline-flex cursor-pointer items-center gap-1.5">
                <input
                  type="checkbox"
                  checked={includeJobs}
                  onChange={(e) => setIncludeJobs(e.target.checked)}
                  className="accent-neutral-200"
                />
                <span>{t("teamBundle.includeJobs")}</span>
              </label>
            </div>
          </div>
          <button
            type="button"
            disabled={busyExport}
            onClick={() => void handleExportBundle()}
            className="inline-flex h-[32px] items-center justify-center gap-1.5 rounded-md border border-neutral-300/20 bg-neutral-100 px-3 text-xs font-semibold text-neutral-950 transition-colors hover:bg-white disabled:opacity-40"
          >
            <Download size={13} aria-hidden="true" />
            {t("teamBundle.exportJson")}
          </button>
        </div>
      </div>

      {/* Dry-run Import Sanitized Bundle */}
      <div className="space-y-2.5 p-4">
        <div className="flex items-center gap-2">
          <Upload size={13} className="shrink-0 text-weak" aria-hidden="true" />
          <h5 className="text-xs font-medium text-neutral-200">{t("teamBundle.importTitle")}</h5>
        </div>
        <textarea
          aria-label={t("teamBundle.importTitle")}
          rows={3}
          value={rawImport}
          onChange={(e) => {
            setRawImport(e.target.value);
            setPreview(null);
            setImportError("");
          }}
          placeholder={t("teamBundle.pastePlaceholder")}
          className="w-full rounded-md border border-edge bg-bg px-3 py-2 font-mono text-[11px] text-neutral-200 placeholder:text-neutral-500 focus:border-neutral-400 focus:outline-none"
        />
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={busyImport || !rawImport.trim()}
            onClick={() => void handlePreviewImport()}
            className="toolbar-button"
          >
            <ShieldCheck size={13} aria-hidden="true" />
            {t("teamBundle.previewBtn")}
          </button>
          {preview?.valid && (preview.newHosts > 0 || preview.newPlaybooks > 0) && (
            <button
              type="button"
              disabled={busyImport}
              onClick={() => void handleApplyImport()}
              className="inline-flex items-center gap-1.5 rounded-md border border-neutral-300/20 bg-neutral-100 px-3 py-1 text-xs font-semibold text-neutral-950 transition-colors hover:bg-white disabled:opacity-40"
            >
              <CheckCircle2 size={13} aria-hidden="true" />
              {t("teamBundle.applyBtn")}
            </button>
          )}
        </div>
        {preview && (
          <div
            role="status"
            className={`rounded-md border px-3 py-2 text-[11px] ${
              preview.valid ? "border-ok/30 bg-ok/10 text-ok" : "border-danger/30 bg-danger/10 text-danger"
            }`}
          >
            {t("teamBundle.previewSummary", {
              digest: preview.digestValid ? t("teamBundle.digestOk") : t("teamBundle.digestBad"),
              newHosts: preview.newHosts,
              totalHosts: preview.totalHosts,
              dupHosts: preview.duplicateHosts,
              newPlaybooks: preview.newPlaybooks,
              totalPlaybooks: preview.totalPlaybooks,
            })}
          </div>
        )}
        {importError && (
          <p
            role="alert"
            className="rounded-md border border-danger/30 bg-danger/10 px-3 py-2 text-[11px] text-danger"
          >
            {importError}
          </p>
        )}
      </div>

      {/* Compliance Audit Export */}
      <div className="flex flex-wrap items-end justify-between gap-3 p-4">
        <div className="min-w-[200px] flex-1 space-y-1.5">
          <div className="flex items-center gap-2">
            <FileSpreadsheet size={13} className="shrink-0 text-weak" aria-hidden="true" />
            <h5 className="text-xs font-medium text-neutral-200">{t("teamBundle.auditTitle")}</h5>
          </div>
          <div className="max-w-[220px]">
            <Select
              aria-label={t("teamBundle.auditFormat")}
              value={auditFormat}
              options={[
                { value: "csv", label: t("teamBundle.auditCsv") },
                { value: "markdown", label: t("teamBundle.auditMd") },
              ]}
              onValueChange={(v) => setAuditFormat(v as "csv" | "markdown")}
            />
          </div>
        </div>
        <button
          type="button"
          disabled={busyAudit}
          onClick={() => void handleExportAudit()}
          className="toolbar-button h-[32px]"
        >
          <Download size={13} aria-hidden="true" />
          {t("teamBundle.auditExportBtn")}
        </button>
      </div>
    </section>
  );
}
