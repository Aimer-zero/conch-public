import { useEffect, useMemo, useState, type ComponentType } from "react";
import {
  BookOpen,
  Bot,
  Boxes,
  Code2,
  Columns2,
  Command,
  CornerDownLeft,
  Cpu,
  Globe,
  History,
  Keyboard,
  Layers,
  Maximize2,
  Network,
  Play,
  Puzzle,
  Rows2,
  ScanLine,
  Search,
  SearchX,
  Server,
  Settings,
  Terminal,
  X,
  Zap,
} from "lucide-react";
import { useDialog } from "../lib/useDialog";
import { useI18nStore, tr } from "../lib/i18n";

export interface PaletteAction {
  id: string;
  label: string;
  hint?: string;
  keywords?: string;
  group?: string;
  shortcut?: string;
  run: () => void;
}

interface ActionMeta {
  groupLabel: string;
  Icon: ComponentType<{ size?: number; className?: string; "aria-hidden"?: boolean }>;
  shortcut?: string;
}

const isMac =
  typeof navigator !== "undefined" && /Mac|iPhone|iPad/i.test(navigator.platform || navigator.userAgent);

function inferActionMeta(action: PaletteAction, en: boolean): ActionMeta {
  const id = action.id;
  const customGroup = action.group?.trim();

  if (id === "host" || id.startsWith("host-")) {
    return {
      groupLabel: customGroup || tr(en, "app.hostsConnections"),
      Icon: Server,
      shortcut: action.shortcut,
    };
  }
  if (id === "quick" || id === "ssh") {
    return {
      groupLabel: customGroup || tr(en, "app.hostsConnections"),
      Icon: Zap,
      shortcut: action.shortcut,
    };
  }
  if (id.startsWith("ext-")) {
    return {
      groupLabel: customGroup || tr(en, "extensions.paletteGroup"),
      Icon: Puzzle,
      shortcut: action.shortcut,
    };
  }
  if (id.startsWith("kube-")) {
    return {
      groupLabel: customGroup || tr(en, "app.kubernetesResources"),
      Icon: Boxes,
      shortcut: action.shortcut,
    };
  }
  if (id === "local") {
    return {
      groupLabel: customGroup || tr(en, "app.terminalPanes"),
      Icon: Terminal,
      shortcut: action.shortcut ?? (isMac ? "⌘T" : undefined),
    };
  }
  if (id === "columns" || id === "rows" || id === "unsplit") {
    return {
      groupLabel: customGroup || tr(en, "app.terminalPanes"),
      Icon: id === "columns" ? Columns2 : id === "rows" ? Rows2 : Maximize2,
      shortcut:
        action.shortcut ??
        (id === "columns" ? (isMac ? "⌘D" : "Ctrl+⇧D") : id === "rows" && isMac ? "⌘⇧D" : undefined),
    };
  }
  if (id.startsWith("t-") || action.hint === "local" || action.hint === "ssh") {
    return {
      groupLabel: customGroup || tr(en, "app.openSessions"),
      Icon: action.hint === "ssh" ? Server : Terminal,
      shortcut: action.shortcut,
    };
  }
  if (id === "workspace" || id === "workspaces" || id.startsWith("workspace-")) {
    return {
      groupLabel: customGroup || tr(en, "app.workspaces2"),
      Icon: Layers,
      shortcut: action.shortcut,
    };
  }
  if (id === "snippet" || id === "snippets" || id.startsWith("snippet-") || id === "history") {
    return {
      groupLabel: customGroup || tr(en, "app.commandsSnippets"),
      Icon: id === "history" ? History : Code2,
      shortcut: action.shortcut,
    };
  }
  if (
    id === "task" ||
    id.startsWith("task-") ||
    id.startsWith("agent-") ||
    id === "playbook" ||
    id === "batch"
  ) {
    return {
      groupLabel: customGroup || tr(en, "app.aiOperations"),
      Icon: id.startsWith("agent-") ? Bot : id === "playbook" ? BookOpen : id === "batch" ? ScanLine : Play,
      shortcut: action.shortcut,
    };
  }
  if (
    id === "settings" ||
    id === "mcp" ||
    id === "shortcuts" ||
    id === "language" ||
    id === "tunnels" ||
    id === "compose"
  ) {
    const iconMap: Record<string, ActionMeta["Icon"]> = {
      settings: Settings,
      mcp: Cpu,
      shortcuts: Keyboard,
      language: Globe,
      tunnels: Network,
      compose: Boxes,
    };
    return {
      groupLabel: customGroup || tr(en, "app.toolsSettings"),
      Icon: iconMap[id] ?? Settings,
      shortcut: action.shortcut,
    };
  }
  return {
    groupLabel: customGroup || tr(en, "app.actions"),
    Icon: Command,
    shortcut: action.shortcut,
  };
}

export function CommandPalette({
  actions,
  onClose,
  label,
  searchLabel,
  placeholder,
}: {
  actions: PaletteAction[];
  onClose: () => void;
  label?: string;
  searchLabel?: string;
  placeholder?: string;
}) {
  const t = useI18nStore((s) => s.t);
  const en = useI18nStore((s) => s.locale) === "en";
  const resolvedLabel = label ?? t("palette.title");
  const resolvedSearchLabel = searchLabel ?? tr(en, "app.searchCommandsAndConnections");
  const resolvedPlaceholder = placeholder ?? t("palette.placeholder");
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const ref = useDialog(onClose);

  const { groups, flatShown } = useMemo(() => {
    const q = query.trim().toLowerCase();
    const matched = actions
      .filter((a) => {
        if (!q) return true;
        return `${a.label} ${a.hint ?? ""} ${a.keywords ?? ""} ${a.group ?? ""}`.toLowerCase().includes(q);
      })
      .slice(0, 50);

    const byGroup = new Map<string, Array<{ action: PaletteAction; meta: ActionMeta }>>();
    for (const action of matched) {
      const meta = inferActionMeta(action, en);
      const list = byGroup.get(meta.groupLabel);
      if (list) list.push({ action, meta });
      else byGroup.set(meta.groupLabel, [{ action, meta }]);
    }

    const orderedGroups: Array<{
      label: string;
      items: Array<{ action: PaletteAction; meta: ActionMeta; flatIndex: number }>;
    }> = [];
    const flat: PaletteAction[] = [];

    for (const [groupLabel, entries] of byGroup.entries()) {
      const items = entries.map((entry) => {
        const flatIndex = flat.length;
        flat.push(entry.action);
        return { ...entry, flatIndex };
      });
      orderedGroups.push({ label: groupLabel, items });
    }

    return { groups: orderedGroups, flatShown: flat };
  }, [actions, query, en]);

  const safeIndex = flatShown.length ? Math.min(index, flatShown.length - 1) : 0;
  const activeAction = flatShown[safeIndex];

  useEffect(() => {
    if (activeAction) {
      document.getElementById(`palette-${activeAction.id}`)?.scrollIntoView?.({ block: "nearest" });
    }
  }, [safeIndex, query, activeAction?.id]);

  const run = (a: PaletteAction) => {
    onClose();
    a.run();
  };

  return (
    <div
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/70 px-4 pt-[13vh] backdrop-blur-md"
    >
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-label={resolvedLabel}
        className="conch-glass-modal relative w-full max-w-xl overflow-hidden rounded-xl"
      >
        <div className="relative flex items-center gap-2.5 border-b border-edge px-4 py-3">
          <Search size={15} className="shrink-0 text-weak" aria-hidden="true" />
          <input
            aria-label={resolvedSearchLabel}
            placeholder={resolvedPlaceholder}
            className="min-w-0 flex-1 border-0 bg-transparent text-[13.5px] text-neutral-100 placeholder:text-weak/80 outline-none"
            style={{ boxShadow: "none", borderColor: "transparent" }}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setIndex(0);
            }}
            role="combobox"
            aria-expanded="true"
            aria-controls="palette-options"
            aria-activedescendant={activeAction ? `palette-${activeAction.id}` : undefined}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing || e.keyCode === 229) return;
              if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                e.preventDefault();
                const len = Math.max(1, flatShown.length);
                setIndex((i) => (Math.min(i, len - 1) + (e.key === "ArrowDown" ? 1 : -1) + len) % len);
              }
              if (e.key === "Enter" && activeAction) {
                e.preventDefault();
                run(activeAction);
              }
            }}
          />
          {query && (
            <button
              type="button"
              tabIndex={-1}
              aria-label={tr(en, "common.clearSearch")}
              onClick={() => {
                setQuery("");
                setIndex(0);
              }}
              className="flex h-5 w-5 shrink-0 items-center justify-center rounded text-weak transition-colors hover:bg-white/[0.08] hover:text-neutral-200"
            >
              <X size={12} aria-hidden="true" />
            </button>
          )}
          <kbd
            aria-hidden="true"
            className="shrink-0 rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] font-medium text-weak"
          >
            ESC
          </kbd>
        </div>

        {/* Categorized Listbox */}
        <div
          role="listbox"
          id="palette-options"
          className="relative max-h-[52vh] overflow-y-auto px-1.5 py-1.5"
        >
          {!flatShown.length ? (
            <div className="flex flex-col items-center justify-center gap-1.5 px-4 py-10 text-center">
              <SearchX size={18} className="text-weak" aria-hidden="true" />
              <p className="text-xs font-medium text-neutral-300">{t("palette.empty")}</p>
              <p className="text-[11px] text-weak">{tr(en, "app.tryAnotherKeywordHostAlias")}</p>
            </div>
          ) : (
            <div className="space-y-2">
              {groups.map((group) => (
                <div key={group.label}>
                  <div className="flex items-center justify-between px-2.5 pb-1 pt-1 text-[10px] font-semibold uppercase tracking-[0.07em] text-weak/80">
                    <span>{group.label}</span>
                    <span className="font-mono text-[9.5px] font-normal tabular-nums text-weak/60">
                      {group.items.length}
                    </span>
                  </div>
                  <div className="space-y-0.5">
                    {group.items.map(({ action, meta, flatIndex }) => {
                      const active = flatIndex === safeIndex;
                      const Icon = meta.Icon;
                      return (
                        <button
                          key={action.id}
                          id={`palette-${action.id}`}
                          type="button"
                          role="option"
                          aria-selected={active}
                          className={`relative flex w-full items-center gap-2.5 overflow-hidden rounded-md px-2.5 py-1.5 text-left text-[13px] transition-colors ${
                            active
                              ? "bg-white/[0.08] text-neutral-100"
                              : "text-neutral-300 hover:bg-white/[0.04] hover:text-neutral-100"
                          }`}
                          onMouseEnter={() => setIndex(flatIndex)}
                          onClick={() => run(action)}
                        >
                          <Icon
                            size={14}
                            className={`shrink-0 transition-colors ${active ? "text-neutral-100" : "text-weak"}`}
                            aria-hidden={true}
                          />
                          <span className="min-w-0 flex-1 truncate font-medium">{action.label}</span>
                          {action.hint && (
                            <span
                              title={action.hint}
                              className="max-w-[42%] shrink-0 truncate font-mono text-[11px] text-weak"
                            >
                              {action.hint}
                            </span>
                          )}
                          {meta.shortcut && (
                            <kbd
                              aria-hidden="true"
                              className="shrink-0 rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak"
                            >
                              {meta.shortcut}
                            </kbd>
                          )}
                          {active && (
                            <CornerDownLeft size={12} className="shrink-0 text-weak" aria-hidden="true" />
                          )}
                        </button>
                      );
                    })}
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>

        {/* Footer */}
        <div className="flex items-center justify-between gap-3 border-t border-edge bg-sidebar/80 px-4 py-2 text-[10.5px] text-weak">
          <span>{t("palette.footer")}</span>
          <span className="font-mono text-[10px] tabular-nums text-weak/80">
            {tr(en, "app.results", { count: flatShown.length })}
          </span>
        </div>
      </div>
    </div>
  );
}
