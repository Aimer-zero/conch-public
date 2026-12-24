import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  Bookmark,
  Check,
  Copy,
  CornerDownLeft,
  Folder,
  FolderPlus,
  History,
  Pencil,
  Plus,
  Search,
  Send,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { shellParityIpc, type SnippetGroup, type SnippetItem } from "../../lib/shellParityIpc";
import {
  extractCustomSnippetVars,
  renderSnippetContent,
  type ExtractedSnippetVar,
} from "../../lib/snippetVariables";
import { validSnippet, type Snippet } from "../../lib/terminalTools";
import { useSessionStore, type Tab } from "../../stores/sessions";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { ConfirmDialog } from "../ConfirmDialog";
import { getHostEnv } from "../../lib/pasteGuard";

export type LibrarySection = "history" | "snippets";
type TargetMode = "current" | "all" | "selected";

interface RichSnippet {
  id: string;
  name: string;
  command: string;
  groupId: string;
  description: string;
}

const ghostBtn =
  "inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] text-neutral-300 transition-colors hover:bg-white/[0.08] hover:text-white disabled:opacity-40";
const inputGlass =
  "conch-input-glass min-w-0 rounded-lg px-2.5 py-1.5 text-xs text-neutral-100 placeholder:text-weak/75 disabled:opacity-45";
const primaryCta =
  "inline-flex items-center justify-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40";
const emptyDraft: RichSnippet = { id: "", name: "", command: "", groupId: "", description: "" };

function fromItem(item: SnippetItem): RichSnippet {
  return {
    id: item.id,
    name: item.name,
    command: item.content,
    groupId: item.groupId || "",
    description: item.description || "",
  };
}

export function CommandLibrary({
  tab,
  visible,
  section,
  onSection,
  history,
  historyError,
  onClearHistory,
  onInsert,
}: {
  tab: Tab;
  visible: boolean;
  section: LibrarySection;
  onSection: (section: LibrarySection) => void;
  history: string[];
  historyError: string;
  onClearHistory?: () => void;
  onInsert: (command: string) => void;
}) {
  const { t, en } = useI18n();
  const allTabs = useSessionStore((s) => s.tabs);
  const openShellTabs = useMemo(
    () => allTabs.filter((x) => x.status === "open" && x.view === "shell"),
    [allTabs],
  );

  const [query, setQuery] = useState("");
  const [snippets, setSnippets] = useState<RichSnippet[]>([]);
  const [groups, setGroups] = useState<SnippetGroup[]>([]);
  const [useSqliteSnippets, setUseSqliteSnippets] = useState(true);
  const [activeGroupId, setActiveGroupId] = useState<string>("__all__");
  const [addingGroup, setAddingGroup] = useState(false);
  const [newGroupName, setNewGroupName] = useState("");
  const [draft, setDraft] = useState<RichSnippet>(emptyDraft);
  const [targetMode, setTargetMode] = useState<TargetMode>("current");
  const [selectedTabIds, setSelectedTabIds] = useState<Set<string>>(() => new Set());
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [paramModal, setParamModal] = useState<{
    snippet: RichSnippet;
    params: ExtractedSnippetVar[];
    values: Record<string, string>;
  } | null>(null);
  const [confirmDispatch, setConfirmDispatch] = useState<{
    targets: Tab[];
    payload: string;
    preview: string;
    hasProd: boolean;
    isBroadcast: boolean;
  } | null>(null);
  const lock = useRef(false);
  const copyTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  useEffect(
    () => () => {
      clearTimeout(copyTimer.current);
    },
    [],
  );
  useEffect(() => {
    if (!visible) setParamModal(null);
  }, [visible]);
  useEffect(() => {
    if (!paramModal) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setParamModal(null);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [paramModal]);

  useEffect(() => {
    const onOpenParams = (event: Event) => {
      const detail = (event as CustomEvent<{ sid?: string; snippet?: Snippet }>).detail;
      if (!detail?.snippet || detail.sid !== tab.sessionId) return;
      const rich: RichSnippet = {
        id: detail.snippet.id,
        name: detail.snippet.name,
        command: detail.snippet.command,
        groupId: "",
        description: "",
      };
      const params = extractCustomSnippetVars(rich.command);
      if (!params.length) {
        void dispatchCommand(renderSnippetContent(rich.command));
        return;
      }
      const values: Record<string, string> = {};
      for (const p of params) values[p.name] = p.defaultValue;
      setParamModal({ snippet: rich, params, values });
    };
    window.addEventListener("conch-open-snippet-params", onOpenParams);
    return () => window.removeEventListener("conch-open-snippet-params", onOpenParams);
  }, [tab.sessionId]);

  useEffect(() => {
    if (!visible || section !== "snippets") return;
    let alive = true;
    setLoaded(false);
    setError("");

    void Promise.all([shellParityIpc.snippetGroupList(), shellParityIpc.snippetItemList()])
      .then(async ([gList, sList]) => {
        if (!alive) return;
        const safeGroups = Array.isArray(gList) ? gList : [];
        const safeItems = Array.isArray(sList) ? sList : [];
        if (safeItems.length === 0) {
          try {
            const legacyRaw = await ipc.settingsGet("terminal.snippets");
            if (!alive) return;
            if (legacyRaw) {
              const legacy = JSON.parse(legacyRaw);
              if (
                Array.isArray(legacy) &&
                legacy.length > 0 &&
                legacy.every(
                  (s) =>
                    s &&
                    typeof s.id === "string" &&
                    typeof s.name === "string" &&
                    typeof s.command === "string" &&
                    validSnippet(s),
                )
              ) {
                setUseSqliteSnippets(false);
                setGroups(safeGroups);
                setSnippets(
                  legacy.map((s: Snippet) => ({
                    id: s.id,
                    name: s.name,
                    command: s.command,
                    groupId: "",
                    description: "",
                  })),
                );
                setLoaded(true);
                return;
              }
            }
          } catch {
            // Fall through to empty SQLite snippet store
          }
        }
        setUseSqliteSnippets(true);
        setGroups(safeGroups);
        setSnippets(safeItems.map(fromItem));
        setLoaded(true);
      })
      .catch(() => {
        // 兼容仅提供旧版 terminal.snippets 设置的后端。
        ipc
          .settingsGet("terminal.snippets")
          .then((value) => {
            const data = value ? JSON.parse(value) : [];
            if (
              !Array.isArray(data) ||
              !data.every(
                (s) =>
                  s &&
                  typeof s.id === "string" &&
                  typeof s.name === "string" &&
                  typeof s.command === "string" &&
                  validSnippet(s),
              )
            ) {
              throw Error(t("app.commandLibraryDataIsCorrupted"));
            }
            if (alive) {
              setUseSqliteSnippets(false);
              setGroups([]);
              setSnippets(
                data.map((s: Snippet) => ({
                  id: s.id,
                  name: s.name,
                  command: s.command,
                  groupId: "",
                  description: "",
                })),
              );
              setLoaded(true);
            }
          })
          .catch((e) => {
            if (alive) setError(String(e));
          });
      });

    return () => {
      alive = false;
    };
  }, [visible, section, en]);

  async function saveSnippetItem(nextDraft: RichSnippet) {
    if (lock.current || !loaded) return;
    const trimmedName = nextDraft.name.trim();
    const trimmedCmd = nextDraft.command.trim();
    if (!trimmedName || !trimmedCmd) {
      setError(t("app.enterANameAndSingle"));
      return;
    }
    lock.current = true;
    setBusy(true);
    setError("");
    try {
      if (useSqliteSnippets) {
        const saved = await shellParityIpc.snippetItemSave({
          ...(nextDraft.id ? { id: nextDraft.id } : {}),
          name: trimmedName,
          content: nextDraft.command,
          description: nextDraft.description,
          groupId: nextDraft.groupId,
        });
        const rich = fromItem(saved);
        setSnippets((prev) =>
          nextDraft.id ? prev.map((s) => (s.id === rich.id ? rich : s)) : [rich, ...prev],
        );
      } else {
        const legacy: Snippet = {
          id: nextDraft.id || crypto.randomUUID(),
          name: trimmedName,
          command: trimmedCmd.replace(/\r?\n/g, " && "),
        };
        const nextList = nextDraft.id
          ? snippets.map((s) => (s.id === legacy.id ? { ...s, ...legacy } : s))
          : [...snippets, { ...emptyDraft, ...legacy }];
        await ipc.snippetsSave(nextList.map((s) => ({ id: s.id, name: s.name, command: s.command })));
        setSnippets(nextList);
      }
      setDraft({
        ...emptyDraft,
        groupId: activeGroupId === "__all__" ? "" : activeGroupId,
      });
      window.dispatchEvent(new Event("conch-snippets-changed"));
    } catch (e) {
      setError(String(e));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }

  async function deleteSnippet(id: string) {
    if (lock.current || !loaded) return;
    lock.current = true;
    setBusy(true);
    setError("");
    try {
      if (useSqliteSnippets) {
        await shellParityIpc.snippetItemDelete(id);
        setSnippets((prev) => prev.filter((s) => s.id !== id));
      } else {
        const next = snippets.filter((s) => s.id !== id);
        await ipc.snippetsSave(next.map((s) => ({ id: s.id, name: s.name, command: s.command })));
        setSnippets(next);
      }
      window.dispatchEvent(new Event("conch-snippets-changed"));
    } catch (e) {
      setError(String(e));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }

  async function createGroup(e: React.FormEvent) {
    e.preventDefault();
    if (!newGroupName.trim() || !useSqliteSnippets) return;
    try {
      const parentId = activeGroupId && activeGroupId !== "__all__" ? activeGroupId : undefined;
      const created = await shellParityIpc.snippetGroupSave({
        name: newGroupName.trim(),
        parentId,
      });
      setGroups((prev) => [...prev, created]);
      setActiveGroupId(created.id);
      setDraft((d) => ({ ...d, groupId: created.id }));
      setNewGroupName("");
      setAddingGroup(false);
    } catch (err) {
      setError(String(err));
    }
  }

  async function executeDispatchTargets(targets: Tab[], payload: string, isBroadcast: boolean) {
    let sent = 0;
    let firstErr: unknown = null;
    for (const target of targets) {
      try {
        await ipc.ptyWrite(target.sessionId, payload);
        sent++;
      } catch (e) {
        if (!firstErr) firstErr = e;
      }
    }
    if (sent > 0 && isBroadcast) {
      useToastStore.getState().push("success", t("shellParity.snippetsBatchSent", { count: String(sent) }));
    } else if (sent === 0 && firstErr) {
      setError(firstErr instanceof Error ? firstErr.message : String(firstErr));
    }
  }

  async function dispatchCommand(rendered: string) {
    setError("");
    const multiLine = rendered.includes("\n");
    const isTabProd = (item: Tab) => item.kind === "ssh" && getHostEnv(item.hostId) === "prod";
    if (targetMode === "current") {
      if (multiLine) {
        setConfirmDispatch({
          targets: [tab],
          payload: rendered.replace(/\r?\n/g, "\r"),
          preview: rendered,
          hasProd: isTabProd(tab),
          isBroadcast: false,
        });
        return;
      }
      try {
        onInsert(rendered);
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      }
      return;
    }

    const targets =
      targetMode === "all" ? openShellTabs : openShellTabs.filter((x) => selectedTabIds.has(x.id));
    if (targets.length === 0) {
      setError(t("app.switchToAnActiveShell"));
      return;
    }
    setConfirmDispatch({
      targets,
      payload: rendered.replace(/\r?\n/g, "\r"),
      preview: rendered,
      hasProd: targets.some(isTabProd),
      isBroadcast: true,
    });
  }

  function copyCommand(key: string, command: string) {
    void navigator.clipboard
      ?.writeText(command)
      .then(() => {
        setCopiedKey(key);
        clearTimeout(copyTimer.current);
        copyTimer.current = setTimeout(() => setCopiedKey(null), 1600);
      })
      .catch(() => {});
  }

  function triggerSnippet(s: RichSnippet) {
    const params = extractCustomSnippetVars(s.command);
    if (!params.length) {
      void dispatchCommand(renderSnippetContent(s.command));
      return;
    }
    const values: Record<string, string> = {};
    for (const p of params) values[p.name] = p.defaultValue;
    setParamModal({ snippet: s, params, values });
  }

  const canInsert =
    targetMode === "current" ? tab.status === "open" && tab.view === "shell" : openShellTabs.length > 0;
  const filteredHistory = history.filter((command) => command.toLowerCase().includes(query.toLowerCase()));
  const visibleSnippets = useMemo(
    () =>
      snippets.filter((s) => {
        if (activeGroupId !== "__all__" && s.groupId !== activeGroupId) return false;
        return true;
      }),
    [snippets, activeGroupId],
  );

  return (
    <section
      hidden={!visible}
      aria-label={t("app.commandLibrary", { title: tab.title })}
      className="command-library flex h-full min-h-0 flex-col text-xs"
    >
      <div className="shrink-0 border-b border-white/[0.07] bg-white/[0.015] px-3 py-2.5">
        <div className="mb-2 flex items-center gap-1.5 text-[11px] text-weak" title={tab.title}>
          <Terminal size={12} className="shrink-0 text-neutral-400" aria-hidden="true" />
          <p className="truncate">{t("app.activePane", { title: tab.title })}</p>
        </div>
        <div
          role="tablist"
          aria-label={t("app.commandCategories")}
          className="conch-glass-bar grid grid-cols-2 gap-0.5 rounded-lg p-0.5"
        >
          {(
            [
              ["history", t("app.history"), History, history.length],
              ["snippets", t("app.snippets"), Bookmark, snippets.length],
            ] as const
          ).map(([id, label, Icon, count]) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={section === id}
              className={`inline-flex items-center justify-center gap-1.5 rounded-md px-2 py-1 text-xs transition-colors ${
                section === id ? "bg-white/[0.12] font-medium text-white" : "text-weak hover:text-neutral-200"
              }`}
              onClick={() => {
                setError("");
                onSection(id);
              }}
            >
              <Icon size={12} aria-hidden="true" />
              <span>{label}</span>
              {count > 0 && (
                <span
                  aria-hidden="true"
                  className="rounded bg-white/[0.07] px-1 py-0.5 font-mono text-[10px] tabular-nums text-weak"
                >
                  {count}
                </span>
              )}
            </button>
          ))}
        </div>
      </div>

      <div className="min-h-0 flex-1 space-y-3 overflow-y-auto p-3">
        {section === "history" ? (
          <>
            <div className="relative">
              <Search
                size={12}
                className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-weak"
                aria-hidden="true"
              />
              <input
                aria-label={t("app.searchCommandHistory2")}
                className={`${inputGlass} w-full pl-7`}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("app.searchCommandsInThisSession")}
              />
            </div>
            <div className="flex items-center justify-between text-[11px] text-weak">
              <span>{t("app.last200ReviewBeforeRunning")}</span>
              <button type="button" className={ghostBtn} disabled={!history.length} onClick={onClearHistory}>
                <Trash2 size={11} aria-hidden="true" />
                {t("common.clear")}
              </button>
            </div>
            {historyError && (
              <p
                role="alert"
                className="rounded-lg border border-danger/25 bg-danger/10 px-2.5 py-2 text-danger"
              >
                {historyError}
              </p>
            )}
            {!filteredHistory.length ? (
              <div className="conch-glass-card rounded-lg px-3 py-6 text-center text-weak">
                {query ? t("app.noMatchingCommands") : t("app.noCommandHistoryForThis")}
              </div>
            ) : (
              <div className="conch-glass-card divide-y divide-white/[0.06] overflow-hidden rounded-lg">
                {filteredHistory.map((command, idx) => {
                  const rowKey = `hist-${idx}-${command}`;
                  const copied = copiedKey === rowKey;
                  return (
                    <div key={command} className="group px-3 py-2.5 transition-colors hover:bg-white/[0.03]">
                      <code className="block whitespace-pre-wrap break-all font-mono text-[11.5px] leading-relaxed text-neutral-200 select-text">
                        {command}
                      </code>
                      <div className="mt-1.5 flex items-center justify-end gap-1 opacity-80 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
                        <button
                          type="button"
                          className={ghostBtn}
                          aria-label={t("app.copyCommand")}
                          title={t("app.copyCommand")}
                          onClick={() => copyCommand(rowKey, command)}
                        >
                          {copied ? (
                            <Check size={11} className="text-ok" aria-hidden="true" />
                          ) : (
                            <Copy size={11} aria-hidden="true" />
                          )}
                        </button>
                        <button
                          type="button"
                          className="inline-flex items-center gap-1 rounded-md border border-white/[0.09] bg-white/[0.04] px-2 py-0.5 text-[11px] font-medium text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.1] hover:text-white disabled:opacity-40"
                          disabled={!canInsert}
                          onClick={() => void dispatchCommand(command)}
                        >
                          <CornerDownLeft size={11} aria-hidden="true" />
                          {t("app.insert")}
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </>
        ) : (
          <>
            {/* Multi-terminal target selector */}
            <div className="space-y-1.5 rounded-lg border border-edge bg-panel p-2">
              <div className="flex items-center gap-1.5">
                <Send size={11} className="shrink-0 text-weak" aria-hidden="true" />
                <Select
                  aria-label={t("shellParity.snippetsTargetCurrent")}
                  className="flex-1 !min-h-7 !py-0.5 text-[11px]"
                  value={targetMode}
                  onValueChange={(v) => setTargetMode(v as TargetMode)}
                  options={[
                    { value: "current", label: t("shellParity.snippetsTargetCurrent") },
                    {
                      value: "all",
                      label: `${t("shellParity.snippetsTargetAll")} (${openShellTabs.length})`,
                    },
                    { value: "selected", label: t("shellParity.snippetsTargetSelected") },
                  ]}
                />
              </div>
              {targetMode === "selected" && openShellTabs.length > 0 && (
                <div className="flex flex-wrap gap-1 pt-1">
                  {openShellTabs.map((item) => {
                    const active = selectedTabIds.has(item.id);
                    const isProd = item.kind === "ssh" && getHostEnv(item.hostId) === "prod";
                    return (
                      <button
                        key={item.id}
                        type="button"
                        onClick={() =>
                          setSelectedTabIds((prev) => {
                            const next = new Set(prev);
                            if (next.has(item.id)) next.delete(item.id);
                            else next.add(item.id);
                            return next;
                          })
                        }
                        className={`inline-flex items-center gap-1 rounded border px-1.5 py-0.5 font-mono text-[10px] ${
                          active
                            ? isProd
                              ? "border-danger/50 bg-danger/15 text-danger"
                              : "border-ok/40 bg-ok/15 text-ok"
                            : "border-edge bg-bg text-weak hover:text-neutral-200"
                        }`}
                      >
                        {isProd && <span className="font-semibold text-danger">PROD</span>}
                        <span>{item.title}</span>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>

            {/* Folder bar */}
            {useSqliteSnippets && (
              <div className="space-y-1.5">
                <div className="flex flex-wrap items-center gap-1">
                  <button
                    type="button"
                    onClick={() => setActiveGroupId("__all__")}
                    className={`inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-[11px] ${
                      activeGroupId === "__all__"
                        ? "border-white/25 bg-raised font-medium text-neutral-100"
                        : "border-edge bg-bg text-weak hover:text-neutral-200"
                    }`}
                  >
                    <Folder size={10} />
                    {t("shellParity.snippetsAllGroups")}
                  </button>
                  {groups.map((g) => (
                    <button
                      key={g.id}
                      type="button"
                      onClick={() => setActiveGroupId(g.id)}
                      className={`inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-[11px] ${
                        activeGroupId === g.id
                          ? "border-white/25 bg-raised font-medium text-neutral-100"
                          : "border-edge bg-bg text-weak hover:text-neutral-200"
                      }`}
                    >
                      <Folder size={10} />
                      <span>{g.name}</span>
                    </button>
                  ))}
                  <button
                    type="button"
                    onClick={() => setAddingGroup((v) => !v)}
                    title={t("shellParity.snippetsNewGroup")}
                    className="inline-flex items-center gap-1 rounded-md border border-dashed border-edge px-2 py-0.5 text-[11px] text-weak hover:text-neutral-200"
                  >
                    <FolderPlus size={10} />
                    {t("shellParity.snippetsNewGroup")}
                  </button>
                </div>
                {addingGroup && (
                  <form onSubmit={(e) => void createGroup(e)} className="flex items-center gap-1.5">
                    <input
                      autoFocus
                      value={newGroupName}
                      onChange={(e) => setNewGroupName(e.target.value)}
                      placeholder={t("shellParity.snippetsGroupName")}
                      className={`${inputGlass} h-7 flex-1`}
                    />
                    <button type="submit" className={primaryCta}>
                      {t("app.add")}
                    </button>
                  </form>
                )}
              </div>
            )}

            {!loaded && !error && (
              <p role="status" className="conch-glass-card rounded-lg px-3 py-4 text-center text-weak">
                {t("app.loadingSnippets")}
              </p>
            )}
            {loaded && !visibleSnippets.length && (
              <p className="conch-glass-card rounded-lg px-3 py-5 text-center text-weak">
                {t("app.noSavedSnippetsYetAdd")}
              </p>
            )}
            {visibleSnippets.length > 0 && (
              <div className="conch-glass-card divide-y divide-white/[0.06] overflow-hidden rounded-lg">
                {visibleSnippets.map((s) => {
                  const params = extractCustomSnippetVars(s.command);
                  const rowKey = `snip-${s.id}`;
                  const copied = copiedKey === rowKey;
                  return (
                    <div key={s.id} className="group px-3 py-2.5 transition-colors hover:bg-white/[0.03]">
                      <div className="mb-1 flex flex-wrap items-center justify-between gap-1.5">
                        <p className="min-w-0 break-words font-medium text-neutral-100">{s.name}</p>
                        {params.length > 0 && (
                          <span className="shrink-0 rounded-full border border-white/[0.12] bg-white/[0.05] px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
                            {params.length} vars
                          </span>
                        )}
                      </div>
                      <code className="block max-h-24 overflow-y-auto whitespace-pre-wrap break-all font-mono text-[11px] leading-relaxed text-weak select-text">
                        {s.command}
                      </code>
                      <div className="mt-2 flex flex-wrap items-center justify-end gap-1 opacity-85 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
                        <button
                          type="button"
                          className={ghostBtn}
                          aria-label={t("app.copyCommand")}
                          title={t("app.copyCommand")}
                          onClick={() => copyCommand(rowKey, renderSnippetContent(s.command))}
                        >
                          {copied ? (
                            <Check size={11} className="text-ok" aria-hidden="true" />
                          ) : (
                            <Copy size={11} aria-hidden="true" />
                          )}
                        </button>
                        <button
                          type="button"
                          className="inline-flex items-center gap-1 rounded-md border border-white/[0.09] bg-white/[0.04] px-2 py-0.5 text-[11px] font-medium text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.1] hover:text-white disabled:opacity-40"
                          disabled={!canInsert}
                          onClick={() => triggerSnippet(s)}
                        >
                          <CornerDownLeft size={11} aria-hidden="true" />
                          {t("app.insert")}
                        </button>
                        <button
                          type="button"
                          className={ghostBtn}
                          disabled={busy}
                          onClick={() => setDraft(s)}
                        >
                          <Pencil size={11} aria-hidden="true" />
                          {t("common.edit")}
                        </button>
                        <button
                          type="button"
                          className={`${ghostBtn} hover:text-danger`}
                          disabled={busy}
                          onClick={() => void deleteSnippet(s.id)}
                        >
                          <Trash2 size={11} aria-hidden="true" />
                          {t("common.delete")}
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}

            <form
              className="conch-glass-card flex flex-col gap-2 rounded-lg p-3"
              onSubmit={(e) => {
                e.preventDefault();
                void saveSnippetItem(draft);
              }}
            >
              <div className="flex items-center justify-between text-[11px] font-medium text-neutral-300">
                <span className="inline-flex items-center gap-1.5">
                  <Plus size={12} className="text-neutral-400" aria-hidden="true" />
                  {draft.id ? t("app.editSnippet") : t("app.newSnippet")}
                </span>
                {draft.id && (
                  <button type="button" className={ghostBtn} onClick={() => setDraft(emptyDraft)}>
                    {t("app.cancelEdit")}
                  </button>
                )}
              </div>
              <input
                aria-label={t("app.snippetName")}
                placeholder={t("settings.name")}
                maxLength={80}
                className={inputGlass}
                value={draft.name}
                onChange={(e) => setDraft({ ...draft, name: e.target.value })}
              />
              {useSqliteSnippets && groups.length > 0 && (
                <Select
                  aria-label={t("shellParity.snippetsGroupName")}
                  className="w-full"
                  value={draft.groupId}
                  onValueChange={(v) => setDraft({ ...draft, groupId: v })}
                  options={[
                    { value: "", label: t("shellParity.snippetsAllGroups") },
                    ...groups.map((g) => ({ value: g.id, label: g.name })),
                  ]}
                />
              )}
              <textarea
                aria-label={t("app.snippetCommand")}
                placeholder={t("app.supportsTemplateVarsEG")}
                rows={3}
                maxLength={16384}
                className={`${inputGlass} resize-y font-mono`}
                value={draft.command}
                onChange={(e) => setDraft({ ...draft, command: e.target.value })}
              />
              <div className="flex justify-end gap-2 pt-0.5">
                <button className={primaryCta} disabled={busy || !loaded}>
                  {busy ? t("common.saving") : draft.id ? t("app.update") : t("app.add")}
                </button>
              </div>
            </form>

            {paramModal &&
              createPortal(
                <div
                  className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 p-4 backdrop-blur-sm"
                  onMouseDown={(e) => {
                    if (e.target === e.currentTarget) setParamModal(null);
                  }}
                >
                  <form
                    role="dialog"
                    aria-modal="true"
                    aria-label={t("app.fillTemplateParameters", { name: paramModal.snippet.name })}
                    className="conch-glass-modal w-full max-w-md space-y-3.5 rounded-xl p-4 text-xs"
                    onSubmit={(e) => {
                      e.preventDefault();
                      const rendered = renderSnippetContent(paramModal.snippet.command, paramModal.values);
                      setParamModal(null);
                      void dispatchCommand(rendered);
                    }}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <h3 className="text-sm font-semibold text-neutral-100">{paramModal.snippet.name}</h3>
                      <button
                        type="button"
                        className={ghostBtn}
                        aria-label={t("common.close")}
                        onClick={() => setParamModal(null)}
                      >
                        <X size={14} aria-hidden="true" />
                      </button>
                    </div>
                    <code className="block max-h-40 overflow-y-auto whitespace-pre-wrap break-all rounded-lg border border-white/[0.08] bg-black/40 p-3 font-mono text-[11px] leading-relaxed text-neutral-200">
                      {renderSnippetContent(paramModal.snippet.command, paramModal.values)}
                    </code>
                    <div className="space-y-2.5">
                      {paramModal.params.map((p, idx) => (
                        <label key={p.name} className="block space-y-1">
                          <span className="font-mono text-[11px] text-weak">{p.name}</span>
                          <input
                            autoFocus={idx === 0}
                            aria-label={t("app.parameter", { name: p.name })}
                            value={paramModal.values[p.name] ?? ""}
                            placeholder={p.defaultValue || t("common.enter", { name: p.name })}
                            onChange={(e) => {
                              const v = e.currentTarget.value;
                              setParamModal((cur) =>
                                cur ? { ...cur, values: { ...cur.values, [p.name]: v } } : null,
                              );
                            }}
                            className={`${inputGlass} w-full font-mono`}
                          />
                        </label>
                      ))}
                    </div>
                    <div className="flex justify-end gap-2 pt-1">
                      <button
                        type="button"
                        className="rounded-lg border border-white/[0.09] bg-white/[0.03] px-3 py-1.5 text-xs text-neutral-300 transition-colors hover:bg-white/[0.08]"
                        onClick={() => setParamModal(null)}
                      >
                        {t("common.cancel")}
                      </button>
                      <button type="submit" className={primaryCta}>
                        {t("app.insertIntoTerminal")}
                      </button>
                    </div>
                  </form>
                </div>,
                document.body,
              )}
          </>
        )}
        {!canInsert && <p className="text-[11px] text-weak">{t("app.switchToAnActiveShell")}</p>}
        {error && (
          <p
            role="alert"
            className="rounded-lg border border-danger/25 bg-danger/10 px-2.5 py-2 break-words text-danger"
          >
            {error}
          </p>
        )}
      </div>
      {confirmDispatch && (
        <ConfirmDialog
          title={
            confirmDispatch.isBroadcast
              ? t("shellParity.snippetsConfirmBroadcastTitle", {
                  count: String(confirmDispatch.targets.length),
                })
              : t("shellParity.snippetsConfirmMultilineTitle")
          }
          message={`${confirmDispatch.hasProd ? t("shellParity.snippetsConfirmProdIncluded") : ""}${confirmDispatch.targets
            .map((tg) =>
              tg.kind === "ssh" && getHostEnv(tg.hostId) === "prod" ? `[PROD] ${tg.title}` : tg.title,
            )
            .join(", ")}`}
          codeBlock={confirmDispatch.preview}
          confirmLabel={t("shellParity.snippetsConfirmExecute")}
          danger={confirmDispatch.hasProd || confirmDispatch.isBroadcast}
          onCancel={() => setConfirmDispatch(null)}
          onConfirm={() => {
            const next = confirmDispatch;
            setConfirmDispatch(null);
            void executeDispatchTargets(next.targets, next.payload, next.isBroadcast);
          }}
        />
      )}
    </section>
  );
}
