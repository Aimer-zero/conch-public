import { lazy, Suspense, useEffect, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  Bot,
  CheckCircle2,
  FileCode2,
  History,
  Layers,
  Plus,
  RefreshCw,
  Rocket,
  ScrollText,
  Search,
  Server,
  Stethoscope,
  X,
} from "lucide-react";
import type { ComposeContainer, ComposeDeployment, ComposeDiscovery } from "../../lib/compose";
import type { InspectionEvidence } from "../../lib/batchRecords";
import type { KubeWindowReturn, KubeWorkspaceLink } from "../../lib/kubeWorkspace";
import { ipc } from "../../lib/ipc";
import { useI18nStore, tr } from "../../lib/i18n";
import type { ExecResult, Host } from "../../lib/types";
import { useSessionStore, type Tab } from "../../stores/sessions";
import { ConfirmDialog } from "../ConfirmDialog";
import { hasVisibleDialog } from "../../lib/useDialog";
import { askAiAboutComposeService } from "../../lib/agent/askAi";
import { KubernetesPanel } from "../kube/KubernetesPanel";
import { KUBE_PALETTE_ACTION_EVENT } from "../../lib/kubePaletteBridge";
import { MCP_UI_ACTION_DOM_EVENT } from "../settings/McpUiBridgeListener";
import { Select } from "../Select";
import { PageHeader } from "../ui/PageHeader";
import { ComposeReleasePanel } from "./ComposeReleasePanel";
import { ComposeDiagnosis } from "./ComposeDiagnosis";

const DockerTools = lazy(() => import("./DockerTools").then((m) => ({ default: m.DockerTools })));
const OpsActivity = lazy(() => import("../batch/OpsActivity").then((m) => ({ default: m.OpsActivity })));

const field =
  "conch-input-glass mt-1.5 w-full rounded-lg px-3 py-2 text-xs text-neutral-100 placeholder:text-weak/75 disabled:opacity-45";
const glassBtn =
  "inline-flex items-center gap-1.5 rounded-md border border-white/[0.09] bg-white/[0.04] px-2.5 py-1 text-xs text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.08] hover:text-white disabled:opacity-40";
const statesZh: Record<string, string> = {
  running: "运行中",
  exited: "已退出",
  created: "已创建",
  paused: "已暂停",
  restarting: "重启中",
  dead: "已失效",
  removing: "移除中",
};
const statesEn: Record<string, string> = {
  running: "Running",
  exited: "Exited",
  created: "Created",
  paused: "Paused",
  restarting: "Restarting",
  dead: "Dead",
  removing: "Removing",
};
const healthLabelsZh: Record<string, string> = {
  starting: "健康检查中",
  healthy: "健康",
  unhealthy: "不健康",
};
const healthLabelsEn: Record<string, string> = {
  starting: "Health Checking",
  healthy: "Healthy",
  unhealthy: "Unhealthy",
};
const containerHealth = (row: ComposeContainer) =>
  /\((?:health:\s*)?(starting|healthy|unhealthy)\)\s*$/i.exec(row.status)?.[1].toLowerCase() ?? "";
const containerState = (row: ComposeContainer, en: boolean) =>
  (en ? statesEn : statesZh)[row.state] ?? row.state;
const healthLabel = (health: string, en: boolean) => (en ? healthLabelsEn : healthLabelsZh)[health];
function replicaLabel(row: ComposeContainer, en: boolean) {
  const health = containerHealth(row);
  return `${row.name} · ${containerState(row, en)}${health ? ` · ${healthLabel(health, en)}` : ""}`;
}
const attentionLevel = (row: ComposeContainer) => {
  const health = containerHealth(row);
  if (row.state !== "running" || health === "unhealthy") return 2;
  return health === "starting" ? 1 : 0;
};
const needsAttention = (row: ComposeContainer) => attentionLevel(row) > 0;
const serviceAttention = (rows: ComposeContainer[]) =>
  rows.reduce((level, row) => Math.max(level, attentionLevel(row)), 0);
const serviceStatesZh = ["运行中", "健康检查中", "待关注"];
const serviceStatesEn = ["Running", "Health Checking", "Needs Attention"];
const logBadgePalette = [
  "text-neutral-200",
  "text-accent",
  "text-ok",
  "text-neutral-300",
  "text-warn",
  "text-neutral-400",
];

export function formatComposeFilesDisplay(directory: string, files: string): string {
  const dir = directory.trim().replace(/\/+$/, "");
  const raw = files.trim();
  if (!raw) return dir;
  const parts = raw
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean);
  if (!parts.length) return dir;
  return parts
    .map((part) => {
      if (part.startsWith("/") || /^[a-zA-Z]:[\\/]/.test(part) || !dir) return part;
      return `${dir}/${part.replace(/^\.\/+/, "")}`;
    })
    .join(", ");
}

interface Props {
  tabs: Tab[];
  hosts: Host[];
  activeId: string | null;
  incident?: InspectionEvidence;
  kubeReturn?: KubeWindowReturn;
  kubeLink?: KubeWorkspaceLink;
  visible?: boolean;
  keepKubernetes?: boolean;
  onOpenKubernetes?: () => void;
  onKubeLinkReceived?: () => void;
  onKubeReturnDone?: (id: string) => void;
  onClose: () => void;
  onBusy: (busy: boolean) => void;
}

interface Snapshot {
  id: number;
  sid: string;
  containers: ComposeContainer[];
  time: string;
}

export function ComposePage({
  tabs,
  hosts,
  activeId,
  incident,
  kubeReturn,
  kubeLink,
  visible = true,
  keepKubernetes,
  onOpenKubernetes,
  onKubeReturnDone,
  onKubeLinkReceived,
  onClose,
  onBusy,
}: Props) {
  const en = useI18nStore((s) => s.locale) === "en";
  const heading = useRef<HTMLHeadingElement>(null);
  const [activity, setActivity] = useState(false);
  const [platform, setPlatform] = useState<"compose" | "kube" | "docker">("kube");
  const [everDocker, setEverDocker] = useState(false);
  const docker = platform === "docker" && !incident;
  const kubernetes = platform === "kube" && !incident;
  const kubeVisible = visible && kubernetes;
  const dockerVisible = visible && docker;
  useEffect(() => {
    if (dockerVisible) setEverDocker(true);
  }, [dockerVisible]);
  const [deployments, setDeployments] = useState<ComposeDeployment[] | null>(null);
  const [revision, setRevision] = useState(0);
  const [selected, setSelected] = useState<number>();
  const [adding, setAdding] = useState(false);
  const [initial, setInitial] = useState<Snapshot>();
  const [busy, setBusy] = useState(false);
  const [kubeEditing, setKubeEditing] = useState(false);
  const navigationBusy = busy || kubeEditing || !!kubeReturn;
  const [error, setError] = useState("");
  const [remove, setRemove] = useState<ComposeDeployment>();
  const connected = tabs.filter(
    (tab) =>
      tab.kind === "ssh" &&
      tab.status === "open" &&
      hosts.some((host) => host.id === tab.hostId) &&
      (!incident || tab.hostId === incident.row.hostId),
  );
  const [session, setSession] = useState("");
  const environments = incident
    ? deployments?.filter((item) => item.target.hostId === incident.row.hostId)
    : deployments;
  const active = environments?.find((item) => item.id === selected) ?? environments?.[0];
  const candidates =
    adding || !active ? connected : connected.filter((tab) => tab.hostId === active.target.hostId);
  const sid =
    candidates.find((tab) => tab.sessionId === session)?.sessionId ??
    candidates.find((tab) => tab.id === activeId)?.sessionId ??
    candidates[0]?.sessionId ??
    "";
  const nameOf = (id: number) => {
    const host = hosts.find((item) => item.id === id);
    return host
      ? `${host.alias} · ${host.username}@${host.host}:${host.port}`
      : en
        ? `Host #${id} · Removed`
        : `主机 #${id} · 配置已移除`;
  };

  useEffect(() => {
    if (visible) heading.current?.focus();
  }, [visible]);
  useEffect(() => {
    if (kubeVisible) onOpenKubernetes?.();
  }, [kubeVisible, onOpenKubernetes]);
  useEffect(() => {
    if (kubeReturn || kubeLink) setPlatform("kube");
  }, [kubeReturn, kubeLink]);
  useEffect(() => {
    const onMcpAction = () => setPlatform("kube");
    window.addEventListener(MCP_UI_ACTION_DOM_EVENT, onMcpAction);
    window.addEventListener(KUBE_PALETTE_ACTION_EVENT, onMcpAction);
    return () => {
      window.removeEventListener(MCP_UI_ACTION_DOM_EVENT, onMcpAction);
      window.removeEventListener(KUBE_PALETTE_ACTION_EVENT, onMcpAction);
    };
  }, []);
  useEffect(() => {
    onBusy(visible && navigationBusy);
  }, [visible, navigationBusy, onBusy]);
  useEffect(() => {
    setInitial((value) => (value?.sid === sid ? value : undefined));
  }, [sid]);
  useEffect(() => {
    if (!visible || kubernetes || docker) return;
    let current = true;
    void ipc
      .composeList()
      .then((items) => {
        if (current) setDeployments(items);
      })
      .catch((reason) => {
        if (current) setError(String(reason));
      });
    return () => {
      current = false;
    };
  }, [revision, visible, kubernetes, docker]);
  useEffect(() => {
    if (!visible) return;
    const close = (event: KeyboardEvent) => {
      const target = event.target instanceof HTMLElement ? event.target : null;
      const inEditableOrTerm = Boolean(target?.closest(".xterm, input, textarea, select, [contenteditable]"));
      if (
        event.key !== "Escape" ||
        event.defaultPrevented ||
        event.isComposing ||
        event.keyCode === 229 ||
        navigationBusy ||
        inEditableOrTerm ||
        hasVisibleDialog()
      )
        return;
      event.preventDefault();
      onClose();
    };
    document.addEventListener("keydown", close);
    return () => document.removeEventListener("keydown", close);
  }, [onClose, navigationBusy, visible]);

  function select(id: number) {
    setSelected(id);
    setAdding(false);
    setInitial(undefined);
    setError("");
  }

  async function removeDeployment(id: number) {
    setRemove(undefined);
    setError("");
    setBusy(true);
    try {
      await ipc.composeRemove(id);
      setDeployments((items) => items?.filter((item) => item.id !== id) ?? []);
      setSelected(undefined);
      setInitial(undefined);
      heading.current?.focus();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  return (
    <main
      aria-labelledby="compose-title"
      hidden={!visible}
      inert={!visible}
      className={`${visible ? "flex" : "hidden"} ops-workspace conch-surface-canvas min-h-0 min-w-0 flex-1 flex-col text-sm`}
    >
      <PageHeader
        title={tr(en, "v27.compose.applications")}
        titleId="compose-title"
        titleRef={heading}
        icon={<Layers size={14} />}
        onBack={onClose}
        backLabel={incident ? tr(en, "v27.compose.backToInspection") : tr(en, "v27.compose.backToWorkspace")}
        backDisabled={navigationBusy}
        tabs={
          !incident && (
            <div
              role="group"
              aria-label={tr(en, "v27.compose.deploymentPlatform")}
              className="ui-header-tabs"
            >
              <button
                type="button"
                className="ui-header-tab"
                aria-pressed={kubernetes}
                disabled={navigationBusy}
                onClick={() => setPlatform("kube")}
              >
                Kubernetes
              </button>
              <button
                type="button"
                className="ui-header-tab"
                aria-pressed={docker}
                disabled={navigationBusy}
                onClick={() => setPlatform("docker")}
              >
                Docker
              </button>
              <button
                type="button"
                className="ui-header-tab"
                aria-pressed={!kubernetes && !docker}
                disabled={navigationBusy}
                onClick={() => setPlatform("compose")}
              >
                Docker Compose
              </button>
            </div>
          )
        }
        actions={
          !incident && (
            <button
              type="button"
              className="ui-icon-btn"
              aria-label={tr(en, "v27.compose.opsActivityLog")}
              title={tr(en, "v27.compose.opsActivityLog")}
              disabled={navigationBusy}
              onClick={() => setActivity(true)}
            >
              <History size={15} aria-hidden="true" />
            </button>
          )
        }
      />
      {visible && activity && (
        <Suspense fallback={null}>
          <OpsActivity onClose={() => setActivity(false)} />
        </Suspense>
      )}
      {(kubeVisible || keepKubernetes) && (
        <KubernetesPanel
          visible={kubeVisible}
          onEditingChange={setKubeEditing}
          incoming={kubeReturn}
          onReturnDone={onKubeReturnDone}
          workspaceLink={kubeLink}
          onWorkspaceLinkReceived={onKubeLinkReceived}
        />
      )}
      {everDocker && (
        <div
          className={dockerVisible ? "flex min-h-0 flex-1 flex-col overflow-hidden" : "hidden"}
          aria-hidden={!dockerVisible}
        >
          <Suspense fallback={null}>
            <DockerTools />
          </Suspense>
        </div>
      )}
      {visible &&
        !kubernetes &&
        !docker &&
        (deployments === null ? (
          <div className="p-4 text-xs">
            {error ? (
              <div className="conch-glass-card max-w-lg rounded-lg p-4">
                <p role="alert" className="mb-3 text-danger">
                  {error}
                </p>
                <button
                  className={glassBtn}
                  onClick={() => {
                    setError("");
                    setRevision((value) => value + 1);
                  }}
                >
                  {tr(en, "v27.compose.reloadProjects")}
                </button>
              </div>
            ) : (
              <p role="status" className="text-weak">
                {tr(en, "v27.compose.loadingLocalProjects")}
              </p>
            )}
          </div>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col sm:flex-row">
            {/* Environment Switcher Rail */}
            <aside
              aria-label={tr(en, "v27.compose.projectEnvironments")}
              className="conch-glass-rail flex max-h-48 shrink-0 flex-col overflow-y-auto border-b border-white/[0.08] sm:max-h-none sm:w-56 sm:border-r sm:border-b-0"
            >
              <div className="flex items-center justify-between border-b border-white/[0.06] px-4 py-3">
                <span className="text-[11px] font-medium tracking-wider text-weak uppercase">
                  {tr(en, "v27.compose.environments")}
                </span>
                <span className="rounded-full border border-white/[0.08] bg-white/[0.05] px-2 py-0.5 font-mono text-[10px] tabular-nums text-weak">
                  {environments?.length ?? 0}
                </span>
              </div>
              <div className="flex-1 space-y-1 p-2.5">
                <button
                  type="button"
                  className="mb-1.5 flex w-full items-center gap-2 rounded-lg border border-dashed border-white/[0.14] bg-white/[0.025] px-3 py-2 text-xs font-medium text-neutral-300 transition-colors hover:border-white/[0.26] hover:bg-white/[0.06] hover:text-white disabled:opacity-40"
                  disabled={busy}
                  aria-pressed={adding}
                  onClick={() => {
                    setAdding(true);
                    setInitial(undefined);
                    setError("");
                  }}
                >
                  <Plus size={13} aria-hidden="true" />
                  {tr(en, "v27.compose.attachComposeProject")}
                </button>
                {environments?.map((item) => {
                  const isSelected = !adding && item.id === active?.id;
                  return (
                    <button
                      type="button"
                      key={item.id}
                      disabled={busy}
                      aria-pressed={isSelected}
                      onClick={() => select(item.id)}
                      className={`block w-full rounded-lg border px-3 py-2 text-left text-xs transition-colors ${
                        isSelected
                          ? "border-white/[0.14] bg-white/[0.09] font-medium text-white"
                          : "border-transparent text-weak hover:bg-white/[0.04] hover:text-neutral-200"
                      }`}
                    >
                      <span className="flex items-center justify-between gap-1.5">
                        <span className="flex min-w-0 items-center gap-1.5">
                          <span
                            aria-hidden="true"
                            className={`h-1.5 w-1.5 shrink-0 rounded-full ${isSelected ? "bg-ok" : "bg-neutral-600"}`}
                          />
                          <span className="truncate">{item.project}</span>
                        </span>
                        <span className="shrink-0 rounded-md border border-white/[0.08] bg-white/[0.05] px-1.5 py-0.5 font-mono text-[10px] text-weak">
                          {item.environment}
                        </span>
                      </span>
                      <span
                        aria-hidden="true"
                        className="mt-1 block truncate pl-3 font-mono text-[10px] text-weak/75"
                      >
                        {nameOf(item.target.hostId).split(" · ")[0]}
                      </span>
                    </button>
                  );
                })}
              </div>
              {active && !adding && (
                <div className="border-t border-white/[0.06] bg-white/[0.015] px-4 py-3 text-[11px]">
                  <div className="mb-2 flex items-center justify-between font-medium text-neutral-300">
                    <span className="flex items-center gap-1.5">
                      <FileCode2 size={12} className="text-neutral-400" aria-hidden="true" />
                      {tr(en, "v27.compose.composeSource")}
                    </span>
                    <span
                      aria-hidden="true"
                      className="rounded border border-white/[0.07] bg-white/[0.04] px-1.5 py-0.5 font-mono text-[9px] text-weak"
                    >
                      YAML
                    </span>
                  </div>
                  <dl className="divide-y divide-white/[0.05] text-[11px]">
                    <div className="flex justify-between gap-2 py-1">
                      <dt className="text-weak">{tr(en, "v27.compose.project")}</dt>
                      <dd className="truncate font-mono text-neutral-200 select-text">
                        {active.source.name}
                      </dd>
                    </div>
                    <div className="flex justify-between gap-2 py-1">
                      <dt className="text-weak">{tr(en, "v27.compose.directory")}</dt>
                      <dd className="truncate font-mono text-neutral-300 select-text">
                        {active.source.directory}
                      </dd>
                    </div>
                    <div className="flex justify-between gap-2 py-1">
                      <dt className="text-weak">{tr(en, "v27.compose.files")}</dt>
                      <dd className="truncate font-mono text-neutral-300 select-text">
                        {active.source.files}
                      </dd>
                    </div>
                  </dl>
                </div>
              )}
            </aside>

            {/* Main Content Area */}
            <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
              <div className="flex min-h-0 flex-1 flex-col">
                {error && (
                  <p
                    role="alert"
                    className="shrink-0 break-words border-b border-danger/25 bg-danger/10 px-5 py-2 text-xs text-danger"
                  >
                    {error}
                  </p>
                )}
                {incident && (
                  <section
                    aria-label={tr(en, "v27.compose.inspectionEvidence")}
                    className="shrink-0 border-b border-white/[0.07] bg-white/[0.025] px-5 py-2.5 text-xs backdrop-blur-md"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <h2 className="font-medium text-neutral-100">
                        {tr(en, "v27.compose.inspectionEvidence2")} {incident.number} ·{" "}
                        {incident.row.check.title}
                      </h2>
                      <span className="font-mono text-[11px] text-weak">
                        {incident.row.host} · {new Date(incident.createdAt).toLocaleString()} ·{" "}
                        {incident.finding?.status ?? incident.row.state}
                      </span>
                    </div>
                    <p className="mt-1 text-weak">
                      {environments?.length
                        ? tr(en, "v27.compose.selectALinkedEnvironmentRefresh")
                        : tr(en, "v27.compose.thisHostHasNoAttached")}
                    </p>
                  </section>
                )}

                {/* De-boxed Project Context Strip */}
                <div className="shrink-0 border-b border-white/[0.07] bg-white/[0.02] px-5 py-3 backdrop-blur-md">
                  {adding || !active ? (
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <h2 className="text-sm font-semibold text-neutral-100">
                        {tr(en, "v27.compose.attachExistingComposeProject")}
                      </h2>
                      <div className="min-w-60">
                        {candidates.length > 0 && (
                          <div className="flex items-center gap-2">
                            <span className="shrink-0 text-xs text-weak">
                              {tr(en, "v27.compose.sshSession")}
                            </span>
                            <Select
                              aria-label={tr(en, "v27.compose.sshSession")}
                              className="min-w-52 flex-1"
                              disabled={busy}
                              value={sid}
                              onValueChange={(value) => {
                                setSession(value);
                                setInitial(undefined);
                              }}
                              options={candidates.map((tab, index) => ({
                                value: tab.sessionId,
                                label: `${nameOf(tab.hostId!)}${tab.viaSid ? tr(en, "v27.compose.viaJump") : ""}${candidates.length > 1 ? (en ? ` · Session ${index + 1}` : ` · 会话 ${index + 1}`) : ""}`,
                              }))}
                            />
                          </div>
                        )}
                      </div>
                    </div>
                  ) : (
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1">
                        <div className="flex items-center gap-2">
                          <h2 className="break-all text-sm font-semibold tracking-tight text-neutral-100">
                            {active.project}
                          </h2>
                          <span className="rounded-full border border-white/[0.12] bg-white/[0.06] px-2 py-0.5 font-mono text-[10px] font-medium text-neutral-200">
                            {active.environment}
                          </span>
                        </div>
                        <span aria-hidden="true" className="text-white/20">
                          ·
                        </span>
                        <span className="inline-flex items-center gap-1.5 break-all font-mono text-xs text-weak">
                          <Server size={12} aria-hidden="true" />
                          {nameOf(active.target.hostId)}
                        </span>
                        <span
                          aria-hidden="true"
                          className="hidden rounded-md border border-white/[0.07] bg-white/[0.03] px-2 py-0.5 font-mono text-[11px] text-weak lg:inline-block"
                        >
                          {formatComposeFilesDisplay(active.source.directory, active.source.files)}
                        </span>
                      </div>
                      <div className="flex flex-wrap items-center gap-2">
                        {candidates.length > 0 ? (
                          <div className="flex items-center gap-2">
                            <span className="shrink-0 text-xs text-weak">
                              {tr(en, "v27.compose.sshSession")}
                            </span>
                            <Select
                              aria-label={tr(en, "v27.compose.sshSession")}
                              className="w-56"
                              disabled={busy}
                              value={sid}
                              onValueChange={(value) => {
                                setSession(value);
                                setInitial(undefined);
                              }}
                              options={candidates.map((tab, index) => ({
                                value: tab.sessionId,
                                label: `${nameOf(tab.hostId!)}${tab.viaSid ? tr(en, "v27.compose.viaJump") : ""}${candidates.length > 1 ? (en ? ` · Session ${index + 1}` : ` · 会话 ${index + 1}`) : ""}`,
                              }))}
                            />
                          </div>
                        ) : (
                          <p
                            role="status"
                            className="rounded-lg border border-white/[0.08] bg-white/[0.03] px-2.5 py-1 text-xs text-weak"
                          >
                            {tr(en, "v27.compose.noActiveSshSessionFor")}
                          </p>
                        )}
                        <button
                          className={`${glassBtn} hover:border-danger/35 hover:text-danger`}
                          disabled={busy}
                          onClick={() => setRemove(active)}
                        >
                          {tr(en, "v27.compose.detach")}
                        </button>
                      </div>
                    </div>
                  )}
                </div>

                {adding || !active ? (
                  <div className="min-h-0 flex-1 overflow-auto p-5">
                    <ComposeAttach
                      sid={sid}
                      hosts={incident ? hosts.filter((h) => h.id === incident.row.hostId) : hosts}
                      busy={busy}
                      working={setBusy}
                      onConnectHost={(host) => {
                        void useSessionStore.getState().openSshTab(host);
                      }}
                      onAttach={(item, containers) => {
                        setDeployments((items) =>
                          [...(items ?? []), item].sort(
                            (a, b) =>
                              a.project.localeCompare(b.project) ||
                              a.environment.localeCompare(b.environment),
                          ),
                        );
                        select(item.id);
                        setInitial({ id: item.id, sid, containers, time: new Date().toLocaleTimeString() });
                        heading.current?.focus();
                      }}
                    />
                  </div>
                ) : (
                  <ComposeServices
                    key={`${active.id}:${sid}`}
                    id={active.id}
                    projectName={active.project}
                    sid={sid}
                    incident={incident}
                    targetLabel={`${active.project} / ${active.environment} · ${nameOf(active.target.hostId)}`}
                    initial={initial?.id === active.id && initial.sid === sid ? initial : undefined}
                    busy={busy}
                    working={setBusy}
                  />
                )}
              </div>
            </div>
          </div>
        ))}
      {visible && remove && (
        <ConfirmDialog
          title={tr(en, "v27.compose.detachProjectEnvironment")}
          message={
            en
              ? `Remove the local "${remove.project} / ${remove.environment}" record. You can re-attach it anytime.`
              : `移除本机的「${remove.project} / ${remove.environment}」记录。删除后可重新接入。`
          }
          onCancel={() => setRemove(undefined)}
          onConfirm={() => void removeDeployment(remove.id)}
        />
      )}
    </main>
  );
}

function ComposeAttach({
  sid,
  hosts,
  busy,
  working,
  onConnectHost,
  onAttach,
}: {
  sid: string;
  hosts: Host[];
  busy: boolean;
  working: (busy: boolean) => void;
  onConnectHost?: (host: Host) => void;
  onAttach: (item: ComposeDeployment, containers: ComposeContainer[]) => void;
}) {
  const en = useI18nStore((s) => s.locale) === "en";
  const [discovery, setDiscovery] = useState<{ sid: string; data: ComposeDiscovery }>();
  const [index, setIndex] = useState(0);
  const [project, setProject] = useState("");
  const [environment, setEnvironment] = useState("");
  const [action, setAction] = useState<"discover" | "attach">();
  const [error, setError] = useState("");
  const data = sid && discovery?.sid === sid ? discovery.data : undefined;
  const source = data?.projects[index];
  useEffect(() => {
    setDiscovery((value) => (value?.sid === sid ? value : undefined));
  }, [sid]);

  async function discover() {
    setAction("discover");
    working(true);
    setError("");
    setDiscovery(undefined);
    try {
      const result = await ipc.composeDiscover(sid);
      setDiscovery({ sid, data: result });
      setIndex(0);
      if (result.projects[0]) setProject((value) => value || result.projects[0].name);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setAction(undefined);
      working(false);
    }
  }

  async function attach() {
    if (!data || !source || !project.trim() || !environment.trim()) return;
    setAction("attach");
    working(true);
    setError("");
    try {
      const result = await ipc.composeAttach(sid, data.target, source, project, environment);
      onAttach(result.deployment, result.containers);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setAction(undefined);
      working(false);
    }
  }

  return (
    <div className="max-w-2xl rounded-xl border border-edge bg-panel p-5">
      {sid ? (
        <button
          type="button"
          className="ui-btn ui-btn-primary"
          disabled={busy}
          onClick={() => void discover()}
        >
          <RefreshCw size={13} aria-hidden="true" />
          {action === "discover"
            ? tr(en, "v27.compose.discovering")
            : data
              ? tr(en, "v27.compose.rediscover")
              : tr(en, "v27.compose.discoverComposeProjects")}
        </button>
      ) : (
        <div className="space-y-3">
          <div className="flex items-start gap-3">
            <div className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-edge bg-bg text-weak">
              <Server size={15} aria-hidden="true" />
            </div>
            <div className="min-w-0">
              <p role="status" className="text-xs font-medium text-neutral-100">
                {tr(
                  en,
                  hosts.length && onConnectHost ? "compose.chooseHost" : "v27.compose.openASavedSshHost",
                )}
              </p>
            </div>
          </div>
          {hosts.length > 0 && onConnectHost && (
            <div className="grid grid-cols-1 gap-2 border-t border-edge/80 pt-3 sm:grid-cols-2">
              {hosts.slice(0, 8).map((host) => (
                <button
                  key={host.id}
                  type="button"
                  disabled={busy}
                  onClick={() => onConnectHost(host)}
                  className="flex items-center justify-between gap-2 rounded-lg border border-edge bg-bg px-3 py-2 text-left transition-colors hover:border-accent/45 hover:bg-raised disabled:opacity-40"
                >
                  <span className="min-w-0">
                    <span className="block truncate text-xs font-medium text-neutral-100">{host.alias}</span>
                    <span className="block truncate font-mono text-[10.5px] text-weak">
                      {host.username}@{host.host}:{host.port}
                    </span>
                  </span>
                  <span className="shrink-0 rounded-md border border-edge bg-panel px-2 py-0.5 text-[10.5px] text-neutral-200">
                    {tr(en, "common.connect")}
                  </span>
                </button>
              ))}
            </div>
          )}
        </div>
      )}
      {error && (
        <p
          role="alert"
          className="mt-3 break-words rounded-lg border border-danger/25 bg-danger/10 px-3 py-2 text-xs text-danger"
        >
          {error}
        </p>
      )}
      {data?.projects.length === 0 && (
        <p role="status" className="mt-3 text-xs leading-5 text-weak">
          {tr(en, "v27.compose.noContainersWithComposeLabels")}
        </p>
      )}
      {data && source && (
        <form
          className="mt-4 space-y-3.5 border-t border-white/[0.06] pt-4"
          onSubmit={(event) => {
            event.preventDefault();
            if (!busy) void attach();
          }}
        >
          <div>
            <p className="text-xs text-weak">{tr(en, "v27.compose.discoveredDeployments")}</p>
            <Select
              aria-label={tr(en, "v27.compose.discoveredDeployments")}
              className="mt-1.5 w-full"
              disabled={busy}
              value={String(index)}
              onValueChange={(value) => setIndex(Number(value))}
              options={data.projects.map((item, n) => ({
                value: String(n),
                label: `${item.name} · ${item.directory} · ${item.files}`,
              }))}
            />
            <p className="mt-2 break-all font-mono text-[11px] text-weak">{source.files}</p>
          </div>
          <label className="block text-xs text-weak">
            {tr(en, "v27.compose.projectName")}
            <input
              className={field}
              value={project}
              required
              maxLength={80}
              disabled={busy}
              onChange={(event) => setProject(event.target.value)}
            />
          </label>
          <label className="block text-xs text-weak">
            {tr(en, "v27.compose.environmentName")}
            <input
              className={field}
              value={environment}
              required
              maxLength={80}
              disabled={busy}
              placeholder={tr(en, "v27.compose.eGProd")}
              onChange={(event) => setEnvironment(event.target.value)}
            />
          </label>
          <button
            className="inline-flex items-center justify-center rounded-md bg-neutral-100 px-4 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
            disabled={busy || !project.trim() || !environment.trim()}
          >
            {action === "attach" ? tr(en, "v27.compose.saving") : tr(en, "v27.compose.saveAttachment")}
          </button>
        </form>
      )}
    </div>
  );
}

function ComposeServices({
  id,
  projectName,
  sid,
  targetLabel,
  initial,
  busy,
  working,
  incident,
}: {
  id: number;
  projectName: string;
  sid: string;
  targetLabel: string;
  initial?: Snapshot;
  busy: boolean;
  working: (busy: boolean) => void;
  incident?: InspectionEvidence;
}) {
  const en = useI18nStore((s) => s.locale) === "en";
  const [snapshot, setSnapshot] = useState(initial);
  const [logs, setLogs] = useState<{ row: ComposeContainer; result: ExecResult }>();
  const [mergedLogs, setMergedLogs] = useState<{
    services: string[];
    failedServices: { service: string; error: string }[];
    sampledTotal: number;
    totalServices: number;
    lines: { service: string; color: string; text: string }[];
    truncated: boolean;
  }>();
  const [mergedServiceFilter, setMergedServiceFilter] = useState<string>("all");
  const [logQuery, setLogQuery] = useState("");
  const [query, setQuery] = useState("");
  const [attentionOnly, setAttentionOnly] = useState(false);
  const [service, setService] = useState("");
  const [container, setContainer] = useState("");
  const [request, setRequest] = useState<string>();
  const [refreshing, setRefreshing] = useState(false);
  const [needsRefresh, setNeedsRefresh] = useState(false);
  const readId = useRef(0);
  const selectedContainer = useRef<string | undefined>(undefined);
  const [error, setError] = useState("");
  const [release, setRelease] = useState<{ service?: string; history?: boolean }>();
  const [diagnosis, setDiagnosis] = useState<ComposeContainer>();
  const logHeading = useRef<HTMLHeadingElement>(null);
  const serviceStates = en ? serviceStatesEn : serviceStatesZh;

  useEffect(() => {
    if (logs) logHeading.current?.focus();
  }, [logs]);
  const groups = new Map<string, ComposeContainer[]>();
  for (const row of snapshot?.containers ?? []) {
    const group = groups.get(row.service);
    if (group) group.push(row);
    else groups.set(row.service, [row]);
  }
  const search = query.trim().toLowerCase();
  const matchesReplica = (row: ComposeContainer) =>
    [row.name, row.image, row.ports].some((value) => value.toLowerCase().includes(search));
  const allServices = Array.from(groups, ([name, replicas]) => ({
    name,
    replicas,
    attention: serviceAttention(replicas),
  }));
  const healthyCount = allServices.filter((s) => s.attention === 0).length;
  const attentionCount = allServices.filter((s) => s.attention > 0).length;
  const services = allServices
    .filter(
      ({ name, replicas, attention }) =>
        (!attentionOnly || attention > 0) &&
        (name.toLowerCase().includes(search) || replicas.some(matchesReplica)),
    )
    .sort((a, b) => b.attention - a.attention || a.name.localeCompare(b.name));
  const chosen = services.find((item) => item.name === service) ?? services[0];
  const matched =
    chosen && search && !chosen.name.toLowerCase().includes(search)
      ? chosen.replicas.filter(matchesReplica)
      : undefined;
  const preferred = matched?.length ? matched : chosen?.replicas;
  const row =
    chosen?.replicas.find((item) => item.id === container) ??
    (preferred && preferred.find((item) => attentionLevel(item) === serviceAttention(preferred)));
  selectedContainer.current = row?.id;
  const currentLogs = logs?.row.id === row?.id ? logs : undefined;
  const logLines = currentLogs?.result.output.split("\n") ?? [];
  const matchingLogs = logQuery.trim()
    ? logLines.filter((line) => line.toLowerCase().includes(logQuery.trim().toLowerCase()))
    : logLines;
  const matchingMergedLogs = (mergedLogs?.lines ?? []).filter(
    (entry) =>
      (mergedServiceFilter === "all" || entry.service === mergedServiceFilter) &&
      (!logQuery.trim() ||
        entry.text.toLowerCase().includes(logQuery.trim().toLowerCase()) ||
        entry.service.toLowerCase().includes(logQuery.trim().toLowerCase())),
  );

  function clearDetails() {
    readId.current++;
    setRequest(undefined);
    setLogs(undefined);
    setMergedLogs(undefined);
    setMergedServiceFilter("all");
    setLogQuery("");
    setDiagnosis(undefined);
    setRelease(undefined);
    if (!needsRefresh) setError("");
  }

  async function refreshStatus(afterChange = false) {
    if (!sid || refreshing || (busy && !afterChange)) return;
    setRefreshing(true);
    setError("");
    try {
      const containers = await ipc.composeStatus(sid, id);
      setSnapshot({ id, sid, containers, time: new Date().toLocaleTimeString() });
      setNeedsRefresh(false);
    } catch (reason) {
      setError(en ? `Failed to refresh status: ${String(reason)}` : `刷新状态失败：${String(reason)}`);
    } finally {
      setRefreshing(false);
    }
  }

  async function loadLogs(row: ComposeContainer) {
    if (busy || !sid || refreshing || needsRefresh || request === row.id) return;
    const revision = ++readId.current;
    const current = () => revision === readId.current && selectedContainer.current === row.id;
    setRequest(row.id);
    setError("");
    try {
      const result = await ipc.composeLogs(sid, id, row.id);
      if (current()) {
        setMergedLogs(undefined);
        setLogs({ row, result });
        setLogQuery("");
      }
    } catch (reason) {
      if (current()) setError(String(reason));
    } finally {
      if (revision === readId.current) setRequest(undefined);
    }
  }

  async function loadAllLogs() {
    if (busy || !sid || refreshing || needsRefresh || request === "__all__" || !services.length) return;
    const revision = ++readId.current;
    setRequest("__all__");
    setError("");
    try {
      const targets = services
        .slice(0, 12)
        .map((s, idx) => ({
          service: s.name,
          color: logBadgePalette[idx % logBadgePalette.length],
          replica: s.replicas[0],
        }))
        .filter((t): t is { service: string; color: string; replica: ComposeContainer } => !!t.replica);
      const settled = await Promise.allSettled(
        targets.map(async (t) => ({ ...t, res: await ipc.composeLogs(sid, id, t.replica.id) })),
      );
      if (revision !== readId.current) return;
      const lines: { service: string; color: string; text: string }[] = [];
      let truncated = false;
      const loadedServices: string[] = [];
      const failedServices: { service: string; error: string }[] = [];
      for (let i = 0; i < settled.length; i += 1) {
        const item = settled[i];
        if (item.status === "fulfilled") {
          const { service: svc, color, res } = item.value;
          loadedServices.push(svc);
          if (res.truncated) truncated = true;
          const svcLines = res.output
            .split("\n")
            .filter((l) => l.length > 0)
            .slice(-40);
          for (const text of svcLines) lines.push({ service: svc, color, text });
        } else {
          failedServices.push({ service: targets[i].service, error: String(item.reason) });
        }
      }
      setLogs(undefined);
      setMergedServiceFilter("all");
      setLogQuery("");
      setMergedLogs({
        services: loadedServices,
        failedServices,
        sampledTotal: targets.length,
        totalServices: services.length,
        lines,
        truncated,
      });
    } catch (reason) {
      if (revision === readId.current) setError(String(reason));
    } finally {
      if (revision === readId.current) setRequest(undefined);
    }
  }

  return (
    <section className="flex min-h-0 flex-1 flex-col" aria-labelledby="compose-services-title">
      {/* Unified Filter, Inline Health Pills & Action Bar */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-white/[0.06] bg-white/[0.015] px-5 py-2.5 text-xs">
        <div className="flex flex-wrap items-center gap-2.5">
          <h3 id="compose-services-title" className="text-xs font-semibold tracking-wide text-neutral-100">
            {tr(en, "v27.compose.services")}
          </h3>
          {snapshot && (
            <p role="status" className="text-xs text-weak">
              {en
                ? `${groups.size} services · ${snapshot.containers.length} containers · Captured at ${snapshot.time}`
                : `${groups.size} 个服务 · ${snapshot.containers.length} 个容器 · 采集于 ${snapshot.time}`}
            </p>
          )}
          {!!snapshot?.containers.length && (
            <div aria-hidden="true" className="hidden items-center gap-1.5 sm:flex">
              <span className="inline-flex items-center gap-1 rounded-full border border-ok/30 bg-ok/10 px-2 py-0.5 font-mono text-[11px] text-ok">
                <CheckCircle2 size={11} /> {healthyCount} {tr(en, "v27.compose.healthy")}
              </span>
              {attentionCount > 0 && (
                <span className="inline-flex items-center gap-1 rounded-full border border-warn/30 bg-warn/10 px-2 py-0.5 font-mono text-[11px] text-warn">
                  <AlertTriangle size={11} /> {attentionCount} {tr(en, "v27.compose.attention")}
                </span>
              )}
            </div>
          )}
          {needsRefresh && (
            <p role="status" className="text-xs text-warn">
              {refreshing
                ? tr(en, "v27.compose.recheckingServiceStatus")
                : tr(en, "v27.compose.showingPreActionSnapshotRefresh")}
            </p>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {!!snapshot?.containers.length && (
            <>
              <label className="kube-search-control relative flex min-w-0 items-center">
                <Search
                  size={13}
                  className="pointer-events-none absolute left-2.5 text-weak"
                  aria-hidden="true"
                />
                <input
                  type="search"
                  aria-label={tr(en, "v27.compose.searchComposeServices")}
                  className="conch-input-glass h-7 w-48 rounded-lg pl-7 pr-2.5 text-xs text-neutral-100 placeholder:text-weak/75 sm:w-56"
                  placeholder={tr(en, "v27.compose.serviceContainerImageOrPort")}
                  disabled={busy}
                  value={query}
                  onChange={(event) => {
                    setQuery(event.target.value);
                    setContainer("");
                    clearDetails();
                  }}
                />
              </label>
              <label className="flex cursor-pointer items-center gap-1.5 rounded-lg border border-white/[0.08] bg-white/[0.03] px-2.5 py-1 text-weak transition-colors hover:border-white/[0.16] hover:text-neutral-200">
                <input
                  type="checkbox"
                  disabled={busy}
                  checked={attentionOnly}
                  onChange={(event) => {
                    setAttentionOnly(event.target.checked);
                    clearDetails();
                  }}
                />
                {tr(en, "v27.compose.needsAttention")}
              </label>
              <span className="font-mono text-[11px] text-weak tabular-nums">
                {en
                  ? `Showing ${services.length} / ${groups.size}`
                  : `显示 ${services.length} / ${groups.size}`}
              </span>
              <span aria-hidden="true" className="h-3.5 w-px bg-white/[0.1]" />
            </>
          )}
          {!!services.length && (
            <button
              type="button"
              className={glassBtn}
              disabled={busy || !sid || refreshing || needsRefresh || request === "__all__"}
              onClick={() => void loadAllLogs()}
            >
              <ScrollText size={12} aria-hidden="true" />
              {request === "__all__"
                ? tr(en, "v27.compose.aggregating")
                : tr(en, "v27.compose.aggregateAllLogs")}
            </button>
          )}
          <button
            type="button"
            className={glassBtn}
            disabled={busy || refreshing}
            onClick={() => {
              setRelease({});
              setDiagnosis(undefined);
            }}
          >
            {tr(en, "v27.compose.releaseHistory")}
          </button>
          <button
            type="button"
            className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
            disabled={busy || !sid || refreshing || !!request}
            onClick={() => void refreshStatus()}
          >
            <RefreshCw size={12} aria-hidden="true" />
            {refreshing ? tr(en, "v27.compose.loading") : tr(en, "v27.compose.refreshStatus")}
          </button>
        </div>
      </div>

      {error && (
        <p
          role="alert"
          className="shrink-0 break-words border-b border-danger/25 bg-danger/10 px-5 py-2 text-xs text-danger"
        >
          {error}
        </p>
      )}
      {sid && !snapshot && !error && !refreshing && !request && (
        <div className="flex flex-1 flex-col p-4">
          <div className="conch-glass-card flex flex-1 items-center justify-center rounded-lg p-6 text-xs text-weak">
            <p>{tr(en, "v27.compose.refreshToInspectContainerRuntime")}</p>
          </div>
        </div>
      )}
      {snapshot?.containers.length === 0 && (
        <div className="p-4">
          <div className="conch-glass-card rounded-lg p-4 text-xs text-weak">
            {tr(en, "v27.compose.noMatchingContainersInThis")}
          </div>
        </div>
      )}

      {!!snapshot?.containers.length && (
        <div className="flex min-h-0 flex-1 flex-col p-4 text-xs">
          {!services.length ? (
            <p role="status" className="conch-glass-card rounded-lg p-4 text-weak">
              {tr(en, "v27.compose.noMatchingComposeServices")}
            </p>
          ) : (
            <div className="flex min-h-0 flex-1 flex-col gap-3 md:flex-row">
              {/* Left/Center Service List + Bottom Docked Log Console */}
              <div className="conch-glass-card flex min-w-0 flex-1 flex-col overflow-hidden rounded-lg">
                <div className="min-h-0 flex-1 overflow-auto">
                  <div
                    aria-hidden="true"
                    className="sticky top-0 z-10 grid h-9 grid-cols-[minmax(8.5rem,1.3fr)_minmax(6.75rem,auto)_minmax(8.5rem,1.45fr)_minmax(6.5rem,1.15fr)_3.8rem] items-center gap-2.5 border-b border-white/[0.06] bg-sidebar/95 px-4 text-[11px] font-medium text-weak backdrop-blur-md"
                  >
                    <span>{tr(en, "v27.compose.serviceContainer")}</span>
                    <span>{tr(en, "v27.compose.status")}</span>
                    <span>{tr(en, "v27.compose.image")}</span>
                    <span>{tr(en, "v27.compose.ports")}</span>
                    <span className="text-right">{tr(en, "v27.compose.replicas")}</span>
                  </div>

                  <ul
                    aria-label={tr(en, "v27.compose.composeServiceList")}
                    className="divide-y divide-white/[0.06]"
                  >
                    {services.map(({ name, replicas, attention }) => {
                      const isSelected = chosen?.name === name;
                      const primary = replicas[0];
                      const shortImage = primary?.image
                        ? primary.image.replace(/^registry\.internal\//, "")
                        : "—";

                      return (
                        <li key={name}>
                          <button
                            type="button"
                            disabled={busy}
                            aria-pressed={isSelected}
                            className={`grid min-h-[46px] w-full grid-cols-[minmax(8.5rem,1.3fr)_minmax(6.75rem,auto)_minmax(8.5rem,1.45fr)_minmax(6.5rem,1.15fr)_3.8rem] items-center gap-2.5 border-l-2 px-4 py-2 text-left transition-colors hover:bg-white/[0.04] ${isSelected ? "border-neutral-100 bg-white/[0.08]" : "border-transparent"}`}
                            onClick={() => {
                              setService(name);
                              setContainer("");
                              clearDetails();
                            }}
                          >
                            <div className="min-w-0">
                              <span className="block truncate font-mono font-medium text-neutral-100">
                                {name}
                              </span>
                              {primary && (
                                <span
                                  aria-hidden="true"
                                  className="block truncate font-mono text-[10px] text-weak"
                                >
                                  {primary.name}
                                </span>
                              )}
                            </div>
                            <span
                              className={`inline-flex w-fit shrink-0 items-center gap-1.5 whitespace-nowrap rounded-full border px-2 py-0.5 text-[11px] font-medium ${attention ? "border-warn/30 bg-warn/12 text-warn" : "border-ok/30 bg-ok/10 text-ok"}`}
                            >
                              <span
                                aria-hidden="true"
                                className={`h-1.5 w-1.5 shrink-0 rounded-full ${attention ? "bg-warn" : "bg-ok"}`}
                              />
                              {serviceStates[attention]}
                            </span>
                            <span aria-hidden="true" className="min-w-0">
                              <span
                                className="inline-block max-w-full truncate rounded-md border border-white/[0.07] bg-white/[0.03] px-1.5 py-0.5 font-mono text-[11px] text-neutral-300"
                                title={shortImage}
                              >
                                {en ? `Image · ${shortImage}` : `镜像 · ${shortImage}`}
                              </span>
                            </span>
                            <span aria-hidden="true" className="truncate font-mono text-[11px] text-weak">
                              {primary?.ports || "—"}
                            </span>
                            <span className="text-right font-mono tabular-nums text-neutral-300">
                              {replicas.filter((item) => item.state === "running").length}/{replicas.length}
                            </span>
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                </div>

                {/* Docked Log Console inside the Center Pane */}
                {mergedLogs && !currentLogs && (
                  <section
                    className="shrink-0 border-t border-white/[0.08] bg-black/35 px-4 py-3 backdrop-blur-md"
                    aria-label={tr(en, "v27.compose.composeAggregatedServiceLogs")}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span aria-hidden="true" className="h-2 w-2 rounded-full bg-neutral-300" />
                        <h4 className="font-mono text-xs font-medium text-neutral-200">
                          {en
                            ? `Aggregated Logs (${mergedLogs.services.length} services)`
                            : `多服务聚合日志（${mergedLogs.services.length} 个服务）`}
                        </h4>
                        <div className="conch-glass-bar flex flex-wrap items-center gap-0.5 rounded-lg p-0.5">
                          <button
                            type="button"
                            onClick={() => setMergedServiceFilter("all")}
                            className={`rounded-md px-1.5 py-0.5 text-[10px] transition-colors ${mergedServiceFilter === "all" ? "bg-white/15 font-medium text-white" : "text-weak hover:text-neutral-200"}`}
                          >
                            {tr(en, "v27.compose.all")}
                          </button>
                          {mergedLogs.services.map((svc, idx) => (
                            <button
                              key={svc}
                              type="button"
                              onClick={() => setMergedServiceFilter(svc)}
                              className={`rounded-md px-1.5 py-0.5 font-mono text-[10px] transition-colors ${mergedServiceFilter === svc ? "bg-white/15 font-medium text-white" : `${logBadgePalette[idx % logBadgePalette.length]} opacity-80 hover:opacity-100`}`}
                            >
                              {svc}
                            </button>
                          ))}
                        </div>
                      </div>
                      <div className="flex items-center gap-2">
                        <button
                          type="button"
                          className={glassBtn}
                          disabled={busy || !sid}
                          onClick={() => {
                            const snippet = matchingMergedLogs
                              .slice(-60)
                              .map((l) => `[${l.service}] ${l.text}`)
                              .join("\n");
                            askAiAboutComposeService({
                              sessionId: sid,
                              project: projectName,
                              service:
                                mergedServiceFilter === "all"
                                  ? mergedLogs.services.join(",")
                                  : mergedServiceFilter,
                              targetLabel,
                              selection: snippet.slice(0, 7500) || undefined,
                            });
                          }}
                        >
                          <Bot size={12} aria-hidden="true" />
                          {tr(en, "v27.compose.askAiAboutLogs")}
                        </button>
                        <input
                          type="search"
                          aria-label={tr(en, "v27.compose.filterAggregatedLogs")}
                          className="conch-input-glass h-7 max-w-full rounded-lg px-2.5 text-xs text-neutral-100 placeholder:text-weak/75"
                          placeholder={tr(en, "v27.compose.filterAggregatedLogs")}
                          value={logQuery}
                          onChange={(event) => setLogQuery(event.target.value)}
                        />
                        <button
                          type="button"
                          className="toolbar-button"
                          aria-label={tr(en, "v27.compose.closeAggregatedLogs")}
                          onClick={() => setMergedLogs(undefined)}
                        >
                          <X size={13} />
                        </button>
                      </div>
                    </div>
                    {mergedLogs.failedServices.length > 0 && (
                      <p
                        role="alert"
                        className="mt-1.5 rounded border border-danger/30 bg-danger/10 px-2.5 py-1.5 text-xs text-danger"
                      >
                        {en
                          ? `Failed to read logs from ${mergedLogs.failedServices.length}/${mergedLogs.sampledTotal} service(s): ${mergedLogs.failedServices.map((f) => `${f.service} (${f.error})`).join(", ")}`
                          : `日志读取失败（${mergedLogs.failedServices.length}/${mergedLogs.sampledTotal} 个服务失败）：${mergedLogs.failedServices.map((f) => `${f.service}（${f.error}）`).join("、")}`}
                      </p>
                    )}
                    <p className="mt-1 font-mono text-[10.5px] text-weak">
                      {en
                        ? `Sampled ${mergedLogs.services.length}/${mergedLogs.sampledTotal} services (${mergedLogs.totalServices} total · first replica · up to 40 lines each)`
                        : `已采集 ${mergedLogs.services.length}/${mergedLogs.sampledTotal} 个服务（共 ${mergedLogs.totalServices} 个，每服务首副本最近 40 行）`}
                    </p>
                    {mergedLogs.truncated && (
                      <p role="status" className="mt-1.5 text-xs text-warn">
                        {tr(en, "v27.compose.outputFromSomeServicesExceeded")}
                      </p>
                    )}
                    <div
                      className="mt-2 max-h-52 overflow-auto rounded-lg border border-white/[0.07] bg-bg p-3 font-mono text-[11.5px] leading-5 text-neutral-300 select-text"
                      tabIndex={0}
                    >
                      {matchingMergedLogs.length ? (
                        matchingMergedLogs.map((item, idx) => (
                          <div key={idx} className="whitespace-pre-wrap break-all">
                            <span className={`mr-2 font-semibold ${item.color}`}>[{item.service}]</span>
                            <span>{item.text}</span>
                          </div>
                        ))
                      ) : mergedLogs.services.length === 0 && mergedLogs.failedServices.length > 0 ? (
                        <span className="text-danger">{tr(en, "compose.allLogsFailed")}</span>
                      ) : mergedLogs.lines.length === 0 ? (
                        <span className="text-weak">{tr(en, "compose.selectedLogsEmpty")}</span>
                      ) : (
                        <span className="text-weak">
                          {tr(en, "v27.compose.noMatchingAggregatedLogLines")}
                        </span>
                      )}
                    </div>
                  </section>
                )}
                {currentLogs && (
                  <section
                    className="shrink-0 border-t border-white/[0.08] bg-black/35 px-4 py-3 backdrop-blur-md"
                    aria-labelledby="compose-log-title"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <span aria-hidden="true" className="h-2 w-2 rounded-full bg-ok" />
                        <h4
                          id="compose-log-title"
                          ref={logHeading}
                          tabIndex={-1}
                          className="break-all font-mono text-xs font-medium text-neutral-200 outline-none"
                        >
                          {currentLogs.row.name} · {tr(en, "v27.compose.last100LogLines")}
                        </h4>
                      </div>
                      <div className="flex items-center gap-2">
                        <button
                          type="button"
                          className={glassBtn}
                          disabled={busy || !sid}
                          onClick={() => {
                            const picked = window.getSelection?.()?.toString().trim() ?? "";
                            askAiAboutComposeService({
                              sessionId: sid,
                              project: projectName,
                              service: currentLogs.row.service,
                              targetLabel,
                              selection:
                                (picked || matchingLogs.slice(-60).join("\n")).slice(0, 7500) || undefined,
                            });
                          }}
                        >
                          <Bot size={12} aria-hidden="true" />
                          {tr(en, "v27.compose.askAiAboutLogs")}
                        </button>
                        <input
                          type="search"
                          aria-label={tr(en, "v27.compose.filterLoadedLogs")}
                          className="conch-input-glass h-7 max-w-full rounded-lg px-2.5 text-xs text-neutral-100 placeholder:text-weak/75"
                          placeholder={tr(en, "v27.compose.filterLoadedLogs")}
                          value={logQuery}
                          onChange={(event) => setLogQuery(event.target.value)}
                        />
                      </div>
                    </div>
                    {currentLogs.result.truncated && (
                      <p role="status" className="mt-1.5 text-xs text-warn">
                        {tr(en, "v27.compose.outputExceededTheLimitLogs")}
                      </p>
                    )}
                    <pre
                      className="mt-2 max-h-44 overflow-auto rounded-lg border border-white/[0.07] bg-bg p-3 whitespace-pre-wrap break-all font-mono text-[11.5px] leading-5 text-neutral-300 select-text"
                      tabIndex={0}
                    >
                      {currentLogs.result.output
                        ? matchingLogs.join("\n") || tr(en, "v27.compose.noMatchingLogLines")
                        : tr(en, "v27.compose.noLogOutput")}
                    </pre>
                  </section>
                )}
              </div>

              {/* Right Service Details Inspector Card (De-boxed Hairline Sections) */}
              {chosen && row && (
                <section
                  aria-label={tr(en, "v27.compose.composeServiceDetails")}
                  className="conch-glass-card flex w-full shrink-0 flex-col divide-y divide-white/[0.06] overflow-y-auto rounded-lg md:w-[340px] lg:w-[400px] xl:w-[430px]"
                >
                  {/* Inspector Header */}
                  <div className="bg-white/[0.02] px-4 py-3.5">
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex min-w-0 items-center gap-2">
                        <span className="rounded-md border border-white/[0.12] bg-white/[0.06] px-1.5 py-0.5 font-mono text-[10px] tracking-wider text-neutral-200 uppercase">
                          Inspector
                        </span>
                        <h4 className="break-all font-mono text-sm font-semibold text-neutral-100">
                          {chosen.name}
                        </h4>
                      </div>
                      <span className="shrink-0 rounded-full border border-white/[0.08] bg-white/[0.04] px-2.5 py-0.5 text-[11px] text-weak">
                        {en
                          ? `${chosen.replicas.length} containers · ${chosen.replicas.filter(needsAttention).length} need attention`
                          : `${chosen.replicas.length} 个容器 · ${chosen.replicas.filter(needsAttention).length} 个待关注`}
                      </span>
                    </div>

                    {/* Crisp Icon Action Toolbar */}
                    <div className="mt-3 flex flex-wrap gap-1.5 border-t border-white/[0.06] pt-3">
                      <button
                        type="button"
                        className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-2.5 py-1 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
                        disabled={busy || !sid}
                        onClick={() =>
                          askAiAboutComposeService({
                            sessionId: sid,
                            project: projectName,
                            service: row.service,
                            targetLabel,
                          })
                        }
                      >
                        <Bot size={12} aria-hidden="true" />
                        {tr(en, "v27.compose.askAi")}
                      </button>
                      <button
                        type="button"
                        className={`${glassBtn} whitespace-nowrap`}
                        disabled={busy || refreshing || needsRefresh || request === row.id}
                        aria-label={en ? `View logs for ${row.name}` : `查看 ${row.name} 的日志`}
                        onClick={() => void loadLogs(row)}
                      >
                        <ScrollText size={12} aria-hidden="true" />
                        {request === row.id ? tr(en, "v27.compose.loading2") : tr(en, "v27.compose.viewLogs")}
                      </button>
                      <button
                        type="button"
                        className={glassBtn}
                        disabled={busy || refreshing}
                        onClick={() => {
                          setRelease({ service: row.service, history: true });
                          setDiagnosis(undefined);
                        }}
                      >
                        <History size={12} aria-hidden="true" />
                        {tr(en, "v27.compose.serviceReleases")}
                      </button>
                      {incident && (
                        <button
                          type="button"
                          className={`${glassBtn} whitespace-nowrap`}
                          disabled={busy || needsRefresh}
                          aria-label={en ? `Diagnose ${row.name}` : `排障 ${row.name}`}
                          onClick={() => {
                            setDiagnosis(row);
                            setRelease(undefined);
                          }}
                        >
                          <Stethoscope size={12} aria-hidden="true" />
                          {tr(en, "v27.compose.diagnose")}
                        </button>
                      )}
                      {row.state === "running" && chosen.replicas.length === 1 && (
                        <button
                          type="button"
                          className={`${glassBtn} whitespace-nowrap`}
                          disabled={busy || refreshing || needsRefresh || !!request}
                          aria-label={en ? `Release ${row.service}` : `发布 ${row.service}`}
                          onClick={() => {
                            setRelease({ service: row.service });
                            setDiagnosis(undefined);
                          }}
                        >
                          <Rocket size={12} aria-hidden="true" />
                          {tr(en, "v27.compose.releaseImage")}
                        </button>
                      )}
                    </div>
                  </div>

                  {/* Spec & Health Hairline Section */}
                  <div className="px-4 py-3.5">
                    {chosen.replicas.length > 1 && (
                      <div className="mb-3">
                        <Select
                          aria-label={tr(en, "v27.compose.selectContainerReplica")}
                          className="w-full"
                          disabled={busy}
                          value={row.id}
                          options={chosen.replicas.map((item) => ({
                            value: item.id,
                            label: replicaLabel(item, en),
                          }))}
                          onValueChange={(value) => {
                            setContainer(value);
                            clearDetails();
                          }}
                        />
                      </div>
                    )}
                    <div
                      aria-hidden="true"
                      className="mb-2 flex items-center gap-1.5 text-[11px] font-medium tracking-wider text-weak uppercase"
                    >
                      <Activity size={12} className="text-neutral-400" /> {tr(en, "v27.compose.specHealth")}
                    </div>
                    <dl className="divide-y divide-white/[0.06]">
                      <div className="kube-property border-t-0">
                        <dt className="text-weak">{tr(en, "v27.compose.container")}</dt>
                        <dd className="break-all font-mono font-medium text-neutral-100 select-text">
                          {row.name}
                        </dd>
                      </div>
                      <div className="kube-property border-t-0">
                        <dt className="text-weak">{tr(en, "v27.compose.state")}</dt>
                        <dd className="break-words">
                          <span
                            className={`font-medium ${row.state === "running" ? "text-ok" : "text-warn"}`}
                          >
                            {containerState(row, en)}
                          </span>{" "}
                          <span className="font-mono text-weak">{row.status}</span>
                        </dd>
                      </div>
                      <div className="kube-property border-t-0">
                        <dt className="text-weak">{tr(en, "v27.compose.health")}</dt>
                        <dd className={`font-medium ${needsAttention(row) ? "text-warn" : "text-ok"}`}>
                          {healthLabel(containerHealth(row), en) ??
                            tr(en, "v27.compose.noHealthcheckReported")}
                        </dd>
                      </div>
                      <div className="kube-property border-t-0">
                        <dt className="text-weak">{tr(en, "v27.compose.image2")}</dt>
                        <dd className="break-all font-mono text-[11px] text-neutral-200 select-text">
                          {row.image || tr(en, "v27.compose.notReported")}
                        </dd>
                      </div>
                      <div className="kube-property border-t-0">
                        <dt className="text-weak">{tr(en, "v27.compose.ports2")}</dt>
                        <dd className="break-all font-mono text-neutral-200 select-text">
                          {row.ports || tr(en, "v27.compose.noPortsPublished")}
                        </dd>
                      </div>
                    </dl>
                  </div>

                  {/* Abnormal Container Warning Only */}
                  {needsAttention(row) && (
                    <div aria-hidden="true" className="px-4 py-3 text-[11px] leading-5 text-warn">
                      {tr(en, "v27.compose.abnormalShort")}
                    </div>
                  )}
                </section>
              )}
            </div>
          )}
        </div>
      )}
      {release && (
        <div className="shrink-0 border-t border-white/[0.08] bg-black/35 px-5 py-3.5 backdrop-blur-md">
          <ComposeReleasePanel
            key={`${release.service ?? "all"}:${!!release.history}`}
            id={id}
            sid={sid}
            targetLabel={targetLabel}
            service={release.service}
            historyOnly={release.history}
            busy={busy || refreshing || !!request}
            working={working}
            onClose={() => setRelease(undefined)}
            onChanged={() => {
              readId.current++;
              setLogs(undefined);
              setDiagnosis(undefined);
              setNeedsRefresh(true);
              void refreshStatus(true);
            }}
          />
        </div>
      )}
      {incident && diagnosis && (
        <div className="shrink-0 border-t border-white/[0.08] bg-black/35 px-5 py-3.5 backdrop-blur-md">
          <ComposeDiagnosis
            key={diagnosis.id}
            id={id}
            sid={sid}
            targetLabel={targetLabel}
            row={diagnosis}
            incident={incident}
            busy={busy}
            working={working}
            onClose={() => setDiagnosis(undefined)}
          />
        </div>
      )}
    </section>
  );
}
