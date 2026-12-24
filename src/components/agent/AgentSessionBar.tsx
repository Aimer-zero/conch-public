import { useEffect, useRef, useState } from "react";
import { useAgentStore, type AgentState, type AgentTab } from "../../stores/agent";
import type { Entry } from "../../lib/agentContext";
import {
  Check,
  ChevronDown,
  Download,
  MessageSquare,
  Minimize2,
  Pencil,
  Pin,
  Plus,
  Search,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { estimateContextUsage } from "../../lib/agent/report";
import { estimateSessionCostUsd, formatContextWindowLabel, formatCostUsd } from "../../lib/agent/budget";
import {
  isSessionPinned,
  loadPinnedSessionIds,
  sortSessionsWithPins,
  togglePinnedSessionId,
} from "../../lib/agent/pinnedSessions";
import { useI18nStore, tr } from "../../lib/i18n";
import {
  AI_PROFILES_CHANGED_EVENT,
  loadAiProfiles,
  setActiveAiProfileId,
  type AiProfile,
} from "../../lib/aiProfiles";
import { Select } from "../Select";
import { useToastStore } from "../../stores/toast";
import { ipc } from "../../lib/ipc";
import { formatSessionTime } from "./AgentEntryRenderer";

interface Props {
  tab: AgentTab;
  st: AgentState;
  busy: boolean;
  onNewSession: () => void;
  onExportReport: () => void;
}

function formatSessionTimeLocale(raw: string, en: boolean): string {
  if (!en) return formatSessionTime(raw);
  if (!raw) return "";
  const iso = raw.includes("T") ? raw : `${raw.replace(" ", "T")}Z`;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return raw.slice(0, 16);
  const now = new Date();
  const sameDay = d.toDateString() === now.toDateString();
  const hhmm = d.toLocaleTimeString("en-US", { hour: "2-digit", minute: "2-digit", hour12: false });
  return sameDay ? hhmm : `${d.getMonth() + 1}/${d.getDate()} ${hhmm}`;
}

export function AgentSessionBar({ tab, st, busy, onNewSession, onExportReport }: Props) {
  const en = useI18nStore((s) => s.locale) === "en";
  const [sessionsOpen, setSessionsOpen] = useState(false);
  const [sessionQuery, setSessionQuery] = useState("");
  const [searchAllScopes, setSearchAllScopes] = useState(false);
  const [searchHits, setSearchHits] = useState<
    {
      id: number;
      scope: string;
      hostId: number;
      title: string;
      preview: string;
      matchedSnippet: string;
      updatedAt: string;
    }[]
  >([]);
  const [renamingId, setRenamingId] = useState<number | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [pinnedIds, setPinnedIds] = useState<number[]>(() => loadPinnedSessionIds());
  const [aiProfiles, setAiProfiles] = useState<AiProfile[]>([]);
  const [activeAiProfile, setActiveAiProfile] = useState("");
  const sessionsMenuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let active = true;
    const sync = () => {
      void loadAiProfiles().then((res) => {
        if (!active) return;
        setAiProfiles(res.profiles);
        setActiveAiProfile(res.activeId);
      });
    };
    sync();
    window.addEventListener(AI_PROFILES_CHANGED_EVENT, sync);
    return () => {
      active = false;
      window.removeEventListener(AI_PROFILES_CHANGED_EVENT, sync);
    };
  }, []);

  const agent = () => useAgentStore.getState();

  // Close session popover on outside click or Escape
  useEffect(() => {
    if (!sessionsOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (sessionsMenuRef.current && !sessionsMenuRef.current.contains(e.target as Node)) {
        setSessionsOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setSessionsOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [sessionsOpen]);

  // Full-text session search (current scope or cross-host) when typing 2+ chars in session menu
  useEffect(() => {
    const q = sessionQuery.trim();
    if (!sessionsOpen || q.length < 2) {
      setSearchHits([]);
      return;
    }
    let alive = true;
    const timer = window.setTimeout(() => {
      void ipc
        .agentSessionsSearch(tab.sessionId, q, searchAllScopes)
        .then((hits) => {
          if (alive) setSearchHits(Array.isArray(hits) ? hits : []);
        })
        .catch(() => {
          if (alive) setSearchHits([]);
        });
    }, 180);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [sessionsOpen, sessionQuery, searchAllScopes, tab.sessionId]);

  const toggleSessions = () => {
    const next = !sessionsOpen;
    setSessionsOpen(next);
    if (next) {
      setPinnedIds(loadPinnedSessionIds());
      void agent().listSessions(tab.id);
    }
  };

  const handleNewSession = () => {
    setSessionsOpen(false);
    onNewSession();
  };

  const handleSwitchSession = (sessionId: number) => {
    setSessionsOpen(false);
    void agent().switchSession(tab.id, tab, sessionId);
  };

  const handleDeleteSession = (e: React.MouseEvent, sessionId: number) => {
    e.stopPropagation();
    if (isSessionPinned(pinnedIds, sessionId)) {
      setPinnedIds(togglePinnedSessionId(sessionId));
    }
    void agent().deleteSession(tab.id, tab, sessionId);
  };

  const handleTogglePin = (e: React.MouseEvent, sessionId: number) => {
    e.stopPropagation();
    setPinnedIds(togglePinnedSessionId(sessionId));
  };

  const handleRenameSubmit = (e: React.FormEvent, sessionId: number) => {
    e.preventDefault();
    e.stopPropagation();
    const trimmed = renameDraft.trim();
    setRenamingId(null);
    if (!trimmed) return;
    void agent().renameSession(tab.id, sessionId, trimmed);
  };

  const firstUserEntry = st.entries.find((e): e is Extract<Entry, { kind: "user" }> => e.kind === "user");
  const activeSaved = st.dbSessionId ? st.sessions?.find((s) => s.id === st.dbSessionId) : undefined;
  const sessionPrefix = tr(en, "v27.agent.session");
  const currentSessionLabel = activeSaved?.preview
    ? `${sessionPrefix} · ${activeSaved.preview.slice(0, 24)}${activeSaved.preview.length > 24 ? "…" : ""}`
    : firstUserEntry
      ? `${sessionPrefix} · ${firstUserEntry.text.slice(0, 24)}${firstUserEntry.text.length > 24 ? "…" : ""}`
      : st.dbSessionId
        ? `${sessionPrefix} #${st.dbSessionId}`
        : tr(en, "v27.agent.sessions");

  const filteredSessions = sortSessionsWithPins(
    (st.sessions ?? []).filter(
      (s) =>
        !sessionQuery.trim() ||
        `${s.preview} ${s.title}`.toLowerCase().includes(sessionQuery.trim().toLowerCase()),
    ),
    pinnedIds,
  );
  const ctxUsage = estimateContextUsage(st.entries, st.historyStart ?? 0, st.model || st.recipient);
  const ctxWindowLabel = formatContextWindowLabel(ctxUsage.windowTokens);
  const ctxCritical = ctxUsage.percent >= 90;
  const ctxWarnThreshold = Math.min(75, st.autoCompactThresholdPct ?? 85);
  const ctxWarning = !ctxCritical && ctxUsage.percent >= ctxWarnThreshold;
  const ctxBarColor = ctxCritical ? "bg-danger" : ctxWarning ? "bg-warn" : "bg-neutral-300/80";
  const ctxTextColor = ctxCritical ? "text-danger" : ctxWarning ? "text-warn" : "text-weak";
  const highlightCompact = ctxUsage.percent >= 75 || ctxUsage.percent >= (st.autoCompactThresholdPct ?? 85);
  const estCost = formatCostUsd(estimateSessionCostUsd(st.model || st.recipient || "", st.tokens));

  return (
    <div className="sticky top-0 z-10 flex min-h-9 shrink-0 flex-wrap items-center justify-between gap-2 border-b border-edge/70 bg-bg/95 px-4 py-1 text-xs backdrop-blur-sm">
      <div className="flex min-w-0 items-center gap-1.5" ref={sessionsMenuRef}>
        <div className="relative">
          <button
            type="button"
            onClick={toggleSessions}
            aria-label={tr(en, "v27.agent.switchAgentSession")}
            aria-expanded={sessionsOpen}
            className="inline-flex max-w-[240px] items-center gap-1.5 rounded-md border border-edge/80 bg-panel px-2.5 py-1 text-xs text-neutral-200 transition-colors hover:border-accent/50 hover:text-white"
          >
            <MessageSquare size={12} className="shrink-0 text-accent" />
            <span className="truncate">{currentSessionLabel}</span>
            <ChevronDown size={12} className="shrink-0 text-weak" />
          </button>
          {sessionsOpen && (
            <div
              role="menu"
              aria-label={tr(en, "v27.agent.sessionHistory")}
              className="absolute left-0 top-full mt-1.5 z-30 w-80 rounded-xl border border-edge bg-panel p-1.5 shadow-2xl"
            >
              <button
                type="button"
                role="menuitem"
                onClick={handleNewSession}
                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-xs font-medium text-accent transition-colors hover:bg-raised"
              >
                <Plus size={13} />
                <span>{tr(en, "v27.agent.newBlankChat")}</span>
              </button>
              <div className="my-1.5 space-y-1 px-1">
                <div className="relative">
                  <Search
                    size={11}
                    className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-weak"
                  />
                  <input
                    aria-label={tr(en, "v27.agent.searchSessionHistory")}
                    value={sessionQuery}
                    onChange={(e) => setSessionQuery(e.target.value)}
                    placeholder={tr(en, "v27.agent.searchSessionsOrErrorKeywords")}
                    className="w-full rounded-md border border-edge bg-bg py-1 pl-7 pr-2 text-[11px] text-neutral-200 placeholder:text-weak focus:border-accent/50 focus:outline-none"
                  />
                </div>
                {sessionQuery.trim().length >= 2 && (
                  <div className="flex items-center justify-between text-[10px] text-weak">
                    <span>{tr(en, "v27.agent.fullTextSearch")}</span>
                    <div className="inline-flex rounded border border-edge bg-bg p-0.5">
                      <button
                        type="button"
                        onClick={() => setSearchAllScopes(false)}
                        className={`rounded px-1.5 py-0.5 ${!searchAllScopes ? "bg-raised text-white" : "text-weak"}`}
                      >
                        {tr(en, "v27.agent.currentHost")}
                      </button>
                      <button
                        type="button"
                        onClick={() => setSearchAllScopes(true)}
                        className={`rounded px-1.5 py-0.5 ${searchAllScopes ? "bg-raised text-white" : "text-weak"}`}
                      >
                        {tr(en, "v27.agent.allHistory")}
                      </button>
                    </div>
                  </div>
                )}
              </div>
              <div className="max-h-64 overflow-y-auto space-y-0.5">
                {sessionQuery.trim().length >= 2 && searchHits.length > 0 ? (
                  searchHits.map((hit) => {
                    const sameHost = (st.sessions ?? []).some((s) => s.id === hit.id);
                    return (
                      <button
                        key={`${hit.scope}:${hit.id}`}
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          if (sameHost) {
                            handleSwitchSession(hit.id);
                          } else {
                            void navigator.clipboard?.writeText(hit.matchedSnippet).catch(() => {});
                            useToastStore
                              .getState()
                              .push(
                                "success",
                                en
                                  ? `This session belongs to "${hit.title || hit.scope}"; matched snippet copied to clipboard`
                                  : `该会话属于「${hit.title || hit.scope}」，已复制匹配片段到剪贴板`,
                              );
                          }
                        }}
                        className="block w-full rounded-lg px-2.5 py-2 text-left text-neutral-300 transition-colors hover:bg-raised"
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span className="truncate text-xs font-medium text-neutral-100">
                            {hit.preview || hit.title || `${sessionPrefix} #${hit.id}`}
                          </span>
                          <span className="shrink-0 text-[10px] text-weak">
                            {sameHost
                              ? tr(en, "v27.agent.switch")
                              : hit.title || tr(en, "v27.agent.otherHost")}
                          </span>
                        </div>
                        <p className="mt-0.5 line-clamp-2 font-mono text-[10px] text-weak">
                          {hit.matchedSnippet}
                        </p>
                      </button>
                    );
                  })
                ) : !filteredSessions.length ? (
                  <p className="px-2.5 py-3 text-center text-[11px] text-weak">
                    {sessionQuery.trim()
                      ? tr(en, "v27.agent.noMatchingSessions")
                      : tr(en, "v27.agent.noSavedSessionsForThis")}
                  </p>
                ) : (
                  filteredSessions.map((s) => {
                    const active = st.dbSessionId === s.id;
                    const isRenaming = renamingId === s.id;
                    const pinned = isSessionPinned(pinnedIds, s.id);
                    return (
                      <div
                        key={s.id}
                        role="menuitem"
                        data-session-id={s.id}
                        onClick={() => {
                          if (!isRenaming) handleSwitchSession(s.id);
                        }}
                        className={`group flex cursor-pointer items-start justify-between gap-2 rounded-lg px-2.5 py-2 text-left transition-colors ${
                          active ? "bg-accent/15 text-neutral-100" : "text-neutral-300 hover:bg-raised"
                        }`}
                      >
                        <div className="min-w-0 flex-1">
                          {isRenaming ? (
                            <form
                              className="flex items-center gap-1"
                              onSubmit={(e) => handleRenameSubmit(e, s.id)}
                              onClick={(e) => e.stopPropagation()}
                            >
                              <input
                                autoFocus
                                aria-label={tr(en, "v27.agent.renameSession")}
                                value={renameDraft}
                                onChange={(e) => setRenameDraft(e.target.value)}
                                onKeyDown={(e) => {
                                  if (e.key === "Escape") {
                                    e.stopPropagation();
                                    setRenamingId(null);
                                  }
                                }}
                                className="min-w-0 flex-1 rounded border border-accent/60 bg-bg px-1.5 py-0.5 text-xs text-neutral-100 focus:outline-none"
                              />
                              <button
                                type="submit"
                                aria-label={tr(en, "v27.agent.confirmRename")}
                                className="rounded p-0.5 text-ok hover:bg-raised"
                              >
                                <Check size={12} />
                              </button>
                            </form>
                          ) : (
                            <p className="truncate text-xs font-medium">
                              {s.preview || s.title || `${sessionPrefix} #${s.id}`}
                            </p>
                          )}
                          <p className="mt-0.5 flex items-center gap-2 text-[10px] text-weak">
                            {pinned && (
                              <span className="inline-flex items-center rounded bg-white/[0.08] px-1 py-px text-[9px] font-medium text-neutral-200">
                                {tr(en, "v27.agent.pinned")}
                              </span>
                            )}
                            <span>
                              {en
                                ? `${s.messageCount} ${s.messageCount === 1 ? "message" : "messages"}`
                                : `${s.messageCount} 条记录`}
                            </span>
                            {s.updatedAt && <span>{formatSessionTimeLocale(s.updatedAt, en)}</span>}
                            {active && <span className="text-accent">{tr(en, "v27.agent.current")}</span>}
                          </p>
                        </div>
                        {!isRenaming && (
                          <div className="flex shrink-0 items-center gap-0.5">
                            <div className="flex items-center gap-0.5 opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
                              <button
                                type="button"
                                aria-label={en ? `Rename session ${s.id}` : `重命名会话 ${s.id}`}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  setRenamingId(s.id);
                                  setRenameDraft(s.preview || s.title || "");
                                }}
                                className="rounded p-1 text-weak hover:bg-bg hover:text-neutral-100"
                              >
                                <Pencil size={11} />
                              </button>
                              <button
                                type="button"
                                aria-label={en ? `Delete session ${s.id}` : `删除会话 ${s.id}`}
                                onClick={(e) => handleDeleteSession(e, s.id)}
                                className="rounded p-1 text-weak hover:bg-danger/20 hover:text-danger"
                              >
                                <Trash2 size={12} />
                              </button>
                            </div>
                            <button
                              type="button"
                              aria-label={
                                pinned
                                  ? en
                                    ? `Unpin session ${s.id}`
                                    : `取消置顶会话 ${s.id}`
                                  : en
                                    ? `Pin session ${s.id}`
                                    : `置顶会话 ${s.id}`
                              }
                              aria-pressed={pinned}
                              title={
                                pinned ? tr(en, "v27.agent.unpinSession") : tr(en, "v27.agent.pinSession")
                              }
                              onClick={(e) => handleTogglePin(e, s.id)}
                              className={`rounded p-1 transition-opacity ${
                                pinned
                                  ? "bg-white/[0.08] text-neutral-100 opacity-100 hover:bg-white/[0.14]"
                                  : "text-weak opacity-0 hover:bg-bg hover:text-neutral-100 group-hover:opacity-100 focus:opacity-100"
                              }`}
                            >
                              <Pin size={11} className={pinned ? "fill-current" : undefined} />
                            </button>
                          </div>
                        )}
                      </div>
                    );
                  })
                )}
              </div>
            </div>
          )}
        </div>
        <button
          type="button"
          disabled={st.phase === "stopping"}
          onClick={handleNewSession}
          aria-label={tr(en, "v27.agent.newChat")}
          title={tr(en, "v27.agent.startACleanAgentChat")}
          className="inline-flex items-center gap-1 rounded-md border border-edge/80 bg-panel px-2 py-1 text-xs text-neutral-300 transition-colors hover:border-accent/50 hover:text-white disabled:opacity-50"
        >
          <Plus size={12} />
          <span>{tr(en, "v27.agent.newChat2")}</span>
        </button>
        <button
          type="button"
          aria-pressed={!!st.readonlyAuto}
          disabled={st.phase === "stopping"}
          onClick={() => void agent().setReadonlyAuto(tab.id, !st.readonlyAuto)}
          title={tr(en, "v27.agent.whenEnabledReadOnlyInspection")}
          className={`inline-flex items-center gap-1 rounded-md border px-2 py-1 text-[11px] transition-colors disabled:opacity-50 ${
            st.readonlyAuto
              ? "border-ok/50 bg-ok/15 text-ok"
              : "border-edge/80 bg-panel text-weak hover:border-edge hover:text-neutral-200"
          }`}
        >
          <ShieldCheck size={12} />
          <span>{tr(en, "v27.agent.autoReadOnly")}</span>
        </button>
      </div>
      <div className="flex shrink-0 items-center gap-2 text-[11px] text-weak">
        {st.entries.length > 0 && (
          <>
            <span
              className="inline-flex items-center gap-1.5"
              title={`${tr(en, "v27.agent.estimatedContextWindowUsageSent")} (${ctxWindowLabel})`}
            >
              <span className={`font-mono text-[10px] ${ctxTextColor}`}>
                {en
                  ? `Context ${ctxUsage.percent}%${estCost ? ` · ~${estCost}` : ""}`
                  : `上下文 ${ctxUsage.percent}%${estCost ? ` · 约 ${estCost}` : ""}`}
              </span>
              <span
                role="progressbar"
                aria-label={tr(en, "v27.agent.contextWindowUsage")}
                aria-valuenow={ctxUsage.percent}
                aria-valuemin={0}
                aria-valuemax={100}
                className="inline-flex h-1.5 w-12 overflow-hidden rounded-full bg-white/[0.08]"
              >
                <span
                  data-testid="agent-context-bar-fill"
                  className={`h-full rounded-full transition-[width] duration-200 ${ctxBarColor}`}
                  style={{ width: `${Math.max(0, Math.min(100, ctxUsage.percent))}%` }}
                />
              </span>
            </span>
            {st.entries.length >= 4 && !busy && (
              <button
                type="button"
                disabled={!!st.compacting}
                onClick={() => void agent().compactSession(tab.id, tab)}
                title={tr(en, "v27.agent.compactEarlierTroubleshootingEntriesInto")}
                className={`inline-flex items-center gap-1 rounded border px-1.5 py-0.5 text-[10px] transition-colors disabled:opacity-50 ${
                  highlightCompact
                    ? "border-warn/40 bg-warn/12 text-warn hover:bg-warn/20"
                    : "border-edge/80 bg-panel text-neutral-300 hover:border-accent/40 hover:text-white"
                }`}
              >
                <Minimize2 size={10} />
                <span>{st.compacting ? tr(en, "v27.agent.compacting") : tr(en, "v27.agent.compact")}</span>
              </button>
            )}
            <button
              type="button"
              onClick={onExportReport}
              title={tr(en, "v27.agent.exportTheCurrentTroubleshootingReport")}
              className="inline-flex items-center gap-1 rounded border border-edge/80 bg-panel px-1.5 py-0.5 text-[10px] text-neutral-300 hover:border-accent/40 hover:text-white"
            >
              <Download size={10} />
              <span>{tr(en, "v27.agent.exportReport")}</span>
            </button>
          </>
        )}
        {aiProfiles.length > 0 && (
          <Select
            aria-label={tr(en, "settings.aiProfiles.selectorLabel")}
            value={activeAiProfile}
            options={aiProfiles.map((p) => ({ value: p.id, label: p.name }))}
            onValueChange={(id) => {
              setActiveAiProfile(id);
              void setActiveAiProfileId(id);
            }}
          />
        )}
        {st.phase === "thinking" && (
          <span className="inline-flex items-center gap-1.5 text-accent">
            <span className="animate-pulse">●</span>
            <span>{tr(en, "v27.agent.thinking")}</span>
          </span>
        )}
        {st.phase === "executing" && (
          <span className="inline-flex items-center gap-1.5 text-warn">
            <span className="animate-pulse">●</span>
            <span>{tr(en, "v27.agent.running")}</span>
          </span>
        )}
        {st.phase === "awaiting_approval" && (
          <span className="text-warn">{tr(en, "v27.agent.awaitingApproval")}</span>
        )}
        {st.cmdCount > 0 && (
          <span className="font-mono text-weak">{en ? `Step ${st.cmdCount}` : `第 ${st.cmdCount} 步`}</span>
        )}
        {(st.tokens.input > 0 || st.tokens.output > 0) && (
          <span className="font-mono text-weak">
            ↑{st.tokens.input} ↓{st.tokens.output}
          </span>
        )}
      </div>
    </div>
  );
}
