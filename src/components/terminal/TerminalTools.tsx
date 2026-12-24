import { useDialog } from "../../lib/useDialog";
import { ProjectDialog } from "../ProjectDialog";
import { useEffect, useRef, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import type { Terminal } from "@xterm/xterm";
import {
  Activity,
  ArrowDown,
  ArrowUp,
  Braces,
  Check,
  Circle,
  Columns2,
  CopyPlus,
  Download,
  Link,
  MoreHorizontal,
  Palette,
  Search,
  Sparkles,
  Upload,
  X,
} from "lucide-react";
import { terminalMatches, validSnippet } from "../../lib/terminalTools";
import { ipc } from "../../lib/ipc";
import { RecordingsPanel } from "./RecordingsPanel";
import { NetworkPanel } from "./NetworkPanel";
import { CommandLibrary, type LibrarySection } from "./CommandLibrary";
import { TerminalHighlightRulesModal } from "./TerminalHighlightRulesModal";
import { SessionDiagnosticsDialog } from "./SessionDiagnosticsDialog";
import { useSessionStore, type Tab } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import { useExperimentalFeatures } from "../../lib/experimental";
import { useI18n } from "../../lib/i18n";
import { readTerminalPrefs, writeTerminalPrefs } from "../../lib/terminalPrefs";
import { BROADCAST_GROUPS, BROADCAST_GROUP_META, useBroadcastStore } from "../../lib/broadcastInput";
import { shellParityIpc, SUPPORTED_TERMINAL_ENCODINGS } from "../../lib/shellParityIpc";
import { matchesShortcut } from "../../lib/shortcuts";
import { hasVisibleDialog } from "../../lib/useDialog";
import { Select } from "../Select";

export interface TerminalToolsLayout {
  toolsTarget?: HTMLElement | null;
  statusTarget?: HTMLElement | null;
  libraryTarget?: HTMLElement | null;
  libraryVisible?: boolean;
  librarySection?: LibrarySection;
  onLibrarySection?: (section: LibrarySection) => void;
}
type Panel = "search" | "tunnels" | "jump" | "record" | "recordings" | null;

export function TerminalTools({
  termRef,
  tab,
  active,
  canInsert,
  history = [],
  historyError = "",
  onClearHistory,
  toolsTarget,
  statusTarget,
  libraryTarget,
  libraryVisible = false,
  librarySection = "history",
  onLibrarySection,
  inlineAiOpen = false,
  onToggleInlineAi,
  hostAutoRecord = false,
}: TerminalToolsLayout & {
  termRef: RefObject<Terminal | null>;
  tab: Tab;
  active: boolean;
  canInsert: () => boolean;
  history?: string[];
  historyError?: string;
  onClearHistory?: () => void;
  inlineAiOpen?: boolean;
  onToggleInlineAi?: () => void;
  hostAutoRecord?: boolean;
}) {
  const { t } = useI18n();
  const [panel, setPanel] = useState<Panel>(null);
  const [projectOpen, setProjectOpen] = useState(false);
  const [highlightRulesOpen, setHighlightRulesOpen] = useState(false);
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  const [endConfirm, setEndConfirm] = useState(false);
  const broadcastGroup = useBroadcastStore((s) => s.groupByTab[tab.id] ?? null);
  const [termPrefs, setTermPrefs] = useState(() => readTerminalPrefs());
  useEffect(() => {
    const onPrefs = () => setTermPrefs(readTerminalPrefs());
    window.addEventListener("conch-terminal-prefs-changed", onPrefs);
    return () => window.removeEventListener("conch-terminal-prefs-changed", onPrefs);
  }, []);
  const [menu, setMenu] = useState(false);
  const [query, setQuery] = useState("");
  const [sensitive, setSensitive] = useState(false);
  const [found, setFound] = useState("");
  const matchIndex = useRef(-1);
  const [experimental] = useExperimentalFeatures();
  const [recording, setRecording] = useState(false);
  const [tunnels, setTunnels] = useState(0);
  const menuRef = useRef<HTMLDivElement>(null);
  const menuButton = useRef<HTMLButtonElement>(null);
  const searchInput = useRef<HTMLInputElement>(null);
  const drawerRef = useRef<HTMLElement>(null);
  const [networkOpened, setNetworkOpened] = useState(false);
  const [libraryOpened, setLibraryOpened] = useState(libraryVisible);
  useEffect(() => {
    if (libraryVisible) setLibraryOpened(true);
  }, [libraryVisible]);
  const drawerOpen = panel !== null && panel !== "search";

  function focusInput() {
    if (tab.view === "agent") {
      document.querySelector<HTMLElement>(`[data-pane="${tab.id}"] [data-agent-composer]`)?.focus();
    } else termRef.current?.focus();
  }
  function close() {
    setPanel(null);
    focusInput();
  }
  function open(next: Panel) {
    setMenu(false);
    setPanel(next);
    if (next === "jump" || next === "tunnels") setNetworkOpened(true);
    if (next === "search")
      requestAnimationFrame(() => {
        searchInput.current?.focus();
        searchInput.current?.select();
      });
  }
  useEffect(() => {
    if (!active) {
      setMenu(false);
      return;
    }
    const key = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229 || hasVisibleDialog()) return;
      if (matchesShortcut(e, "terminalSearch")) {
        e.preventDefault();
        open("search");
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [active]);
  useEffect(() => {
    if (!menu) return;
    menuRef.current?.querySelector<HTMLElement>('[role="menuitem"]')?.focus();
    const dismiss = (e: PointerEvent) => {
      if (!menuRef.current?.contains(e.target as Node) && !menuButton.current?.contains(e.target as Node))
        setMenu(false);
    };
    document.addEventListener("pointerdown", dismiss);
    return () => document.removeEventListener("pointerdown", dismiss);
  }, [menu]);
  useEffect(() => {
    if (drawerOpen) drawerRef.current?.focus();
  }, [panel]);
  function search(step: number, reset = false) {
    const term = termRef.current;
    if (!term) return;
    if (!query) {
      setFound("");
      term.clearSelection();
      return;
    }
    const matches = terminalMatches(term, query, sensitive);
    if (!matches.length) {
      matchIndex.current = -1;
      setFound("0/0");
      term.clearSelection();
      return;
    }
    matchIndex.current =
      reset || matchIndex.current < 0
        ? step > 0
          ? 0
          : matches.length - 1
        : (matchIndex.current + step + matches.length) % matches.length;
    const m = matches[matchIndex.current];
    term.select(m.col, m.row, m.length);
    term.scrollToLine(Math.max(0, m.row - 2));
    setFound(`${matchIndex.current + 1}/${matches.length}${matches.length === 500 ? "+" : ""}`);
  }
  useEffect(() => {
    if (panel !== "search") return;
    const len = termRef.current?.buffer?.active?.length ?? 0;
    if (len <= 200 || !query) {
      search(1, true);
      return;
    }
    const timer = window.setTimeout(() => search(1, true), 100);
    return () => window.clearTimeout(timer);
  }, [query, sensitive, panel]);
  function insert(command: string) {
    if (
      !validSnippet({ id: "insert", name: "命令", command }) ||
      !termRef.current ||
      !canInsert() ||
      tab.status !== "open" ||
      tab.view !== "shell"
    ) {
      throw Error("请切到 Shell 并返回空白命令提示符后再填入，避免写进密码框或正在运行的程序");
    }
    termRef.current.paste(command);
    termRef.current.focus();
  }
  useEffect(() => {
    if (!active) return;
    const fill = (event: Event) => {
      const detail = (event as CustomEvent<{ sid: string; command: string }>).detail;
      if (detail?.sid !== tab.sessionId) return;
      try {
        insert(detail.command);
      } catch (e) {
        useToastStore.getState().push("error", String(e));
      }
    };
    window.addEventListener("conch-insert-snippet", fill);
    return () => window.removeEventListener("conch-insert-snippet", fill);
  }, [active, tab.sessionId, tab.status, tab.view, canInsert]);
  const title =
    panel === "tunnels"
      ? "端口转发"
      : panel === "jump"
        ? "通过此主机连接"
        : panel === "recordings"
          ? "录制记录"
          : "终端录制";
  return (
    <>
      {projectOpen && (
        <ProjectDialog
          sid={tab.sessionId}
          expectedTarget={tab.agentTarget}
          onClose={() => setProjectOpen(false)}
        />
      )}
      {highlightRulesOpen && <TerminalHighlightRulesModal onClose={() => setHighlightRulesOpen(false)} />}
      {diagnosticsOpen && (
        <SessionDiagnosticsDialog sessionId={tab.sessionId} onClose={() => setDiagnosticsOpen(false)} />
      )}
      {endConfirm && (
        <EndPersistent
          onCancel={() => setEndConfirm(false)}
          onEnd={() => {
            setEndConfirm(false);
            void useSessionStore.getState().endPersistent(tab.id);
          }}
        />
      )}

      {tunnels > 0 &&
        (statusTarget ?? toolsTarget) &&
        createPortal(
          <button
            className="toolbar-button text-accent"
            title="管理当前会话的端口转发"
            onClick={() => open("tunnels")}
          >
            <Link size={13} />
            <span>隧道 {tunnels}</span>
          </button>,
          (statusTarget ?? toolsTarget)!,
        )}
      {toolsTarget &&
        createPortal(
          <>
            {onToggleInlineAi && tab.view === "shell" && (
              <button
                className="toolbar-button"
                aria-label="行内 AI 命令生成"
                title="行内 AI 命令生成 · ⌘⇧K / Ctrl+Shift+K"
                aria-pressed={inlineAiOpen}
                onClick={onToggleInlineAi}
              >
                <Sparkles size={14} />
              </button>
            )}
            <button
              className="toolbar-button"
              aria-label="查找终端输出"
              title="查找终端输出 · ⌘F / Ctrl+F"
              aria-pressed={panel === "search"}
              onClick={() => (panel === "search" ? close() : open("search"))}
            >
              <Search size={14} />
            </button>
            <button
              ref={menuButton}
              className="toolbar-button"
              aria-label="更多会话工具"
              title="更多会话工具"
              aria-haspopup="menu"
              aria-expanded={menu}
              onClick={() => setMenu(!menu)}
              onKeyDown={(e) => {
                if (e.key === "ArrowDown") {
                  e.preventDefault();
                  setMenu(true);
                }
              }}
            >
              <MoreHorizontal size={16} />
            </button>
            {menu && (
              <div
                ref={menuRef}
                role="menu"
                aria-label="会话工具"
                className="session-tools-menu"
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.preventDefault();
                    e.stopPropagation();
                    setMenu(false);
                    menuButton.current?.focus();
                  }
                  if (["ArrowDown", "ArrowUp", "Home", "End"].includes(e.key)) {
                    e.preventDefault();
                    const items = Array.from(
                      e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'),
                    );
                    const index = items.indexOf(document.activeElement as HTMLButtonElement);
                    items[
                      e.key === "Home"
                        ? 0
                        : e.key === "End"
                          ? items.length - 1
                          : (index + (e.key === "ArrowUp" ? -1 : 1) + items.length) % items.length
                    ]?.focus();
                  }
                  if (e.key === "Tab") setMenu(false);
                }}
              >
                <button
                  role="menuitem"
                  disabled={tab.status !== "open"}
                  onClick={() => {
                    setMenu(false);
                    setProjectOpen(true);
                  }}
                >
                  项目资料
                </button>
                {tab.kind === "ssh" && (
                  <>
                    {!tab.persistent && (
                      <button
                        role="menuitem"
                        disabled={tab.status !== "open"}
                        onClick={() => {
                          setMenu(false);
                          void useSessionStore.getState().startPersistent(tab.id);
                        }}
                      >
                        新建 tmux 持久会话
                      </button>
                    )}
                    {tab.persistent && (
                      <>
                        <button
                          role="menuitem"
                          disabled={tab.status !== "open"}
                          onClick={() => {
                            setMenu(false);
                            void useSessionStore.getState().disconnectTab(tab.id);
                          }}
                        >
                          断开连接（保留远端任务）
                        </button>
                        <button
                          role="menuitem"
                          disabled={tab.status !== "open"}
                          onClick={() => {
                            setMenu(false);
                            setEndConfirm(true);
                          }}
                        >
                          结束远端持久会话…
                        </button>
                      </>
                    )}
                    <button role="menuitem" onClick={() => open("tunnels")}>
                      <Link size={14} />
                      端口转发
                    </button>
                    <button role="menuitem" onClick={() => open("jump")}>
                      <ArrowUp size={14} />
                      通过此主机连接
                    </button>
                    {(!tab.protocol || tab.protocol === "ssh") && (
                      <button
                        role="menuitem"
                        disabled={tab.status !== "open"}
                        onClick={() => {
                          setMenu(false);
                          void useSessionStore
                            .getState()
                            .cloneSshTab(tab.id)
                            .then(() => {
                              useToastStore.getState().push("success", t("shellParity.clonedNotice"));
                            });
                        }}
                      >
                        <CopyPlus size={14} />
                        {t("shellParity.cloneSession")}
                      </button>
                    )}
                    <button
                      role="menuitem"
                      onClick={() => {
                        setMenu(false);
                        setDiagnosticsOpen(true);
                      }}
                    >
                      <Activity size={14} />
                      {t("shellParity.diagnosticsTitle")}
                    </button>
                    <div
                      className="flex items-center justify-between gap-2 px-2.5 py-1.5"
                      onPointerDown={(e) => e.stopPropagation()}
                    >
                      <span className="text-[11px] text-weak">{t("shellParity.encodingLabel")}</span>
                      <Select
                        aria-label={t("shellParity.encodingLabel")}
                        className="w-28 !min-h-6 !py-0.5 font-mono text-[10.5px]"
                        value={tab.encoding || "UTF-8"}
                        disabled={tab.status !== "open"}
                        options={SUPPORTED_TERMINAL_ENCODINGS.map((enc) => ({ value: enc, label: enc }))}
                        onValueChange={(enc) => {
                          void shellParityIpc
                            .sessionSetEncoding(tab.sessionId, enc)
                            .then((applied) => {
                              useSessionStore.getState().updateTab(tab.id, { encoding: applied });
                              useToastStore
                                .getState()
                                .push("success", t("shellParity.encodingSwitched", { encoding: applied }));
                            })
                            .catch((e) => useToastStore.getState().push("error", String(e)));
                        }}
                      />
                    </div>
                    <div role="separator" className="my-1 border-t border-edge" />
                  </>
                )}
                <div
                  className="flex items-center justify-between gap-2 px-2.5 py-1.5"
                  onPointerDown={(e) => e.stopPropagation()}
                >
                  <span className="text-[11px] text-weak">{t("shellParity.broadcastGroup")}</span>
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      onClick={() => useBroadcastStore.getState().setTabGroup(tab.id, null)}
                      className={`rounded border px-1.5 py-0.5 text-[10px] ${
                        !broadcastGroup
                          ? "border-neutral-400/50 bg-white/[0.1] text-neutral-100"
                          : "border-edge bg-bg text-weak hover:text-neutral-200"
                      }`}
                    >
                      —
                    </button>
                    {BROADCAST_GROUPS.map((grp) => (
                      <button
                        key={grp}
                        type="button"
                        onClick={() =>
                          useBroadcastStore
                            .getState()
                            .setTabGroup(tab.id, broadcastGroup === grp ? null : grp)
                        }
                        className={`rounded border px-1.5 py-0.5 font-mono text-[10px] font-semibold ${
                          broadcastGroup === grp
                            ? BROADCAST_GROUP_META[grp].badgeClass
                            : "border-edge bg-bg text-weak hover:text-neutral-200"
                        }`}
                      >
                        {grp}
                      </button>
                    ))}
                  </div>
                </div>
                <button
                  role="menuitem"
                  onClick={() => {
                    setMenu(false);
                    setHighlightRulesOpen(true);
                  }}
                >
                  <Palette size={14} />
                  {t("shellParity.highlightRules")}
                </button>
                <button
                  role="menuitem"
                  onClick={() => {
                    writeTerminalPrefs({ rainbowBracketsEnabled: !termPrefs.rainbowBracketsEnabled });
                    setMenu(false);
                  }}
                >
                  <Braces size={14} />
                  <span className="flex-1 text-left">{t("shellParity.rainbowBrackets")}</span>
                  {termPrefs.rainbowBracketsEnabled && <Check size={12} className="shrink-0 text-ok" />}
                </button>
                <button
                  role="menuitem"
                  onClick={() => {
                    writeTerminalPrefs({ wideMode: !termPrefs.wideMode });
                    setMenu(false);
                  }}
                >
                  <Columns2 size={14} />
                  <span className="flex-1 text-left">{t("shellParity.wideMode")}</span>
                  {termPrefs.wideMode && <Check size={12} className="shrink-0 text-ok" />}
                </button>
                {tab.kind === "ssh" && tab.status === "open" && (
                  <>
                    <button
                      role="menuitem"
                      onClick={() => {
                        void ipc.ptyWrite(tab.sessionId, "rz\r");
                        setMenu(false);
                      }}
                    >
                      <Upload size={14} />
                      {t("zmodem.upload")}
                    </button>
                    <button
                      role="menuitem"
                      onClick={() => {
                        void ipc.ptyWrite(tab.sessionId, "sz ");
                        setMenu(false);
                      }}
                    >
                      <Download size={14} />
                      {t("zmodem.download")}
                    </button>
                  </>
                )}
                <div role="separator" className="my-1 border-t border-edge" />
                {experimental.terminalOps && (
                  <button
                    role="menuitem"
                    disabled={tab.status !== "open" && !recording}
                    onClick={() => open("record")}
                  >
                    <Circle size={14} />
                    {recording ? "管理录制" : "开始录制"}
                  </button>
                )}
                {experimental.terminalOps && (
                  <button role="menuitem" onClick={() => open("recordings")}>
                    <MoreHorizontal size={14} />
                    录制记录
                  </button>
                )}
              </div>
            )}
          </>,
          toolsTarget,
        )}
      {libraryTarget &&
        active &&
        (libraryVisible || libraryOpened) &&
        createPortal(
          <CommandLibrary
            tab={tab}
            visible={libraryVisible}
            section={librarySection}
            onSection={onLibrarySection ?? (() => {})}
            history={history}
            historyError={historyError}
            onClearHistory={onClearHistory}
            onInsert={insert}
          />,
          libraryTarget,
        )}
      {panel === "search" && (
        <form
          aria-label="查找终端输出"
          className="terminal-find"
          onSubmit={(e) => {
            e.preventDefault();
            search(1);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              close();
            }
            if (e.key === "Enter" && e.nativeEvent.isComposing) e.preventDefault();
            else if (e.key === "Enter" && e.shiftKey) {
              e.preventDefault();
              search(-1);
            }
          }}
        >
          <Search size={13} className="shrink-0 text-weak" />
          <input
            ref={searchInput}
            autoFocus
            aria-label="搜索终端输出"
            placeholder="查找输出…"
            maxLength={256}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <button
            type="button"
            className="toolbar-button"
            aria-label="区分大小写"
            title="区分大小写"
            aria-pressed={sensitive}
            onClick={() => setSensitive(!sensitive)}
          >
            Aa
          </button>
          <span
            role="status"
            aria-live="polite"
            className="min-w-7 shrink-0 text-center text-[10px] text-weak"
          >
            {found}
          </span>
          <button
            type="button"
            className="toolbar-button"
            aria-label="上一个匹配"
            title="上一个 · Shift+Enter"
            disabled={!query}
            onClick={() => search(-1)}
          >
            <ArrowUp size={13} />
          </button>
          <button
            type="submit"
            className="toolbar-button"
            aria-label="下一个匹配"
            title="下一个 · Enter"
            disabled={!query}
          >
            <ArrowDown size={13} />
          </button>
          <button
            type="button"
            className="toolbar-button"
            aria-label="关闭搜索"
            title="关闭 · Esc"
            onClick={close}
          >
            <X size={13} />
          </button>
        </form>
      )}
      <aside
        ref={drawerRef}
        tabIndex={-1}
        hidden={!drawerOpen}
        aria-label={title}
        className="session-tool-drawer"
        onKeyDown={(e) => {
          if (e.key === "Escape" && !e.defaultPrevented) {
            e.preventDefault();
            e.stopPropagation();
            close();
          }
        }}
      >
        <div className="flex h-10 shrink-0 items-center justify-between border-b border-edge px-3">
          <h2 className="text-xs font-medium">{title}</h2>
          <button className="toolbar-button" aria-label="关闭会话工具" onClick={close}>
            <X size={14} />
          </button>
        </div>
        {networkOpened && (
          <NetworkPanel
            tab={tab}
            visible={panel === "tunnels" || panel === "jump"}
            section={panel === "jump" ? "jump" : "tunnels"}
            onActiveTunnels={setTunnels}
          />
        )}
        <RecordingsPanel
          sid={tab.sessionId}
          title={tab.title}
          hostId={tab.hostId}
          hostAutoRecord={hostAutoRecord}
          connected={tab.status === "open"}
          visible={panel === "record" || panel === "recordings"}
          termRef={termRef}
          onRecording={setRecording}
          controlsTarget={statusTarget ?? toolsTarget}
          onOpen={() => open("record")}
        />
      </aside>
    </>
  );
}

function EndPersistent({ onCancel, onEnd }: { onCancel: () => void; onEnd: () => void }) {
  const ref = useDialog(onCancel);
  return (
    <div className="absolute inset-0 z-50 flex items-center justify-center bg-bg/90">
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-label="结束持久会话"
        className="rounded border border-edge bg-panel p-5 text-sm"
      >
        <p>结束此 tmux 会话会终止其中的程序。</p>
        <div className="mt-4 flex gap-3">
          <button className="toolbar-button" onClick={onCancel}>
            取消
          </button>
          <button className="toolbar-button text-danger" onClick={onEnd}>
            结束会话
          </button>
        </div>
      </div>
    </div>
  );
}
