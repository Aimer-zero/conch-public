import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { CONCH_TERMINAL_CONTRAST, CONCH_TERMINAL_THEME } from "../../lib/terminalTheme";
import { ExternalLink, PanelRightOpen, Plug, ScrollText, TerminalSquare, X } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import {
  kubeWindowId,
  kubeWindowToolId,
  type KubeLiveLogPreferences,
  type KubeLogTransfer,
  type KubeTerminalHandoff,
  type KubeTerminalPacket,
  type SharedLogTime,
} from "../../lib/kubeWorkspace";
import { b64ToBytes } from "../../lib/base64";
import { registerTerminalResponses } from "../../lib/terminalResponses";
import { kubeLogRetryDelay, resumeKubeLogs, type KubeLogCursor } from "../../lib/kube";
import type { KubeNodeShellStatus, KubePod, KubeScope } from "../../lib/kube";
import { atLogEnd, KubernetesLogExport, KubernetesLogHistory } from "./KubernetesLogHistory";
import { Select } from "../Select";
import { KubernetesAggregateLogs, type PeerLogQuery } from "./KubernetesAggregateLogs";
import { KubernetesRowActions } from "./KubernetesRowActions";
import { KubernetesLogText, KubernetesTextFindControls, useKubernetesTextFind } from "./KubernetesTextFind";
import type { IncidentLogSelection } from "./KubernetesIncidentHandoff";

export const podToolNames = { shell: "Shell", attach: "Attach", logs: "实时日志", aggregate: "聚合日志" };
export type PodTool = keyof typeof podToolNames;
const POD_SHELL_OPTIONS = [
  { value: "/bin/sh", label: "/bin/sh" },
  { value: "/bin/bash", label: "/bin/bash" },
  { value: "/bin/ash", label: "/bin/ash" },
  { value: "/bin/zsh", label: "/bin/zsh" },
];
export type TerminalDock = {
  handoff?: KubeTerminalHandoff;
  onHandoff?: (error?: string) => void;
  onMove?: (sid: string, destination: string) => Promise<void>;
  moving?: boolean;
  shouldCloseTerminal?: () => boolean;
};
export function KubernetesToolDock({
  pod,
  scope,
  tool,
  shell,
  clusterName,
  around,
  onClose,
  initialView,
  launchTime,
  peerQuery,
  onView,
  onIncident,
  visible = true,
  ...terminalDock
}: {
  pod: KubePod;
  scope: KubeScope;
  tool: PodTool;
  shell?: string;
  clusterName: string;
  around?: string;
  onClose: () => void;
  initialView?: KubeLogTransfer["view"];
  onView?: (view: NonNullable<KubeLogTransfer["view"]>) => void;
  launchTime?: SharedLogTime;
  peerQuery?: PeerLogQuery;
  onIncident?: (query: IncidentLogSelection) => void;
  visible?: boolean;
} & TerminalDock) {
  return tool === "aggregate" ? (
    <KubernetesAggregateLogs
      visible={visible}
      scope={scope}
      target={pod}
      singlePod={pod}
      clusterName={clusterName}
      around={around}
      onClose={onClose}
      initialView={initialView && "mode" in initialView ? initialView : undefined}
      launchTime={launchTime}
      peerQuery={peerQuery}
      onView={onView}
      onIncident={onIncident && ((query, [source]) => onIncident({ ...query, container: source.container }))}
    />
  ) : (
    <SinglePodTool
      {...terminalDock}
      visible={visible}
      pod={pod}
      scope={scope}
      tool={tool}
      shell={shell}
      clusterName={clusterName}
      onClose={onClose}
      initialView={initialView && "history" in initialView ? initialView : undefined}
      onView={onView}
    />
  );
}

function SinglePodTool({
  pod,
  scope,
  tool,
  shell,
  clusterName,
  onClose,
  initialView,
  onView,
  visible,
  handoff,
  onHandoff,
  onMove,
  moving,
  shouldCloseTerminal,
}: {
  pod: KubePod;
  scope: KubeScope;
  tool: Exclude<PodTool, "aggregate">;
  shell?: string;
  clusterName: string;
  onClose: () => void;
  initialView?: KubeLiveLogPreferences;
  onView?: (view: KubeLiveLogPreferences) => void;
  visible: boolean;
} & TerminalDock) {
  const candidates = pod.containers.filter((item) => tool === "logs" || item.state === "running");
  const [container, setContainer] = useState(
    (
      candidates.find((item) => item.name === (handoff?.container ?? initialView?.container)) ??
      candidates.find((item) => item.kind === "app") ??
      candidates[0]
    )?.name ?? "",
  );
  const [execShell, setExecShell] = useState(shell || "/bin/sh");
  const [connect, setConnect] = useState(!!handoff || (initialView?.connected ?? tool === "logs"));
  const [transfer, setTransfer] = useState(handoff);
  const [sid, setSid] = useState<string>();
  const [moveError, setMoveError] = useState("");
  const title = podToolNames[tool];
  const destination = `${clusterName} / ${scope.namespace} / ${pod.name}`;
  const readOnly = tool === "attach" && !candidates.find((item) => item.name === container)?.stdin;
  useLayoutEffect(() => {
    if (tool !== "logs") onView?.({ container, query: "", connected: false, follow: false, history: false });
  }, [tool, container, onView]);
  return (
    <section aria-label="Pod 工具区" className="flex h-full min-h-0 flex-col bg-bg text-xs">
      <header className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-edge bg-sidebar px-3 py-1.5">
        <div className="flex min-w-0 flex-1 items-center gap-2" title={destination}>
          {tool === "shell" ? (
            <TerminalSquare size={15} className="shrink-0 text-accent" />
          ) : tool === "attach" ? (
            <Plug size={15} className="shrink-0 text-accent" />
          ) : (
            <ScrollText size={15} className="shrink-0 text-accent" />
          )}
          <span className="shrink-0 font-semibold">{title}</span>
          <span className="truncate text-weak">{destination}</span>
        </div>
        <Select
          aria-label="工具区容器"
          className="max-w-40"
          value={container}
          options={candidates.map(({ name }) => ({ label: name, value: name }))}
          onValueChange={(value) => {
            setContainer(value);
            setConnect(tool === "logs");
          }}
          disabled={!visible || (connect && tool !== "logs")}
        />
        {tool === "shell" && (
          <Select
            aria-label="Shell 解释器"
            className="max-w-32 font-mono"
            value={execShell}
            options={POD_SHELL_OPTIONS}
            onValueChange={setExecShell}
            disabled={!visible || connect}
          />
        )}
        {onMove && tool !== "logs" && (
          <TerminalMove
            disabled={!sid || !!moving}
            onChoose={(destination) => {
              if (!sid) return;
              setMoveError("");
              void onMove(sid, destination).catch((error: Error) => setMoveError(error.message));
            }}
          />
        )}
        <button
          className="toolbar-button"
          disabled={!container || moving}
          onClick={() => {
            setMoveError("");
            setTransfer(undefined);
            setConnect((value) => !value);
          }}
        >
          {tool === "logs" ? (connect ? "暂停" : "继续") : connect ? "断开" : `连接 ${title}`}
        </button>
        <button className="toolbar-button" aria-label="关闭工具区" onClick={onClose}>
          <X size={14} />
        </button>
      </header>
      {moveError && (
        <p role="alert" className="shrink-0 break-words border-b border-edge px-3 py-1.5 text-danger">
          {moveError}
        </p>
      )}
      {!container ? (
        <p className="p-3 text-weak">没有可用容器。</p>
      ) : tool === "logs" ? (
        <LiveLogs
          scope={scope}
          pod={pod}
          container={container}
          connect={connect}
          initialView={initialView}
          onView={onView}
        />
      ) : connect ? (
        <PodTerminal
          scope={scope}
          pod={pod}
          container={container}
          mode={tool}
          shell={tool === "shell" ? execShell : undefined}
          readOnly={readOnly}
          handoff={transfer}
          onHandoff={onHandoff}
          onSession={setSid}
          shouldCloseTerminal={shouldCloseTerminal}
        />
      ) : (
        <p className="p-3 text-weak">
          {tool === "attach"
            ? readOnly
              ? "连接现有容器进程，当前容器未开放标准输入。"
              : "连接现有容器进程，输入会发送给该进程。"
            : `连接后在所选容器运行 ${execShell}。`}
        </p>
      )}
    </section>
  );
}

export function TerminalMove({
  disabled,
  onChoose,
}: {
  disabled: boolean;
  onChoose: (destination: string) => void;
}) {
  const [windows, setWindows] = useState<Awaited<ReturnType<typeof ipc.kubeWindowDestinations>>>();
  const [unavailable, setUnavailable] = useState(false);
  const latest = useRef(0);
  function load() {
    const request = ++latest.current;
    setWindows(undefined);
    setUnavailable(false);
    void ipc
      .kubeWindowDestinations()
      .then((value) => {
        if (latest.current === request) setWindows(value);
      })
      .catch(() => {
        if (latest.current === request) setUnavailable(true);
      });
  }
  return (
    <KubernetesRowActions
      name="移动终端"
      toolbar={{ icon: ExternalLink, onOpen: load }}
      disabled={disabled}
      actions={[
        ...(kubeWindowId()
          ? [{ label: "移回主窗口", icon: PanelRightOpen, run: () => onChoose("main") }]
          : []),
        { label: "移至新独立窗口", icon: ExternalLink, run: () => onChoose("new") },
        ...(windows ?? []).map(({ label, workspace }) => ({
          label: workspace ? `窗口 ${label.slice(10, 16)} · ${workspace}` : `独立窗口 ${label.slice(10, 16)}`,
          icon: PanelRightOpen,
          run: () => onChoose(label),
        })),
        ...(!windows
          ? [
              {
                label: unavailable ? "无法读取已打开的窗口" : "正在读取已打开的窗口…",
                icon: PanelRightOpen,
                disabled: true,
                run: () => {},
              },
            ]
          : []),
      ]}
    />
  );
}

const liveLogSize = 512 * 1024;

function LiveLogs({
  scope,
  pod,
  container,
  connect,
  initialView,
  onView,
}: {
  scope: KubeScope;
  pod: KubePod;
  container: string;
  connect: boolean;
  initialView?: KubeLiveLogPreferences;
  onView?: (view: KubeLiveLogPreferences) => void;
}) {
  const { t } = useI18n();
  const [lines, setLines] = useState("");
  const [query, setQuery] = useState(initialView?.query ?? "");
  const [status, setStatus] = useState("");
  const [history, setHistory] = useState(initialView?.history ?? false);
  const [follow, setFollow] = useState(initialView?.follow ?? true);
  const [previousLogs, setPreviousLogs] = useState(false);
  const [showTimestamps, setShowTimestamps] = useState(true);
  const [wrapLines, setWrapLines] = useState(false);
  useLayoutEffect(() => {
    onView?.({ container, query, connected: connect, history, follow });
  }, [onView, container, query, connect, history, follow]);
  const output = useRef<HTMLPreElement>(null);
  const complete = useRef("");
  const cursor = useRef<KubeLogCursor>({ messages: new Map() });
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid } = pod;
  useLayoutEffect(() => {
    complete.current = "";
    cursor.current = { messages: new Map() };
    setLines("");
    setStatus("");
  }, [context, namespace, profile, connectionId, uid, container]);
  useLayoutEffect(() => {
    if (!connect) {
      setLines(complete.current);
      setStatus("");
      return;
    }
    let active = true;
    let current: string | undefined;
    let timer: ReturnType<typeof setTimeout>;
    let failures = 0;
    setStatus("正在连接日志…");
    function start() {
      const id = kubeWindowToolId("kube-log-");
      current = id;
      const decoder = new TextDecoder();
      const resume = resumeKubeLogs(cursor.current);
      let carry = "";
      let clipped = false;
      function receive(text: string) {
        const parts = (carry + text).split("\n");
        carry = parts.pop()!;
        const accepted: string[] = [];
        for (const line of parts) {
          const space = line.indexOf(" ");
          const acceptedLine =
            clipped || space <= 0 || resume.accept(line.slice(0, space), line.slice(space + 1));
          clipped = false;
          if (acceptedLine) accepted.push(line + "\n");
        }
        if (carry.length > liveLogSize) {
          carry = carry.slice(-liveLogSize);
          clipped = true;
        }
        if (accepted.length) complete.current = (complete.current + accepted.join("")).slice(-liveLogSize);
        setLines((complete.current + (resume.catchingUp ? "" : carry)).slice(-liveLogSize));
      }
      function failed(reason: string) {
        if (!active || current !== id) return;
        current = undefined;
        setLines(complete.current);
        const delay = kubeLogRetryDelay(reason, failures);
        if (delay === undefined) {
          setStatus(reason);
          return;
        }
        failures++;
        setStatus(`正在重连日志… ${reason}`);
        timer = setTimeout(start, delay);
      }
      void ipc
        .kubeFollowLogs(
          { context, namespace, ...(profile ? { profile } : {}), ...(connectionId ? { connectionId } : {}) },
          { name, uid },
          container,
          id,
          (chunk) => {
            if (!active || current !== id) return;
            if (chunk.data) {
              receive(decoder.decode(b64ToBytes(chunk.data), { stream: true }));
              failures = 0;
              setStatus("");
            }
            if (chunk.ended) {
              if (chunk.error) {
                failed(chunk.error);
                return;
              }
              const tail = decoder.decode();
              if (tail || carry) receive(tail + "\n");
              current = undefined;
              setStatus("日志流已结束。");
            }
          },
          resume.since,
        )
        .then(() => {
          if (!active || current !== id) return ipc.kubeStopLogs(id);
          setStatus((value) => (value === "正在连接日志…" ? "等待日志…" : value));
        })
        .catch((reason) => failed(String(reason)));
    }
    start();
    return () => {
      active = false;
      clearTimeout(timer);
      if (current) void ipc.kubeStopLogs(current).catch(() => {});
    };
  }, [connect, context, namespace, profile, connectionId, name, uid, container]);
  const shown = useMemo(() => {
    const rawLines = lines ? lines.split("\n") : [];
    const formatted = showTimestamps
      ? rawLines
      : rawLines.map((line) =>
          line.replace(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})\s+/, ""),
        );
    const keyword = query.toLowerCase();
    return keyword
      ? formatted.filter((line) => line.toLowerCase().includes(keyword)).join("\n")
      : formatted.join("\n");
  }, [lines, query, showTimestamps]);
  const find = useKubernetesTextFind(shown);
  useLayoutEffect(() => {
    if (follow && !query && !find.open && output.current)
      output.current.scrollTop = output.current.scrollHeight;
  }, [lines, follow, query, history, find.open]);
  return (
    <>
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-edge px-3 py-1.5">
        {!history && (
          <>
            <input
              type="search"
              aria-label="搜索实时日志"
              placeholder="筛选日志"
              className="min-w-0 rounded border border-edge bg-raised px-2 py-1"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
            <label className="flex items-center gap-1.5">
              <input
                type="checkbox"
                disabled={find.open}
                checked={follow && !find.open}
                onChange={(event) => setFollow(event.target.checked)}
              />
              跟随末尾
            </label>
            <label className="flex items-center gap-1.5">
              <input
                type="checkbox"
                checked={showTimestamps}
                onChange={(event) => setShowTimestamps(event.target.checked)}
              />
              {t("kubeLogs.timestamps")}
            </label>
            <label className="flex items-center gap-1.5">
              <input
                type="checkbox"
                checked={wrapLines}
                onChange={(event) => setWrapLines(event.target.checked)}
              />
              {t("kubeLogs.wrap")}
            </label>
            <button
              type="button"
              className="toolbar-button"
              onClick={() => {
                complete.current = "";
                setLines("");
              }}
            >
              {t("kubeLogs.clear")}
            </button>
            <KubernetesLogExport key={container} content={shown} target={name} container={container} />
          </>
        )}
        <button
          className="toolbar-button"
          aria-pressed={history && !previousLogs}
          onClick={() => {
            if (history && !previousLogs) setHistory(false);
            else {
              setPreviousLogs(false);
              setHistory(true);
            }
          }}
        >
          {history && !previousLogs ? t("kubeLogs.backToLive") : t("kubeLogs.history")}
        </button>
        <button
          className="toolbar-button"
          aria-pressed={history && previousLogs}
          title={t("kubeLogs.previousTitle")}
          onClick={() => {
            if (history && previousLogs) {
              setHistory(false);
              setPreviousLogs(false);
            } else {
              setPreviousLogs(true);
              setHistory(true);
            }
          }}
        >
          {t("kubeLogs.previous")}
        </button>
        {status && (
          <span role="status" className="min-w-0 truncate text-weak" title={status}>
            {status}
          </span>
        )}
      </div>
      {history ? (
        <div className="min-h-0 flex-1 overflow-auto px-3">
          <KubernetesLogHistory
            key={`${container}:${previousLogs ? "prev" : "curr"}`}
            scope={scope}
            target={{ name, uid }}
            container={container}
            previous={previousLogs}
            before={previousLogs ? undefined : lines.split(" ", 1)[0]}
            defaultOpen
          />
        </div>
      ) : (
        <KubernetesLogText
          ref={output}
          aria-label="实时日志内容"
          tabIndex={0}
          controls={<KubernetesTextFindControls find={find} label="查找日志" />}
          onKeyDown={find.onKeyDown}
          onScroll={(event) => {
            if (!query && !find.open && event.currentTarget.clientHeight)
              setFollow(atLogEnd(event.currentTarget));
          }}
          className={`min-h-0 flex-1 overflow-auto px-3 py-2 font-mono leading-5 select-text ${wrapLines ? "whitespace-pre-wrap break-all" : "whitespace-pre"}`}
        >
          {shown ? find.highlight(shown) : query ? "没有匹配的日志。" : ""}
        </KubernetesLogText>
      )}
    </>
  );
}

type TerminalConnection = {
  handoff?: KubeTerminalHandoff;
  onHandoff?: (error?: string) => void;
  onSession?: (sid?: string) => void;
  shouldCloseTerminal?: () => boolean;
};
function PodTerminal({
  scope,
  pod,
  container,
  mode,
  shell,
  readOnly,
  ...connection
}: {
  scope: KubeScope;
  pod: KubePod;
  container: string;
  mode: "shell" | "attach";
  shell?: string;
  readOnly: boolean;
} & TerminalConnection) {
  const { context, namespace, profile, connectionId } = scope;
  const { name, uid } = pod;
  const start = useCallback(
    (sid: string) => {
      const reqScope = {
        context,
        namespace,
        ...(profile ? { profile } : {}),
        ...(connectionId ? { connectionId } : {}),
      };
      return shell && shell !== "/bin/sh"
        ? ipc.kubeShell(reqScope, { name, uid }, container, sid, mode, shell)
        : ipc.kubeShell(reqScope, { name, uid }, container, sid, mode);
    },
    [context, namespace, profile, connectionId, name, uid, container, mode, shell],
  );
  return <ContainerTerminal prefix="kube" start={start} readOnly={readOnly} {...connection} />;
}

export function ContainerTerminal({
  prefix,
  start,
  label = "容器终端",
  readOnly = false,
  handoff,
  onSession,
  onHandoff,
  shouldCloseTerminal,
  onExit,
  onStartError,
  onNodeShellStatus,
}: {
  prefix: "kube" | "docker" | "aws-sso" | "aws-role" | "azure-sp";
  start: (sid: string) => Promise<void>;
  readOnly?: boolean;
  label?: string;
  onExit?: (code: number | null) => void;
  onStartError?: (reason: string) => void;
  onNodeShellStatus?: (status: KubeNodeShellStatus) => void;
} & TerminalConnection) {
  const root = useRef<HTMLDivElement>(null);
  const azure = prefix === "azure-sp";
  const wizard = azure || prefix === "aws-sso" || prefix === "aws-role";
  const connecting = azure
    ? "正在打开 Azure CLI 验证终端…"
    : wizard
      ? "正在打开 AWS CLI 向导…"
      : label === "容器终端"
        ? "正在连接容器…"
        : `正在连接${label}…`;
  const [status, setStatus] = useState(connecting);
  const callbacks = useRef({
    onSession,
    onHandoff,
    shouldCloseTerminal,
    onExit,
    onStartError,
    onNodeShellStatus,
  });
  callbacks.current = { onSession, onHandoff, shouldCloseTerminal, onExit, onStartError, onNodeShellStatus };
  useEffect(() => {
    if (!root.current) return;
    const element = root.current;
    const trigger = document.activeElement;
    let active = true;
    let opened = false;
    let starting = false;
    let adopted = false;
    let replayDone: (() => void) | undefined;
    let buffered: KubeTerminalPacket[] | undefined = handoff ? [] : undefined;
    setStatus(connecting);
    const sid = handoff?.sid ?? kubeWindowToolId(`${prefix}-shell-`);
    const terminal = new Terminal({
      disableStdin: readOnly,
      fontFamily: "'JetBrains Mono', 'SF Mono', Menlo, monospace",
      fontSize: 12,
      cursorBlink: true,
      scrollback: 3000,
      minimumContrastRatio: CONCH_TERMINAL_CONTRAST,
      theme: CONCH_TERMINAL_THEME,
    });
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(element);
    const resize = () => {
      if (!active || element.closest("[hidden]")) return;
      fit.fit();
      if (opened) void ipc.ptyResize(sid, terminal.cols, terminal.rows).catch(() => {});
    };
    const observer = new ResizeObserver(resize);
    observer.observe(element);
    const writeInput = (data: string) => {
      if (opened)
        void ipc.ptyWrite(sid, data).catch((reason) => {
          if (active) setStatus(String(reason));
        });
    };
    const responses = registerTerminalResponses(terminal, writeInput);
    const input = terminal.onData(writeInput);
    const listeners: UnlistenFn[] = [];
    async function register<T>(event: string, receive: (value: T) => void, broadcast = false) {
      const windowId = kubeWindowId();
      const target =
        prefix === "docker" || broadcast ? undefined : windowId ? `kube-view-${windowId}` : "main";
      const remove = await listen<T>(
        event,
        (packet) => {
          if (active) receive(packet.payload);
        },
        target ? { target } : undefined,
      );
      if (active) listeners.push(remove);
      else remove();
    }
    let exited = false;
    let writeInFlight = false;
    const pendingChunks: Uint8Array[] = [];
    let pendingBytes = 0;
    let pendingEpoch = 0;
    let pendingEnd = 0;
    let writeRaf: number | undefined;
    let writeFallback: ReturnType<typeof setTimeout> | undefined;
    function flushWrites() {
      if (writeRaf !== undefined) {
        cancelAnimationFrame(writeRaf);
        writeRaf = undefined;
      }
      if (writeFallback !== undefined) {
        clearTimeout(writeFallback);
        writeFallback = undefined;
      }
      if (!active || pendingChunks.length === 0) {
        pendingChunks.length = 0;
        pendingBytes = 0;
        return;
      }
      let merged: Uint8Array;
      if (pendingChunks.length === 1) {
        merged = pendingChunks[0];
      } else {
        merged = new Uint8Array(pendingBytes);
        let offset = 0;
        for (let i = 0; i < pendingChunks.length; i++) {
          merged.set(pendingChunks[i], offset);
          offset += pendingChunks[i].length;
        }
      }
      const ackEpoch = pendingEpoch;
      const ackEnd = pendingEnd;
      pendingChunks.length = 0;
      pendingBytes = 0;
      pendingEnd = 0;
      writeInFlight = true;
      terminal.write(merged, () => {
        writeInFlight = false;
        void ipc.ptyAck(sid, ackEpoch, ackEnd).catch(() => {});
        if (pendingBytes >= 64 * 1024) flushWrites();
      });
    }
    function write(packet: KubeTerminalPacket) {
      const bytes = b64ToBytes(packet.data);
      if (!writeInFlight && pendingChunks.length === 0) {
        writeInFlight = true;
        terminal.write(bytes, () => {
          writeInFlight = false;
          void ipc.ptyAck(sid, packet.epoch, packet.end).catch(() => {});
          if (pendingBytes >= 64 * 1024) flushWrites();
        });
        return;
      }
      if (pendingChunks.length > 0 && pendingEpoch !== packet.epoch) {
        flushWrites();
      }
      pendingChunks.push(bytes);
      pendingBytes += bytes.length;
      pendingEpoch = packet.epoch;
      if (packet.end > pendingEnd) pendingEnd = packet.end;
      if (pendingBytes >= 64 * 1024) {
        flushWrites();
        return;
      }
      if (writeRaf === undefined) {
        writeRaf = requestAnimationFrame(flushWrites);
      }
      if (document.hidden && writeFallback === undefined) {
        writeFallback = setTimeout(flushWrites, 32);
      }
    }
    void (async () => {
      try {
        if (callbacks.current.onNodeShellStatus)
          await register<KubeNodeShellStatus>(
            `node-shell://${sid}`,
            (status) => callbacks.current.onNodeShellStatus?.(status),
            true,
          );
        await register<KubeTerminalPacket>(`term://${sid}`, (packet) => {
          if (buffered) buffered.push(packet);
          else write(packet);
        });
        await register<{ code?: number | null } | null>(`exit://${sid}`, (payload) => {
          exited = true;
          opened = false;
          callbacks.current.onSession?.();
          setStatus(wizard ? "" : `${label}连接已结束。`);
          callbacks.current.onExit?.(payload?.code ?? null);
        });
        if (!active) return;
        starting = true;
        if (handoff) {
          const replay = await ipc.kubeWindowTakeTerminal(handoff.id);
          adopted = true;
          if (active) {
            if (replay.clipped) terminal.write("[仅保留最近的终端输出]\r\n");
            await new Promise<void>((resolve) => {
              replayDone = resolve;
              terminal.write(b64ToBytes(replay.data), resolve);
            });
            replayDone = undefined;
            if (!active) return;
            void ipc.ptyAck(sid, replay.epoch, replay.end).catch(() => {});
            const output = buffered!;
            buffered = undefined;
            output.filter((packet) => packet.end > replay.end).forEach(write);
          }
        } else await start(sid);
        starting = false;
        if (!active) {
          await ipc.sessionClose(sid);
          return;
        }
        if (handoff) callbacks.current.onHandoff?.();
        if (!exited) {
          opened = true;
          callbacks.current.onSession?.(sid);
          setStatus("");
          resize();
          if (
            !element.closest("[hidden]") &&
            (document.activeElement === trigger || element.contains(document.activeElement))
          ) {
            terminal.focus();
          }
        }
      } catch (reason) {
        starting = false;
        if (handoff && !adopted) callbacks.current.onHandoff?.(String(reason));
        if (active) {
          setStatus(String(reason));
          callbacks.current.onStartError?.(String(reason));
        }
      }
    })();
    return () => {
      active = false;
      if (writeRaf !== undefined) cancelAnimationFrame(writeRaf);
      if (writeFallback !== undefined) clearTimeout(writeFallback);
      pendingChunks.length = 0;
      observer.disconnect();
      responses.dispose();
      input.dispose();
      listeners.forEach((remove) => remove());
      terminal.dispose();
      replayDone?.();
      callbacks.current.onSession?.();
      const shouldClose = callbacks.current.shouldCloseTerminal?.() !== false;
      if ((opened || adopted || (!handoff && prefix === "kube" && starting)) && shouldClose) {
        void ipc.sessionClose(sid).catch(() => {});
      }
    };
  }, [prefix, start, readOnly, handoff, connecting, wizard, label]);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {status && (
        <p role="status" className="shrink-0 break-words px-3 py-1.5 text-weak">
          {status}
        </p>
      )}
      <div
        ref={root}
        className="min-h-0 flex-1 overflow-hidden px-2 py-1"
        aria-label={
          azure
            ? "Azure 服务主体验证终端"
            : prefix === "aws-sso"
              ? "AWS SSO 配置终端"
              : prefix === "aws-role"
                ? "AWS IAM 角色验证终端"
                : label
        }
      />
    </div>
  );
}
