import { ChevronDown, ChevronRight, SlidersHorizontal } from "lucide-react";
import { useMemo, useState } from "react";
import { useI18n } from "../../../lib/i18n";
import { Select } from "../../Select";

import type { ProbeNodeRole, ProbeTargetOs } from "./probeCommands";
import type { ProbeInvitation } from "./useProbeInvitation";
export function AssistProbeOptions({
  invitation,
  ttlSecs,
  setTtlSecs,
  allowMultiProbe,
  setAllowMultiProbe,
}: {
  invitation: ProbeInvitation;
  ttlSecs: number;
  setTtlSecs: (ttl: number) => void;
  allowMultiProbe: boolean;
  setAllowMultiProbe: (multi: boolean) => void;
}) {
  const { t } = useI18n();
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const ttlOptions = useMemo(
    () => [
      { value: "1800", label: t("assist.ttl30m") },
      { value: "3600", label: t("assist.ttl60m") },
      { value: "7200", label: t("assist.ttl2h") },
    ],
    [t],
  );

  const {
    targetOs,
    setTargetOs,
    nodeRole,
    setNodeRole,
    nodeLabel,
    setNodeLabel,
    logDirs,
    setLogDirs,
    dbEnvVar,
    setDbEnvVar,
    sshTargets,
    setSshTargets,
    enableDocker,
    setEnableDocker,
    enableKube,
    setEnableKube,
    osOptions,
    roleOptions,
    advancedSummaryChips,
  } = invitation;
  return (
    <>
      {/* Collapsible More Options (TTL, Multi-Node, Probe Flags) */}
      <div className="ui-settings-card">
        <button
          type="button"
          aria-expanded={advancedOpen}
          onClick={() => setAdvancedOpen((prev) => !prev)}
          className="flex w-full items-center justify-between gap-2 px-4 py-3 text-left text-xs transition-colors hover:bg-raised/60"
        >
          <span className="flex min-w-0 items-center gap-1.5 font-medium text-neutral-200">
            <SlidersHorizontal size={12} className="shrink-0 text-neutral-400" aria-hidden="true" />
            <span>{t("assist.advancedOptionsToggle")}</span>
          </span>
          <span className="flex shrink-0 items-center gap-1.5">
            {advancedSummaryChips.map((chip) => (
              <span
                key={chip}
                className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300"
              >
                {chip}
              </span>
            ))}
            {advancedOpen ? (
              <ChevronDown size={13} className="text-weak" aria-hidden="true" />
            ) : (
              <ChevronRight size={13} className="text-weak" aria-hidden="true" />
            )}
          </span>
        </button>

        {advancedOpen && (
          <div data-testid="remote-assist-advanced-options" className="space-y-3 border-t border-edge p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-3 border-b border-edge pb-3">
              <div className="flex items-center gap-2">
                <span className="text-[11px] text-weak">{t("assist.ttlLabel")}</span>
                <div className="w-40">
                  <Select
                    aria-label={t("assist.ttlAria")}
                    value={String(ttlSecs)}
                    options={ttlOptions}
                    onValueChange={(value) => setTtlSecs(Number(value))}
                    className="h-7 text-[11px]"
                  />
                </div>
              </div>

              <label
                title={t("assist.multiProbeHint")}
                className="flex cursor-pointer items-center gap-2 text-[11px] text-neutral-200"
              >
                <input
                  type="checkbox"
                  checked={allowMultiProbe}
                  onChange={(event) => setAllowMultiProbe(event.target.checked)}
                  className="conch-switch"
                />
                <span>{t("assist.multiProbeLabel")}</span>
              </label>
            </div>
            <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              <div className="space-y-1">
                <span className="block text-[11px] font-medium text-neutral-200">
                  {t("assist.targetOsLabel")}
                </span>
                <Select
                  aria-label={t("assist.targetOsAria")}
                  value={targetOs}
                  options={osOptions}
                  onValueChange={(value) => setTargetOs(value as ProbeTargetOs)}
                  className="h-7 text-[11px]"
                />
              </div>
              {allowMultiProbe && (
                <div className="space-y-1">
                  <span className="block text-[11px] font-medium text-neutral-200">
                    {t("assist.roleLabel")}
                  </span>
                  <Select
                    aria-label={t("assist.roleAria")}
                    value={nodeRole}
                    options={roleOptions}
                    onValueChange={(value) => setNodeRole(value as ProbeNodeRole)}
                    className="h-7 text-[11px]"
                  />
                </div>
              )}
            </div>

            <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              {allowMultiProbe && (
                <label className="block space-y-1">
                  <span className="block text-[11px] font-medium text-neutral-200">
                    {t("assist.nodeLabelField")}
                  </span>
                  <input
                    type="text"
                    value={nodeLabel}
                    onChange={(event) => setNodeLabel(event.target.value)}
                    placeholder={t("assist.nodeLabelPlaceholder")}
                    className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                  />
                </label>
              )}
              <label className="block space-y-1">
                <span className="block text-[11px] font-medium text-neutral-200">
                  {t("assist.logDirsLabel")}
                </span>
                <input
                  type="text"
                  value={logDirs}
                  onChange={(event) => setLogDirs(event.target.value)}
                  placeholder={targetOs === "windows" ? "C:\\App\\logs" : t("assist.logDirsPlaceholder")}
                  className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                />
              </label>
            </div>

            <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              <label className="block space-y-1">
                <span className="block text-[11px] font-medium text-neutral-200">
                  {t("assist.dbEnvLabel")}
                </span>
                <input
                  type="text"
                  value={dbEnvVar}
                  onChange={(event) => setDbEnvVar(event.target.value)}
                  placeholder={t("assist.dbEnvPlaceholder")}
                  className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                />
              </label>
              <label className="block space-y-1">
                <span className="block text-[11px] font-medium text-neutral-200">
                  {t("assist.sshTargetsLabel")}
                </span>
                <input
                  type="text"
                  value={sshTargets}
                  onChange={(event) => setSshTargets(event.target.value)}
                  placeholder={t("assist.sshTargetsPlaceholder")}
                  className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400 focus:outline-none"
                />
              </label>
            </div>

            <div className="flex flex-wrap items-center gap-4 pt-0.5">
              <label className="flex cursor-pointer items-center gap-1.5 text-[11px] text-neutral-200">
                <input
                  type="checkbox"
                  checked={enableDocker}
                  onChange={(event) => setEnableDocker(event.target.checked)}
                  className="h-3.5 w-3.5 rounded border-edge bg-bg accent-neutral-200"
                />
                <span>{t("assist.capDocker")}</span>
              </label>
              <label className="flex cursor-pointer items-center gap-1.5 text-[11px] text-neutral-200">
                <input
                  type="checkbox"
                  checked={enableKube}
                  onChange={(event) => setEnableKube(event.target.checked)}
                  className="h-3.5 w-3.5 rounded border-edge bg-bg accent-neutral-200"
                />
                <span>{t("assist.capKube")}</span>
              </label>
            </div>
          </div>
        )}
      </div>
    </>
  );
}
