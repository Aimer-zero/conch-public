import { memo, useCallback, useEffect, useState } from "react";
import { Activity, Bot, Folder, Link2, RefreshCw, TerminalSquare, X } from "lucide-react";
import { getHostColor, HOST_COLOR_EVENT, HOST_COLOR_META } from "../../lib/hostTags";
import { getHostEnv, HOST_ENV_EVENT, HOST_ENV_META } from "../../lib/pasteGuard";
import { BROADCAST_GROUP_META, useBroadcastStore } from "../../lib/broadcastInput";
import { ipc } from "../../lib/ipc";
import { formatShortcutDisplay, getEffectiveShortcut, SHORTCUTS_CHANGED_EVENT } from "../../lib/shortcuts";
import { resolveJumpChain } from "../../lib/sshChain";
import { isSftpCapableTab } from "../../lib/sessionCapabilities";
import type { Host } from "../../lib/types";
import { useI18nStore } from "../../lib/i18n";
import {
  keepsPersistentTabOnClose,
  tabConnectedUsername,
  useSessionStore,
  type Tab,
} from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import { JumpServerAccess } from "./JumpServerAccess";

export interface WorkspaceBarProps {
  tab: Tab;
  host?: Host;
  hosts?: Host[];
  filesOpen: boolean;
  monitorOpen: boolean;
  isSplit?: boolean;
  isActive?: boolean;
  onFiles: () => void;
  onMonitor: () => void;
  onReconnect: () => void;
  onToolsTarget: (id: string, node: HTMLDivElement | null) => void;
}

export const WorkspaceBar = memo(function WorkspaceBar({
  tab,
  host,
  hosts,
  filesOpen,
  monitorOpen,
  isSplit,
  isActive,
  onFiles,
  onMonitor,
  onReconnect,
  onToolsTarget,
}: WorkspaceBarProps) {
  const setView = useSessionStore((s) => s.setView);
  const t = useI18nStore((s) => s.t);
  const broadcastGroup = useBroadcastStore((s) => s.groupByTab[tab.id] ?? null);
  const broadcastMeta = broadcastGroup ? BROADCAST_GROUP_META[broadcastGroup] : null;
  const proto = tab.protocol ?? host?.protocol ?? "ssh";
  const isStreamProto = proto === "telnet" || proto === "serial" || proto === "jumpserver";
  const monitoringDisabled = Boolean(tab.disableMonitoring || host?.disable_monitoring || isStreamProto);
  const agentOpen = tab.view === "agent";
  const [, setTagTick] = useState(0);
  useEffect(() => {
    const sync = () => setTagTick((n) => n + 1);
    window.addEventListener(HOST_ENV_EVENT, sync);
    window.addEventListener(HOST_COLOR_EVENT, sync);
    return () => {
      window.removeEventListener(HOST_ENV_EVENT, sync);
      window.removeEventListener(HOST_COLOR_EVENT, sync);
    };
  }, []);
  const toolsRef = useCallback(
    (node: HTMLDivElement | null) => onToolsTarget(tab.id, node),
    [tab.id, onToolsTarget],
  );
  const statusRef = useCallback(
    (node: HTMLDivElement | null) => onToolsTarget(`status:${tab.id}`, node),
    [tab.id, onToolsTarget],
  );
  let jumpLabel = "";
  if (host?.jump_host_id && hosts?.length) {
    try {
      jumpLabel = resolveJumpChain(host, hosts).pathLabel;
    } catch {
      /* ignore cycle in badge */
    }
  }
  const env = tab.kind === "ssh" ? getHostEnv(tab.hostId) : "";
  const envMeta = env ? HOST_ENV_META[env] : null;
  const color = tab.kind === "ssh" ? getHostColor(tab.hostId) : "";
  const colorMeta = color ? HOST_COLOR_META[color] : null;
  const connectedUser = tab.kind === "ssh" ? tabConnectedUsername(tab, host) : undefined;
  const displayUser = connectedUser ?? host?.username;
  const hostUserChanged =
    tab.kind === "ssh" &&
    !tab.quick &&
    !isStreamProto &&
    tab.status === "open" &&
    !!host?.username &&
    !!connectedUser &&
    connectedUser !== host.username;
  const shellUserSwitched =
    tab.kind === "ssh" &&
    !isStreamProto &&
    tab.status === "open" &&
    !tab.singlePty &&
    tab.transport !== "mosh" &&
    Boolean(
      tab.followShell ||
        tab.shellIdentityChanged ||
        (tab.shellPromptUser && displayUser && tab.shellPromptUser !== displayUser),
    );
  const [followBusy, setFollowBusy] = useState(false);
  const [toggleAgentShortcut, setToggleAgentShortcut] = useState(() =>
    formatShortcutDisplay(getEffectiveShortcut("toggleAgent")),
  );
  useEffect(() => {
    const refreshShortcut = () =>
      setToggleAgentShortcut(formatShortcutDisplay(getEffectiveShortcut("toggleAgent")));
    window.addEventListener(SHORTCUTS_CHANGED_EVENT, refreshShortcut);
    return () => window.removeEventListener(SHORTCUTS_CHANGED_EVENT, refreshShortcut);
  }, []);
  const toggleFollowShell = async () => {
    if (followBusy) return;
    setFollowBusy(true);
    try {
      const next = !tab.followShell;
      const effective = await ipc.sessionSetFollowShell(tab.sessionId, next);
      useSessionStore.getState().updateTab(tab.id, { followShell: effective });
    } catch (e) {
      useToastStore.getState().push("error", e instanceof Error ? e.message : String(e));
    } finally {
      setFollowBusy(false);
    }
  };
  const dimmed = !!isSplit && !isActive;
  const modeSwitch = (
    <div className="inline-flex shrink-0 items-center gap-0.5 rounded-md bg-white/[0.04] p-0.5">
      <button
        type="button"
        className={`toolbar-button rounded px-2 text-[11px] ${isSplit ? "py-0.5" : "py-0.5 px-2.5 text-[11.5px]"}`}
        aria-pressed={!agentOpen}
        aria-label="Shell"
        onClick={() => setView(tab.id, "shell")}
        title={`Shell · ${toggleAgentShortcut}`}
      >
        <TerminalSquare size={12} aria-hidden="true" />
        <span className="mode-label">Shell</span>
      </button>
      <button
        type="button"
        className={`toolbar-button rounded px-2 text-[11px] ${isSplit ? "py-0.5" : "py-0.5 px-2.5 text-[11.5px]"}`}
        aria-pressed={agentOpen}
        aria-label="Agent"
        aria-description={t("shell.agentInTerminal")}
        onClick={() => setView(tab.id, "agent")}
        title={`${t("shell.agentInTerminal")} · ${toggleAgentShortcut}`}
      >
        <Bot size={12} aria-hidden="true" />
        <span className="mode-label">Agent</span>
      </button>
    </div>
  );
  return (
    <div
      className={`workspace-bar relative z-40 shrink-0 items-center gap-2 border-b border-white/[0.06] transition-opacity ${isSplit ? "flex justify-between min-h-8 h-8 px-2.5" : "grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] min-h-9 h-9 px-3"} ${isSplit && isActive ? "bg-white/[0.035]" : "bg-transparent"} ${dimmed ? "opacity-50 hover:opacity-85" : ""}`}
    >
      <div className="flex min-w-0 items-center gap-2 overflow-hidden">
        <span
          className={`h-1.5 w-1.5 shrink-0 rounded-full ${tab.status === "open" ? (dimmed ? "bg-ok/60" : "bg-ok") : "bg-warn"}`}
        />
        {colorMeta && (
          <span
            className={`inline-flex shrink-0 items-center gap-1 rounded-full px-1.5 py-0.5 text-[9px] font-medium leading-3.5 ${colorMeta.badgeClass}`}
            title={t("shell.colorMarker", { label: colorMeta.label })}
          >
            <span className={`h-1.5 w-1.5 rounded-full ${colorMeta.swatchClass}`} />
            {!isSplit && <span>{colorMeta.label}</span>}
          </span>
        )}
        {envMeta && (
          <span
            className={`shrink-0 rounded px-1.5 py-0.5 font-mono text-[9px] font-medium leading-3.5 ${envMeta.badgeClass}`}
            title={envMeta.title}
          >
            {envMeta.label}
          </span>
        )}
        {(isSplit || tab.kind !== "local") && (
          <span
            className={`min-w-0 truncate text-xs font-medium ${isSplit && isActive ? "text-neutral-100" : "text-neutral-200"}`}
            title={host ? `${displayUser}@${host.host}:${host.port}` : tab.title}
          >
            {host ? `${displayUser}@${tab.quick ? host.host : host.alias}` : tab.title}
          </span>
        )}
        {!isSplit && host && (
          <span className="workspace-meta truncate font-mono text-[10px] text-weak">
            {`${host.host}:${host.port}`}
          </span>
        )}
        {hostUserChanged && host && (
          <button
            type="button"
            className="inline-flex shrink-0 items-center gap-1 rounded border border-warn/35 bg-warn/10 px-1.5 py-0.5 text-[10px] font-medium text-warn transition hover:bg-warn/20"
            title={t("shell.reconnectAsUserTitle", { from: connectedUser ?? "", to: host.username })}
            onClick={() => void useSessionStore.getState().reconnectTabWithHost(tab.id, host)}
          >
            <RefreshCw size={10} aria-hidden="true" />
            <span>{t("shell.reconnectAsUser", { user: host.username })}</span>
          </button>
        )}
        {shellUserSwitched && (
          <button
            type="button"
            disabled={followBusy}
            aria-pressed={!!tab.followShell}
            className={`inline-flex shrink-0 items-center gap-1 rounded border px-1.5 py-0.5 text-[10px] font-medium transition ${
              tab.followShell
                ? "border-ok/35 bg-ok/15 text-ok hover:bg-ok/25"
                : "border-warn/35 bg-warn/10 text-warn hover:bg-warn/20"
            }`}
            title={
              tab.followShell
                ? t("shell.followShellOnTitle", { user: tab.shellPromptUser || displayUser || "shell" })
                : t("shell.followShellOffTitle", {
                    from: displayUser ?? "",
                    to: tab.shellPromptUser || "shell",
                  })
            }
            onClick={() => void toggleFollowShell()}
          >
            <Link2 size={10} aria-hidden="true" />
            <span>
              {tab.followShell
                ? tab.shellPromptUser
                  ? t("shell.followShellOnUser", { user: tab.shellPromptUser })
                  : t("shell.followShellOn")
                : tab.shellPromptUser
                  ? t("shell.followShellOffUser", { user: tab.shellPromptUser })
                  : t("shell.followShellOff")}
            </span>
          </button>
        )}
        {tab.persistent && (
          <span
            className="shrink-0 rounded-full border border-ok/35 bg-ok/15 px-1.5 py-0.5 font-mono text-[10px] font-medium text-ok"
            title={t("shell.tmuxSession", { name: tab.persistent })}
          >
            tmux
          </span>
        )}
        {isStreamProto && (
          <span className="shrink-0 rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[9.5px] uppercase text-neutral-300">
            {proto}
          </span>
        )}
        {broadcastMeta && (
          <span
            className={`inline-flex shrink-0 items-center gap-1 rounded border px-1.5 py-0.5 font-mono text-[9.5px] font-semibold ${broadcastMeta.badgeClass}`}
            title={`${t("shellParity.broadcastGroup")} ${broadcastMeta.label}`}
          >
            <span className={`h-1.5 w-1.5 rounded-full ${broadcastMeta.dotClass}`} />
            {broadcastMeta.label}
          </span>
        )}
        {jumpLabel && (
          <span
            className="hidden truncate rounded border border-edge/80 bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak xl:inline-block"
            title={t("shell.jumpChain", { chain: jumpLabel })}
          >
            {jumpLabel}
          </span>
        )}
        <span className="sr-only">
          ● {t(`status.${tab.status}`)}
          {tab.persistent ? " · tmux" : ""}
        </span>
        {isSplit && (
          <>
            <span aria-hidden="true" className="mx-0.5 h-3 w-px shrink-0 bg-white/[0.08]" />
            {modeSwitch}
          </>
        )}
        <div ref={statusRef} className="session-status-tools" aria-label={t("shell.sessionStatus")} />
      </div>
      {!isSplit && <div className="justify-self-center">{modeSwitch}</div>}
      <div className={`flex shrink-0 items-center gap-0.5 ${!isSplit ? "justify-self-end" : ""}`}>
        {(tab.status === "closed" || tab.status === "failed") && (
          <button
            type="button"
            className="toolbar-button"
            disabled={!!tab.restoreIssue}
            title={tab.restoreIssue}
            onClick={onReconnect}
          >
            {t("shell.reconnect")}
          </button>
        )}
        {proto === "jumpserver" && tab.status === "open" && (
          <JumpServerAccess key={tab.sessionId} sid={tab.sessionId} title={tab.title} />
        )}
        {isSftpCapableTab(tab) && (
          <button
            type="button"
            className="toolbar-button"
            aria-label={t("shell.sftpFiles")}
            aria-pressed={filesOpen}
            disabled={tab.status !== "open" && !filesOpen}
            onClick={onFiles}
            title={t("shell.sftpFiles")}
          >
            <Folder size={13} />
            <span className="toolbar-label">{t("shell.files")}</span>
          </button>
        )}
        {!monitoringDisabled && (
          <button
            type="button"
            className="toolbar-button"
            aria-label={t("shell.hostStatus")}
            aria-pressed={monitorOpen}
            disabled={tab.status !== "open" && !monitorOpen}
            onClick={onMonitor}
            title={t("shell.hostStatus")}
          >
            <Activity size={13} />
            <span className="toolbar-label">{t("shell.hostStatus")}</span>
          </button>
        )}
        <div
          ref={toolsRef}
          className="relative flex shrink-0 items-center gap-0.5"
          aria-label={t("shell.sessionTools")}
        />
        <button
          type="button"
          className="toolbar-button hover:text-danger"
          aria-label={t("shell.closePane", { title: tab.title })}
          title={
            keepsPersistentTabOnClose(tab) ? t("shell.disconnectKeepPersistent") : t("shell.closePaneTitle")
          }
          onClick={() => void useSessionStore.getState().closeTab(tab.id)}
        >
          <X size={13} />
        </button>
      </div>
    </div>
  );
});
