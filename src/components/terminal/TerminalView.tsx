import { lazy, memo, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Terminal, type IMarker } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebglAddon } from "@xterm/addon-webgl";
import { listen } from "@tauri-apps/api/event";
import { registerTerminalResponses } from "../../lib/terminalResponses";
import {
  readLastTerminalDirectory,
  registerTerminalContext,
  registerOsc52Handler,
  trackShellDirectory,
  terminalPromptLine,
  terminalSelection,
  resumeDirectoryCommand,
} from "../../lib/terminalContext";
import { ipc } from "../../lib/ipc";
import { diagnostic } from "../../lib/diagnostics";
import { b64ToBytes } from "../../lib/base64";
import { clearTerminalReady, markTerminalReady } from "../../lib/terminalReady";
import { isMacPlatform, matchesAnyAppShortcut } from "../../lib/shortcuts";
import { rememberCommand, shellCommand } from "../../lib/shellSuggestions";
import { registerTerminalIme } from "../../lib/terminalIme";
import { CommandBlockTracker } from "../../lib/commandBlocks";
import { TerminalCommandBar } from "./TerminalCommandBar";
import { useTerminalDragDrop } from "../../lib/useTerminalDragDrop";
import { useSessionStore, type Tab } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import { TerminalTools, type TerminalToolsLayout } from "./TerminalTools";
import { ZmodemStatus, useZmodem } from "./ZmodemStatus";
const AgentView = lazy(() => import("../agent/AgentView").then((m) => ({ default: m.AgentView })));
import "@xterm/xterm/css/xterm.css";
import "../../styles/terminal-m5.css";
import { assessPaste } from "../../lib/pasteGuard";
import type { PendingPasteState, TerminalContextMenuState } from "./TerminalOverlays";
import { applyBackspaceSequence } from "../../lib/broadcastInput";
import { CONCH_TERMINAL_CONTRAST, resolveTerminalTheme } from "../../lib/terminalTheme";
import {
  readTerminalPrefs,
  TERMINAL_PREFS_EVENT,
  type RightClickPasteMode,
  type TerminalPrefs,
} from "../../lib/terminalPrefs";
import { attachTerminalDecorations, type TerminalDecorationController } from "../../lib/terminalDecorations";
import { SerialToolbar, type SerialDisplayOptions } from "./SerialToolbar";
import { PredictiveEchoEngine, type PredictiveEchoState } from "../../lib/predictiveEcho";
import {
  attachTerminalUrlLinkProvider,
  broadcastTerminalData,
  extractClipboardLocalFilePaths,
  formatSerialHexLine,
  pasteClipboardWithGuard,
  uploadPastedFilesToSession,
  type CursorAnchor,
} from "./terminalHelpers";
import { createTerminalWriteCoalescer, type TerminalWriteCoalescer } from "./terminalWriteCoalescer";
import { useTerminalHistory } from "./useTerminalHistory";
import { useTerminalSuggestions } from "./useTerminalSuggestions";
import { useTerminalWindowListeners } from "./useTerminalWindowListeners";
import { TerminalOverlaysHost } from "./TerminalOverlaysHost";

interface Props extends TerminalToolsLayout {
  sessionId: string;
  loginUser?: string;
  hostAutoRecord?: boolean;
  status: Tab["status"];
  active?: boolean;
  workspaceVisible?: boolean;
  /** Agent 与 Shell 切换使用同一内容区，后台保留终端实例与连接。 */
  agentMode?: boolean;
  agentTab?: Tab;
  agentDraft?: string;
  onAgentDraftConsumed?: () => void;
}

export const TerminalView = memo(function TerminalView({
  sessionId,
  loginUser,
  hostAutoRecord = false,
  status,
  active = true,
  workspaceVisible = true,
  agentMode = false,
  agentTab,
  agentDraft,
  onAgentDraftConsumed,
  toolsTarget,
  statusTarget,
  libraryTarget,
  libraryVisible,
  librarySection,
  onLibrarySection,
}: Props) {
  const loginUserRef = useRef(loginUser);
  loginUserRef.current = loginUser;
  const tabRef = useRef(agentTab);
  tabRef.current = agentTab;
  const statusRef = useRef(status);
  statusRef.current = status;
  const agentModeRef = useRef(agentMode);
  const activeRef = useRef(active);
  const workspaceVisibleRef = useRef(workspaceVisible);
  workspaceVisibleRef.current = workspaceVisible;

  const [contextMenu, setContextMenu] = useState<TerminalContextMenuState | null>(null);
  const [pendingPaste, setPendingPaste] = useState<PendingPasteState | null>(null);
  const [historySearchOpen, setHistorySearchOpen] = useState(false);
  const [inlineAiOpen, setInlineAiOpen] = useState(false);
  const [reconnectDiagOpen, setReconnectDiagOpen] = useState(false);

  const [initialPrefsSnapshot] = useState(() => readTerminalPrefs());
  const copyOnSelectRef = useRef(initialPrefsSnapshot.copyOnSelect);
  const rightClickPasteModeRef = useRef<RightClickPasteMode>(initialPrefsSnapshot.rightClickPasteMode);
  const middleClickPasteRef = useRef(initialPrefsSnapshot.middleClickPaste);
  const filePasteAutoUploadRef = useRef(initialPrefsSnapshot.filePasteAutoUpload);
  const osc52EnabledRef = useRef(initialPrefsSnapshot.osc52Clipboard);
  const localEchoModeRef = useRef(initialPrefsSnapshot.localEchoMode);

  const [wideMode, setWideMode] = useState(() => initialPrefsSnapshot.wideMode);
  const [wideModeCols, setWideModeCols] = useState(() => initialPrefsSnapshot.wideModeCols);
  const wideModeRef = useRef(wideMode);
  const wideModeColsRef = useRef(wideModeCols);
  wideModeRef.current = wideMode;
  wideModeColsRef.current = wideModeCols;

  const [ligaturesEnabled, setLigaturesEnabled] = useState(() => initialPrefsSnapshot.fontLigatures);
  const [hintsEnabled, setHintsEnabled] = useState(() => initialPrefsSnapshot.shellSuggestions);
  const hintsEnabledRef = useRef(hintsEnabled);
  hintsEnabledRef.current = hintsEnabled;

  const [serialOpts, setSerialOpts] = useState<SerialDisplayOptions>({
    hexView: false,
    timestamp: false,
    localEcho: false,
  });
  const serialOptsRef = useRef(serialOpts);
  serialOptsRef.current = serialOpts;

  const [predictiveEcho] = useState(() => new PredictiveEchoEngine());
  const predictiveEchoRef = useRef(predictiveEcho);
  const [echoState, setEchoState] = useState<PredictiveEchoState>({
    pending: "",
    active: false,
    rttMs: null,
  });
  const [echoFont, setEchoFont] = useState(() => ({
    fontFamily: initialPrefsSnapshot.fontFamily,
    fontSize: initialPrefsSnapshot.fontSize,
  }));

  const zmodem = useZmodem(
    sessionId,
    status === "open" && agentTab?.kind === "ssh" && agentTab.protocol !== "jumpserver",
  );
  const transferring = zmodem.active.current;
  const showAgent = agentMode && !!agentTab;
  const [agentOpened, setAgentOpened] = useState(showAgent);
  const [viewportHeight, setViewportHeight] = useState(400);
  const outerRef = useRef<HTMLDivElement>(null);
  const ref = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const writeCoalescerRef = useRef<TerminalWriteCoalescer | null>(null);
  const decorationsRef = useRef<TerminalDecorationController | null>(null);
  const directoryTrackerRef = useRef<{ setVisible?: (visible: boolean) => void } | null>(null);

  const [trackerState, setTrackerState] = useState(() => ({
    sessionId,
    tracker: new CommandBlockTracker(),
  }));
  if (trackerState.sessionId !== sessionId) {
    setTrackerState({ sessionId, tracker: new CommandBlockTracker() });
  }
  const blockTracker = trackerState.tracker;
  const blockTrackerRef = useRef(blockTracker);
  blockTrackerRef.current = blockTracker;
  useEffect(
    () => () => {
      blockTracker.dispose();
    },
    [blockTracker],
  );
  const blockDecoderRef = useRef<TextDecoder | null>(null);
  if (!blockDecoderRef.current) blockDecoderRef.current = new TextDecoder("utf-8", { fatal: false });

  const [inputError, setInputError] = useState("");
  const [resuming, setResuming] = useState(false);
  const [resumeNotice, setResumeNotice] = useState("");
  const [selection, setSelection] = useState("");
  const [command, setCommand] = useState<string | null>(null);
  const [selected, setSelected] = useState(0);
  const [composing, setComposing] = useState(false);
  const composingRef = useRef(false);
  const dismissedRef = useRef<string | null>(null);
  const suggestionNavRef = useRef(false);
  const [cursorAnchor, setCursorAnchor] = useState<CursorAnchor>({
    top: 6,
    left: 20,
    lineHeight: 18,
  });

  const dragDrop = useTerminalDragDrop({
    enabled:
      workspaceVisible &&
      !agentMode &&
      status === "open" &&
      agentTab?.kind === "ssh" &&
      agentTab.protocol !== "jumpserver",
    sessionId,
    fallbackDir: agentTab?.sftpPath,
    containerRef: outerRef,
  });

  const { history, setHistory, historyError, setHistoryError, historyRef, historyRevision, clearHistory } =
    useTerminalHistory(sessionId, status);

  const {
    suggestionsId,
    suggestionRef,
    suggestionEntries,
    suggestionsRef,
    suggestionPosition,
    clearCompletionCache,
  } = useTerminalSuggestions({
    sessionId,
    status,
    active,
    agentMode,
    hintsEnabled,
    composing,
    command,
    selected,
    cursorAnchor,
    outerRef,
    termRef,
    historyRef,
    dismissedRef,
  });

  const acceptSuggestionRef = useRef<(value: string) => void>(() => {});
  const canInsertRef = useRef<() => boolean>(() => false);
  const refreshLayoutRef = useRef<() => void>(() => {});
  const refreshAnchorRef = useRef<() => void>(() => {});

  const toggleInlineAi = useCallback(() => setInlineAiOpen((v) => !v), []);
  const dismissContextMenu = useCallback(() => setContextMenu(null), []);

  useTerminalWindowListeners({
    active,
    workspaceVisible,
    agentMode,
    hasContextMenu: Boolean(contextMenu),
    termRef,
    onToggleInlineAi: toggleInlineAi,
    onDismissContextMenu: dismissContextMenu,
  });

  useLayoutEffect(() => {
    refreshAnchorRef.current();
  }, [showAgent]);

  // 模式切换不销毁 xterm：Agent 获得 HTML 输入焦点，切回 Shell 立即恢复 PTY 输入。
  useEffect(() => {
    const switching = agentModeRef.current !== agentMode;
    agentModeRef.current = agentMode;
    activeRef.current = active;
    const isVisibleTerminal = active && workspaceVisible && !agentMode;
    writeCoalescerRef.current?.setForeground(active && workspaceVisible);
    decorationsRef.current?.setVisible?.(isVisibleTerminal);
    directoryTrackerRef.current?.setVisible?.(isVisibleTerminal);
    // Input ownership cannot wait for a frame: WKWebView may suspend painting
    // while a window is occluded or the app is switching back to the foreground.
    refreshLayoutRef.current();
    const term = termRef.current;
    // Agent 有自己的青色光标，隐藏 xterm 的失焦轮廓；后台标签暂停光标闪烁计时器。
    if (term) {
      term.options.cursorInactiveStyle = agentMode ? "none" : "outline";
      const ownsInput = isVisibleTerminal;
      term.options.cursorBlink = ownsInput;
      term.options.disableStdin = !ownsInput || !!inputError || status !== "open" || resuming || transferring;
      if (!ownsInput) term.blur();
      else if (
        status === "open" &&
        !document.querySelector('[role="dialog"]') &&
        (switching ||
          (!(document.activeElement instanceof HTMLInputElement) &&
            !(document.activeElement instanceof HTMLButtonElement)))
      )
        term.focus();
    }
    if (workspaceVisible && agentMode && active && !document.querySelector('[role="dialog"]')) {
      outerRef.current?.querySelector<HTMLInputElement>("[data-agent-composer]")?.focus();
    }
  }, [agentMode, status, active, workspaceVisible, inputError, resuming, transferring]);

  useEffect(() => {
    const initialPrefs = readTerminalPrefs();
    copyOnSelectRef.current = initialPrefs.copyOnSelect;
    rightClickPasteModeRef.current = initialPrefs.rightClickPasteMode;
    middleClickPasteRef.current = initialPrefs.middleClickPaste;
    filePasteAutoUploadRef.current = initialPrefs.filePasteAutoUpload;
    osc52EnabledRef.current = initialPrefs.osc52Clipboard;
    wideModeRef.current = initialPrefs.wideMode;
    wideModeColsRef.current = initialPrefs.wideModeCols;
    setWideMode(initialPrefs.wideMode);
    setWideModeCols(initialPrefs.wideModeCols);
    setLigaturesEnabled(initialPrefs.fontLigatures);

    const term = new Terminal({
      allowProposedApi: true,
      fontFamily: initialPrefs.fontFamily,
      fontSize: initialPrefs.fontSize,
      scrollback: initialPrefs.scrollback,
      cursorBlink: true,
      cursorStyle: initialPrefs.cursorStyle,
      lineHeight: initialPrefs.lineHeight,
      minimumContrastRatio: CONCH_TERMINAL_CONTRAST,
      theme: resolveTerminalTheme(initialPrefs.themeId),
    });
    const fit = new FitAddon();
    let webglAddon: WebglAddon | null = null;
    let copySelectTimer: ReturnType<typeof setTimeout> | undefined;
    let fitNeeded = false;
    historyRef.current = [];
    termRef.current = term;
    const ownsInput = activeRef.current && workspaceVisibleRef.current && !agentModeRef.current;
    term.options.cursorBlink = ownsInput;
    term.options.disableStdin = !ownsInput;
    term.options.cursorInactiveStyle = agentModeRef.current ? "none" : "outline";
    term.open(ref.current!);
    term.loadAddon(fit);

    const decorations: TerminalDecorationController = attachTerminalDecorations(term, {
      highlightsEnabled: initialPrefs.highlightRulesEnabled,
      rainbowBrackets: initialPrefs.rainbowBracketsEnabled,
      cursorLineHighlight: initialPrefs.cursorLineHighlight,
    });
    decorations.setVisible?.(ownsInput);
    decorationsRef.current = decorations;
    const linkProvider = attachTerminalUrlLinkProvider(term);
    const disposeSelection =
      typeof term.onSelectionChange === "function"
        ? term.onSelectionChange(() => {
            if (!copyOnSelectRef.current) return;
            clearTimeout(copySelectTimer);
            copySelectTimer = setTimeout(() => {
              const text = term.getSelection?.() ?? "";
              if (text) void navigator.clipboard?.writeText(text).catch(() => {});
            }, 120);
          })
        : undefined;

    const applyPrefs = (e: Event) => {
      const next = (e as CustomEvent<TerminalPrefs>).detail ?? readTerminalPrefs();
      copyOnSelectRef.current = next.copyOnSelect;
      rightClickPasteModeRef.current = next.rightClickPasteMode;
      middleClickPasteRef.current = next.middleClickPaste;
      filePasteAutoUploadRef.current = next.filePasteAutoUpload;
      osc52EnabledRef.current = next.osc52Clipboard;
      localEchoModeRef.current = next.localEchoMode;
      wideModeRef.current = next.wideMode;
      wideModeColsRef.current = next.wideModeCols;
      setWideMode(next.wideMode);
      setWideModeCols(next.wideModeCols);
      decorations.setOptions({
        highlightsEnabled: next.highlightRulesEnabled,
        rainbowBrackets: next.rainbowBracketsEnabled,
        cursorLineHighlight: next.cursorLineHighlight,
      });
      setEchoFont({ fontFamily: next.fontFamily, fontSize: next.fontSize });
      if (next.localEchoMode === "off") {
        setEchoState(predictiveEchoRef.current.reset());
      }
      hintsEnabledRef.current = next.shellSuggestions;
      setHintsEnabled(next.shellSuggestions);
      setLigaturesEnabled(next.fontLigatures);
      term.options.fontFamily = next.fontFamily;
      term.options.fontSize = next.fontSize;
      term.options.lineHeight = next.lineHeight;
      term.options.cursorStyle = next.cursorStyle;
      term.options.scrollback = next.scrollback;
      term.options.theme = resolveTerminalTheme(next.themeId);
      if (next.fontLigatures && webglAddon) {
        try {
          webglAddon.dispose();
        } catch {
          /* already disposed */
        }
        webglAddon = null;
      }
      if (!workspaceVisibleRef.current) {
        fitNeeded = true;
        return;
      }
      try {
        fit.fit();
      } catch {
        /* ignore fit during unmount */
      }
      try {
        term.refresh(0, term.rows - 1);
      } catch {
        /* ignore */
      }
      if (term.cols > 0 && term.rows > 0) void ipc.ptyResize(sessionId, term.cols, term.rows).catch(() => {});
    };
    window.addEventListener(TERMINAL_PREFS_EVENT, applyPrefs);

    // shortcut: WKWebView WebGL may keep the first frame blank until a mode switch;
    // also keep DOM renderer when font ligatures are enabled so ligatures render everywhere.
    if (!navigator.platform.startsWith("Mac") && !initialPrefs.fontLigatures) {
      try {
        const webgl = new WebglAddon();
        // 系统休眠或窗口变化导致 WebGL 上下文丢失时，回退到默认渲染器。
        webgl.onContextLoss(() => {
          try {
            webgl.dispose();
          } catch {
            /* 已释放 */
          }
          if (webglAddon === webgl) webglAddon = null;
          term.refresh(0, term.rows - 1);
        });
        term.loadAddon(webgl);
        webglAddon = webgl;
      } catch {
        /* WebGL 不可用时由 xterm 自动使用默认渲染器 */
      }
    }

    const directoryTracker = trackShellDirectory(
      term,
      () => loginUserRef.current,
      () => !!tabRef.current?.persistent,
      {
        onOsc7: (dir) => blockTrackerRef.current.onOsc7(dir?.path ?? null),
        onPromptMeta: (meta) => blockTrackerRef.current.enrichPromptMeta(meta),
        onIdentityChange: ({ promptUser, identityChanged, sameHostUserSwitch }) => {
          const curTab = tabRef.current;
          if (!curTab || curTab.kind !== "ssh") return;
          useSessionStore.getState().updateTab(curTab.id, {
            shellPromptUser: promptUser,
            shellIdentityChanged: identityChanged,
          });
          const req = ipc.sessionReportShellUser?.(sessionId, promptUser ?? null, sameHostUserSwitch);
          if (req && typeof req.then === "function") {
            void req
              .then((effectiveFollow) => {
                if (typeof effectiveFollow === "boolean" && tabRef.current?.id === curTab.id) {
                  useSessionStore.getState().updateTab(curTab.id, { followShell: effectiveFollow });
                }
              })
              .catch(() => {});
          }
        },
      },
    );
    directoryTracker.setVisible?.(ownsInput);
    directoryTrackerRef.current = directoryTracker;
    const clearContext = registerTerminalContext(
      sessionId,
      directoryTracker.read,
      directoryTracker.state,
      directoryTracker.lastDirectory,
    );
    const osc52 = registerOsc52Handler(term, () => osc52EnabledRef.current);
    setSelection("");
    const selectionListener = term.onSelectionChange?.(() =>
      setSelection(terminalSelection(term.getSelection())),
    );
    const ime = registerTerminalIme(
      term.textarea,
      navigator.platform.startsWith("Mac") &&
        /AppleWebKit/i.test(navigator.userAgent) &&
        !/Chrome|Chromium|Edg\//i.test(navigator.userAgent),
      (value) => {
        composingRef.current = value;
        setComposing(value);
      },
    );

    const readCommand = () => {
      const buffer = term.buffer?.active;
      if (
        !buffer ||
        (buffer.type === "alternate" && !tabRef.current?.persistent) ||
        buffer.viewportY !== buffer.baseY
      )
        return null;
      const line = terminalPromptLine(term, !!tabRef.current?.persistent);
      return directoryTracker.command() ?? (line === null ? null : shellCommand(line));
    };
    canInsertRef.current = () => !zmodem.active.current && readCommand() === "";

    let disposed = false;
    let inputFailed = false;
    let connectionEpoch = 0;
    let resumeCommand: string | null = null;
    let resumeTimer: ReturnType<typeof setTimeout> | undefined;
    let resumePath = "";
    let resumedCommand = false;
    setInputError("");

    const writeInput = (data: string) => {
      if (disposed || inputFailed || zmodem.active.current) return;
      const epoch = connectionEpoch;
      void ipc.ptyWrite(sessionId, data).catch((error) => {
        if (disposed || inputFailed || epoch !== connectionEpoch) return;
        inputFailed = true;
        setInputError(error instanceof Error ? error.message : String(error));
      });
    };

    let submitted: { marker: IMarker; prefix: string; revision: number } | null = null;
    const recordSubmitted = () => {
      if (!submitted) return;
      const { marker, prefix, revision } = submitted;
      const discard = () => {
        marker.dispose();
        submitted = null;
      };
      if (marker.isDisposed || revision !== historyRevision.current) {
        discard();
        return;
      }
      const buffer = term.buffer.active;
      if (buffer.type !== "normal") return;
      const cursor = buffer.baseY + buffer.cursorY;
      let value = "";
      for (let row = marker.line, count = 0; count < 16; row++, count++) {
        const line = buffer.getLine(row);
        if (!line) {
          discard();
          return;
        }
        const wrapped = buffer.getLine(row + 1)?.isWrapped;
        value += line.translateToString(!wrapped);
        if (wrapped) continue;
        if (row >= cursor) return; // Wait until PTY echo has completed the submitted line.
        discard();
        if (!value.startsWith(prefix)) return;
        const cmd = value.slice(prefix.length);
        directoryTracker.noteCommand(cmd);
        const next = rememberCommand(historyRef.current, cmd);
        if (next !== historyRef.current) {
          historyRef.current = next;
          setHistory(next);
          void ipc.terminalHistoryAdd(sessionId, cmd).catch((e) => {
            if (!disposed) setHistoryError(`历史保存失败：${String(e)}`);
          });
        }
        return;
      }
      discard();
    };

    let paintFrame: number | undefined;
    let paintFallback: ReturnType<typeof setTimeout> | undefined;
    let lastReportedCwdKey = "";
    const updateAnchor = () => {
      if (disposed || !workspaceVisibleRef.current) return;
      const currentTab = tabRef.current;
      const cwd = directoryTracker.lastDirectory();
      if (currentTab && cwd) {
        const nextCwdKey = `${cwd.shell}:${cwd.path}`;
        if (nextCwdKey !== lastReportedCwdKey) {
          lastReportedCwdKey = nextCwdKey;
          useSessionStore.getState().updateTab(currentTab.id, { resumeDirectory: cwd });
        }
      }
      if (!activeRef.current) return;
      const nextCommand = readCommand();
      if (nextCommand !== suggestionsRef.current.command) {
        if (nextCommand !== dismissedRef.current) dismissedRef.current = null;
        suggestionNavRef.current = false;
        setSelected(0);
        setCommand(nextCommand);
      }
      const needsAnchor =
        predictiveEchoRef.current.hasPending() ||
        (hintsEnabledRef.current && !!nextCommand && nextCommand.trim().length >= 2);
      if (!needsAnchor) return;
      const mount = ref.current;
      const outer = outerRef.current;
      const screen = mount?.querySelector<HTMLElement>(".xterm-screen");
      if (!mount || !outer || !screen || term.cols < 1 || term.rows < 1) return;

      // 测试桩与极早期 xterm 实例可能不暴露 buffer；此时保留默认锚点。
      const buffer = term.buffer?.active;
      if (!buffer) return;
      const absoluteLine = buffer.baseY + buffer.cursorY;
      const visibleRow = Math.max(0, Math.min(term.rows - 1, absoluteLine - buffer.viewportY));
      const screenRect = screen.getBoundingClientRect();
      const outerRect = outer.getBoundingClientRect();
      // Keep the previous cursor metrics until the terminal has a visible screen.
      if (screenRect.width <= 0 || screenRect.height <= 0 || outerRect.height <= 0) return;
      const lineHeight = screenRect.height / term.rows;
      const next = {
        top: screenRect.top - outerRect.top + visibleRow * lineHeight,
        left:
          screenRect.left -
          outerRect.left +
          (Math.min(buffer.cursorX, term.cols - 1) * screenRect.width) / term.cols,
        lineHeight,
      };
      setCursorAnchor((prev) =>
        Math.abs(prev.top - next.top) < 0.5 &&
        Math.abs(prev.left - next.left) < 0.5 &&
        Math.abs(prev.lineHeight - next.lineHeight) < 0.5
          ? prev
          : next,
      );
    };

    let lastResize = "";
    const sendResize = () => {
      const size = `${term.cols}:${term.rows}`;
      if (size === lastResize) return;
      lastResize = size;
      void ipc.ptyResize(sessionId, term.cols, term.rows).catch((error) => {
        lastResize = "";
        console.error(error);
      });
    };

    const scheduleUpdate = () => {
      if (disposed || !workspaceVisibleRef.current || paintFrame !== undefined) return;
      const flush = () => {
        if (paintFrame !== undefined) cancelAnimationFrame(paintFrame);
        paintFrame = undefined;
        clearTimeout(paintFallback);
        if (disposed || !workspaceVisibleRef.current) return;
        if (fitNeeded) {
          // Reading geometry after every terminal paint forces WebKit to lay out log rows again.
          const rect = ref.current?.getBoundingClientRect();
          if (!rect || rect.width <= 0 || rect.height <= 0) return;
          fitNeeded = false;
          // A terminal opened while hidden may still have zero font metrics.
          term.resize(term.cols, term.rows);
          fit.fit();
          if (wideModeRef.current && wideModeColsRef.current > term.cols) {
            term.resize(wideModeColsRef.current, Math.max(12, term.rows));
          }
          sendResize();
          term.refresh(0, term.rows - 1);
        }
        updateAnchor();
      };
      paintFrame = requestAnimationFrame(flush);
      if (fitNeeded) {
        paintFallback = setTimeout(flush, 100);
      }
    };

    const refreshLayout = () => {
      fitNeeded = true;
      scheduleUpdate();
    };
    refreshLayoutRef.current = refreshLayout;
    refreshAnchorRef.current = scheduleUpdate;

    const resizeViewport = () => {
      if (!workspaceVisibleRef.current) {
        fitNeeded = true;
        return;
      }
      const height = outerRef.current?.clientHeight ?? 0;
      // The Shell viewport has 12px top and 8px bottom padding.
      if (height > 20) setViewportHeight(height - 20);
      refreshLayout();
    };
    const ro = new ResizeObserver(resizeViewport);
    ro.observe(outerRef.current!);
    ro.observe(ref.current!);
    resizeViewport();
    const onWindowFocus = () => {
      if (workspaceVisibleRef.current) refreshLayout();
      else fitNeeded = true;
    };
    window.addEventListener("focus", onWindowFocus);
    const onVisibility = () => {
      if (!document.hidden) {
        if (workspaceVisibleRef.current) refreshLayout();
        else fitNeeded = true;
      }
    };
    document.addEventListener("visibilitychange", onVisibility);
    void document.fonts?.ready.then(() => {
      if (!disposed) {
        if (workspaceVisibleRef.current) refreshLayout();
        else fitNeeded = true;
      }
    });

    // 后端 session 注册完成（ready://<sid>）后补一次 fit+resize：
    // 覆盖「挂载即 resize 打在未注册 session 上」与「SSH 初始 80x24 不跟随窗口」两个问题
    let listenersReady = false;
    let listenFailed = false;
    const unlisteners: (() => void)[] = [];
    const register = (event: string, handler: (e: { payload: unknown }) => void) =>
      listen(event, handler).then((off) => {
        if (disposed || listenFailed) off();
        else unlisteners.push(off);
      });

    let echoStallTimer: ReturnType<typeof setTimeout> | undefined;
    const syncEchoState = (next: PredictiveEchoState) => {
      setEchoState((prev) =>
        prev.pending === next.pending && prev.active === next.active && prev.rttMs === next.rttMs
          ? prev
          : next,
      );
    };

    const readyListener = register(`ready://${sessionId}`, () => {
      if (disposed) return;
      connectionEpoch++;
      clearTimeout(echoStallTimer);
      syncEchoState(predictiveEchoRef.current.reset());
      inputFailed = false;
      setInputError("");
      clearCompletionCache();
      directoryTracker.clear();
      blockTrackerRef.current.resetTransport();
      blockDecoderRef.current = new TextDecoder("utf-8", { fatal: false });
      submitted?.marker.dispose();
      submitted = null;
      const tab = useSessionStore.getState().tabs.find((t) => t.sessionId === sessionId);
      const directory = tab?.persistent ? null : tab?.resumeDirectory;
      if (directory) term.write("\r\n");
      resumeCommand = directory ? resumeDirectoryCommand(directory) : null;
      resumePath = directory?.path ?? "";
      resumedCommand = false;
      clearTimeout(resumeTimer);
      setResuming(!!resumeCommand);
      setResumeNotice(resumeCommand ? `正在等待 Shell，恢复目录：${resumePath}` : "");
      if (resumeCommand)
        resumeTimer = setTimeout(() => {
          resumeCommand = null;
          setResuming(false);
          setResumeNotice(`未识别到可恢复的 Shell 提示符，请手动进入 ${resumePath}`);
          if (tab) useSessionStore.getState().directoryResumed(tab.id);
        }, 8000);
      lastResize = "";
      refreshLayout();
    });

    const responses = registerTerminalResponses(term, writeInput);
    const disposeData = term.onData((raw) => {
      const d = ime.filterData(raw);
      if (
        agentModeRef.current ||
        !activeRef.current ||
        statusRef.current !== "open" ||
        resumeCommand ||
        zmodem.active.current
      )
        return;
      if (!d) return;
      // A reconnect or reading scrollback can leave the viewport behind the live
      // prompt. Typing resumes following output; background output alone must not
      // take the reader away from history.
      blockTrackerRef.current?.onInput(d);
      term.scrollToBottom();
      if (d === "\r") {
        recordSubmitted();
        const submittedCmd = directoryTracker.submittedCommand() ?? readCommand();
        if (submittedCmd !== null) {
          directoryTracker.noteCommand(submittedCmd);
          blockTrackerRef.current?.noteSubmittedCommand(
            submittedCmd,
            directoryTracker.lastDirectory()?.path ?? null,
          );
        }
        const prompt = terminalPromptLine(term, !!tabRef.current?.persistent);
        submitted?.marker.dispose();
        submitted = null;
        if (submittedCmd !== null && prompt !== null) {
          const buffer = term.buffer.active;
          const cursor = buffer.baseY + buffer.cursorY;
          let row = cursor;
          while (row > 0 && buffer.getLine(row)?.isWrapped) row--;
          const marker = term.registerMarker?.(row - cursor);
          if (marker)
            submitted = {
              marker,
              prefix: prompt.slice(0, prompt.length - submittedCmd.length),
              revision: historyRevision.current,
            };
        }
        dismissedRef.current = readCommand();
        setCommand(null);
      }
      const bufForPrompt = term.buffer?.active;
      const activeCursorLine =
        bufForPrompt && typeof bufForPrompt.getLine === "function"
          ? (bufForPrompt.getLine(bufForPrompt.baseY + bufForPrompt.cursorY)?.translateToString(true) ?? "")
          : "";
      const mappedLocal = applyBackspaceSequence(d, tabRef.current?.backspaceSequence);
      writeInput(mappedLocal);
      if (tabRef.current?.protocol === "serial" && serialOptsRef.current.localEcho) {
        term.write(mappedLocal === "\r" ? "\r\n" : mappedLocal);
      }
      broadcastTerminalData(tabRef.current, d, activeCursorLine);
      if (tabRef.current?.kind === "ssh" && tabRef.current?.transport !== "mosh") {
        const nextEcho = predictiveEchoRef.current.onInput(d, {
          enabled: true,
          mode: localEchoModeRef.current,
          isAlternateBuffer: bufForPrompt?.type === "alternate",
          currentLine: activeCursorLine,
        });
        syncEchoState(nextEcho);
        updateAnchor();
        clearTimeout(echoStallTimer);
        if (
          predictiveEchoRef.current.hasPending() &&
          !nextEcho.active &&
          localEchoModeRef.current === "auto"
        ) {
          echoStallTimer = setTimeout(() => {
            if (!disposed) {
              syncEchoState(predictiveEchoRef.current.getState(localEchoModeRef.current));
              updateAnchor();
            }
          }, 80);
        }
      }
    });

    const acceptSuggestion = (value: string) => {
      const current = suggestionsRef.current.command;
      if (current === null || readCommand() !== current || !value.startsWith(current)) return;
      // Only append a selected suffix; completion never submits a command.
      writeInput(value.slice(current.length));
      dismissedRef.current = current;
      setCommand(null);
      term.focus();
    };
    acceptSuggestionRef.current = acceptSuggestion;

    term.attachCustomKeyEventHandler((e) => {
      if (ime.shouldIgnoreKey(e)) return false;
      // IME owns Tab/arrows/Enter until composition is committed, even when WebKit
      // reports isComposing=false on the final keydown.
      if (composingRef.current || e.isComposing || e.keyCode === 229) return true;
      // Let application shortcuts (including user-customized bindings) bubble without sending
      // control bytes to the shell, while preserving Unix Ctrl+W/D/T/K/F/I/L on macOS.
      const lower = e.key.toLowerCase();
      const primaryMod = isMacPlatform() ? e.metaKey && !e.ctrlKey : e.ctrlKey || e.metaKey;
      if (matchesAnyAppShortcut(e)) return false;
      if (primaryMod && e.shiftKey && !e.altKey && lower === "k") return false; // Inline AI bar
      if (primaryMod && !e.altKey && (e.key === "=" || e.key === "+" || e.key === "-" || e.key === "0")) {
        return false; // Font zoom
      }
      if (e.metaKey && !e.ctrlKey && !e.shiftKey && /^[1-9]$/.test(e.key)) return false;
      if (
        e.type === "keydown" &&
        e.ctrlKey &&
        !e.metaKey &&
        !e.altKey &&
        !e.shiftKey &&
        lower === "r" &&
        activeRef.current &&
        !agentModeRef.current &&
        statusRef.current === "open" &&
        term.buffer?.active?.type === "normal"
      ) {
        e.preventDefault();
        setHistorySearchOpen(true);
        return false;
      }
      const current = suggestionsRef.current;
      if (
        e.type !== "keydown" ||
        e.isComposing ||
        e.ctrlKey ||
        e.metaKey ||
        e.altKey ||
        !activeRef.current ||
        agentModeRef.current ||
        !current.suggestions.length ||
        readCommand() !== current.command
      )
        return true;
      if (e.key === "Escape") {
        suggestionNavRef.current = false;
        dismissedRef.current = current.command;
        setCommand(null);
      } else if (e.key === "ArrowUp") {
        // Never hijack native shell history on ↑ unless user explicitly stepped into the popup via ↓.
        if (!suggestionNavRef.current || current.selected <= 0) {
          suggestionNavRef.current = false;
          dismissedRef.current = current.command;
          setCommand(null);
          return true;
        }
        setSelected((i) => Math.max(0, i - 1));
      } else if (e.key === "ArrowDown") {
        if (!suggestionNavRef.current) {
          suggestionNavRef.current = true;
          setSelected(current.suggestions.length > 1 ? 1 : 0);
        } else {
          setSelected((i) => (i + 1) % current.suggestions.length);
        }
      } else if ((e.key === "Tab" && !e.shiftKey) || e.key === "ArrowRight") {
        const value = current.suggestions[current.selected];
        if (!value || current.command === null) return true;
        suggestionNavRef.current = false;
        acceptSuggestion(value);
      } else return true;
      e.preventDefault();
      return false;
    });

    const disposeCursor =
      typeof term.onCursorMove === "function" ? term.onCursorMove(scheduleUpdate) : { dispose: () => {} };
    // Coalesce render updates onto rAF to avoid per-frame DOM reflow storms during fast log output.
    const disposeRender = term.onRender?.(scheduleUpdate);
    const disposeScroll = term.onScroll?.(scheduleUpdate);

    let pendingAckEpoch: number | null = null;
    let pendingAckEnd = 0;
    let lastSentAckEpoch: number | null = null;
    let lastSentAckEnd = 0;
    let ackFlushTimer: ReturnType<typeof setTimeout> | undefined;
    const flushPtyAck = () => {
      if (ackFlushTimer !== undefined) {
        clearTimeout(ackFlushTimer);
        ackFlushTimer = undefined;
      }
      if (pendingAckEpoch === null) return;
      const ep = pendingAckEpoch;
      const end = pendingAckEnd;
      if (ep === lastSentAckEpoch && end <= lastSentAckEnd) return;
      lastSentAckEpoch = ep;
      lastSentAckEnd = end;
      void ipc.ptyAck(sessionId, ep, end).catch(() => {});
    };

    const writeCoalescer = createTerminalWriteCoalescer({
      term,
      initialForeground: activeRef.current && workspaceVisibleRef.current,
      onBacklog: (pending) => diagnostic("output-backlog", pending),
      onWriteComplete: (_batchBytes, epoch, ackEpoch, ackEnd) => {
        if (ackEpoch !== null) {
          const epochChanged = pendingAckEpoch !== null && pendingAckEpoch !== ackEpoch;
          if (epochChanged) flushPtyAck();
          pendingAckEpoch = ackEpoch;
          pendingAckEnd = Math.max(epochChanged ? 0 : pendingAckEnd, ackEnd);
          const unackedBytes = lastSentAckEpoch === ackEpoch ? pendingAckEnd - lastSentAckEnd : pendingAckEnd;
          if (unackedBytes >= 65536 || lastSentAckEpoch !== ackEpoch) {
            flushPtyAck();
          } else if (ackFlushTimer === undefined) {
            ackFlushTimer = setTimeout(flushPtyAck, 16);
          }
        }
        if (disposed) return;
        // Only restore after output from the NEW shell contains a complete prompt.
        // Never send saved input or replay a command interrupted by the disconnect.
        const restoring = epoch === connectionEpoch && (resumeCommand || resumedCommand);
        const directory = restoring ? directoryTracker.read() : null;
        const prompt = directory ? terminalPromptLine(term) : null;
        if (
          epoch === connectionEpoch &&
          directory &&
          prompt &&
          (directoryTracker.command() === "" || shellCommand(prompt) === "") &&
          !["failed", "closed"].includes(statusRef.current)
        ) {
          if (resumeCommand) {
            const cmd = resumeCommand;
            resumeCommand = null;
            clearTimeout(resumeTimer);
            setResuming(false);
            if (tabRef.current) useSessionStore.getState().directoryResumed(tabRef.current.id);
            resumedCommand = true;
            setResumeNotice(`已重新连接，正在恢复目录：${resumePath}`);
            writeInput(cmd);
          } else if (resumedCommand) {
            resumedCommand = false;
            setResumeNotice(`已重新连接 · 当前目录：${directory.path}`);
            resumeTimer = setTimeout(() => setResumeNotice(""), 5000);
          }
        }
        recordSubmitted();
        if (activeRef.current && workspaceVisibleRef.current) {
          scheduleUpdate();
        }
      },
    });
    writeCoalescerRef.current = writeCoalescer;

    const containsOscIntroducer = (buf: Uint8Array): boolean => {
      const len = buf.length;
      for (let i = 0; i < len; i++) {
        if (buf[i] === 0x1b && (i + 1 === len || buf[i + 1] === 0x5d)) {
          return true;
        }
      }
      return false;
    };

    let skippedBlockDecode = false;
    const dataListener = register(`term://${sessionId}`, (e) => {
      if (disposed) return;
      const packet =
        typeof e.payload === "string" ? null : (e.payload as { data: string; epoch: number; end: number });
      const bytes = b64ToBytes(packet ? packet.data : (e.payload as string));
      const epoch = connectionEpoch;
      const isSerial = tabRef.current?.protocol === "serial";
      const isSshPredictive = tabRef.current?.kind === "ssh" && tabRef.current?.transport !== "mosh";
      const needsPredictive = isSshPredictive && predictiveEchoRef.current.needsOutput();
      const needsBlockDecode =
        isSerial ||
        needsPredictive ||
        Boolean(blockTrackerRef.current?.isTrackingOutput()) ||
        containsOscIntroducer(bytes);

      if (needsBlockDecode) {
        if (skippedBlockDecode) {
          blockDecoderRef.current = new TextDecoder("utf-8", { fatal: false });
          skippedBlockDecode = false;
        }
        const decodedChunk = blockDecoderRef.current!.decode(bytes, { stream: true });
        blockTrackerRef.current?.onOutput(decodedChunk);
        if (needsPredictive) {
          syncEchoState(predictiveEchoRef.current.onOutput(decodedChunk, localEchoModeRef.current));
        }
        if (
          isSerial &&
          (serialOptsRef.current.hexView || (serialOptsRef.current.timestamp && decodedChunk.includes("\n")))
        ) {
          const termPayload = serialOptsRef.current.hexView
            ? formatSerialHexLine(bytes, serialOptsRef.current.timestamp)
            : decodedChunk.replace(/\n/g, `\n[${new Date().toTimeString().slice(0, 8)}] `);
          writeCoalescer.writeImmediateString(termPayload, bytes.length, epoch, packet);
          return;
        }
      } else {
        skippedBlockDecode = true;
        if (blockTrackerRef.current?.hasRunningBlock()) {
          blockTrackerRef.current.noteThrottledBytes(bytes);
        }
      }
      writeCoalescer.enqueueBytes(bytes, epoch, packet);
    });

    // 两个 Tauri 事件监听都真正注册后再允许 store 打开 PTY。
    // 否则 shell 的首个 prompt 可能在 listen Promise resolve 前就被永久丢弃。
    Promise.all([readyListener, dataListener])
      .then(() => {
        if (disposed) return;
        listenersReady = true;
        markTerminalReady(sessionId);
      })
      .catch((error) => {
        listenFailed = true;
        for (const off of unlisteners.splice(0)) off();
        if (!disposed) console.error(error);
      });

    if (ownsInput && !document.querySelector('[role="dialog"]')) term.focus();
    refreshLayout();

    return () => {
      disposed = true;
      clearTimeout(echoStallTimer);
      clearTimeout(resumeTimer);
      clearTimeout(copySelectTimer);
      submitted?.marker.dispose();
      clearContext();
      osc52.dispose();
      directoryTracker.dispose();
      directoryTrackerRef.current = null;
      selectionListener?.dispose();
      ime.dispose();
      flushPtyAck();
      writeCoalescer.dispose();
      writeCoalescerRef.current = null;
      if (paintFrame !== undefined) cancelAnimationFrame(paintFrame);
      clearTimeout(paintFallback);
      refreshLayoutRef.current = () => {};
      refreshAnchorRef.current = () => {};
      canInsertRef.current = () => false;
      acceptSuggestionRef.current = () => {};
      if (listenersReady) clearTerminalReady(sessionId);
      for (const off of unlisteners.splice(0)) off();
      responses.dispose();
      disposeData.dispose();
      disposeCursor.dispose();
      disposeRender?.dispose();
      disposeScroll?.dispose();
      linkProvider?.dispose();
      disposeSelection?.dispose();
      decorations.dispose();
      decorationsRef.current = null;
      window.removeEventListener(TERMINAL_PREFS_EVENT, applyPrefs);
      ro.disconnect();
      window.removeEventListener("focus", onWindowFocus);
      document.removeEventListener("visibilitychange", onVisibility);
      term.dispose();
    };
  }, [sessionId]);

  useEffect(() => {
    if (showAgent) setAgentOpened(true);
  }, [showAgent]);

  const runTerminalCommand = (cmd: string, execute: boolean) => {
    if (statusRef.current !== "open" || zmodem.active.current || inputError) return;
    const payload = execute ? `${cmd}\r` : cmd;
    termRef.current?.scrollToBottom();
    termRef.current?.focus();
    blockTrackerRef.current?.onInput(payload);
    if (execute) {
      blockTrackerRef.current?.noteSubmittedCommand(cmd, readLastTerminalDirectory(sessionId)?.path ?? null);
    }
    void ipc.ptyWrite(sessionId, payload).catch((err) => {
      const msg = err instanceof Error ? err.message : String(err);
      useToastStore.getState().push("error", `命令发送失败：${msg}`);
    });
    broadcastTerminalData(tabRef.current, payload);
  };

  return (
    <div className="relative flex h-full min-h-0 flex-col">
      {agentTab && (
        <TerminalTools
          termRef={termRef}
          tab={agentTab}
          active={active && workspaceVisible}
          canInsert={() => !agentModeRef.current && canInsertRef.current()}
          history={history}
          historyError={historyError}
          onClearHistory={() => void clearHistory()}
          toolsTarget={toolsTarget}
          statusTarget={statusTarget}
          libraryTarget={libraryTarget}
          libraryVisible={libraryVisible}
          librarySection={librarySection}
          onLibrarySection={onLibrarySection}
          inlineAiOpen={inlineAiOpen}
          onToggleInlineAi={toggleInlineAi}
          hostAutoRecord={hostAutoRecord}
        />
      )}
      {!agentMode && agentTab?.protocol === "serial" && (
        <SerialToolbar
          sessionId={sessionId}
          connected={status === "open"}
          options={serialOpts}
          onChangeOptions={(patch) => setSerialOpts((prev) => ({ ...prev, ...patch }))}
        />
      )}
      {zmodem.progress && (
        <ZmodemStatus sid={sessionId} progress={zmodem.progress} onDismiss={zmodem.dismiss} />
      )}
      {inputError && (
        <div role="alert" className="shrink-0 border-b border-edge bg-panel px-4 py-2 text-xs text-danger">
          终端输入已暂停：{inputError}
          。后续输入未发送，请关闭此连接后重新连接；重新执行前先核实上一条命令的结果。
        </div>
      )}
      <div ref={outerRef} className="relative min-h-0 flex-1 w-full">
        {(agentOpened || showAgent) && agentTab && (
          <div hidden={!showAgent} className="h-full min-h-0">
            <Suspense
              fallback={
                <div className="flex h-full items-center justify-center bg-bg text-xs text-weak">…</div>
              }
            >
              <AgentView
                tab={agentTab}
                inline
                inputEnabled={showAgent && workspaceVisible}
                terminalSelection={selection}
                suggestedPrompt={agentDraft}
                onPromptConsumed={onAgentDraftConsumed}
              />
            </Suspense>
          </div>
        )}
        <div
          data-terminal-flow
          className={`h-full overflow-hidden pt-3 pb-2 ${showAgent ? "pointer-events-none invisible absolute inset-0" : ""}`}
          aria-hidden={showAgent}
          onMouseDown={(e) => {
            if (!agentMode && e.button === 0 && e.target === e.currentTarget) {
              // Blank space keeps the same input focus as the live rows.
              e.preventDefault();
              termRef.current?.focus();
            }
          }}
        >
          <div
            data-live-terminal
            className={`relative mx-5 ${wideMode ? "overflow-x-auto overflow-y-hidden" : "overflow-hidden"}`}
            style={{ height: viewportHeight }}
            onMouseDown={(e) => {
              if (!agentMode && e.button === 0) {
                e.preventDefault();
                termRef.current?.focus();
              }
            }}
            onAuxClick={(e) => {
              if (agentMode || status !== "open" || e.button !== 1 || !middleClickPasteRef.current) return;
              e.preventDefault();
              pasteClipboardWithGuard(termRef.current, setPendingPaste);
            }}
            onPasteCapture={(e) => {
              if (agentMode || status !== "open") return;
              if (
                filePasteAutoUploadRef.current &&
                agentTab?.kind === "ssh" &&
                (!agentTab.protocol || agentTab.protocol === "ssh")
              ) {
                const filePaths = extractClipboardLocalFilePaths(e.clipboardData);
                if (filePaths.length > 0) {
                  e.preventDefault();
                  e.stopPropagation();
                  uploadPastedFilesToSession(sessionId, agentTab, filePaths);
                  return;
                }
              }
              const text = e.clipboardData?.getData("text") ?? "";
              const assessment = assessPaste(text);
              if (assessment.needsConfirm) {
                e.preventDefault();
                e.stopPropagation();
                setPendingPaste({ text, assessment });
              }
            }}
            onContextMenu={(e) => {
              if (agentMode) return;
              e.preventDefault();
              const selectedText = termRef.current?.getSelection?.() ?? "";
              const rcMode = rightClickPasteModeRef.current;
              if (rcMode !== "disabled" && !e.shiftKey) {
                if (selectedText) {
                  if (rcMode === "always") {
                    void navigator.clipboard?.writeText(selectedText).catch(() => {});
                    termRef.current?.clearSelection?.();
                    return;
                  }
                  // rcMode === "ifContent": show menu when selection exists
                } else if (status === "open") {
                  pasteClipboardWithGuard(termRef.current, setPendingPaste);
                  return;
                }
              }
              setContextMenu({ x: e.clientX, y: e.clientY, selected: selectedText });
            }}
          >
            <div
              ref={ref}
              className={`h-full overflow-hidden ${wideMode ? "" : "w-full"} ${ligaturesEnabled ? "conch-term-ligatures" : "conch-term-no-ligatures"}`}
              style={wideMode ? { minWidth: `${Math.max(120, wideModeCols) * 8.4}px` } : undefined}
            />
          </div>
        </div>
        <TerminalOverlaysHost
          sessionId={sessionId}
          status={status}
          statusRef={statusRef}
          showAgent={showAgent}
          agentMode={agentMode}
          agentTab={agentTab}
          termRef={termRef}
          echoState={echoState}
          echoFont={echoFont}
          cursorAnchor={cursorAnchor}
          contextMenu={contextMenu}
          onCloseContextMenu={dismissContextMenu}
          pendingPaste={pendingPaste}
          onChangePendingPaste={setPendingPaste}
          suggestionRef={suggestionRef}
          suggestionsId={suggestionsId}
          suggestionEntries={suggestionEntries}
          suggestionPosition={suggestionPosition}
          command={command}
          selected={selected}
          onAcceptSuggestion={(value) => acceptSuggestionRef.current(value)}
          draggingOver={dragDrop.draggingOver}
          uploading={dragDrop.uploading}
          inlineAiOpen={inlineAiOpen}
          onCloseInlineAi={() => setInlineAiOpen(false)}
          onRunTerminalCommand={runTerminalCommand}
          historySearchOpen={historySearchOpen}
          history={history}
          onCloseHistorySearch={() => setHistorySearchOpen(false)}
          onInputError={setInputError}
          resumeNotice={resumeNotice}
          reconnectDiagOpen={reconnectDiagOpen}
          onOpenReconnectDiag={() => setReconnectDiagOpen(true)}
          onCloseReconnectDiag={() => setReconnectDiagOpen(false)}
        />
      </div>
      {!agentMode && (
        <TerminalCommandBar
          sessionId={sessionId}
          tracker={blockTracker}
          connected={status === "open"}
          onRunCommand={status === "open" ? runTerminalCommand : undefined}
        />
      )}
    </div>
  );
});
