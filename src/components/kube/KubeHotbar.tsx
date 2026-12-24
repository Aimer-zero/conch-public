import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  ChevronDown,
  ExternalLink,
  LayoutGrid,
  Pencil,
  Pin,
  PinOff,
  RotateCcw,
  Save,
  TerminalSquare,
  Trash2,
  X,
} from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { resolveClusterAppearance } from "../../lib/clusterAppearance";
import { KUBE_CLUSTER_PREFS_EVENT } from "../../lib/kubeClusterPrefs";
import {
  workspaceToolsIpc,
  type ClosedWindowEntry,
  type NamedWindowLayout,
} from "../../lib/workspaceToolsIpc";
import { useToastStore } from "../../stores/toast";
import { hasVisibleDialog } from "../../lib/useDialog";
import { EmbeddedAskAiTerminal, ExternalAiToolsMenu } from "../agent/ExternalAiToolsMenu";
import {
  clusterDisplayName,
  clusterKey,
  clusterLabel,
  clusterScope,
  type Cluster,
  type Favorite,
} from "./kubePanelTypes";

export function KubeHotbar({
  visible = true,
  activeCluster,
  activeNamespace,
  allClusters,
  favorites,
  onSelectCluster,
  onTogglePin,
  onPopOutWindow,
  canPopOut,
  canGoBack = false,
  canGoForward = false,
  onGoBack,
  onGoForward,
}: {
  visible?: boolean;
  activeCluster: Cluster | undefined;
  activeNamespace?: string;
  allClusters: Cluster[];
  favorites: Favorite[];
  onSelectCluster: (cluster: Cluster) => void;
  onTogglePin: (cluster: Cluster) => void;
  onPopOutWindow?: () => void;
  canPopOut?: boolean;
  canGoBack?: boolean;
  canGoForward?: boolean;
  onGoBack?: () => void;
  onGoForward?: () => void;
}) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);
  const [, setAppearanceTick] = useState(0);
  const [layoutsOpen, setLayoutsOpen] = useState(false);
  const [shellMenuOpen, setShellMenuOpen] = useState(false);
  const [closedWindows, setClosedWindows] = useState<ClosedWindowEntry[]>([]);
  const [layouts, setLayouts] = useState<NamedWindowLayout[]>([]);
  const [layoutName, setLayoutName] = useState("");
  const [renameTitle, setRenameTitle] = useState("");
  const [activeClusterShell, setActiveClusterShell] = useState<{
    sid: string;
    title: string;
    context: string;
  } | null>(null);

  const layoutsRef = useRef<HTMLDivElement>(null);
  const shellMenuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const bump = () => setAppearanceTick((v) => v + 1);
    window.addEventListener(KUBE_CLUSTER_PREFS_EVENT, bump);
    return () => window.removeEventListener(KUBE_CLUSTER_PREFS_EVENT, bump);
  }, []);

  const refreshLayouts = useCallback(async () => {
    try {
      const [closed, saved] = await Promise.all([
        workspaceToolsIpc.kubeWindowClosedList(),
        workspaceToolsIpc.kubeWindowLayoutsList(),
      ]);
      setClosedWindows(closed);
      setLayouts(saved);
    } catch {
      // Non-Tauri test runtime
    }
  }, []);

  useEffect(() => {
    if (!layoutsOpen) return;
    void refreshLayouts();
    const onDown = (e: MouseEvent) => {
      if (layoutsRef.current && !layoutsRef.current.contains(e.target as Node)) {
        setLayoutsOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [layoutsOpen, refreshLayouts]);

  useEffect(() => {
    if (!shellMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (shellMenuRef.current && !shellMenuRef.current.contains(e.target as Node)) {
        setShellMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [shellMenuOpen]);

  const pinnedClusters = favorites
    .map((fav) => allClusters.find((c) => clusterKey(c) === fav.key))
    .filter((c): c is Cluster => Boolean(c))
    .slice(0, 9);

  const activeKey = activeCluster ? clusterKey(activeCluster) : "";
  const activeIsPinned = Boolean(activeCluster && favorites.some((f) => f.key === activeKey));

  // Alt+1..9 instant hotbar switching (only while Kubernetes panel is visible & focus is outside terminals/inputs/dialogs)
  useEffect(() => {
    if (!visible || !pinnedClusters.length) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (!event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
      if (hasVisibleDialog()) return;
      const target = event.target instanceof HTMLElement ? event.target : null;
      if (target?.closest(".xterm, input, textarea, select, [contenteditable]")) return;
      const idx = Number.parseInt(event.key, 10) - 1;
      if (idx >= 0 && idx < pinnedClusters.length) {
        const targetCluster = pinnedClusters[idx];
        if (targetCluster) {
          event.preventDefault();
          onSelectCluster(targetCluster);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [visible, pinnedClusters, onSelectCluster]);

  const activeClusterRef = useRef(activeCluster);
  activeClusterRef.current = activeCluster;
  const activeNamespaceRef = useRef(activeNamespace);
  activeNamespaceRef.current = activeNamespace;

  const openClusterShell = useCallback(
    async (kind: "shell" | "k9s") => {
      const clusterTarget = activeClusterRef.current;
      if (!clusterTarget) return;
      setShellMenuOpen(false);
      const scope = clusterScope(clusterTarget, activeNamespaceRef.current ?? "");
      try {
        const res = await workspaceToolsIpc.aiToolsOpenClusterShell({
          context: scope.context,
          profile: scope.profile,
          namespace: scope.namespace || undefined,
          kind,
        });
        setActiveClusterShell((prev) => {
          if (prev && prev.sid !== res.sid) {
            void ipc.sessionClose(prev.sid).catch(() => {});
          }
          return {
            sid: res.sid,
            title: kind === "k9s" ? `k9s · ${clusterTarget.name}` : `Cluster Shell · ${clusterTarget.name}`,
            context: res.context,
          };
        });
      } catch (e) {
        pushToast("error", String(e));
      }
    },
    [pushToast],
  );

  useEffect(() => {
    const onRequest = (ev: Event) => {
      const detail = (ev as CustomEvent<{ kind?: "shell" | "k9s" }>).detail;
      if (detail?.kind === "shell" || detail?.kind === "k9s") {
        void openClusterShell(detail.kind);
      }
    };
    window.addEventListener("conch-kube-open-cluster-shell", onRequest);
    return () => window.removeEventListener("conch-kube-open-cluster-shell", onRequest);
  }, [openClusterShell]);

  if (!pinnedClusters.length && !activeCluster) return null;

  const activeScope = activeCluster ? clusterScope(activeCluster, activeNamespace ?? "") : undefined;

  return (
    <>
      <div
        aria-label={t("kube.hotbar.label")}
        className="flex h-9 shrink-0 items-center gap-1.5 border-b border-edge bg-sidebar/90 px-2.5 text-[11px]"
      >
        {/* Per-Window Back / Forward History Navigation */}
        {(onGoBack || onGoForward) && (
          <div className="flex shrink-0 items-center gap-0.5 border-r border-edge pr-1.5">
            <button
              type="button"
              disabled={!canGoBack}
              onClick={onGoBack}
              title={t("kube.navHistory.back")}
              aria-label={t("kube.navHistory.back")}
              className="rounded p-1 text-neutral-300 transition-colors hover:bg-raised hover:text-neutral-100 disabled:opacity-35"
            >
              <ArrowLeft size={12} aria-hidden="true" />
            </button>
            <button
              type="button"
              disabled={!canGoForward}
              onClick={onGoForward}
              title={t("kube.navHistory.forward")}
              aria-label={t("kube.navHistory.forward")}
              className="rounded p-1 text-neutral-300 transition-colors hover:bg-raised hover:text-neutral-100 disabled:opacity-35"
            >
              <ArrowRight size={12} aria-hidden="true" />
            </button>
          </div>
        )}

        {pinnedClusters.length > 0 && (
          <span className="shrink-0 font-mono text-[10px] uppercase tracking-wider text-weak">
            {t("kube.hotbar.label")}
          </span>
        )}
        <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
          {pinnedClusters.map((item, idx) => {
            const key = clusterKey(item);
            const selected = key === activeKey;
            const label = clusterLabel(item);
            const appearance = resolveClusterAppearance(clusterScope(item, ""), item.name);
            return (
              <div
                key={key}
                className={`group inline-flex shrink-0 items-center gap-1 rounded-md border px-2 py-0.5 transition-colors ${
                  selected
                    ? "border-accent/45 bg-accent/12 text-neutral-100"
                    : "border-edge bg-panel text-neutral-300 hover:border-white/[0.16] hover:text-neutral-100"
                }`}
              >
                <button
                  type="button"
                  onClick={() => onSelectCluster(item)}
                  title={`${label} (Alt+${idx + 1})`}
                  className="inline-flex items-center gap-1.5"
                >
                  {appearance.iconDataUrl ? (
                    <img src={appearance.iconDataUrl} alt="" className="size-3.5 rounded-sm object-cover" />
                  ) : appearance.color ? (
                    <span
                      className="size-2 shrink-0 rounded-full"
                      style={{ backgroundColor: appearance.color }}
                    />
                  ) : null}
                  <span className="font-mono text-[9px] text-weak">{idx + 1}</span>
                  <span className="max-w-32 truncate font-medium">{clusterDisplayName(item)}</span>
                </button>
                <button
                  type="button"
                  aria-label={`${t("kube.hotbar.unpin")} ${label}`}
                  onClick={() => onTogglePin(item)}
                  className="rounded p-0.5 text-weak opacity-0 transition-opacity hover:text-neutral-100 group-hover:opacity-100"
                >
                  <X size={10} aria-hidden="true" />
                </button>
              </div>
            );
          })}
        </div>

        <div className="flex shrink-0 items-center gap-1">
          {/* Cluster-Scoped Shell / k9s Launcher (dock-actions-menu) */}
          {activeCluster && (
            <div ref={shellMenuRef} className="relative">
              <button
                type="button"
                aria-expanded={shellMenuOpen}
                onClick={() => setShellMenuOpen((v) => !v)}
                title={t("kube.dockMenu.title")}
                className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-0.5 text-[10px] text-neutral-200 transition-colors hover:border-white/[0.16] hover:bg-raised"
              >
                <TerminalSquare size={10} aria-hidden="true" />
                <span>{t("kube.dockMenu.shellBtn")}</span>
                <ChevronDown size={10} className="text-weak" />
              </button>
              {shellMenuOpen && (
                <div className="absolute right-0 top-full z-50 mt-1 w-max min-w-40 overflow-hidden rounded-lg border border-edge bg-panel p-1 shadow-2xl">
                  <button
                    type="button"
                    onClick={() => void openClusterShell("shell")}
                    className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-200 hover:bg-raised"
                  >
                    <TerminalSquare size={12} className="shrink-0 text-weak" aria-hidden="true" />
                    {t("kube.dockMenu.clusterShell")}
                  </button>
                  <button
                    type="button"
                    onClick={() => void openClusterShell("k9s")}
                    className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-200 hover:bg-raised"
                  >
                    <TerminalSquare size={12} className="shrink-0 text-weak" aria-hidden="true" />
                    {t("kube.dockMenu.k9sTerminal")}
                  </button>
                </div>
              )}
            </div>
          )}

          {/* Cluster-Scoped External AI Coding Agent Switcher */}
          {activeCluster && activeScope && (
            <ExternalAiToolsMenu
              compact
              popoverDirection="down"
              cluster={{
                context: activeScope.context,
                profile: activeScope.profile,
                label: activeCluster.name,
                namespace: activeNamespace,
              }}
            />
          )}

          {/* Window Layouts & Reopen Closed (Cmd+Shift+T) + Rename */}
          <div ref={layoutsRef} className="relative">
            <button
              type="button"
              onClick={() => setLayoutsOpen((v) => !v)}
              title={t("kube.windows.layoutsTitle")}
              className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-0.5 text-[10px] text-weak transition-colors hover:border-white/[0.16] hover:text-neutral-100"
            >
              <LayoutGrid size={10} aria-hidden="true" />
              <span>{t("kube.windows.layoutsBtn")}</span>
            </button>
            {layoutsOpen && (
              <div className="absolute right-0 top-full z-50 mt-1 w-72 space-y-3 rounded-xl border border-edge bg-panel p-3 text-xs shadow-2xl">
                <div className="flex items-center justify-between">
                  <span className="font-semibold text-neutral-100">{t("kube.windows.layoutsTitle")}</span>
                  <button
                    type="button"
                    disabled={closedWindows.length === 0}
                    onClick={async () => {
                      try {
                        const opened = await workspaceToolsIpc.kubeWindowReopenLast();
                        if (opened) {
                          pushToast("success", t("kube.windows.reopened"));
                          void refreshLayouts();
                        }
                      } catch (e) {
                        pushToast("error", String(e));
                      }
                    }}
                    className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-2 py-0.5 text-[11px] text-accent hover:bg-raised disabled:opacity-40"
                    title="⌘⇧T"
                  >
                    <RotateCcw size={11} />
                    {t("kube.windows.reopenClosed")} ({closedWindows.length})
                  </button>
                </div>

                {/* Rename current window */}
                <div className="flex items-center gap-1.5">
                  <input
                    type="text"
                    value={renameTitle}
                    onChange={(e) => setRenameTitle(e.target.value)}
                    placeholder={t("kube.windows.renamePlaceholder")}
                    className="min-w-0 flex-1 rounded border border-edge bg-bg px-2 py-1 text-[11px] text-neutral-100"
                  />
                  <button
                    type="button"
                    disabled={!renameTitle.trim()}
                    onClick={async () => {
                      try {
                        await workspaceToolsIpc.kubeWindowRename(renameTitle.trim());
                        setRenameTitle("");
                        pushToast("success", t("kube.windows.renamed"));
                      } catch (e) {
                        pushToast("error", String(e));
                      }
                    }}
                    className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-2 py-1 text-[11px] text-neutral-200 hover:bg-raised disabled:opacity-40"
                  >
                    <Pencil size={11} />
                  </button>
                </div>

                {/* Save Named Layout */}
                <div className="flex items-center gap-1.5 border-t border-edge pt-2.5">
                  <input
                    type="text"
                    value={layoutName}
                    onChange={(e) => setLayoutName(e.target.value)}
                    placeholder={t("kube.windows.saveLayoutPlaceholder")}
                    className="min-w-0 flex-1 rounded border border-edge bg-bg px-2 py-1 text-[11px] text-neutral-100"
                  />
                  <button
                    type="button"
                    disabled={!layoutName.trim()}
                    onClick={async () => {
                      try {
                        const next = await workspaceToolsIpc.kubeWindowLayoutSave(layoutName.trim());
                        setLayouts(next);
                        setLayoutName("");
                        pushToast("success", t("kube.windows.layoutSaved"));
                      } catch (e) {
                        pushToast("error", String(e));
                      }
                    }}
                    className="inline-flex items-center gap-1 rounded bg-accent px-2 py-1 text-[11px] text-white hover:opacity-90 disabled:opacity-40"
                  >
                    <Save size={11} />
                  </button>
                </div>

                {/* Saved Layouts List */}
                <div className="max-h-36 space-y-1 overflow-y-auto">
                  {layouts.length === 0 ? (
                    <div className="py-2 text-center text-[11px] text-weak">
                      {t("kube.windows.noLayouts")}
                    </div>
                  ) : (
                    layouts.map((l) => (
                      <div
                        key={l.name}
                        className="flex items-center justify-between rounded border border-edge bg-bg px-2 py-1.5"
                      >
                        <button
                          type="button"
                          onClick={async () => {
                            try {
                              const count = await workspaceToolsIpc.kubeWindowLayoutRestore(l.name);
                              pushToast(
                                "success",
                                t("kube.windows.layoutRestored", { count: String(count) }),
                              );
                              setLayoutsOpen(false);
                            } catch (e) {
                              pushToast("error", String(e));
                            }
                          }}
                          className="min-w-0 flex-1 text-left"
                        >
                          <div className="truncate font-medium text-neutral-100">{l.name}</div>
                          <div className="text-[10px] text-weak">{l.windows.length} windows</div>
                        </button>
                        <button
                          type="button"
                          onClick={async () => {
                            const next = await workspaceToolsIpc.kubeWindowLayoutDelete(l.name);
                            setLayouts(next);
                          }}
                          className="rounded p-1 text-weak hover:text-danger"
                          aria-label={t("common.delete")}
                        >
                          <Trash2 size={11} />
                        </button>
                      </div>
                    ))
                  )}
                </div>
              </div>
            )}
          </div>

          {activeCluster && (
            <button
              type="button"
              onClick={() => onTogglePin(activeCluster)}
              title={activeIsPinned ? t("kube.hotbar.unpin") : t("kube.hotbar.pinCurrent")}
              className={`inline-flex items-center gap-1 rounded border px-2 py-0.5 text-[10px] transition-colors ${
                activeIsPinned
                  ? "border-accent/40 bg-accent/10 text-accent"
                  : "border-edge bg-panel text-weak hover:text-neutral-100"
              }`}
            >
              {activeIsPinned ? (
                <PinOff size={10} aria-hidden="true" />
              ) : (
                <Pin size={10} aria-hidden="true" />
              )}
              <span>{activeIsPinned ? t("kube.hotbar.unpin") : t("kube.hotbar.pinCurrent")}</span>
            </button>
          )}
          {canPopOut && onPopOutWindow && (
            <button
              type="button"
              onClick={onPopOutWindow}
              title={t("kube.hotbar.popOut")}
              className="inline-flex items-center gap-1 rounded border border-edge bg-panel px-2 py-0.5 text-[10px] text-weak transition-colors hover:border-white/[0.16] hover:text-neutral-100"
            >
              <ExternalLink size={10} aria-hidden="true" />
              <span>{t("kube.hotbar.popOut")}</span>
            </button>
          )}
        </div>
      </div>

      {activeClusterShell && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4"
          role="dialog"
          aria-modal="true"
          aria-label={activeClusterShell.title}
        >
          <div className="w-full max-w-4xl">
            <EmbeddedAskAiTerminal
              ptySessionId={activeClusterShell.sid}
              toolName={activeClusterShell.title}
              sessionId={activeClusterShell.sid}
              cwd=""
              clusterLabel={activeClusterShell.context}
              onClose={() => setActiveClusterShell(null)}
            />
          </div>
        </div>
      )}
    </>
  );
}
