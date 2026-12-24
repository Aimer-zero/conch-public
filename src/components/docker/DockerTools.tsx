import { useI18n } from "../../lib/i18n";
import { ActionMenu } from "../ui/ActionMenu";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  Bot,
  Box,
  Database,
  Download,
  Eraser,
  Eye,
  FileCode,
  HardDrive,
  Image,
  Layers,
  Network,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  ScrollText,
  Search,
  Square,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { DockerContainerDetails } from "./DockerContainerDetails";
import {
  DockerCreateNetworkDialog,
  DockerCreateVolumeDialog,
  DockerImageHistoryModal,
  DockerNetworkInspectModal,
  DockerRunContainerDialog,
} from "./DockerCrudDialogs";
import { DockerLiveLogsModal } from "./DockerLiveLogsModal";
import { askAi } from "../../lib/agent/askAi";
import { ComposeEditorDialog } from "./ComposeEditorDialog";
import { useExperimentalFeatures } from "../../lib/experimental";
import { formatActionableError } from "../../lib/actionableErrors";
import { useToastStore } from "../../stores/toast";
import { useSessionStore } from "../../stores/sessions";
import { ipc, type DockerRuntimeInfo } from "../../lib/ipc";
import type { DockerAction, DockerKind, DockerRow } from "../../lib/operations";
import { ConfirmDialog } from "../ConfirmDialog";
import { getHostEnv } from "../../lib/pasteGuard";
import { ContainerTerminal } from "../kube/KubernetesToolDock";
import { Select } from "../Select";

const kinds = [
  { id: "containers", label: "容器", icon: Box },
  { id: "images", label: "镜像", icon: Image },
  { id: "volumes", label: "卷", icon: Database },
  { id: "networks", label: "网络", icon: Network },
] as const;

const actions = {
  start: { label: "启动", icon: Play },
  stop: { label: "停止", icon: Square },
  restart: { label: "重启", icon: RotateCw },
  remove: { label: "删除", icon: Trash2 },
};

const DOCKER_SHELL_OPTIONS = [
  { value: "/bin/sh", label: "/bin/sh" },
  { value: "/bin/bash", label: "/bin/bash" },
  { value: "/bin/ash", label: "/bin/ash" },
];

const glassBtn =
  "inline-flex items-center gap-1.5 rounded-md border border-white/[0.09] bg-white/[0.04] px-2.5 py-1.5 text-xs text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.08] hover:text-white disabled:opacity-40";
const primaryCta = "ui-btn ui-btn-primary";

function dockerStatusStyle(status: string): { pill: string; dot: string } {
  const lower = status.trim().toLowerCase();
  if (lower === "running" || lower.startsWith("up")) {
    return {
      pill: "border-ok/30 bg-ok/10 text-ok",
      dot: "bg-ok",
    };
  }
  if (
    lower.includes("restart") ||
    lower.includes("paused") ||
    lower.includes("created") ||
    lower.includes("unhealthy") ||
    lower.includes("starting")
  ) {
    return {
      pill: "border-warn/30 bg-warn/10 text-warn",
      dot: "bg-warn",
    };
  }
  return {
    pill: "border-white/[0.1] bg-white/[0.04] text-weak",
    dot: "bg-neutral-500",
  };
}

function DockerStatusBadge({ status }: { status: string }) {
  const tone = dockerStatusStyle(status);
  return (
    <span
      className={`inline-flex shrink-0 items-center gap-1.5 rounded-full border px-2 py-0.5 font-mono text-[10px] font-medium ${tone.pill}`}
    >
      <span aria-hidden="true" className={`h-1.5 w-1.5 rounded-full ${tone.dot}`} />
      <span>{status || "—"}</span>
    </span>
  );
}

function formatRuntimeLabel(info: DockerRuntimeInfo): { name: string; version: string; cls: string } {
  const lower = info.runtime.toLowerCase();
  const version = info.serverVersion || info.clientVersion || info.version || "";
  if (info.is_podman || lower.includes("podman")) {
    return { name: "Podman", version, cls: "border-white/[0.12] bg-white/[0.05] text-neutral-200" };
  }
  if (lower.includes("nerdctl") || lower.includes("containerd")) {
    return { name: "Nerdctl", version, cls: "border-white/[0.12] bg-white/[0.05] text-neutral-200" };
  }
  return { name: "Docker", version, cls: "border-white/[0.12] bg-white/[0.05] text-neutral-200" };
}

export function DockerTools() {
  const tabs = useSessionStore((s) => s.tabs);
  const sshTabs = useMemo(() => tabs.filter((t) => t.kind === "ssh" && t.status === "open"), [tabs]);
  const [contexts, setContexts] = useState<string[]>([]);
  const [contextsLoaded, setContextsLoaded] = useState(false);
  const [context, setContext] = useState("");
  const isSshContext = context.startsWith("ssh:");
  const sshSid = isSshContext ? context.slice(4) : undefined;
  const activeSshTab = sshSid ? sshTabs.find((t) => t.sessionId === sshSid) : undefined;
  const activeContextLabel = activeSshTab ? `SSH · ${activeSshTab.title}` : context;
  const isProdContext = Boolean(activeSshTab?.hostId && getHostEnv(activeSshTab.hostId) === "prod");
  const prodPrefix = isProdContext ? "[PROD] " : "";
  const contextOptions = [
    ...contexts.map((value) => ({ value, label: value })),
    ...sshTabs.map((t) => ({ value: `ssh:${t.sessionId}`, label: `SSH · ${t.title}` })),
  ];
  const [kind, setKind] = useState<DockerKind>("containers");
  const [inventory, setInventory] = useState<{ engine: string; items: DockerRow[] }>();
  const [runtimeInfo, setRuntimeInfo] = useState<DockerRuntimeInfo | null>(null);
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState("");
  const [revision, reload] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [confirm, setConfirm] = useState<DockerAction>();
  const { t } = useI18n();
  const [confirmPrune, setConfirmPrune] = useState(false);
  const [confirmBuilderPrune, setConfirmBuilderPrune] = useState(false);
  const [diskOpen, setDiskOpen] = useState(false);
  const [diskBusy, setDiskBusy] = useState(false);
  const [diskRows, setDiskRows] = useState<
    { resourceType: string; totalCount: string; active: string; size: string; reclaimable: string }[]
  >([]);
  const [diskContext, setDiskContext] = useState("");
  const [diskError, setDiskError] = useState("");
  const [experimental] = useExperimentalFeatures();
  const [composeEditor, setComposeEditor] = useState(false);
  const pushToast = useToastStore((s) => s.push);
  const [dock, setDock] = useState<{ kind: "shell" | "logs"; id: string; name: string; engine: string }>();
  const [dockShell, setDockShell] = useState("/bin/sh");
  const [inspectOpen, setInspectOpen] = useState(false);
  const [pullOpen, setPullOpen] = useState(false);
  const [pullImage, setPullImage] = useState("");
  const [runContainerOpen, setRunContainerOpen] = useState(false);
  const [createVolumeOpen, setCreateVolumeOpen] = useState(false);
  const [createNetworkOpen, setCreateNetworkOpen] = useState(false);
  const [networkInspectName, setNetworkInspectName] = useState<string | null>(null);
  const [imageHistoryTarget, setImageHistoryTarget] = useState<string | null>(null);
  const runtimeSeqRef = useRef(0);

  const key = (row: DockerRow) => `${row.id}/${row.name}`;
  const current = inventory?.items.find((row) => key(row) === selected);

  const shell = useCallback(
    (sid: string) => {
      if (isSshContext && sshSid) {
        return ipc.dockerExecOpenRemote(sid, sshSid, dock?.id ?? "", dockShell);
      }
      return ipc.dockerShell(context, dock?.engine ?? "", dock?.id ?? "", sid);
    },
    [context, isSshContext, sshSid, dock?.engine, dock?.id, dockShell],
  );

  useEffect(() => {
    let active = true;
    void ipc.dockerContexts().then(
      (rows) => {
        if (!active) return;
        const list = Array.isArray(rows) ? rows : [];
        setContexts(list);
        setContextsLoaded(true);
        if (list.length) setContext((prev) => prev || list[0]);
      },
      (reason) => {
        if (!active) return;
        setContextsLoaded(true);
        const openSsh = useSessionStore
          .getState()
          .tabs.filter((t) => t.kind === "ssh" && t.status === "open");
        if (!openSsh.length) setError(String(reason));
      },
    );
    return () => {
      active = false;
    };
  }, []);

  useEffect(() => {
    if (!contextsLoaded) return;
    if (context.startsWith("ssh:")) {
      const sid = context.slice(4);
      if (!sshTabs.some((t) => t.sessionId === sid)) {
        setInventory(undefined);
        setRuntimeInfo(null);
        setSelected("");
        setDock(undefined);
        setInspectOpen(false);
        setConfirm(undefined);
        setConfirmPrune(false);
        setConfirmBuilderPrune(false);
        const fallback = contexts[0] ?? (sshTabs[0] ? `ssh:${sshTabs[0].sessionId}` : "");
        setContext(fallback);
        if (!fallback) setError("所选 SSH 会话已断开，请重新连接或切换本地 Docker Context。");
      }
      return;
    }
    if (!context && !contexts.length && sshTabs.length) {
      setError("");
      setContext(`ssh:${sshTabs[0].sessionId}`);
    }
  }, [contextsLoaded, context, contexts, sshTabs]);

  useEffect(() => {
    if (!context) {
      setRuntimeInfo(null);
      return;
    }
    let active = true;
    const seq = ++runtimeSeqRef.current;
    setRuntimeInfo(null);
    void Promise.resolve()
      .then(() => ipc.dockerRuntimeInfo(context))
      .then((info) => {
        if (active && seq === runtimeSeqRef.current && info?.runtime) setRuntimeInfo(info);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [context, revision]);

  useEffect(() => {
    if (!context) {
      setBusy(false);
      return;
    }
    let active = true;
    setError("");
    setBusy(true);
    void ipc
      .dockerInventory(context, kind)
      .then(
        (result) => {
          if (active) setInventory(result);
        },
        (reason) => {
          if (active) {
            setError(formatActionableError(reason).formatted);
            setInventory(undefined);
          }
        },
      )
      .finally(() => {
        if (active) setBusy(false);
      });
    return () => {
      active = false;
    };
  }, [context, kind, revision]);

  useEffect(() => {
    // Switching Docker engine contexts immediately clears prior engine's disk statistics
    // so Engine A's reclaimable bytes can NEVER remain displayed under Engine B.
    setDiskRows([]);
    setDiskContext("");
    setDiskError("");
    setConfirmBuilderPrune(false);
    if (!context || !diskOpen) {
      setDiskBusy(false);
      return;
    }
    let active = true;
    const requestedContext = context;
    setDiskBusy(true);
    void ipc
      .dockerDiskUsage(requestedContext)
      .then(
        (rows) => {
          if (active) {
            setDiskRows(rows);
            setDiskContext(requestedContext);
            setDiskError("");
          }
        },
        (reason) => {
          if (active) {
            setDiskRows([]);
            setDiskContext("");
            setDiskError(String(reason));
          }
        },
      )
      .finally(() => {
        if (active) setDiskBusy(false);
      });
    return () => {
      active = false;
    };
  }, [context, diskOpen, revision]);

  const diskLabel = (t: string) =>
    ({
      Images: "镜像 (Images)",
      Containers: "容器 (Containers)",
      "Local Volumes": "本地卷 (Volumes)",
      "Build Cache": "构建缓存 (Build Cache)",
    })[t] ?? t;

  async function perform(work: () => Promise<void>) {
    setBusy(true);
    setError("");
    try {
      await work();
    } catch (reason) {
      setError(formatActionableError(reason).formatted);
    } finally {
      setBusy(false);
    }
  }

  function openDock(next: "shell" | "logs") {
    if (!current || !inventory) return;
    setDock({ kind: next, id: current.id, name: current.name, engine: inventory.engine });
  }

  const filteredItems = useMemo(
    () =>
      (inventory?.items ?? []).filter((row) =>
        [row.name, row.id, row.summary, row.detail, row.status].some((value) =>
          value.toLowerCase().includes(query.trim().toLowerCase()),
        ),
      ),
    [inventory?.items, query],
  );

  const runtimeBadge = runtimeInfo ? formatRuntimeLabel(runtimeInfo) : null;
  const emptyMessage = busy
    ? "正在读取 Docker 资源…"
    : !context
      ? "选择要查看的 Docker 引擎。"
      : "没有匹配的资源。";

  return (
    <div className="flex min-h-0 flex-1 flex-col" aria-label="Docker 工作区">
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-white/[0.07] bg-white/[0.02] px-4 py-2.5 backdrop-blur-md">
        <div className="min-w-44 max-w-56">
          <Select
            aria-label="Docker Context"
            className="w-full"
            value={context}
            options={[{ value: "", label: "选择 Docker 引擎 / SSH 主机", disabled: true }, ...contextOptions]}
            onValueChange={(value) => {
              setInventory(undefined);
              setRuntimeInfo(null);
              setSelected("");
              setDock(undefined);
              setConfirm(undefined);
              setConfirmPrune(false);
              setConfirmBuilderPrune(false);
              setContext(value);
            }}
            disabled={busy || !contextOptions.length}
          />
        </div>
        {runtimeBadge && runtimeInfo && (
          <span
            aria-label="容器运行时"
            title={`${runtimeInfo.runtime} ${runtimeBadge.version}${runtimeInfo.architecture ? ` (${runtimeInfo.architecture})` : ""}`.trim()}
            className={`inline-flex items-center gap-1 rounded-full border px-2.5 py-0.5 font-mono text-[10px] font-medium ${runtimeBadge.cls}`}
          >
            <span>{runtimeBadge.name}</span>
            {runtimeBadge.version && <span className="opacity-80">{runtimeBadge.version}</span>}
          </span>
        )}
        <div
          className="conch-glass-bar inline-flex flex-wrap items-center gap-0.5 rounded-lg p-0.5"
          aria-label="Docker 资源"
        >
          {kinds.map(({ id, label, icon: Icon }) => (
            <button
              key={id}
              type="button"
              className={`toolbar-button rounded-md px-2.5 py-1 text-xs transition-colors ${
                kind === id
                  ? "bg-white/[0.12] font-medium text-white"
                  : "text-weak hover:bg-white/[0.04] hover:text-neutral-200"
              }`}
              aria-pressed={kind === id}
              disabled={busy}
              onClick={() => {
                if (id === kind) return;
                setInventory(undefined);
                setSelected("");
                setQuery("");
                setKind(id);
              }}
            >
              <Icon size={13} aria-hidden="true" />
              {label}
            </button>
          ))}
        </div>
        <label className="conch-input-glass flex min-w-36 items-center gap-2 rounded-lg px-2.5 py-1.5 text-xs">
          <Search size={13} className="shrink-0 text-weak" aria-hidden="true" />
          <input
            className="w-32 bg-transparent text-neutral-100 outline-none placeholder:text-weak/70"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="搜索资源"
            aria-label="搜索 Docker 资源"
          />
        </label>
        <div className="ml-auto flex flex-wrap items-center gap-1.5">
          {inventory && (
            <span className="hidden rounded-full border border-white/[0.08] bg-white/[0.03] px-2.5 py-0.5 font-mono text-[10px] tabular-nums text-weak sm:inline-block">
              {filteredItems.length} 项
            </span>
          )}
          {kind === "containers" && (
            <button
              type="button"
              className={primaryCta}
              disabled={!context || busy}
              onClick={() => setRunContainerOpen(true)}
            >
              <Plus size={13} aria-hidden="true" />
              运行容器
            </button>
          )}
          {kind === "volumes" && (
            <button
              type="button"
              className={primaryCta}
              disabled={!context || busy}
              onClick={() => setCreateVolumeOpen(true)}
            >
              <Plus size={13} aria-hidden="true" />
              新建卷
            </button>
          )}
          {kind === "networks" && (
            <button
              type="button"
              className={primaryCta}
              disabled={!context || busy}
              onClick={() => setCreateNetworkOpen(true)}
            >
              <Plus size={13} aria-hidden="true" />
              新建网络
            </button>
          )}
          <button
            type="button"
            className={glassBtn}
            disabled={!context || busy}
            onClick={() => reload((value) => value + 1)}
          >
            <RefreshCw size={13} aria-hidden="true" />
            刷新
          </button>
          <button
            type="button"
            className={`${glassBtn} ${diskOpen ? "border-white/[0.2] bg-white/[0.1] text-white" : ""}`}
            aria-pressed={diskOpen}
            disabled={!context || busy}
            onClick={() => setDiskOpen((v) => !v)}
          >
            <HardDrive size={13} aria-hidden="true" />
            磁盘空间
          </button>
          <ActionMenu label={t("common.maintenance")}>
            <button
              type="button"
              className={glassBtn}
              disabled={!context || !inventory || busy}
              onClick={() => setConfirmPrune(true)}
            >
              <Eraser size={13} aria-hidden="true" />
              {t("docker.pruneUnused")}
            </button>
          </ActionMenu>
          {kind === "images" && (
            <button
              type="button"
              className={`${glassBtn} ${pullOpen ? "border-white/[0.2] bg-white/[0.1] text-white" : ""}`}
              disabled={!context || !inventory || busy}
              onClick={() => setPullOpen((v) => !v)}
            >
              <Download size={13} aria-hidden="true" />
              拉取镜像
            </button>
          )}
          {experimental.terminalOps && (
            <button
              type="button"
              className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.14] bg-white/[0.06] px-2.5 py-1.5 text-xs text-neutral-100 transition-colors hover:border-white/[0.24] hover:bg-white/[0.11] disabled:opacity-40"
              disabled={!context}
              onClick={() => setComposeEditor(true)}
            >
              <FileCode size={13} aria-hidden="true" />
              Compose 部署
            </button>
          )}
        </div>
      </div>

      {kind === "images" && pullOpen && inventory && (
        <form
          className="flex shrink-0 flex-wrap items-center gap-2 border-b border-white/[0.07] bg-white/[0.02] px-4 py-2.5 text-xs backdrop-blur-sm"
          onSubmit={(e) => {
            e.preventDefault();
            const img = pullImage.trim();
            if (!img) return;
            void perform(async () => {
              await ipc.dockerPull(context, inventory.engine, img);
              pushToast("success", `镜像已拉取：${img}`);
              setPullImage("");
              setPullOpen(false);
              reload((v) => v + 1);
            });
          }}
        >
          <input
            type="text"
            aria-label="拉取镜像名称"
            value={pullImage}
            onChange={(e) => setPullImage(e.currentTarget.value)}
            placeholder="例如 nginx:alpine 或 redis:7-alpine"
            className="conch-input-glass h-8 w-72 rounded-lg px-2.5 font-mono text-xs text-neutral-100 placeholder:text-weak/75"
          />
          <button type="submit" className={primaryCta} disabled={busy || !pullImage.trim()}>
            {busy ? "拉取中…" : "确认拉取"}
          </button>
        </form>
      )}

      {error && (
        <p
          className="shrink-0 break-words border-b border-danger/25 bg-danger/10 px-4 py-2 text-xs text-danger"
          role="alert"
        >
          {error}
        </p>
      )}

      <div className="min-h-0 flex-1 space-y-3 overflow-auto p-4">
        {diskOpen && context && (
          <section
            aria-label="Docker 磁盘占用"
            className="conch-glass-card overflow-hidden rounded-lg text-xs"
          >
            <div className="flex flex-wrap items-center justify-between gap-2 border-b border-white/[0.06] bg-white/[0.02] px-4 py-2.5">
              <span className="font-medium text-neutral-100">磁盘空间占用（docker system df）</span>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  className={glassBtn}
                  disabled={diskBusy || busy}
                  onClick={() => reload((v) => v + 1)}
                >
                  <RefreshCw size={12} aria-hidden="true" />
                  刷新
                </button>
                <button
                  type="button"
                  className="inline-flex items-center gap-1.5 rounded-lg border border-warn/30 bg-warn/10 px-2.5 py-1.5 text-xs text-warn transition-colors hover:bg-warn/15 disabled:opacity-40"
                  disabled={diskBusy || busy || !inventory || diskContext !== context || Boolean(diskError)}
                  onClick={() => setConfirmBuilderPrune(true)}
                >
                  <Eraser size={12} aria-hidden="true" />
                  清理构建缓存
                </button>
                <button
                  type="button"
                  className="toolbar-button"
                  aria-label="关闭磁盘占用"
                  onClick={() => setDiskOpen(false)}
                >
                  <X size={13} aria-hidden="true" />
                </button>
              </div>
            </div>
            {diskBusy && !diskRows.length ? (
              <p className="px-4 py-4 text-weak">正在统计磁盘空间…</p>
            ) : diskError ? (
              <div
                role="alert"
                className="flex flex-wrap items-center justify-between gap-2 bg-danger/10 px-4 py-3 text-xs text-danger"
              >
                <span className="min-w-0 break-words">磁盘占用读取失败：{diskError}</span>
                <button
                  type="button"
                  className={glassBtn}
                  disabled={diskBusy || busy}
                  onClick={() => reload((v) => v + 1)}
                >
                  <RefreshCw size={12} aria-hidden="true" />
                  重试
                </button>
              </div>
            ) : !diskRows.length || diskContext !== context ? (
              <p className="px-4 py-4 text-weak">暂无磁盘占用数据。</p>
            ) : (
              <div className="grid grid-cols-2 divide-y divide-white/[0.06] sm:grid-cols-4 sm:divide-x sm:divide-y-0">
                {diskRows.map((row) => (
                  <div key={row.resourceType} className="px-4 py-3">
                    <div className="truncate text-[11px] text-weak">{diskLabel(row.resourceType)}</div>
                    <div className="mt-1 font-mono text-sm font-semibold tabular-nums text-neutral-100">
                      {row.size || "0B"}
                    </div>
                    <div className="mt-1 flex items-center justify-between gap-1 font-mono text-[10px] tabular-nums text-weak">
                      <span>
                        {row.active}/{row.totalCount} 活跃
                      </span>
                      <span className="truncate text-warn" title={`可回收 ${row.reclaimable}`}>
                        可回收 {row.reclaimable || "0B"}
                      </span>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </section>
        )}

        {current && (
          <section
            className="conch-glass-card flex flex-wrap items-center gap-2 rounded-lg px-4 py-2.5"
            aria-label="Docker 资源操作"
          >
            <div className="flex min-w-0 items-center gap-2">
              <strong className="min-w-0 break-all font-mono text-xs text-neutral-100">{current.name}</strong>
              {kind === "containers" && current.status && <DockerStatusBadge status={current.status} />}
            </div>
            <span aria-hidden="true" className="hidden h-3.5 w-px bg-white/[0.1] sm:inline-block" />
            {kind === "containers" && (
              <>
                <button
                  type="button"
                  className={`${glassBtn} ${inspectOpen ? "border-white/[0.2] bg-white/[0.1] text-white" : ""}`}
                  disabled={busy}
                  onClick={() => setInspectOpen((v) => !v)}
                >
                  <Activity size={13} aria-hidden="true" />
                  详情与监控
                </button>
                <button type="button" className={glassBtn} disabled={busy} onClick={() => openDock("logs")}>
                  <ScrollText size={13} aria-hidden="true" />
                  日志
                </button>
                <button
                  type="button"
                  className={glassBtn}
                  disabled={busy || current.status !== "running"}
                  title={isSshContext ? "在远端 SSH 容器内打开交互式终端" : "打开容器交互式终端"}
                  onClick={() => openDock("shell")}
                >
                  <Terminal size={13} aria-hidden="true" />
                  Shell
                </button>
                {(current.status === "running" ? (["stop", "restart"] as const) : (["start"] as const)).map(
                  (op) => {
                    const { label, icon: Icon } = actions[op];
                    return (
                      <button
                        key={op}
                        type="button"
                        className={glassBtn}
                        disabled={busy}
                        onClick={() => setConfirm(op)}
                      >
                        <Icon size={13} aria-hidden="true" />
                        {label}
                      </button>
                    );
                  },
                )}
              </>
            )}
            {kind === "images" && (
              <button
                type="button"
                className={glassBtn}
                disabled={busy}
                onClick={() => setImageHistoryTarget(current.name || current.id)}
              >
                <Layers size={13} aria-hidden="true" />
                镜像层历史
              </button>
            )}
            {kind === "networks" && (
              <button
                type="button"
                className={glassBtn}
                disabled={busy}
                onClick={() => setNetworkInspectName(current.name)}
              >
                <Eye size={13} aria-hidden="true" />
                网络详情
              </button>
            )}
            <button
              type="button"
              className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.14] bg-white/[0.06] px-2.5 py-1.5 text-xs text-neutral-100 transition-colors hover:border-white/[0.24] hover:bg-white/[0.11] disabled:opacity-40"
              disabled={busy}
              onClick={() =>
                askAi({
                  sessionId: sshSid,
                  prompt: `排查 Docker ${kind} 资源 ${current.name}（${isSshContext ? "远端 SSH Docker" : `context=${context}`}，状态 ${current.status || "—"}）。请用 docker_query 并行检查详情与日志，定位问题并给出建议。`,
                })
              }
            >
              <Bot size={13} aria-hidden="true" />问 AI
            </button>
            <button
              type="button"
              className="inline-flex items-center gap-1.5 rounded-lg border border-danger/25 bg-danger/10 px-2.5 py-1.5 text-xs text-danger transition-colors hover:border-danger/45 hover:bg-danger/15 disabled:opacity-40"
              disabled={busy || (kind === "containers" && current.status === "running")}
              onClick={() => setConfirm("remove")}
            >
              <Trash2 size={13} aria-hidden="true" />
              删除
            </button>
          </section>
        )}

        {current && kind === "containers" && inspectOpen && inventory && (
          <div className="conch-glass-card overflow-hidden rounded-lg">
            <DockerContainerDetails
              key={current.id}
              context={context}
              engine={inventory.engine}
              id={current.id}
              name={current.name}
              running={current.status === "running"}
              onClose={() => setInspectOpen(false)}
            />
          </div>
        )}

        <section aria-label="Docker 资源列表" className="conch-glass-card overflow-hidden rounded-lg">
          {filteredItems.length ? (
            <div className="overflow-x-auto">
              <table className="w-full table-fixed text-left text-xs" aria-label="Docker 资源列表">
                <thead>
                  <tr className="border-b border-white/[0.06] bg-white/[0.025] text-[11px] text-weak">
                    <th scope="col" className="w-[28%] px-4 py-2.5 font-medium">
                      名称
                    </th>
                    {kind === "containers" ? (
                      <>
                        <th scope="col" className="w-[16%] px-3 py-2.5 font-medium">
                          状态
                        </th>
                        <th scope="col" className="w-[32%] px-3 py-2.5 font-medium">
                          镜像
                        </th>
                        <th scope="col" className="hidden w-[24%] px-3 py-2.5 font-medium sm:table-cell">
                          端口
                        </th>
                      </>
                    ) : (
                      <>
                        <th scope="col" className="w-[32%] px-3 py-2.5 font-medium">
                          {kind === "images" ? "大小" : "驱动"}
                        </th>
                        <th scope="col" className="w-[40%] px-3 py-2.5 font-medium">
                          {kind === "images" ? "创建时间" : "范围"}
                        </th>
                      </>
                    )}
                  </tr>
                </thead>
                <tbody className="divide-y divide-white/[0.06]">
                  {filteredItems.map((row) => {
                    const uid = key(row);
                    const isSelected = selected === uid;
                    return (
                      <tr
                        key={uid}
                        data-selected={isSelected}
                        className={`cursor-pointer transition-colors ${isSelected ? "bg-white/[0.08]" : "hover:bg-white/[0.035]"}`}
                        onClick={(event) => {
                          if (busy || (event.target as HTMLElement).closest("button, a, input")) return;
                          event.currentTarget.querySelector("button")?.focus({ preventScroll: true });
                          setSelected(uid);
                        }}
                      >
                        <th
                          scope="row"
                          className={`truncate border-l-2 px-4 py-2.5 font-medium ${isSelected ? "border-neutral-100 text-white" : "border-transparent text-neutral-100"}`}
                        >
                          <button
                            type="button"
                            disabled={busy}
                            title={row.name}
                            aria-label={row.name}
                            aria-pressed={isSelected}
                            className="block max-w-full truncate text-left font-mono text-xs hover:text-white disabled:opacity-50"
                            onClick={(event) => {
                              event.currentTarget.focus({ preventScroll: true });
                              setSelected(uid);
                            }}
                          >
                            {row.name}
                          </button>
                        </th>
                        {kind === "containers" ? (
                          <>
                            <td className="px-3 py-2.5">
                              <DockerStatusBadge status={row.status} />
                            </td>
                            <td
                              className="truncate px-3 py-2.5 font-mono text-[11px] text-neutral-300"
                              title={row.summary}
                            >
                              {row.summary || "—"}
                            </td>
                            <td
                              className="hidden truncate px-3 py-2.5 font-mono text-[11px] text-weak sm:table-cell"
                              title={row.detail}
                            >
                              {row.detail || "—"}
                            </td>
                          </>
                        ) : (
                          <>
                            <td
                              className="truncate px-3 py-2.5 font-mono text-[11px] tabular-nums text-neutral-300"
                              title={row.summary}
                            >
                              {row.summary || "—"}
                            </td>
                            <td
                              className="truncate px-3 py-2.5 font-mono text-[11px] text-weak"
                              title={row.detail}
                            >
                              {row.detail || "—"}
                            </td>
                          </>
                        )}
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          ) : (
            <p role="status" className="px-5 py-10 text-center text-xs text-weak">
              {emptyMessage}
            </p>
          )}
        </section>
      </div>

      {dock?.kind === "logs" && (
        <DockerLiveLogsModal
          key={`${context}/${dock.id}`}
          context={context}
          containerId={dock.id}
          containerName={dock.name}
          isSshContext={isSshContext}
          sshSid={sshSid}
          onClose={() => setDock(undefined)}
        />
      )}
      {dock?.kind === "shell" && (
        <section
          className="flex h-[min(38vh,20rem)] shrink-0 flex-col border-t border-white/[0.08] bg-sidebar/95 backdrop-blur-md"
          aria-label="Docker 工具区"
        >
          <div className="conch-glass-header flex flex-wrap items-center gap-2 px-4 py-1.5">
            <span className="min-w-0 truncate font-mono text-xs font-medium text-neutral-100">
              {dock.name} · {isSshContext ? "SSH 远端容器 Shell" : "Shell"}
            </span>
            {isSshContext && (
              <Select
                aria-label="Docker Shell 解释器"
                className="!min-h-7 !py-0.5 font-mono text-[11px]"
                value={dockShell}
                options={DOCKER_SHELL_OPTIONS}
                onValueChange={setDockShell}
              />
            )}
            <button
              type="button"
              className="toolbar-button ml-auto"
              aria-label="关闭 Docker 工具"
              onClick={() => setDock(undefined)}
            >
              <X size={15} aria-hidden="true" />
            </button>
          </div>
          <ContainerTerminal key={`${context}/${dock.id}/${dockShell}`} prefix="docker" start={shell} />
        </section>
      )}

      {confirm && current && inventory && (
        <ConfirmDialog
          title={`${actions[confirm].label} Docker 资源`}
          message={`${prodPrefix}${activeContextLabel} / ${current.name}`}
          confirmLabel={actions[confirm].label}
          onCancel={() => setConfirm(undefined)}
          onConfirm={() => {
            setConfirm(undefined);
            void perform(async () => {
              await ipc.dockerAction(context, inventory.engine, kind, current.id, confirm);
              reload((value) => value + 1);
            });
          }}
        />
      )}
      {confirmPrune && inventory && (
        <ConfirmDialog
          title={`清理未使用的 Docker ${kinds.find((k) => k.id === kind)?.label ?? ""}`}
          message={`将在「${prodPrefix}${activeContextLabel}」上执行 prune，仅清理未使用的资源，不可恢复。`}
          confirmLabel="确认清理"
          onCancel={() => setConfirmPrune(false)}
          onConfirm={() => {
            setConfirmPrune(false);
            void perform(async () => {
              const out = await ipc.dockerPrune(context, inventory.engine, kind);
              pushToast("success", out.split("\n").pop() || "清理完成");
              reload((value) => value + 1);
            });
          }}
        />
      )}
      {confirmBuilderPrune && inventory && (
        <ConfirmDialog
          title="清理 Docker 构建缓存"
          message={`将在「${prodPrefix}${activeContextLabel}」上执行 docker builder prune -f，仅清理未使用的构建缓存，不影响运行中的容器与镜像。`}
          confirmLabel="确认清理"
          onCancel={() => setConfirmBuilderPrune(false)}
          onConfirm={() => {
            setConfirmBuilderPrune(false);
            void perform(async () => {
              const out = await ipc.dockerBuilderPrune(context, inventory.engine);
              pushToast("success", out.split("\n").filter(Boolean).pop() || "构建缓存已清理");
              reload((value) => value + 1);
            });
          }}
        />
      )}
      {runContainerOpen && context && (
        <DockerRunContainerDialog
          context={context}
          onClose={() => setRunContainerOpen(false)}
          onCreated={() => reload((v) => v + 1)}
        />
      )}
      {createVolumeOpen && context && (
        <DockerCreateVolumeDialog
          context={context}
          onClose={() => setCreateVolumeOpen(false)}
          onCreated={() => reload((v) => v + 1)}
        />
      )}
      {createNetworkOpen && context && (
        <DockerCreateNetworkDialog
          context={context}
          onClose={() => setCreateNetworkOpen(false)}
          onCreated={() => reload((v) => v + 1)}
        />
      )}
      {networkInspectName && context && (
        <DockerNetworkInspectModal
          context={context}
          name={networkInspectName}
          onClose={() => setNetworkInspectName(null)}
        />
      )}
      {imageHistoryTarget && context && (
        <DockerImageHistoryModal
          context={context}
          image={imageHistoryTarget}
          onClose={() => setImageHistoryTarget(null)}
        />
      )}
      {composeEditor && <ComposeEditorDialog context={context} onClose={() => setComposeEditor(false)} />}
    </div>
  );
}
