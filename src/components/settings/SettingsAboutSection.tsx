import { useEffect, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ipc } from "../../lib/ipc";
import { workspaceToolsIpc, type CliInstallStatus } from "../../lib/workspaceToolsIpc";
import { readDiagnostics } from "../../lib/diagnostics";
import { tr, useI18nStore } from "../../lib/i18n";
import type { AppMeta } from "../../lib/types";
import { useToastStore } from "../../stores/toast";
import { errMsg, getSettingsShortcuts } from "./settingsCatalog";
import { SettingRow, SettingsGroup } from "../ui/SettingRow";
import { ShortcutsSettingsSection } from "./ShortcutsSettingsSection";

const CONCH_ISSUES_URL = "https://github.com/Aimer-zero/conch-public/issues/new";

export interface SettingsAboutSectionProps {
  meta: AppMeta | null;
  metaLoaded: boolean;
  checking: boolean;
  setChecking: (checking: boolean) => void;
  working: boolean;
  modelDisabled: boolean;
}

export function SettingsAboutSection({
  meta,
  metaLoaded,
  checking,
  setChecking,
  working,
  modelDisabled,
}: SettingsAboutSectionProps) {
  const { locale, t } = useI18nStore();
  const en = locale === "en";
  const [credentialResult, setCredentialResult] = useState("");
  const [cliStatus, setCliStatus] = useState<CliInstallStatus | null>(null);
  const [installingCli, setInstallingCli] = useState(false);
  const push = useToastStore((s) => s.push);
  const shortcuts = getSettingsShortcuts(en);

  useEffect(() => {
    void workspaceToolsIpc
      .cliInstallStatus()
      .then((st) => {
        if (st && typeof st.executablePath === "string") setCliStatus(st);
      })
      .catch(() => {});
  }, []);

  const copyRedactedSummary = async () => {
    try {
      const summary = await workspaceToolsIpc.diagnosticsSummary(readDiagnostics().length);
      await navigator.clipboard?.writeText(summary);
      push("success", t("settings.diagSummaryCopied"));
      return summary;
    } catch (e) {
      push("error", errMsg(e));
      return null;
    }
  };

  const openGitHubIssue = async () => {
    const summary = await copyRedactedSummary();
    const issueUrl = summary ? `${CONCH_ISSUES_URL}?body=${encodeURIComponent(summary)}` : CONCH_ISSUES_URL;
    void openUrl(issueUrl).catch(() => {
      window.open(issueUrl, "_blank", "noopener,noreferrer");
    });
  };

  return (
    <div className="space-y-6">
      <SettingsGroup>
        <section aria-label={t("settings.credentials")}>
          <SettingRow
            label={meta?.credential_backend || t("settings.credentials")}
            description={
              credentialResult ? (
                <span role="status" className="text-ok">
                  {credentialResult}
                </span>
              ) : undefined
            }
          >
            <button
              type="button"
              className="ui-btn ui-btn-secondary"
              disabled={modelDisabled}
              onClick={() => {
                setChecking(true);
                setCredentialResult("");
                void ipc
                  .credentialCheck()
                  .then(setCredentialResult)
                  .catch((e) => setCredentialResult(`${tr(en, "settings.checkFailed")}${errMsg(e)}`))
                  .finally(() => setChecking(false));
              }}
            >
              {checking ? t("settings.checking") : t("settings.checkCredentials")}
            </button>
          </SettingRow>
        </section>
        <section aria-label={t("settings.diagnostics")} className="border-t border-edge/80">
          <SettingRow label={t("settings.diagnostics")}>
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                className="ui-btn ui-btn-secondary"
                disabled={working}
                onClick={() =>
                  void ipc
                    .diagnosticsExport(readDiagnostics())
                    .then((path) => {
                      if (path) push("success", tr(en, "settings.diagnosticsExported"));
                    })
                    .catch((e) => push("error", `${tr(en, "settings.exportFailed")}${errMsg(e)}`))
                }
              >
                {t("settings.exportDiagnostics")}
              </button>
              <button
                type="button"
                className="ui-btn ui-btn-secondary"
                disabled={working}
                onClick={() => void copyRedactedSummary()}
              >
                {t("settings.copyDiagSummary")}
              </button>
              <button
                type="button"
                className="ui-btn ui-btn-secondary"
                disabled={working}
                onClick={() => void openGitHubIssue()}
              >
                {t("settings.reportIssue")}
              </button>
            </div>
          </SettingRow>
        </section>
        <section aria-label={t("settings.cliTitle")} className="border-t border-edge/80">
          <SettingRow
            label={t("settings.cliTitle")}
            title={t("settings.cliHint")}
            description={
              cliStatus ? (
                <span className="block font-mono text-[11px] text-neutral-300">
                  {cliStatus.onPath
                    ? `${t("settings.cliOnPath")}: ${cliStatus.installedPath ?? cliStatus.recommendedPath}`
                    : `${t("settings.cliNotOnPath")} · ${cliStatus.shellHint}`}
                </span>
              ) : undefined
            }
          >
            <button
              type="button"
              className="ui-btn ui-btn-secondary"
              disabled={working || installingCli}
              onClick={() => {
                setInstallingCli(true);
                void workspaceToolsIpc
                  .cliInstallSymlink()
                  .then((st) => {
                    setCliStatus(st);
                    push(
                      "success",
                      `${t("settings.cliInstalledNotice")}: ${st.installedPath ?? st.recommendedPath}`,
                    );
                  })
                  .catch((e) => push("error", errMsg(e)))
                  .finally(() => setInstallingCli(false));
              }}
            >
              {t("settings.cliInstallBtn")}
            </button>
          </SettingRow>
        </section>
      </SettingsGroup>

      <section aria-label={t("settings.appInfo")} className="ui-settings-group">
        <h3 className="ui-settings-group-title">{t("settings.appInfo")}</h3>
        <div className="ui-settings-card">
          {meta ? (
            <dl className="divide-y divide-edge/80 text-xs">
              {[
                [t("settings.version"), `Conch ${meta.version}`, "font-mono text-neutral-100"],
                [
                  t("settings.buildTime"),
                  new Date(Number(meta.build_time) * 1000).toLocaleString(),
                  "text-neutral-200",
                ],
                [
                  t("settings.buildId"),
                  `${meta.revision ?? "unknown"} · ${meta.build_time}`,
                  "break-all font-mono text-neutral-200 select-text",
                ],
                [t("settings.execPath"), meta.executable, "break-all font-mono text-neutral-300 select-text"],
              ].map(([label, val, cls]) => (
                <div
                  key={label}
                  className="grid grid-cols-[minmax(6rem,0.28fr)_minmax(0,1fr)] gap-3 px-4 py-2.5"
                >
                  <dt className="text-weak">{label}</dt>
                  <dd className={cls}>{val}</dd>
                </div>
              ))}
            </dl>
          ) : (
            <p className="px-4 py-3.5 text-xs text-weak">
              {metaLoaded ? tr(en, "settings.appInfoUnavailable") : tr(en, "common.loading2")}
            </p>
          )}
        </div>
      </section>

      <section aria-label={t("settings.shortcuts")} className="ui-settings-group space-y-4">
        <ShortcutsSettingsSection />
        <div className="ui-settings-card">
          <dl className="grid grid-cols-1 text-xs sm:grid-cols-2">
            {shortcuts.map(([keys, desc], idx) => (
              <div
                key={keys}
                className={`flex items-center justify-between gap-3 border-b border-edge/80 px-4 py-2.5 last:border-b-0 ${idx % 2 === 0 ? "sm:border-r sm:border-edge/80" : ""}`}
              >
                <dt className="text-neutral-300">{desc}</dt>
                <dd className="shrink-0">
                  <kbd className="ui-kbd">{keys}</kbd>
                </dd>
              </div>
            ))}
          </dl>
        </div>
      </section>
    </div>
  );
}
