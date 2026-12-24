import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { Search, SlidersHorizontal, X } from "lucide-react";
import { UpdateControl } from "./UpdateControl";
import { SettingsExtras } from "./SettingsExtras";
import { TeamPanel } from "./TeamPanel";
import { AgentMemorySettings } from "./AgentMemorySettings";
import { ExperimentalSettings } from "./ExperimentalSettings";
import { TerminalAppearanceSettings } from "./TerminalAppearanceSettings";
import { McpSettingsPanel } from "./McpSettingsPanel";
import { SshKeyManagerPanel } from "./SshKeyManagerPanel";
import { UsageAnalyticsPanel } from "./UsageAnalyticsPanel";
import { VaultSyncPanel } from "./VaultSyncPanel";
import { SettingsModelSection } from "./SettingsModelSection";
import { SettingsGeneralSection } from "./SettingsGeneralSection";
import { SettingsAboutSection } from "./SettingsAboutSection";
import { EnterpriseExtensionsSection } from "./EnterpriseExtensionsSection";
import { SECTION_KEYWORDS, type Section, sections } from "./settingsCatalog";
import { PageHeader } from "../ui/PageHeader";
import { tr, useI18nStore } from "../../lib/i18n";
import { hasVisibleDialog } from "../../lib/useDialog";
import { ipc } from "../../lib/ipc";
import type { AppMeta } from "../../lib/types";
import { useAgentStore } from "../../stores/agent";

interface Props {
  onRevealUpdateBlocker?: (blocker: import("../../stores/updates").UpdateInfo["blockers"][number]) => void;
  initialSection?: Section;
  onClose: () => void;
  onBusy?: (busy: boolean) => void;
}

// 仅记住用户主动选择的分类。配置模型、更新等专用入口仍按指定分类打开。
function lastSettingsSection(): Section {
  try {
    const saved = localStorage.getItem("conch.settings.section");
    return sections.find(({ id }) => id === saved)?.id ?? "general";
  } catch {
    return "general";
  }
}

export function SettingsPage({
  onClose,
  onBusy,
  initialSection: requestedSection,
  onRevealUpdateBlocker,
}: Props) {
  const [rememberedSection] = useState(lastSettingsSection);
  const initialSection = requestedSection ?? rememberedSection;
  const [section, setSection] = useState<Section>(initialSection);
  const { locale, t } = useI18nStore();
  const en = locale === "en";
  const [visited, setVisited] = useState<Section[]>([initialSection]);
  const [modelBusy, setModelBusy] = useState(false);
  const [checking, setChecking] = useState(false);
  const [extraBusy, setExtraBusy] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [compact, setCompact] = useState(false);

  useEffect(() => {
    if (!extraBusy) {
      setSection(initialSection);
      setVisited((prev) => (prev.includes(initialSection) ? prev : [...prev, initialSection]));
    }
  }, [initialSection]);

  useEffect(() => {
    document
      .getElementById(`settings-tab-${section}`)
      ?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [section, compact]);

  const selectSection = (id: Section) => {
    setSection(id);
    try {
      localStorage.setItem("conch.settings.section", id);
    } catch {
      // 存储不可用时仍允许正常切换。
    }
    setVisited((previous) => (previous.includes(id) ? previous : [...previous, id]));
  };

  const filteredItems = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return sections.map((item) => ({ item, matchedKeyword: null as string | null }));
    return sections
      .map((item) => {
        const hay = `${t(`settings.${item.id}`)} ${item.id}`.toLowerCase();
        if (hay.includes(q)) return { item, matchedKeyword: null as string | null };
        const kw = SECTION_KEYWORDS[item.id].find((k) => k.toLowerCase().includes(q));
        return kw ? { item, matchedKeyword: kw } : null;
      })
      .filter(
        (entry): entry is { item: (typeof sections)[number]; matchedKeyword: string | null } =>
          entry !== null,
      );
  }, [searchQuery, t]);

  const currentSection = sections.find((item) => item.id === section)!;
  const titleRef = useRef<HTMLHeadingElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const previous = document.activeElement;
    titleRef.current?.focus();
    return () => {
      if (
        document.activeElement === document.body &&
        previous instanceof HTMLElement &&
        !previous.closest("main")
      )
        previous.focus();
    };
  }, []);

  useEffect(() => {
    if (contentRef.current) contentRef.current.scrollTop = 0;
  }, [section]);

  useEffect(() => {
    const media = window.matchMedia?.("(max-width: 639px)");
    if (!media) return;
    const update = () => setCompact(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);

  const locked = useAgentStore((s) =>
    Object.values(s.byTab).some((a) => !["idle", "paused"].includes(a.phase)),
  );
  const [meta, setMeta] = useState<AppMeta | null>(null);
  const [metaLoaded, setMetaLoaded] = useState(false);

  useEffect(() => {
    void ipc
      .appMeta()
      .then((m) => setMeta(m ?? null))
      .catch(() => {})
      .finally(() => setMetaLoaded(true));
  }, []);

  const working = modelBusy || checking || extraBusy;
  const modelDisabled = working || locked;

  useEffect(() => {
    onBusy?.(working);
    return () => onBusy?.(false);
  }, [onBusy, working]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (
        event.key !== "Escape" ||
        event.defaultPrevented ||
        event.isComposing ||
        event.keyCode === 229 ||
        hasVisibleDialog()
      )
        return;
      event.preventDefault();
      if (!working) onClose();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [onClose, working]);

  const filteredHasActive = filteredItems.some((entry) => entry.item.id === section);
  const isSearching = searchQuery.trim().length > 0;

  return (
    <main
      aria-labelledby="settings-title"
      className="settings-page conch-surface-canvas flex min-h-0 min-w-0 flex-1 flex-col text-sm"
    >
      <PageHeader
        title={t("settings.title")}
        titleId="settings-title"
        titleRef={titleRef}
        icon={<SlidersHorizontal size={14} />}
        onBack={onClose}
        backLabel={t("settings.back")}
        backDisabled={working}
      />

      <div className="flex min-h-0 flex-1 flex-col sm:flex-row">
        <aside className="settings-nav shrink-0 border-b border-edge sm:flex sm:w-[228px] sm:flex-col sm:border-r sm:border-b-0">
          <div className="px-3 pt-3 pb-2">
            <div className="relative flex items-center">
              <Search
                size={13}
                aria-hidden="true"
                className="pointer-events-none absolute left-2.5 text-weak"
              />
              <input
                type="search"
                aria-label={tr(en, "settings.searchSettings")}
                value={searchQuery}
                disabled={working}
                onChange={(e) => setSearchQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && filteredItems.length > 0 && !e.nativeEvent.isComposing)
                    selectSection(filteredItems[0].item.id);
                }}
                placeholder={tr(en, "settings.searchPlaceholder")}
                className="settings-search disabled:opacity-50"
              />
              {isSearching && (
                <button
                  type="button"
                  aria-label={tr(en, "common.clearSearch")}
                  onClick={() => setSearchQuery("")}
                  className="absolute right-2 rounded p-0.5 text-weak transition-colors hover:bg-raised hover:text-neutral-200"
                >
                  <X size={11} aria-hidden="true" />
                </button>
              )}
            </div>
            {isSearching && (
              <div className="mt-2 hidden items-center justify-between px-1 sm:flex">
                <span className="text-[10px] font-semibold tracking-wider text-weak/80 uppercase">
                  {tr(en, "settings.matches")}
                </span>
                <span className="rounded bg-raised px-1.5 py-0.5 font-mono text-[10px] tabular-nums text-weak">
                  {filteredItems.length}/{sections.length}
                </span>
              </div>
            )}
          </div>

          <div
            className="flex min-h-0 gap-0.5 overflow-x-auto px-2 pb-2 sm:flex-col sm:overflow-y-auto"
            role="tablist"
            aria-label={tr(en, "settings.settingsCategories")}
            aria-orientation={compact ? "horizontal" : "vertical"}
          >
            {filteredItems.length === 0 ? (
              <div className="w-full space-y-2 rounded-lg border border-dashed border-edge bg-bg/50 px-3 py-5 text-center text-xs text-weak">
                <p>{tr(en, "settings.noMatchingSettings")}</p>
                <button
                  type="button"
                  onClick={() => setSearchQuery("")}
                  className="text-[11px] text-neutral-200 hover:underline"
                >
                  {tr(en, "settings.resetSearch")}
                </button>
              </div>
            ) : (
              filteredItems.map(({ item, matchedKeyword }, index) => {
                const { id, icon: Icon } = item;
                const active = section === id;
                const group = !isSearching && "groupKey" in item ? t(item.groupKey) : undefined;
                return (
                  <Fragment key={id}>
                    {group && (
                      <div
                        aria-hidden="true"
                        data-first={index === 0 ? "true" : undefined}
                        className="settings-nav-group hidden sm:block"
                      >
                        {group}
                      </div>
                    )}
                    <button
                      id={`settings-tab-${id}`}
                      aria-controls={`settings-panel-${id}`}
                      tabIndex={active || (!filteredHasActive && index === 0) ? 0 : -1}
                      type="button"
                      role="tab"
                      aria-selected={active}
                      className="settings-nav-item"
                      disabled={working}
                      onClick={() => selectSection(id)}
                      onKeyDown={(e) => {
                        if (e.nativeEvent.isComposing || e.keyCode === 229 || filteredItems.length === 0)
                          return;
                        const next =
                          e.key === "ArrowRight" || e.key === "ArrowDown"
                            ? (index + 1) % filteredItems.length
                            : e.key === "ArrowLeft" || e.key === "ArrowUp"
                              ? (index + filteredItems.length - 1) % filteredItems.length
                              : e.key === "Home"
                                ? 0
                                : e.key === "End"
                                  ? filteredItems.length - 1
                                  : -1;
                        if (next < 0) return;
                        e.preventDefault();
                        const target = filteredItems[next].item.id;
                        selectSection(target);
                        document.getElementById(`settings-tab-${target}`)?.focus();
                      }}
                    >
                      <span className="flex min-w-0 items-center gap-2.5">
                        <Icon size={15} aria-hidden="true" className="shrink-0" />
                        <span className="truncate">{t(`settings.${id}`)}</span>
                      </span>
                      {matchedKeyword && (
                        <span
                          aria-hidden="true"
                          className="hidden shrink-0 rounded bg-raised px-1.5 py-0.5 font-mono text-[9.5px] text-neutral-200 sm:inline"
                        >
                          {matchedKeyword}
                        </span>
                      )}
                    </button>
                  </Fragment>
                );
              })
            )}
          </div>
          <div className="mt-auto hidden border-t border-edge px-4 py-2.5 font-mono text-[11px] text-weak sm:flex sm:items-center sm:justify-between">
            <span className="flex items-center gap-1.5">
              <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-ok" />
              Conch
            </span>
            <span>{meta ? `v${meta.version}` : ""}</span>
          </div>
        </aside>

        <div
          ref={contentRef}
          className="settings-content min-h-0 min-w-0 flex-1 overflow-y-auto bg-transparent"
        >
          <div className="settings-container">
            <header className="settings-section-header">
              <h2 className="settings-section-title">{t(`settings.${currentSection.id}`)}</h2>
              {locked && (
                <p className="mt-3 rounded-lg border border-warn/30 bg-warn/12 px-3.5 py-2 text-xs leading-5 text-warn">
                  {tr(en, "settings.agentTaskInProgressStop")}
                </p>
              )}
            </header>

            <div
              hidden={section !== "model"}
              role="tabpanel"
              id="settings-panel-model"
              aria-labelledby="settings-tab-model"
              className="settings-model space-y-4"
            >
              <SettingsModelSection
                locked={locked}
                shellBusy={checking || extraBusy}
                onBusyChange={setModelBusy}
              />
            </div>

            {sections
              .filter((item) => !["model", "about"].includes(item.id))
              .map((item) => (
                <div
                  key={item.id}
                  hidden={section !== item.id}
                  role="tabpanel"
                  id={`settings-panel-${item.id}`}
                  aria-labelledby={`settings-tab-${item.id}`}
                >
                  {item.id === "general" ? (
                    <SettingsGeneralSection />
                  ) : item.id === "mcp" ? (
                    visited.includes("mcp") && <McpSettingsPanel onBusy={setExtraBusy} />
                  ) : item.id === "usage" ? (
                    visited.includes("usage") && <UsageAnalyticsPanel />
                  ) : item.id === "sshKeys" ? (
                    visited.includes("sshKeys") && <SshKeyManagerPanel onBusy={setExtraBusy} />
                  ) : item.id === "sync" ? (
                    visited.includes("sync") && (
                      <VaultSyncPanel
                        locked={locked}
                        onBusy={setExtraBusy}
                        onOpenLocalBackup={() => selectSection("backup")}
                        onImported={() => setVisited((prev) => prev.filter((id) => id !== "agent"))}
                      />
                    )
                  ) : item.id === "terminal" ? (
                    <TerminalAppearanceSettings />
                  ) : item.id === "experimental" ? (
                    <ExperimentalSettings />
                  ) : item.id === "update" ? (
                    section === "update" && (
                      <UpdateControl onBusy={setExtraBusy} onReveal={onRevealUpdateBlocker} />
                    )
                  ) : item.id === "team" ? (
                    visited.includes("team") && <TeamPanel locked={locked} setBusy={setExtraBusy} />
                  ) : item.id === "enterprise" ? (
                    visited.includes("enterprise") && <EnterpriseExtensionsSection />
                  ) : item.id === "memory" ? (
                    visited.includes("memory") && <AgentMemorySettings locked={locked} />
                  ) : (
                    visited.includes(item.id) && (
                      <SettingsExtras
                        section={item.id as "agent" | "backup" | "audit"}
                        locked={locked}
                        setBusy={setExtraBusy}
                        onNavigateSection={selectSection}
                        onImported={() => setVisited((prev) => prev.filter((id) => id !== "agent"))}
                      />
                    )
                  )}
                </div>
              ))}

            <div
              hidden={section !== "about"}
              role="tabpanel"
              id="settings-panel-about"
              aria-labelledby="settings-tab-about"
            >
              <SettingsAboutSection
                meta={meta}
                metaLoaded={metaLoaded}
                checking={checking}
                setChecking={setChecking}
                working={working}
                modelDisabled={modelDisabled}
              />
            </div>
          </div>
        </div>
      </div>
    </main>
  );
}
