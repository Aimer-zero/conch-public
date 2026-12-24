import { tr } from "../../lib/i18n";
import { AlertTriangle, Check } from "lucide-react";
import { Select } from "../Select";
import { HostPicker } from "../HostPicker";
import type { ScheduleActionKind, ScheduleTargetKind } from "../../lib/ipc";
import type { TargetScopeMode } from "../../lib/schedulerScope";
import type { Host, StructuredRunbook } from "../../lib/types";

const BUILTIN_CHECKS = [
  { id: "load", zh: "负载与运行时间", en: "Load & Uptime", cmd: "uptime" },
  { id: "disk", zh: "磁盘空间", en: "Disk Usage", cmd: "df -h" },
  { id: "memory", zh: "内存占用", en: "Memory Usage", cmd: "free -m" },
  { id: "docker", zh: "Docker 容器状态", en: "Docker Containers", cmd: "docker ps" },
  { id: "system", zh: "系统内核信息", en: "System Kernel Info", cmd: "uname -a" },
];

const fieldCls =
  "conch-input-glass h-8 w-full rounded-md px-2.5 text-xs text-neutral-100 placeholder:text-weak/75 disabled:opacity-50";

function parseClampedInt(raw: string, fallback: number, min: number, max: number): number {
  const n = Number.parseInt(raw.trim(), 10);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(min, Math.min(max, n));
}

interface Props {
  en: boolean;
  actionKind: ScheduleActionKind;
  targetKind: ScheduleTargetKind;
  onTargetKindChange: (next: ScheduleTargetKind) => void;
  targetScopeMode?: TargetScopeMode;
  onTargetScopeModeChange?: (next: TargetScopeMode) => void;
  missingTargetIds?: string[];
  hosts: Host[];
  kubeContexts: string[];
  targetIds: string[];
  onTargetIdsChange: (next: string[]) => void;
  onDemandSsh: boolean;
  onDemandSshChange: (v: boolean) => void;
  checkIds: string[];
  onToggleCheck: (id: string) => void;
  diskWarnDraft: string;
  onDiskWarnChange: (v: string) => void;
  memWarnDraft: string;
  onMemWarnChange: (v: string) => void;
  kubeNamespace: string;
  onKubeNamespaceChange: (v: string) => void;
  scoreThresholdDraft: string;
  onScoreThresholdChange: (v: string) => void;
  command: string;
  onCommandChange: (v: string) => void;
  expectContains: string;
  onExpectContainsChange: (v: string) => void;
  forbidContains: string;
  onForbidContainsChange: (v: string) => void;
  runbooks: StructuredRunbook[];
  runbookId: string;
  onRunbookIdChange: (v: string) => void;
  opsGroup?: string;
  onOpsGroupChange?: (v: string) => void;
  opsService?: string;
  onOpsServiceChange?: (v: string) => void;
  opsEnv?: string;
  onOpsEnvChange?: (v: string) => void;
  opsSymptom?: string;
  onOpsSymptomChange?: (v: string) => void;
}

export function ScheduleScopeTab({
  en,
  actionKind,
  targetKind,
  onTargetKindChange,
  targetScopeMode = "all_active",
  onTargetScopeModeChange,
  missingTargetIds = [],
  hosts,
  kubeContexts,
  targetIds,
  onTargetIdsChange,
  onDemandSsh,
  onDemandSshChange,
  checkIds,
  onToggleCheck,
  diskWarnDraft,
  onDiskWarnChange,
  memWarnDraft,
  onMemWarnChange,
  kubeNamespace,
  onKubeNamespaceChange,
  scoreThresholdDraft,
  onScoreThresholdChange,
  command,
  onCommandChange,
  expectContains,
  onExpectContainsChange,
  forbidContains,
  onForbidContainsChange,
  runbooks,
  runbookId,
  onRunbookIdChange,
  opsGroup = "",
  onOpsGroupChange,
  opsService = "",
  onOpsServiceChange,
  opsEnv = "",
  onOpsEnvChange,
  opsSymptom = "",
  onOpsSymptomChange,
}: Props) {
  const toggleCtx = (ctx: string) => {
    onTargetIdsChange(targetIds.includes(ctx) ? targetIds.filter((x) => x !== ctx) : [...targetIds, ctx]);
  };

  const renderSshScopeSection = () => (
    <div className="space-y-2.5">
      {targetScopeMode === "missing" && (
        <div
          role="alert"
          className="flex items-start gap-2 rounded-lg border border-warn/40 bg-warn/10 px-3 py-2 text-[11.5px] leading-snug text-warn"
        >
          <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
          <span>
            {tr(en, "scheduler.scopeMissingBanner", {
              ids: missingTargetIds.length ? missingTargetIds.map((id) => `#${id}`).join(", ") : "—",
            })}
          </span>
        </div>
      )}
      {onTargetScopeModeChange && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="ui-segmented" role="group" aria-label={tr(en, "scheduler.executionTarget")}>
            <button
              type="button"
              aria-pressed={targetScopeMode === "all_active"}
              onClick={() => onTargetScopeModeChange("all_active")}
              className="ui-segmented-item"
            >
              {tr(en, "scheduler.allOnlineSshExplicit")}
            </button>
            <button
              type="button"
              aria-pressed={targetScopeMode !== "all_active"}
              onClick={() => onTargetScopeModeChange("specific")}
              className="ui-segmented-item"
            >
              {tr(en, "scheduler.specificHostsExplicit")}
            </button>
          </div>
          {targetScopeMode === "all_active" ? (
            <span className="text-[11px] text-weak">{tr(en, "scheduler.allConnectedSsh")}</span>
          ) : targetScopeMode === "specific" && targetIds.length === 0 ? (
            <span className="text-[11px] text-warn">{tr(en, "scheduler.noHostsSelected")}</span>
          ) : null}
        </div>
      )}
      <HostPicker
        hosts={hosts}
        selectedIds={targetIds}
        onChange={onTargetIdsChange}
        onDemandSsh={onDemandSsh}
        onDemandSshChange={onDemandSshChange}
        targetScopeMode={targetScopeMode}
        en={en}
      />
    </div>
  );

  return (
    <div className="space-y-4">
      {actionKind === "batch_checks" && (
        <>
          {renderSshScopeSection()}

          <div className="space-y-2 border-t border-edge pt-3.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11px] font-medium text-neutral-200">
                {tr(en, "scheduler.readOnlyChecksThresholds")}
              </span>
              <span className="font-mono text-[10px] text-weak tabular-nums">
                {checkIds.length} / {BUILTIN_CHECKS.length}
              </span>
            </div>

            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              {BUILTIN_CHECKS.map((c) => {
                const active = checkIds.includes(c.id);
                const hasThreshold = c.id === "disk" || c.id === "memory";
                return (
                  <div
                    key={c.id}
                    className={`flex items-center justify-between gap-2 rounded-lg border px-3 py-2 transition-colors ${
                      active
                        ? "border-white/[0.2] bg-raised text-neutral-100"
                        : "border-edge bg-panel text-weak hover:border-white/[0.14]"
                    }`}
                  >
                    <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2">
                      <input type="checkbox" checked={active} onChange={() => onToggleCheck(c.id)} />
                      <div className="min-w-0">
                        <div
                          className={`truncate text-[11.5px] font-medium ${active ? "text-neutral-100" : "text-neutral-300"}`}
                        >
                          {en ? c.en : c.zh}
                        </div>
                        <code className="font-mono text-[10px] text-weak">{c.cmd}</code>
                      </div>
                    </label>

                    {hasThreshold && active && (
                      <div className="flex shrink-0 items-center gap-1 rounded-md border border-edge bg-bg px-2 py-0.5">
                        <label
                          htmlFor={c.id === "disk" ? "sched-disk-warn" : "sched-mem-warn"}
                          className="text-[10px] text-weak"
                        >
                          ≥
                        </label>
                        <input
                          id={c.id === "disk" ? "sched-disk-warn" : "sched-mem-warn"}
                          aria-label={
                            c.id === "disk"
                              ? tr(en, "scheduler.diskAlertThreshold")
                              : tr(en, "scheduler.memoryAlertThreshold")
                          }
                          type="number"
                          min={10}
                          max={99}
                          value={c.id === "disk" ? diskWarnDraft : memWarnDraft}
                          onChange={(e) =>
                            c.id === "disk"
                              ? onDiskWarnChange(e.target.value)
                              : onMemWarnChange(e.target.value)
                          }
                          onBlur={() =>
                            c.id === "disk"
                              ? onDiskWarnChange(String(parseClampedInt(diskWarnDraft, 85, 10, 99)))
                              : onMemWarnChange(String(parseClampedInt(memWarnDraft, 90, 10, 99)))
                          }
                          className="w-8 bg-transparent text-right font-mono text-[11px] font-semibold text-warn outline-none"
                        />
                        <span className="font-mono text-[10px] text-weak">%</span>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </div>
        </>
      )}

      {actionKind === "kube_health" && (
        <div className="space-y-4">
          {targetScopeMode === "missing" && (
            <div
              role="alert"
              className="flex items-start gap-2 rounded-lg border border-warn/40 bg-warn/10 px-3 py-2 text-[11.5px] leading-snug text-warn"
            >
              <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
              <span>
                {tr(en, "scheduler.scopeMissingClustersBanner", {
                  ids: missingTargetIds.length ? missingTargetIds.join(", ") : "—",
                })}
              </span>
            </div>
          )}
          {onTargetScopeModeChange && (
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="ui-segmented" role="group" aria-label={tr(en, "scheduler.executionTarget")}>
                <button
                  type="button"
                  aria-pressed={targetScopeMode === "all_active"}
                  onClick={() => onTargetScopeModeChange("all_active")}
                  className="ui-segmented-item"
                >
                  {tr(en, "scheduler.allLocalClusters")}
                </button>
                <button
                  type="button"
                  aria-pressed={targetScopeMode !== "all_active"}
                  onClick={() => onTargetScopeModeChange("specific")}
                  className="ui-segmented-item"
                >
                  {tr(en, "scheduler.specificClustersExplicit")}
                </button>
              </div>
              {targetScopeMode === "specific" && targetIds.length === 0 && (
                <span className="text-[11px] text-warn">{tr(en, "scheduler.noClustersSelected")}</span>
              )}
            </div>
          )}
          <div className="space-y-2">
            <div className="text-[11px] font-medium text-neutral-200">
              {tr(en, "scheduler.targetClustersEmptyAllLocal")}
            </div>
            {kubeContexts.length === 0 ? (
              <p className="rounded-lg border border-dashed border-edge px-3 py-3 text-[11px] text-weak">
                {tr(en, "scheduler.allDiscoveredKubeconfigContextsWill")}
              </p>
            ) : (
              <div className="flex flex-wrap gap-1.5">
                {kubeContexts.map((ctx) => {
                  const checked = targetIds.includes(ctx);
                  return (
                    <button
                      key={ctx}
                      type="button"
                      aria-pressed={checked}
                      onClick={() => toggleCtx(ctx)}
                      className={`inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 font-mono text-[11px] transition-colors ${
                        checked
                          ? "border-white/[0.22] bg-raised font-medium text-neutral-100"
                          : "border-edge bg-panel text-weak hover:border-white/[0.16] hover:text-neutral-200"
                      }`}
                    >
                      <span
                        aria-hidden="true"
                        className={`flex h-3.5 w-3.5 items-center justify-center rounded-full ${
                          checked ? "bg-neutral-200 text-bg" : "bg-white/[0.06] text-transparent"
                        }`}
                      >
                        <Check size={9} strokeWidth={2.75} />
                      </span>
                      {ctx}
                    </button>
                  );
                })}
              </div>
            )}
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1 block text-[11px] text-weak">
                {tr(en, "scheduler.namespaceOptional")}
              </label>
              <input
                value={kubeNamespace}
                onChange={(e) => onKubeNamespaceChange(e.target.value)}
                placeholder="production"
                className={`${fieldCls} font-mono`}
              />
            </div>
            <div>
              <label className="mb-1 block text-[11px] text-weak">{tr(en, "scheduler.minHealthScore")}</label>
              <div className="relative">
                <input
                  type="number"
                  min={1}
                  max={100}
                  value={scoreThresholdDraft}
                  onChange={(e) => onScoreThresholdChange(e.target.value)}
                  onBlur={() =>
                    onScoreThresholdChange(String(parseClampedInt(scoreThresholdDraft, 85, 1, 100)))
                  }
                  className={`${fieldCls} pr-10 font-mono`}
                />
                <span className="pointer-events-none absolute top-1/2 right-3 -translate-y-1/2 font-mono text-[10px] text-weak">
                  /100
                </span>
              </div>
            </div>
          </div>
        </div>
      )}

      {actionKind === "runbook" && (
        <div className="space-y-3.5">
          <div>
            <label className="mb-1 block text-[11px] font-medium text-neutral-300">
              {tr(en, "scheduler.executionTarget")}
            </label>
            <Select
              aria-label={tr(en, "scheduler.executionTarget")}
              className="w-full"
              value={targetKind}
              onValueChange={(v) => onTargetKindChange(v as ScheduleTargetKind)}
              options={[
                {
                  value: "ssh_hosts",
                  label: tr(en, "scheduler.sshHostsOnlineOrOn"),
                },
                {
                  value: "local",
                  label: tr(en, "scheduler.localMachineWorksInTray"),
                },
              ]}
            />
          </div>
          {targetKind === "ssh_hosts" && renderSshScopeSection()}
          <div className="space-y-2 border-t border-edge pt-3">
            <div className="flex items-center justify-between">
              <span className="text-[11px] font-medium text-neutral-200">
                {tr(en, "scheduler.selectDagRunbookReadOnly")}
              </span>
              <span className="text-[10px] text-neutral-400">
                {tr(en, "scheduler.mutatingStepsAutoSkipped")}
              </span>
            </div>
            {runbooks.length === 0 ? (
              <p className="rounded-lg border border-dashed border-edge px-3 py-3 text-[11px] text-weak">
                {tr(en, "scheduler.noRunbooksFoundYetCreate")}
              </p>
            ) : (
              <div className="grid max-h-[160px] gap-1.5 overflow-y-auto pr-0.5">
                {runbooks.map((rb) => {
                  const active = runbookId === rb.id;
                  const roKinds = new Set(["shell", "k8s", "docker", "probe", "assert", "verify"]);
                  const roSteps = rb.steps.filter(
                    (s) => s.readOnly !== false && !s.requireApproval && roKinds.has(s.kind),
                  ).length;
                  const skipped = rb.steps.length - roSteps;
                  return (
                    <button
                      key={rb.id}
                      type="button"
                      aria-pressed={active}
                      onClick={() => onRunbookIdChange(rb.id)}
                      className={`flex items-center justify-between gap-2 rounded-lg border px-3 py-2 text-left transition-colors ${
                        active
                          ? "border-white/[0.2] bg-raised text-neutral-100"
                          : "border-edge bg-panel text-neutral-300 hover:border-white/[0.15]"
                      }`}
                    >
                      <div className="min-w-0">
                        <div className="truncate text-[11.5px] font-medium">{rb.name}</div>
                        <div className="mt-0.5 truncate text-[10.5px] text-weak">
                          {rb.description || tr(en, "scheduler.structuredDagRunbook")}
                        </div>
                      </div>
                      <div className="flex shrink-0 items-center gap-1 font-mono text-[10px]">
                        <span className="rounded bg-ok/12 px-1.5 py-0.5 text-ok">
                          {tr(en, "scheduler.readOnly", { roSteps })}
                        </span>
                        {skipped > 0 && (
                          <span className="rounded bg-warn/15 px-1.5 py-0.5 text-warn">
                            {tr(en, "scheduler.skipped", { skipped })}
                          </span>
                        )}
                      </div>
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      )}

      {actionKind === "readonly_command" && (
        <div className="space-y-3.5">
          <div>
            <label className="mb-1 block text-[11px] font-medium text-neutral-300">
              {tr(en, "scheduler.executionTarget")}
            </label>
            <Select
              aria-label={tr(en, "scheduler.executionTarget")}
              className="w-full"
              value={targetKind}
              onValueChange={(v) => onTargetKindChange(v as ScheduleTargetKind)}
              options={[
                {
                  value: "ssh_hosts",
                  label: tr(en, "scheduler.connectedSshSessions"),
                },
                {
                  value: "local",
                  label: tr(en, "scheduler.localMachineWorksInTray"),
                },
              ]}
            />
          </div>
          {targetKind === "ssh_hosts" && renderSshScopeSection()}
          <div>
            <label className="mb-1 block text-[11px] font-medium text-neutral-300">
              {tr(en, "scheduler.readOnlyCommand2")}
            </label>
            <input
              value={command}
              onChange={(e) => onCommandChange(e.target.value)}
              placeholder="df -h"
              className={`${fieldCls} font-mono`}
            />
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1 block text-[11px] text-weak">
                {tr(en, "scheduler.expectSubstringOptional")}
              </label>
              <input
                value={expectContains}
                onChange={(e) => onExpectContainsChange(e.target.value)}
                placeholder="active (running)"
                className={`${fieldCls} font-mono`}
              />
            </div>
            <div>
              <label className="mb-1 block text-[11px] text-weak">
                {tr(en, "scheduler.forbidSubstringOptional")}
              </label>
              <input
                value={forbidContains}
                onChange={(e) => onForbidContainsChange(e.target.value)}
                placeholder="OOMKilled"
                className={`${fieldCls} font-mono`}
              />
            </div>
          </div>
        </div>
      )}
      {actionKind === "ops_system_triage" && (
        <div className="space-y-3">
          <div className="grid gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1 block text-[11px] font-medium text-neutral-300">
                {tr(en, "aiops.schedGroupOptional")}
              </label>
              <Select
                aria-label={tr(en, "aiops.schedGroupOptional")}
                className="w-full"
                value={opsGroup}
                onValueChange={(v) => onOpsGroupChange?.(v)}
                options={[
                  { value: "", label: tr(en, "aiops.scopeAll") },
                  ...Array.from(
                    new Set(hosts.map((h) => h.group_name?.trim()).filter(Boolean) as string[]),
                  ).map((g) => ({ value: g, label: g })),
                ]}
              />
            </div>
            <div>
              <label className="mb-1 block text-[11px] font-medium text-neutral-300">
                {tr(en, "aiops.schedEnvOptional")}
              </label>
              <Select
                aria-label={tr(en, "aiops.schedEnvOptional")}
                className="w-full"
                value={opsEnv}
                onValueChange={(v) => onOpsEnvChange?.(v)}
                options={[
                  { value: "", label: tr(en, "aiops.envAll") },
                  { value: "prod", label: "PROD" },
                  { value: "staging", label: "STAGING" },
                  { value: "dev", label: "DEV" },
                  { value: "untagged", label: "UNTAGGED" },
                ]}
              />
            </div>
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1 block text-[11px] text-weak">
                {tr(en, "aiops.schedServiceOptional")}
              </label>
              <input
                value={opsService}
                onChange={(e) => onOpsServiceChange?.(e.target.value)}
                placeholder="login-service"
                className={fieldCls}
              />
            </div>
            <div>
              <label className="mb-1 block text-[11px] text-weak">
                {tr(en, "aiops.schedSymptomOptional")}
              </label>
              <input
                value={opsSymptom}
                onChange={(e) => onOpsSymptomChange?.(e.target.value)}
                placeholder="prod-health-audit"
                className={fieldCls}
              />
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
