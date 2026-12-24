import { useEffect, useState } from "react";
import {
  ArrowRight,
  ChevronLeft,
  ChevronRight,
  Download,
  FileJson,
  FileUp,
  FolderOpen,
  Filter,
  FlaskConical,
  Lock,
  Plus,
  Route,
  Search,
  Server,
  ShieldCheck,
  Terminal,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import type { AuditRow, BackupPreview, Profile, Rule } from "../../lib/preferences";
import { Select } from "../Select";
import { SettingRow } from "../ui/SettingRow";
import { AgentPermissions } from "./AgentPermissions";
import { KubernetesSshK3sImport } from "../kube/KubernetesSshK3sImport";
import { HostImportPanel } from "./HostImportPanel";
import { DEFAULT_ROUTING_CONFIG, parseRoutingConfig, type AgentRoutingConfig } from "../../lib/agent/budget";

const actionsZh: Record<string, string> = {
  "auto-started": "自动执行开始",
  "approved-started": "审批后执行开始",
  succeeded: "执行成功",
  failed: "执行失败",
  error: "执行异常",
  interrupted: "已中止／超时",
  rejected: "用户拒绝",
  blocked: "后端拦截",
  batch_success: "批量执行成功",
  batch_failed_or_unknown: "批量失败／结果未知",
  batch_dispatch: "批量执行开始",
};
const actionsEn: Record<string, string> = {
  "auto-started": "Auto-exec started",
  "approved-started": "Approved exec started",
  succeeded: "Succeeded",
  failed: "Failed",
  error: "Execution error",
  interrupted: "Interrupted / Timed out",
  rejected: "Rejected by user",
  blocked: "Blocked by policy",
  batch_success: "Batch succeeded",
  batch_failed_or_unknown: "Batch failed / unknown",
  batch_dispatch: "Batch dispatched",
};
const levelsZh: Record<string, string> = {
  safe: "只读",
  cautious: "须审批",
  dangerous: "高危",
  denied: "已拦截",
};
const levelsEn: Record<string, string> = {
  safe: "Read-Only",
  cautious: "Approval",
  dangerous: "Dangerous",
  denied: "Blocked",
};
const levelBadgeCls: Record<string, string> = {
  safe: "bg-ok/15 text-ok border-ok/30",
  cautious: "bg-warn/15 text-warn border-warn/30",
  dangerous: "bg-danger/15 text-danger border-danger/30",
  denied: "bg-danger/15 text-danger border-danger/30",
};
const primaryBtn = "ui-btn ui-btn-primary";
const button = "ui-btn ui-btn-secondary";
const sourceIcon = "size-8 shrink-0 rounded-md border border-edge bg-sidebar p-[7px] text-neutral-400";
const sourceName = "text-[13px] font-medium text-neutral-100";
const input =
  "conch-input-glass w-full rounded-md px-3 py-1.5 text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50";

export function SettingsExtras({
  section,
  locked,
  setBusy,
  onImported,
  onNavigateSection,
}: {
  section: "agent" | "backup" | "audit";
  locked: boolean;
  setBusy: (busy: boolean) => void;
  onImported?: () => void;
  onNavigateSection?: (section: "sync" | "backup" | "agent" | "audit") => void;
}) {
  const { t, en } = useI18n();
  const actions = en ? actionsEn : actionsZh;
  const levels = en ? levelsEn : levelsZh;
  const [restore, setRestore] = useState(true);
  const [rules, setRules] = useState<Rule[]>([]);
  const [routing, setRouting] = useState<AgentRoutingConfig>(DEFAULT_ROUTING_CONFIG);
  const [maxStepsDraft, setMaxStepsDraft] = useState("100");
  const [compactPctDraft, setCompactPctDraft] = useState("85");
  const [maxCostDraft, setMaxCostDraft] = useState("0");
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [busy, localBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [test, setTest] = useState("");
  const [verdict, setVerdict] = useState("");
  const [backup, setBackup] = useState("");
  const [preview, setPreview] = useState<BackupPreview | null>(null);
  const [sshPreview, setSshPreview] = useState<import("../../lib/types").SshHostEntry[] | null>(null);
  const [sshDigest, setSshDigest] = useState<string | undefined>(undefined);

  const [audit, setAudit] = useState<AuditRow[]>([]);
  const [auditTotal, setAuditTotal] = useState(0);
  const [auditPage, setAuditPage] = useState(1);
  const [auditPageSize, setAuditPageSize] = useState(20);
  const [query, setQuery] = useState("");
  const [levelFilter, setLevelFilter] = useState("");
  const [savedQuery, setSavedQuery] = useState("");
  const [savedLevel, setSavedLevel] = useState("");
  const [confirmClearAudit, setConfirmClearAudit] = useState(false);

  const working = (value: boolean) => {
    localBusy(value);
    setBusy(value);
  };

  async function task(run: () => Promise<void>) {
    if (busy) return;
    working(true);
    setError("");
    setMessage("");
    try {
      await run();
    } catch (e) {
      setError(String(e));
    } finally {
      working(false);
    }
  }

  async function loadAuditPage(page: number, pageSize: number, q: string, lvl: string) {
    const res = await ipc.auditQuery(page, pageSize, q, lvl);
    if (res && Array.isArray(res.items)) {
      setAudit(res.items);
      setAuditTotal(res.total);
      setAuditPage(res.page);
      setAuditPageSize(res.pageSize);
      setSavedQuery(q);
      setSavedLevel(lvl);
      return;
    }
    const fallback = await ipc.auditList(q);
    const list = Array.isArray(fallback) ? fallback : [];
    const filtered = lvl ? list.filter((r) => r.level === lvl) : list;
    const totalPages = Math.max(1, Math.ceil(filtered.length / pageSize));
    const safePage = Math.max(1, Math.min(page, totalPages));
    setAudit(filtered.slice((safePage - 1) * pageSize, safePage * pageSize));
    setAuditTotal(filtered.length);
    setAuditPage(safePage);
    setAuditPageSize(pageSize);
    setSavedQuery(q);
    setSavedLevel(lvl);
  }

  useEffect(() => {
    if (section !== "agent") return;
    let alive = true;
    Promise.all([
      ipc.settingsGet("agent.restore"),
      ipc.settingsGet("agent.rules"),
      ipc.settingsGet("agent.routing.v1").catch(() => null),
      ipc.providerList().catch(() => []),
    ])
      .then(([r, rulesRaw, routingRaw, profs]) => {
        const data = JSON.parse(rulesRaw || "[]");
        if (!Array.isArray(data)) throw Error(t("settings.corruptedRulesFormat"));
        if (alive) {
          const parsedRouting = parseRoutingConfig(routingRaw);
          setRestore(r !== "off");
          setRules(data);
          setRouting(parsedRouting);
          setMaxStepsDraft(String(parsedRouting.maxStepsPerTurn));
          setCompactPctDraft(String(parsedRouting.autoCompactThresholdPct));
          setMaxCostDraft(String(parsedRouting.maxCostUsd));
          setProfiles(Array.isArray(profs) ? profs : []);
          setLoaded(true);
        }
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, [section]);

  useEffect(() => {
    setMessage("");
    setError("");
    if (section === "audit") {
      setConfirmClearAudit(false);
      void task(() => loadAuditPage(1, auditPageSize, "", ""));
    }
  }, [section]);

  useEffect(() => {
    if (!message) return;
    const timer = window.setTimeout(() => setMessage(""), 4000);
    return () => window.clearTimeout(timer);
  }, [message]);

  const totalPages = Math.max(1, Math.ceil(auditTotal / auditPageSize));

  return (
    <div className="text-xs">
      {section === "agent" && (
        <div className="space-y-4">
          <section aria-label={t("settings.executionPermissions")} className="min-w-0 space-y-4 ui-card p-4">
            <div className="flex items-center gap-2">
              <ShieldCheck size={14} className="shrink-0 text-weak" aria-hidden="true" />
              <h3 className="text-xs font-semibold text-neutral-100">{t("settings.executionPermissions")}</h3>
            </div>
            <AgentPermissions locked={locked || busy} onBusy={working} />
          </section>

          <section
            aria-label={t("settings.conversationApprovalRules")}
            className="min-w-0 divide-y divide-edge overflow-hidden ui-card"
          >
            <div className="space-y-3 p-4">
              {!loaded && (
                <p role="status" className="text-xs text-weak">
                  {t("settings.loadingAgentSettings")}
                </p>
              )}
              <SettingRow className="min-h-0 p-0" label={t("settings.conversationHistory")}>
                <input
                  type="checkbox"
                  aria-label={t("settings.saveConversationsToResumeLast")}
                  className="conch-switch conch-switch-ok shrink-0"
                  checked={restore}
                  disabled={busy || locked || !loaded}
                  onChange={(e) => setRestore(e.target.checked)}
                />
              </SettingRow>
            </div>

            <div className="space-y-3.5 p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Filter size={14} className="shrink-0 text-weak" aria-hidden="true" />
                  <h3 className="text-xs font-semibold text-neutral-100">
                    {t("settings.customApprovalRules")}
                  </h3>
                </div>
                <button
                  type="button"
                  className={button}
                  disabled={busy || locked || !loaded || rules.length >= 100}
                  onClick={() => setRules([...rules, { kind: "confirm", pattern: "" }])}
                >
                  <Plus size={12} aria-hidden="true" />
                  {t("settings.addRule")}
                </button>
              </div>
              {!rules.length ? (
                <p className="rounded-md border border-dashed border-edge bg-bg/40 px-3.5 py-2.5 text-[11px] text-weak">
                  {t("settings.noCustomRulesConfigured")}
                </p>
              ) : (
                <div className="divide-y divide-edge rounded-md border border-edge bg-bg/50">
                  {rules.map((r, i) => (
                    <div key={i} className="flex flex-wrap items-center gap-2.5 p-2.5">
                      <Select
                        aria-label={t("settings.ruleType", { value: i + 1 })}
                        value={r.kind}
                        disabled={busy || locked}
                        onValueChange={(v) =>
                          setRules(rules.map((x, j) => (j === i ? { ...x, kind: v as Rule["kind"] } : x)))
                        }
                        options={[
                          { value: "confirm", label: t("settings.requireApproval") },
                          { value: "deny", label: t("settings.blockExecution") },
                          ...(r.kind === "allow"
                            ? [
                                {
                                  value: "allow",
                                  label: t("settings.legacyAllowlistBoundedByBuilt"),
                                },
                              ]
                            : []),
                        ]}
                      />
                      <input
                        aria-label={t("settings.ruleRegex", { value: i + 1 })}
                        maxLength={512}
                        placeholder={t("settings.eGSudoB")}
                        className={`${input} min-w-32 flex-1 font-mono`}
                        disabled={busy || locked}
                        value={r.pattern}
                        onChange={(e) =>
                          setRules(rules.map((x, j) => (j === i ? { ...x, pattern: e.target.value } : x)))
                        }
                      />
                      <button
                        type="button"
                        className="ui-btn ui-btn-danger"
                        disabled={busy || locked}
                        onClick={() => setRules(rules.filter((_, j) => j !== i))}
                      >
                        <Trash2 size={11} aria-hidden="true" />
                        {t("settings.remove")}
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>

            <div className="space-y-3.5 p-4">
              <div className="flex items-center gap-2">
                <Route size={14} className="shrink-0 text-weak" aria-hidden="true" />
                <h3 className="text-xs font-semibold text-neutral-100">
                  {t("settings.modelRoutingBudgetGuardrails")}
                </h3>
              </div>
              <div className="-mx-4">
                <SettingRow label={t("settings.fastSummaryCompactionModelOptional")}>
                  <Select
                    aria-label={t("settings.fastSummaryModel")}
                    className="w-60"
                    value={routing.fastProvider}
                    disabled={busy || locked || !loaded}
                    onValueChange={(v) => setRouting((cur) => ({ ...cur, fastProvider: v }))}
                    options={[
                      { value: "", label: t("settings.followDefaultModel") },
                      ...profiles.map((p) => ({ value: p.name, label: `${p.name} · ${p.model}` })),
                    ]}
                  />
                </SettingRow>
                <SettingRow label={t("settings.fallbackModel")}>
                  <Select
                    aria-label={t("settings.fallbackModel2")}
                    className="w-60"
                    value={routing.fallbackProvider}
                    disabled={busy || locked || !loaded}
                    onValueChange={(v) => setRouting((cur) => ({ ...cur, fallbackProvider: v }))}
                    options={[
                      { value: "", label: t("settings.disabled") },
                      ...profiles.map((p) => ({ value: p.name, label: `${p.name} · ${p.model}` })),
                    ]}
                  />
                </SettingRow>
                <SettingRow label={t("settings.maxToolStepsPerTurn")}>
                  <input
                    type="number"
                    min={10}
                    max={200}
                    aria-label={t("settings.maxToolStepsPerTurn2")}
                    className="settings-input w-32 font-mono disabled:opacity-50"
                    disabled={busy || locked || !loaded}
                    value={maxStepsDraft}
                    onChange={(e) => setMaxStepsDraft(e.target.value)}
                    onBlur={() => {
                      const c = Math.max(10, Math.min(200, Math.round(Number(maxStepsDraft)) || 100));
                      setMaxStepsDraft(String(c));
                      setRouting((cur) => ({ ...cur, maxStepsPerTurn: c }));
                    }}
                  />
                </SettingRow>
                <SettingRow label={t("settings.autoCompactionThreshold")}>
                  <input
                    type="number"
                    min={50}
                    max={98}
                    aria-label={t("settings.autoCompactionThreshold2")}
                    className="settings-input w-32 font-mono disabled:opacity-50"
                    disabled={busy || locked || !loaded}
                    value={compactPctDraft}
                    onChange={(e) => setCompactPctDraft(e.target.value)}
                    onBlur={() => {
                      const c = Math.max(50, Math.min(98, Math.round(Number(compactPctDraft)) || 85));
                      setCompactPctDraft(String(c));
                      setRouting((cur) => ({ ...cur, autoCompactThresholdPct: c }));
                    }}
                  />
                </SettingRow>
                <SettingRow label={t("settings.perSessionCostCapUsd")}>
                  <input
                    type="number"
                    min={0}
                    max={100}
                    step="0.1"
                    aria-label={t("settings.perSessionCostCap")}
                    className="settings-input w-32 font-mono disabled:opacity-50"
                    disabled={busy || locked || !loaded}
                    value={maxCostDraft}
                    onChange={(e) => setMaxCostDraft(e.target.value)}
                    onBlur={() => {
                      const n = Number(maxCostDraft);
                      const c = Number.isFinite(n) && n > 0 ? Math.min(100, Math.round(n * 100) / 100) : 0;
                      setMaxCostDraft(String(c));
                      setRouting((cur) => ({ ...cur, maxCostUsd: c }));
                    }}
                  />
                </SettingRow>
              </div>
              <div className="flex flex-wrap items-center justify-end gap-3 pt-1">
                <button
                  type="button"
                  className={primaryBtn}
                  disabled={busy || locked || !loaded || rules.some((r) => !r.pattern)}
                  onClick={() =>
                    void task(async () => {
                      const nCost = Number(maxCostDraft);
                      const finalRouting: AgentRoutingConfig = {
                        ...routing,
                        maxStepsPerTurn: Math.max(
                          10,
                          Math.min(200, Math.round(Number(maxStepsDraft)) || routing.maxStepsPerTurn),
                        ),
                        autoCompactThresholdPct: Math.max(
                          50,
                          Math.min(
                            98,
                            Math.round(Number(compactPctDraft)) || routing.autoCompactThresholdPct,
                          ),
                        ),
                        maxCostUsd:
                          Number.isFinite(nCost) && nCost > 0
                            ? Math.min(100, Math.round(nCost * 100) / 100)
                            : 0,
                      };
                      setRouting(finalRouting);
                      setMaxStepsDraft(String(finalRouting.maxStepsPerTurn));
                      setCompactPctDraft(String(finalRouting.autoCompactThresholdPct));
                      setMaxCostDraft(String(finalRouting.maxCostUsd));
                      await ipc.agentPreferencesSave("manual", restore, rules);
                      await ipc.settingsSet("agent.routing.v1", JSON.stringify(finalRouting));
                      setMessage(t("settings.agentSettingsSavedTakesEffect"));
                    })
                  }
                >
                  {t("settings.saveAgentSettings")}
                </button>
              </div>
            </div>

            <div className="space-y-2.5 bg-bg/40 p-4">
              <label className="block text-[11px] font-medium text-neutral-300">
                <span className="inline-flex items-center gap-1.5">
                  <FlaskConical size={12} className="text-weak" aria-hidden="true" />
                  {t("settings.testSavedRules")}
                </span>
                <div className="mt-2 flex gap-2">
                  <input
                    aria-label={t("settings.testCommand")}
                    className={`${input} min-w-0 flex-1 font-mono`}
                    placeholder={t("settings.eGDockerPs")}
                    value={test}
                    onChange={(e) => setTest(e.target.value)}
                  />
                  <button
                    type="button"
                    className={`${button} shrink-0`}
                    disabled={busy || !test.trim()}
                    onClick={() =>
                      void task(async () => {
                        const v = await ipc.rulesTest(test);
                        setVerdict(`${levels[v.level] ?? v.level} · ${v.reason}`);
                      })
                    }
                  >
                    {t("settings.checkRiskDryRun")}
                  </button>
                </div>
              </label>
              {verdict && (
                <p
                  role="status"
                  className="rounded-md border border-edge bg-bg px-3 py-2 font-mono text-[11px] text-neutral-200"
                >
                  {verdict}
                </p>
              )}
            </div>
          </section>
        </div>
      )}

      {section === "backup" && (
        <div className="@container space-y-6">
          <section aria-labelledby="settings-import-sources">
            <h3 id="settings-import-sources" className="ui-settings-group-title">
              {t("settings.n01ImportCenterSshKubernetes")}
            </h3>
            <div className="divide-y divide-edge ui-card">
              <section aria-label={t("settings.importSshConfig")} className="px-4 py-3">
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div className="flex items-center gap-3">
                    <Terminal className={sourceIcon} aria-hidden="true" />
                    <div>
                      <h4 className={sourceName}>SSH Config</h4>
                      <code className="text-[11px] text-weak">~/.ssh/config</code>
                    </div>
                  </div>
                  <div className="flex flex-wrap gap-2">
                    <button
                      type="button"
                      className={button}
                      disabled={busy}
                      onClick={() =>
                        void task(async () => {
                          const r = await ipc.importSshConfig(true);
                          setSshPreview(r.entries);
                          setSshDigest(r.digest);
                          if (!r.entries.length) setMessage(t("settings.noImportableHostsFoundIn"));
                        })
                      }
                    >
                      {t("settings.previewConfig")}
                    </button>
                    {sshPreview && sshPreview.length > 0 && (
                      <button
                        type="button"
                        className={primaryBtn}
                        disabled={busy}
                        onClick={() =>
                          void task(async () => {
                            const r = await ipc.importSshConfig(false, sshDigest);
                            setSshPreview(null);
                            setSshDigest(undefined);
                            setMessage(t("settings.importedSshHostS", { saved: r.saved }));
                            window.dispatchEvent(new Event("conch-hosts-changed"));
                          })
                        }
                      >
                        {t("settings.confirmImportHosts", { count: sshPreview.length })}
                      </button>
                    )}
                  </div>
                </div>
                {sshPreview && sshPreview.length > 0 && (
                  <ul className="mt-3 max-h-40 divide-y divide-edge overflow-auto rounded-md border border-edge bg-bg px-3 py-1 text-[11px]">
                    {sshPreview.map((h, i) => (
                      <li key={i} className="truncate py-1.5 font-mono text-neutral-200">
                        {h.alias} · {h.username || "—"}@{h.host}:{h.port}
                      </li>
                    ))}
                  </ul>
                )}
              </section>
              <section
                aria-label={t("settings.importKubeconfig")}
                className="flex flex-wrap items-center justify-between gap-3 px-4 py-3"
              >
                <div className="flex items-center gap-3">
                  <Server className={sourceIcon} aria-hidden="true" />
                  <h4 className={sourceName}>Kubeconfig</h4>
                </div>
                <div className="flex flex-wrap gap-2">
                  <button
                    type="button"
                    className={button}
                    disabled={busy}
                    onClick={() =>
                      void task(async () => {
                        const r = await ipc.kubeLinkConfig();
                        setMessage(
                          r.errors.length
                            ? r.errors.join(t("settings.text"))
                            : t("settings.linkedKubeconfigFileS", { accepted: r.accepted }),
                        );
                      })
                    }
                  >
                    <FileUp size={13} aria-hidden="true" />
                    {t("settings.importPickFile")}
                  </button>
                  <button
                    type="button"
                    className={button}
                    disabled={busy}
                    onClick={() =>
                      void task(async () => {
                        const r = await ipc.kubeLinkConfigFolder();
                        setMessage(
                          r.errors.length
                            ? r.errors.join(t("settings.text"))
                            : t("settings.linkedKubeconfigFolderS", { accepted: r.accepted }),
                        );
                      })
                    }
                  >
                    <FolderOpen size={13} aria-hidden="true" />
                    {t("settings.importPickFolder")}
                  </button>
                </div>
              </section>
              <KubernetesSshK3sImport
                compact
                onImported={(r) =>
                  setMessage(
                    r.errors.length
                      ? r.errors.join(t("settings.text"))
                      : t("settings.importedAndLinkedK3sCluster", { accepted: r.accepted }),
                  )
                }
              />
            </div>
          </section>
          <HostImportPanel disabled={busy} onBusy={working} onImported={setMessage} />
          <section aria-labelledby="settings-backup-heading">
            <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
              <h3 id="settings-backup-heading" className="ui-settings-group-title mb-0">
                {t("settings.localJsonBackupTitle")}
              </h3>
              {onNavigateSection && (
                <button
                  type="button"
                  onClick={() => onNavigateSection("sync")}
                  className="inline-flex items-center gap-1.5 rounded text-xs text-weak hover:text-neutral-100 focus-visible:outline-offset-4"
                >
                  <Lock size={11} className="text-weak" aria-hidden="true" />
                  <span>{t("settings.needEncryptedCredentialsOrCloud")}</span>
                  <ArrowRight size={11} aria-hidden="true" />
                </button>
              )}
            </div>
            <div className="ui-card px-4 py-3">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex min-w-0 items-center gap-3">
                  <FileJson className={sourceIcon} aria-hidden="true" />
                  <div>
                    <h4 className={sourceName}>{t("settings.configurationFile")}</h4>
                    <p className="mt-0.5 text-[11px] text-weak">{t("settings.backupScope")}</p>
                  </div>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    className={button}
                    disabled={busy}
                    onClick={() =>
                      void task(async () => {
                        const path = await ipc.backupExport();
                        if (path) setMessage(t("common.exported", { path }));
                      })
                    }
                  >
                    <Download size={12} aria-hidden="true" />
                    {t("settings.exportBackup")}
                  </button>
                  <label
                    className={`${button} relative focus-within:outline-2 focus-within:outline-offset-2 focus-within:outline-neutral-400 ${busy || locked ? "opacity-40" : "cursor-pointer"}`}
                  >
                    <Upload size={12} aria-hidden="true" />
                    {t("settings.importConfiguration")}
                    <input
                      aria-label={t("settings.selectBackupFile")}
                      type="file"
                      accept=".json,application/json"
                      disabled={busy || locked}
                      className="sr-only"
                      onChange={(e) => {
                        const f = e.target.files?.[0];
                        setPreview(null);
                        setBackup("");
                        if (!f) return;
                        void task(async () => {
                          if (f.size > 2_000_000) throw Error(t("settings.fileExceeds2Mb"));
                          const text = await f.text();
                          const p = await ipc.backupImport(text, false);
                          setBackup(text);
                          setPreview(p);
                        });
                        e.target.value = "";
                      }}
                    />
                  </label>
                </div>
              </div>
              {preview && (
                <div className="mt-3 space-y-3 border-t border-edge pt-3.5 text-xs">
                  <p className="font-medium text-neutral-100">
                    {t("settings.willAddHostSAnd", { added: preview.added, skipped: preview.skipped })}
                  </p>
                  <p className="text-[11px] text-weak">
                    {en
                      ? `Preferences to replace: ${preview.preferences.join(", ") || "None"}`
                      : `将替换偏好：${preview.preferences.join("、") || "无"}`}
                  </p>
                  <ul className="max-h-40 divide-y divide-edge overflow-auto rounded-md border border-edge bg-bg px-3 py-1 break-all font-mono text-[11px]">
                    {preview.hosts.map((h, i) => (
                      <li key={i} className="py-1.5 text-neutral-200">
                        {h.alias} · {h.username}@{h.host}:{h.port}
                      </li>
                    ))}
                  </ul>
                  <button
                    type="button"
                    className={primaryBtn}
                    disabled={busy || locked}
                    onClick={() =>
                      void task(async () => {
                        const p = await ipc.backupImport(backup, true);
                        setPreview(null);
                        setBackup("");
                        onImported?.();
                        setMessage(
                          t("settings.importCompleteAddedSkippedCheck", {
                            added: p.added,
                            skipped: p.skipped,
                          }),
                        );
                        window.dispatchEvent(new Event("conch-hosts-changed"));
                      })
                    }
                  >
                    {t("settings.confirmImportReplacePreferences")}
                  </button>
                </div>
              )}
            </div>
          </section>
        </div>
      )}

      {section === "audit" && (
        <div className="space-y-4">
          <div className="space-y-3 ui-card p-4">
            <form
              className="flex flex-wrap items-center gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                setConfirmClearAudit(false);
                void task(() => loadAuditPage(1, auditPageSize, query.trim(), levelFilter));
              }}
            >
              <div className="relative min-w-44 flex-1">
                <Search
                  size={13}
                  className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
                  aria-hidden="true"
                />
                <input
                  className={`${input} pl-8`}
                  aria-label={t("settings.searchAuditLog")}
                  placeholder={t("settings.searchCommandStatusOrReason")}
                  value={query}
                  maxLength={512}
                  onChange={(e) => setQuery(e.target.value)}
                />
              </div>
              <Select
                aria-label={t("settings.filterAuditByRiskLevel")}
                value={levelFilter}
                disabled={busy}
                onValueChange={(v) => {
                  setLevelFilter(v);
                  setConfirmClearAudit(false);
                  void task(() => loadAuditPage(1, auditPageSize, query.trim(), v));
                }}
                options={[
                  { value: "", label: t("settings.allRiskLevels") },
                  { value: "safe", label: levels.safe },
                  { value: "cautious", label: levels.cautious },
                  { value: "dangerous", label: levels.dangerous },
                  { value: "denied", label: levels.denied },
                ]}
              />
              <Select
                aria-label={t("settings.auditRowsPerPage")}
                value={String(auditPageSize)}
                disabled={busy}
                onValueChange={(v) => {
                  const nextSize = Number(v) || 20;
                  setAuditPageSize(nextSize);
                  void task(() => loadAuditPage(1, nextSize, savedQuery, savedLevel));
                }}
                options={[
                  { value: "10", label: t("common.n10Page") },
                  { value: "20", label: t("common.n20Page") },
                  { value: "50", label: t("common.n50Page") },
                ]}
              />
              <button type="submit" className={`${button} shrink-0`} disabled={busy}>
                {t("settings.search")}
              </button>
              {auditTotal > 0 &&
                (confirmClearAudit ? (
                  <div className="flex items-center gap-2 rounded-md border border-danger/35 bg-danger/12 px-3 py-1.5 text-xs">
                    <span className="text-danger">
                      {en
                        ? `Clear ${savedQuery || savedLevel ? "filtered results" : "all audit records"} (${auditTotal})?`
                        : `确认清空${savedQuery || savedLevel ? "当前筛选结果" : "全部审计记录"}（${auditTotal} 条）？`}
                    </span>
                    <button
                      type="button"
                      className="font-medium text-danger hover:underline"
                      disabled={busy}
                      onClick={() => {
                        setConfirmClearAudit(false);
                        void task(async () => {
                          const removed = await ipc.auditClear(savedQuery, savedLevel);
                          setMessage(t("settings.clearedAuditRecordS", { removed }));
                          await loadAuditPage(1, auditPageSize, savedQuery, savedLevel);
                        });
                      }}
                    >
                      {t("common.confirmClear")}
                    </button>
                    <button
                      type="button"
                      className="text-weak hover:text-neutral-200"
                      onClick={() => setConfirmClearAudit(false)}
                    >
                      {t("common.cancel")}
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    className="inline-flex items-center gap-1.5 rounded-md border border-danger/30 bg-danger/10 px-3 py-1.5 text-xs text-danger transition-colors hover:bg-danger/15 disabled:opacity-40"
                    disabled={busy}
                    onClick={() => setConfirmClearAudit(true)}
                  >
                    <Trash2 size={12} aria-hidden="true" />
                    {t("common.clear")}
                  </button>
                ))}
            </form>

            <div className="flex flex-wrap items-center justify-between gap-2 border-t border-edge pt-3 text-[11px] text-weak tabular-nums">
              <span>
                {en
                  ? `${auditTotal} audit record(s) · Page ${auditPage} / ${totalPages}${savedQuery || savedLevel ? " (Filtered)" : ""}`
                  : `共 ${auditTotal} 条审计记录 · 第 ${auditPage} / ${totalPages} 页${savedQuery || savedLevel ? "（已筛选）" : ""}`}
              </span>
              {totalPages > 1 && (
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    className={button}
                    disabled={busy || auditPage <= 1}
                    onClick={() =>
                      void task(() => loadAuditPage(auditPage - 1, auditPageSize, savedQuery, savedLevel))
                    }
                  >
                    <ChevronLeft size={12} aria-hidden="true" />
                    {t("common.previous")}
                  </button>
                  <button
                    type="button"
                    className={button}
                    disabled={busy || auditPage >= totalPages}
                    onClick={() =>
                      void task(() => loadAuditPage(auditPage + 1, auditPageSize, savedQuery, savedLevel))
                    }
                  >
                    {t("common.next")}
                    <ChevronRight size={12} aria-hidden="true" />
                  </button>
                </div>
              )}
            </div>
          </div>

          {!busy && !audit.length && (
            <p className="ui-card py-8 text-center text-xs text-weak">
              {t("settings.noMatchingAuditRecords")}
            </p>
          )}

          {audit.length > 0 && (
            <div className="divide-y divide-edge overflow-hidden ui-card">
              {audit.map((a) => (
                <article key={a.id} className="group px-4 py-3 text-xs transition-colors hover:bg-raised/35">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="rounded bg-raised px-1.5 py-0.5 font-mono text-[10px] text-weak">
                        #{a.id}
                      </span>
                      <span
                        className={`rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${levelBadgeCls[a.level] ?? "border-edge bg-raised text-weak"}`}
                      >
                        {levels[a.level] ?? a.level}
                      </span>
                      <span className="font-medium text-neutral-200">{actions[a.action] ?? a.action}</span>
                    </div>
                    <div className="flex items-center gap-2">
                      <time className="font-mono text-[11px] text-weak">{a.createdAt} UTC</time>
                      <button
                        type="button"
                        aria-label={t("settings.deleteAudit", { id: a.id })}
                        title={t("settings.deleteThisAuditRecord")}
                        disabled={busy}
                        onClick={() =>
                          void task(async () => {
                            await ipc.auditDelete(a.id);
                            const nextPage = audit.length <= 1 && auditPage > 1 ? auditPage - 1 : auditPage;
                            await loadAuditPage(nextPage, auditPageSize, savedQuery, savedLevel);
                          })
                        }
                        className="rounded-md p-1 text-weak opacity-0 transition-opacity hover:bg-danger/15 hover:text-danger group-hover:opacity-100 focus:opacity-100 disabled:opacity-30"
                      >
                        <Trash2 size={13} aria-hidden="true" />
                      </button>
                    </div>
                  </div>
                  <pre className="my-2 overflow-x-auto whitespace-pre-wrap break-all rounded-md border border-edge bg-bg px-3 py-2 font-mono text-[11px] leading-5 text-neutral-100 select-text">
                    {a.command}
                  </pre>
                  <details className="break-all text-[11px] text-weak">
                    <summary className="cursor-pointer hover:text-neutral-200">
                      {t("settings.sessionVerdictDetails")}
                    </summary>
                    <p className="mt-1.5 rounded-md border border-edge bg-bg/70 px-3 py-2 text-neutral-300">
                      {a.reason}
                      {a.sessionId ? t("settings.session", { sessionId: a.sessionId }) : ""}
                    </p>
                  </details>
                </article>
              ))}
            </div>
          )}

          {totalPages > 1 && (
            <div className="flex items-center justify-end gap-2 text-xs">
              <button
                type="button"
                className={button}
                disabled={busy || auditPage <= 1}
                onClick={() =>
                  void task(() => loadAuditPage(auditPage - 1, auditPageSize, savedQuery, savedLevel))
                }
              >
                <ChevronLeft size={12} aria-hidden="true" />
                {t("common.previous")}
              </button>
              <span className="font-mono text-weak tabular-nums">
                {auditPage} / {totalPages}
              </span>
              <button
                type="button"
                className={button}
                disabled={busy || auditPage >= totalPages}
                onClick={() =>
                  void task(() => loadAuditPage(auditPage + 1, auditPageSize, savedQuery, savedLevel))
                }
              >
                {t("common.next")}
                <ChevronRight size={12} aria-hidden="true" />
              </button>
            </div>
          )}
        </div>
      )}

      {busy && (
        <p role="status" className="mt-3 text-xs text-weak">
          {t("common.processing")}
        </p>
      )}
      {message && (
        <div
          role="status"
          className="mt-3 flex items-center justify-between gap-2 rounded-lg border border-ok/30 bg-ok/12 px-3.5 py-2 break-all text-xs text-ok"
        >
          <span>{message}</span>
          <button
            type="button"
            aria-label={t("common.close")}
            onClick={() => setMessage("")}
            className="shrink-0 rounded p-0.5 text-ok/80 transition-colors hover:bg-ok/15 hover:text-ok"
          >
            <X size={13} aria-hidden="true" />
          </button>
        </div>
      )}
      {error && (
        <div
          role="alert"
          className="mt-3 flex items-center justify-between gap-2 rounded-lg border border-danger/30 bg-danger/12 px-3.5 py-2 break-all text-xs text-danger"
        >
          <span>{error}</span>
          <button
            type="button"
            aria-label={t("common.close")}
            onClick={() => setError("")}
            className="shrink-0 rounded p-0.5 text-danger/80 transition-colors hover:bg-danger/15 hover:text-danger"
          >
            <X size={13} aria-hidden="true" />
          </button>
        </div>
      )}
    </div>
  );
}
