import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useShallow } from "zustand/react/shallow";
import { Check, ChevronDown, ChevronLeft, ChevronRight, Plus, Search, X } from "lucide-react";
import { useSessionStore, type Tab, workspaceId } from "../stores/sessions";
import { getHostEnv, HOST_ENV_EVENT, HOST_ENV_META, type HostEnv } from "../lib/pasteGuard";
import { getHostColor, HOST_COLOR_EVENT, HOST_COLOR_META } from "../lib/hostTags";
import { useI18nStore } from "../lib/i18n";

// 状态点：reconnecting 黄、closed/failed 红、connecting 灰色脉冲、open 悬停时绿
function dotClass(status: Tab["status"]): string {
  switch (status) {
    case "reconnecting":
      return "bg-warn";
    case "closed":
    case "failed":
      return "bg-danger";
    case "connecting":
      return "bg-neutral-500 animate-pulse";
    default:
      return "bg-ok";
  }
}

function resolveGroupEnv(members: Tab[]): HostEnv {
  const rank: Record<HostEnv, number> = { prod: 3, staging: 2, dev: 1, "": 0 };
  let best: HostEnv = "";
  for (const m of members) {
    if (m.kind !== "ssh") continue;
    const e = getHostEnv(m.hostId);
    if (rank[e] > rank[best]) best = e;
  }
  return best;
}

export function TabBar({
  onSelect,
  onActivate,
  actions,
  className = "",
}: {
  onSelect?: () => void;
  /** Called whenever the user picks or opens a tab, so full pages can yield to the workspace. */
  onActivate?: () => void;
  actions?: React.ReactNode;
  className?: string;
}) {
  const { tabs, activeId, setActive, closeWorkspace, openLocalTab, layouts } = useSessionStore(
    useShallow((s) => ({
      tabs: s.tabs,
      activeId: s.activeId,
      setActive: s.setActive,
      closeWorkspace: s.closeWorkspace,
      openLocalTab: s.openLocalTab,
      layouts: s.layouts,
    })),
  );
  const t = useI18nStore((s) => s.t);
  const [, setTagTick] = useState(0);
  const [canScrollLeft, setCanScrollLeft] = useState(false);
  const [canScrollRight, setCanScrollRight] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [menuQuery, setMenuQuery] = useState("");
  const stripRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const tabRefs = useRef<Map<string, HTMLDivElement>>(new Map());

  useEffect(() => {
    const sync = () => setTagTick((n) => n + 1);
    window.addEventListener(HOST_ENV_EVENT, sync);
    window.addEventListener(HOST_COLOR_EVENT, sync);
    return () => {
      window.removeEventListener(HOST_ENV_EVENT, sync);
      window.removeEventListener(HOST_COLOR_EVENT, sync);
    };
  }, []);

  const groups = useMemo(() => {
    const raw = [...new Set(tabs.map(workspaceId))].map((id) => ({
      id,
      members: tabs.filter((tab) => workspaceId(tab) === id),
    }));
    const titleTotals = new Map<string, number>();
    for (const g of raw) {
      const title = g.members[0]?.title ?? "";
      titleTotals.set(title, (titleTotals.get(title) ?? 0) + 1);
    }
    const titleSeen = new Map<string, number>();
    return raw.map((g) => {
      const title = g.members[0]?.title ?? "";
      const index = (titleSeen.get(title) ?? 0) + 1;
      titleSeen.set(title, index);
      return {
        ...g,
        duplicateIndex: (titleTotals.get(title) ?? 0) > 1 ? index : null,
      };
    });
  }, [tabs]);

  const updateScrollEdges = useCallback(() => {
    const el = stripRef.current;
    if (!el) {
      setCanScrollLeft(false);
      setCanScrollRight(false);
      return;
    }
    const maxScroll = Math.max(0, el.scrollWidth - el.clientWidth);
    setCanScrollLeft(el.scrollLeft > 2);
    setCanScrollRight(maxScroll - el.scrollLeft > 2);
  }, []);

  useEffect(() => {
    updateScrollEdges();
    const el = stripRef.current;
    if (!el) return;
    el.addEventListener("scroll", updateScrollEdges, { passive: true });
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(updateScrollEdges);
    observer?.observe(el);
    window.addEventListener("resize", updateScrollEdges);
    return () => {
      el.removeEventListener("scroll", updateScrollEdges);
      observer?.disconnect();
      window.removeEventListener("resize", updateScrollEdges);
    };
  }, [groups.length, updateScrollEdges]);

  // Keep the active server tab scrolled into view when opening or switching among many servers.
  useEffect(() => {
    if (!activeId) return;
    const activeGroup = groups.find((g) => g.members.some((m) => m.id === activeId));
    if (!activeGroup) return;
    const node = tabRefs.current.get(activeGroup.id);
    if (node && typeof node.scrollIntoView === "function") {
      node.scrollIntoView({ inline: "nearest", block: "nearest" });
    }
    updateScrollEdges();
  }, [activeId, groups, updateScrollEdges]);

  // Close the all-tabs switcher popover on outside click or Escape.
  useEffect(() => {
    if (!menuOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
        setMenuQuery("");
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setMenuOpen(false);
        setMenuQuery("");
      }
    };
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [menuOpen]);

  const scrollByStep = (delta: number) => {
    const el = stripRef.current;
    if (!el) return;
    el.scrollTo({ left: el.scrollLeft + delta, behavior: "smooth" });
  };

  const handleStripWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    const el = stripRef.current;
    if (!el || el.scrollWidth <= el.clientWidth) return;
    if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
      el.scrollLeft += e.deltaY;
      updateScrollEdges();
    }
  };

  const overflowing = canScrollLeft || canScrollRight;
  const showOverflowMenu = overflowing || groups.length >= 4;
  const filteredGroups = useMemo(() => {
    const q = menuQuery.trim().toLowerCase();
    if (!q) return groups;
    return groups.filter((g) =>
      g.members.some(
        (m) =>
          m.title.toLowerCase().includes(q) ||
          (m.kind === "ssh" && (getHostEnv(m.hostId) || "").toLowerCase().includes(q)),
      ),
    );
  }, [groups, menuQuery]);

  const activateGroup = (tab: Tab) => {
    setActive(tab.id);
    onActivate?.();
    onSelect?.();
  };

  return (
    <div className={`flex min-w-0 items-center gap-1 ${className}`} aria-label={t("shell.tabs")}>
      {canScrollLeft && (
        <button
          type="button"
          data-tauri-drag-region="false"
          aria-label={t("shell.scrollTabsLeft")}
          title={t("shell.scrollTabsLeft")}
          onClick={() => scrollByStep(-220)}
          className="ui-icon-btn ui-icon-btn-sm shrink-0"
        >
          <ChevronLeft size={13} aria-hidden="true" />
        </button>
      )}
      <div
        ref={stripRef}
        onWheel={handleStripWheel}
        className="app-tab-strip flex min-w-0 items-center gap-1 overflow-x-auto"
      >
        {groups.map(({ id, members, duplicateIndex }) => {
          const tab = members.find((x) => x.id === layouts[id]?.activeId) ?? members[0];
          const selected = members.some((x) => x.id === activeId);
          const status =
            members.find((x) => x.status === "failed" || x.status === "reconnecting")?.status ?? tab.status;
          const env = resolveGroupEnv(members);
          const envMeta = env ? HOST_ENV_META[env] : null;
          const color = members[0].kind === "ssh" ? getHostColor(members[0].hostId) : "";
          const colorMeta = color ? HOST_COLOR_META[color] : null;
          const fullTitle =
            duplicateIndex != null ? `${members[0].title} #${duplicateIndex}` : members[0].title;
          return (
            <div
              key={id}
              ref={(node) => {
                if (node) tabRefs.current.set(id, node);
                else tabRefs.current.delete(id);
              }}
              data-tauri-drag-region="false"
              data-selected={selected ? "true" : undefined}
              title={
                members.length > 1
                  ? `${fullTitle} · ${t("shell.panes", { count: members.length })}`
                  : fullTitle
              }
              onClick={() => activateGroup(tab)}
              className={`app-tab group relative flex h-7 w-fit min-w-[104px] max-w-[192px] shrink-0 cursor-pointer select-none items-center gap-1.5 overflow-hidden rounded-lg border pr-1 pl-2.5 text-xs transition-colors ${
                selected
                  ? "border-white/[0.11] bg-[#222227] font-medium text-white shadow-[inset_0_1px_0_rgba(255,255,255,0.06)]"
                  : "border-transparent text-weak hover:bg-white/[0.05] hover:text-neutral-200"
              }`}
            >
              <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${dotClass(status)}`} />
              {colorMeta && (
                <span
                  className={`h-2 w-2 shrink-0 rounded-full ${colorMeta.swatchClass}`}
                  title={t("shell.colorMarker", { label: colorMeta.label })}
                />
              )}
              {envMeta && (
                <span
                  className={`shrink-0 rounded px-1 font-mono text-[9px] font-medium leading-3.5 ${envMeta.badgeClass}`}
                  title={envMeta.title}
                >
                  {envMeta.label}
                </span>
              )}
              <button className="min-w-0 flex-1 truncate text-left" aria-pressed={selected}>
                {members[0].title}
              </button>
              {duplicateIndex != null && (
                <span className="shrink-0 font-mono text-[10px] text-neutral-500">#{duplicateIndex}</span>
              )}
              {members.length > 1 && (
                <span
                  className="shrink-0 rounded bg-white/[0.06] px-1 font-mono text-[10px] text-weak"
                  title={t("shell.panes", { count: members.length })}
                >
                  {t("shell.splitCount", { count: members.length })}
                </span>
              )}
              <button
                className={`shrink-0 rounded p-0.5 text-weak hover:bg-white/10 hover:text-neutral-100 focus:opacity-100 group-hover:opacity-100 ${selected ? "opacity-70" : "opacity-0"}`}
                title={members.length > 1 ? t("shell.closeAllPanes") : t("shell.closeTab")}
                aria-label={t("shell.closeTabNamed", { title: members[0].title })}
                onClick={(e) => {
                  e.stopPropagation();
                  void closeWorkspace(id);
                }}
              >
                <X size={11} />
              </button>
            </div>
          );
        })}
      </div>
      {canScrollRight && (
        <button
          type="button"
          data-tauri-drag-region="false"
          aria-label={t("shell.scrollTabsRight")}
          title={t("shell.scrollTabsRight")}
          onClick={() => scrollByStep(220)}
          className="ui-icon-btn ui-icon-btn-sm shrink-0"
        >
          <ChevronRight size={13} aria-hidden="true" />
        </button>
      )}
      {showOverflowMenu && (
        <div className="relative shrink-0" ref={menuRef} data-tauri-drag-region="false">
          <button
            type="button"
            data-testid="tabbar-overflow-trigger"
            aria-label={t("shell.allTabs", { count: groups.length })}
            aria-expanded={menuOpen}
            title={t("shell.allTabs", { count: groups.length })}
            onClick={() => setMenuOpen((open) => !open)}
            className="inline-flex h-7 shrink-0 items-center gap-1 rounded-lg border border-edge/80 bg-panel/80 px-2 font-mono text-[11px] text-neutral-300 transition-colors hover:border-white/20 hover:bg-raised hover:text-white"
          >
            <span>{groups.length}</span>
            <ChevronDown size={12} aria-hidden="true" className="text-weak" />
          </button>
          {menuOpen && (
            <div
              role="menu"
              data-testid="tabbar-overflow-menu"
              aria-label={t("shell.allTabs", { count: groups.length })}
              className="absolute right-0 top-full z-50 mt-1.5 w-72 rounded-xl border border-edge bg-panel p-1.5 shadow-2xl"
            >
              {groups.length > 5 && (
                <div className="relative mb-1.5 px-1">
                  <Search
                    size={12}
                    aria-hidden="true"
                    className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-weak"
                  />
                  <input
                    autoFocus
                    type="text"
                    value={menuQuery}
                    onChange={(e) => setMenuQuery(e.target.value)}
                    placeholder={t("shell.filterTabs")}
                    aria-label={t("shell.filterTabs")}
                    className="w-full rounded-lg border border-edge bg-bg py-1.5 pr-2.5 pl-7 text-xs text-neutral-100 placeholder:text-weak focus:border-white/25 focus:outline-none"
                  />
                </div>
              )}
              <div className="max-h-72 space-y-0.5 overflow-y-auto">
                {filteredGroups.length === 0 ? (
                  <p className="px-2.5 py-3 text-center text-xs text-weak">{t("shell.noMatchingTabs")}</p>
                ) : (
                  filteredGroups.map(({ id, members, duplicateIndex }) => {
                    const tab = members.find((x) => x.id === layouts[id]?.activeId) ?? members[0];
                    const selected = members.some((x) => x.id === activeId);
                    const status =
                      members.find((x) => x.status === "failed" || x.status === "reconnecting")?.status ??
                      tab.status;
                    const env = resolveGroupEnv(members);
                    const envMeta = env ? HOST_ENV_META[env] : null;
                    const color = members[0].kind === "ssh" ? getHostColor(members[0].hostId) : "";
                    const colorMeta = color ? HOST_COLOR_META[color] : null;
                    return (
                      <div
                        key={id}
                        role="menuitem"
                        onClick={() => {
                          activateGroup(tab);
                          setMenuOpen(false);
                          setMenuQuery("");
                        }}
                        className={`group flex cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-xs transition-colors ${
                          selected
                            ? "bg-white/[0.08] font-medium text-white"
                            : "text-neutral-300 hover:bg-white/[0.05] hover:text-white"
                        }`}
                      >
                        <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${dotClass(status)}`} />
                        {colorMeta && (
                          <span className={`h-2 w-2 shrink-0 rounded-full ${colorMeta.swatchClass}`} />
                        )}
                        {envMeta && (
                          <span
                            className={`shrink-0 rounded px-1 font-mono text-[9px] font-medium leading-3.5 ${envMeta.badgeClass}`}
                          >
                            {envMeta.label}
                          </span>
                        )}
                        <span className="min-w-0 flex-1 truncate">{members[0].title}</span>
                        {duplicateIndex != null && (
                          <span className="shrink-0 font-mono text-[10px] text-neutral-500">
                            #{duplicateIndex}
                          </span>
                        )}
                        {members.length > 1 && (
                          <span className="shrink-0 rounded bg-white/[0.06] px-1 font-mono text-[10px] text-weak">
                            {t("shell.splitCount", { count: members.length })}
                          </span>
                        )}
                        {selected && (
                          <Check size={12} aria-hidden="true" className="shrink-0 text-neutral-200" />
                        )}
                        <button
                          type="button"
                          aria-label={t("shell.closeTabNamed", { title: members[0].title })}
                          onClick={(e) => {
                            e.stopPropagation();
                            void closeWorkspace(id);
                          }}
                          className="shrink-0 rounded p-0.5 text-weak opacity-0 transition-opacity hover:bg-white/10 hover:text-white group-hover:opacity-100"
                        >
                          <X size={11} />
                        </button>
                      </div>
                    );
                  })
                )}
              </div>
            </div>
          )}
        </div>
      )}
      <button
        data-tauri-drag-region="false"
        onClick={(e) => {
          if (e.detail <= 1) {
            onActivate?.();
            void openLocalTab();
          }
        }}
        title={`${t("tabbar.newLocal")} · ⌘T`}
        aria-label={t("tabbar.newLocal")}
        className="ui-icon-btn ui-icon-btn-sm shrink-0"
      >
        <Plus size={14} />
      </button>
      {actions}
    </div>
  );
}
