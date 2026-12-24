import { remoteEditorError } from "../../lib/remoteEditorErrors";
import { useI18n } from "../../lib/i18n";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { ArrowLeft, Code2, Plus, Search, X } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { RemoteText } from "../../lib/types";
import { queueEditorDraft, registerEditorDraft, waitForEditorDraft } from "../../lib/editorDrafts";
import { detectConfigLanguage, LANGUAGE_LABELS } from "../../lib/syntaxHighlight";
import {
  basenameOf,
  clearSessionTabs,
  closeTab,
  createEditorTab,
  detectCrlf,
  dirnameOf,
  getSessionTabs,
  hasAnyBusy,
  hasAnyDirty,
  isTabDirty,
  makeTabKey,
  normalizeTabContent,
  openTab,
  setActiveTab,
  subscribeSessionTabs,
  updateTab,
  type EditorTab,
} from "../../lib/remoteEditorTabs";
import { RemoteEditorDiff } from "./RemoteEditorDiff";
import { RemoteEditorPicker } from "./RemoteEditorPicker";
import { RemoteEditorSurface } from "./RemoteEditorSurface";
import "./RemoteEditor.css";

const button = "rounded border border-edge px-2 py-1 text-xs hover:bg-raised disabled:opacity-40";

export function RemoteEditor({
  sid,
  initial,
  connected,
  onClose,
  onDirty,
  onBusy,
  suspended = false,
}: {
  suspended?: boolean;
  sid: string;
  initial: RemoteText;
  connected: boolean;
  onClose: () => void;
  onDirty: (dirty: boolean) => void;
  onBusy: (busy: boolean) => void;
}) {
  const { t: tr } = useI18n();
  const subscribe = useCallback((listener: () => void) => subscribeSessionTabs(sid, listener), [sid]);
  const getSnapshot = useCallback(() => getSessionTabs(sid), [sid]);
  const sessionState = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);

  const fallbackTab = useMemo(() => createEditorTab(initial), [initial]);
  const tabs = sessionState.tabs.length > 0 ? sessionState.tabs : [fallbackTab];
  const activeTab = tabs.find((t) => t.key === sessionState.activeKey) ?? tabs[0];

  const [highlightEnabled, setHighlightEnabled] = useState(true);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [openingFile, setOpeningFile] = useState(false);
  const [discardTarget, setDiscardTarget] = useState<null | { scope: "all" } | { scope: "tab"; key: string }>(
    null,
  );
  const [closing, setClosing] = useState(false);
  const [globalError, setGlobalError] = useState("");
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findCase, setFindCase] = useState(false);
  const [findIdx, setFindIdx] = useState(0);

  const contentRef = useRef<HTMLTextAreaElement>(null);
  const choiceRef = useRef<HTMLButtonElement>(null);
  const previewRef = useRef<HTMLDivElement>(null);
  const findInputRef = useRef<HTMLInputElement>(null);

  const mountedRef = useRef(true);
  const loadingKeysRef = useRef<Set<string>>(new Set());
  const editedKeysRef = useRef<Set<string>>(new Set());
  const autosaveTimersRef = useRef<Map<string, ReturnType<typeof setTimeout>>>(new Map());
  const draftEpochsRef = useRef<Map<string, number>>(new Map());
  const opLockRef = useRef(false);
  const flushAllRef = useRef<() => Promise<void>>(async () => {});

  useLayoutEffect(() => {
    openTab(sid, initial);
  }, [sid, initial.path, initial.scope]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      for (const t of autosaveTimersRef.current.values()) clearTimeout(t);
      autosaveTimersRef.current.clear();
    };
  }, []);

  useEffect(() => {
    for (const tab of sessionState.tabs) {
      if (tab.loaded || loadingKeysRef.current.has(tab.key)) continue;
      loadingKeysRef.current.add(tab.key);
      const tabKey = tab.key;
      const docPath = tab.original.path;
      const docScope = tab.original.scope;
      const initialText = tab.original.text;

      void queueEditorDraft(tabKey, () => ipc.editorDraftLoad(sid, docPath, docScope))
        .then(async (saved) => {
          if (!mountedRef.current) return;
          if (saved && saved.text !== initialText) {
            updateTab(sid, tabKey, (t) => ({ ...t, recovered: saved, loaded: true }));
          } else {
            if (saved) await queueEditorDraft(tabKey, () => ipc.editorDraftDelete(sid, docPath, docScope));
            if (mountedRef.current) {
              updateTab(sid, tabKey, (t) => ({ ...t, loaded: true }));
            }
          }
        })
        .catch((e) => {
          if (mountedRef.current) {
            updateTab(sid, tabKey, (t) => ({
              ...t,
              loaded: true,
              draftStatus: tr("editor.draftLoadFailed", { error: remoteEditorError(e) }),
            }));
          }
        })
        .finally(() => {
          loadingKeysRef.current.delete(tabKey);
        });
    }
  }, [sid, sessionState.tabs]);

  const flushTab = useCallback(
    async (tabKey: string) => {
      const timer = autosaveTimersRef.current.get(tabKey);
      if (timer !== undefined) {
        clearTimeout(timer);
        autosaveTimersRef.current.delete(tabKey);
      }
      const tab = getSessionTabs(sid).tabs.find((t) => t.key === tabKey);
      if (!tab || !tab.loaded || tab.recovered || tab.busy || tab.discarded) {
        await waitForEditorDraft(tabKey);
        return;
      }
      const tabDirty = isTabDirty(tab);
      if (!tabDirty && !editedKeysRef.current.has(tabKey)) {
        await waitForEditorDraft(tabKey);
        return;
      }
      const nextEpoch = (draftEpochsRef.current.get(tabKey) ?? 0) + 1;
      draftEpochsRef.current.set(tabKey, nextEpoch);
      const normalized = normalizeTabContent(tab.draft, tab.crlf);
      await queueEditorDraft(tabKey, () => ipc.editorDraftSave(sid, tab.original, normalized));
      if (!tabDirty && draftEpochsRef.current.get(tabKey) === nextEpoch) editedKeysRef.current.delete(tabKey);
      if (mountedRef.current && draftEpochsRef.current.get(tabKey) === nextEpoch) {
        updateTab(sid, tabKey, (t) => ({
          ...t,
          draftStatus: tabDirty ? tr("editor.draftSaved") : "",
        }));
      }
    },
    [sid, tr],
  );

  flushAllRef.current = async () => {
    await Promise.all(getSessionTabs(sid).tabs.map((t) => flushTab(t.key)));
  };

  useEffect(() => {
    const unregister = registerEditorDraft(sid, () => flushAllRef.current());
    return () => {
      unregister();
      const pendingFlush = flushAllRef.current();
      clearSessionTabs(sid);
      void pendingFlush.catch(console.error);
    };
  }, [sid]);

  const scheduleAutosave = useCallback(
    (tabKey: string, nextDirty: boolean) => {
      const prevTimer = autosaveTimersRef.current.get(tabKey);
      if (prevTimer !== undefined) clearTimeout(prevTimer);
      draftEpochsRef.current.set(tabKey, (draftEpochsRef.current.get(tabKey) ?? 0) + 1);
      updateTab(sid, tabKey, (t) => ({
        ...t,
        draftStatus: nextDirty ? tr("editor.draftSaving") : "",
      }));
      const timer = setTimeout(() => {
        autosaveTimersRef.current.delete(tabKey);
        void flushTab(tabKey).catch((e) => {
          if (mountedRef.current) {
            updateTab(sid, tabKey, (t) => ({
              ...t,
              draftStatus: tr("editor.draftSaveFailed", { error: remoteEditorError(e) }),
            }));
          }
        });
      }, 400);
      autosaveTimersRef.current.set(tabKey, timer);
    },
    [sid, flushTab, tr],
  );

  async function discardTabDraft(tab: EditorTab) {
    const prevTimer = autosaveTimersRef.current.get(tab.key);
    if (prevTimer !== undefined) {
      clearTimeout(prevTimer);
      autosaveTimersRef.current.delete(tab.key);
    }
    draftEpochsRef.current.set(tab.key, (draftEpochsRef.current.get(tab.key) ?? 0) + 1);
    updateTab(sid, tab.key, (t) => ({ ...t, discarded: true }));
    try {
      await queueEditorDraft(tab.key, () =>
        ipc.editorDraftDelete(sid, tab.original.path, tab.original.scope),
      );
    } finally {
      updateTab(sid, tab.key, (t) => ({ ...t, discarded: false }));
    }
    editedKeysRef.current.delete(tab.key);
    if (mountedRef.current) {
      updateTab(sid, tab.key, (t) => ({ ...t, recovered: null, draftStatus: "" }));
    }
  }

  const lang = useMemo(() => detectConfigLanguage(activeTab.original.path), [activeTab.original.path]);
  const content = useMemo(
    () => normalizeTabContent(activeTab.draft, activeTab.crlf),
    [activeTab.draft, activeTab.crlf],
  );
  const activeDirty = isTabDirty(activeTab);
  const anyDirty = tabs.some(isTabDirty);
  const anyBusy = tabs.some((t) => t.busy) || closing || openingFile;

  useEffect(() => {
    if (discardTarget) choiceRef.current?.focus();
    else if (activeTab.preview) previewRef.current?.focus();
    else if (findOpen) findInputRef.current?.focus();
    else contentRef.current?.focus();
  }, [discardTarget, activeTab.preview, activeTab.key, findOpen]);

  async function closeCleanTabs(tab?: EditorTab) {
    setClosing(true);
    onBusy(true);
    setGlobalError("");
    try {
      if (tab) await flushTab(tab.key);
      else await flushAllRef.current();
      const remaining = tab ? closeTab(sid, tab.key).remaining : 0;
      if (!tab) clearSessionTabs(sid);
      onDirty(hasAnyDirty(sid));
      if (remaining === 0) onClose();
    } catch (e) {
      setGlobalError(remoteEditorError(e));
    } finally {
      if (mountedRef.current) {
        setClosing(false);
        onBusy(hasAnyBusy(sid));
      }
    }
  }

  function requestCloseAll() {
    if (anyBusy) return;
    if (anyDirty) setDiscardTarget({ scope: "all" });
    else void closeCleanTabs();
  }

  function requestCloseSingleTab(tab: EditorTab) {
    if (anyBusy) return;
    if (isTabDirty(tab)) {
      setActiveTab(sid, tab.key);
      setDiscardTarget({ scope: "tab", key: tab.key });
    } else void closeCleanTabs(tab);
  }

  async function finishDiscardAction(keep: boolean) {
    if (closing || !discardTarget) return;
    setClosing(true);
    onBusy(true);
    setGlobalError("");
    try {
      if (discardTarget.scope === "all") {
        const currentTabs = getSessionTabs(sid).tabs;
        if (keep) {
          await Promise.all(currentTabs.map((t) => flushTab(t.key)));
        } else {
          for (const t of currentTabs) {
            await discardTabDraft(t);
            updateTab(sid, t.key, (tab) => ({ ...tab, discarded: true }));
          }
        }
        setDiscardTarget(null);
        clearSessionTabs(sid);
        onDirty(false);
        onClose();
      } else {
        const target = getSessionTabs(sid).tabs.find((t) => t.key === discardTarget.key);
        if (target) {
          if (keep) await flushTab(target.key);
          else {
            await discardTabDraft(target);
            updateTab(sid, target.key, (tab) => ({ ...tab, discarded: true }));
          }
          const res = closeTab(sid, target.key, { force: true });
          setDiscardTarget(null);
          if (res.remaining === 0) {
            onDirty(false);
            onClose();
          } else {
            onDirty(hasAnyDirty(sid));
          }
        } else {
          setDiscardTarget(null);
        }
      }
    } catch (e) {
      setGlobalError(remoteEditorError(e));
    } finally {
      if (mountedRef.current) {
        setClosing(false);
        onBusy(hasAnyBusy(sid));
      }
    }
  }

  async function saveActiveTab() {
    if (opLockRef.current || !connected || !activeDirty || !activeTab.preview) return;
    const tabKey = activeTab.key;
    opLockRef.current = true;
    updateTab(sid, tabKey, (t) => ({ ...t, busy: true, error: "", notice: "" }));
    onBusy(true);
    try {
      const saved = await ipc.sftpSaveText(sid, activeTab.original, content);
      if (!mountedRef.current) return;
      const savedDoc = saved.document;
      updateTab(sid, tabKey, (t) => ({
        ...t,
        original: savedDoc,
        draft: savedDoc.text,
        crlf: detectCrlf(savedDoc.text),
        preview: false,
        busy: true,
        remoteReloaded: false,
        notice: tr("editor.saved", { path: saved.backupPath }),
      }));
      onDirty(hasAnyDirty(sid));
      await discardTabDraft({ ...activeTab, original: savedDoc }).catch((e) => {
        if (mountedRef.current) {
          updateTab(sid, tabKey, (t) => ({
            ...t,
            draftStatus: tr("editor.cleanupFailed", { error: remoteEditorError(e) }),
          }));
        }
      });
    } catch (e) {
      if (mountedRef.current) {
        updateTab(sid, tabKey, (t) => ({ ...t, error: remoteEditorError(e), busy: false }));
      }
    } finally {
      opLockRef.current = false;
      if (mountedRef.current) {
        updateTab(sid, tabKey, (t) => (t.busy ? { ...t, busy: false } : t));
        onBusy(hasAnyBusy(sid));
      }
    }
  }

  async function reloadActiveTab() {
    if (opLockRef.current || !connected) return;
    const tabKey = activeTab.key;
    opLockRef.current = true;
    updateTab(sid, tabKey, (t) => ({ ...t, busy: true, error: "" }));
    onBusy(true);
    try {
      const latest = await ipc.sftpReadText(sid, activeTab.original.path);
      if (!mountedRef.current) return;
      const latestCrlf = detectCrlf(latest.text);
      const externalChanged =
        latest.text !== activeTab.original.text ||
        latest.text !== normalizeTabContent(activeTab.draft, latestCrlf);
      updateTab(sid, tabKey, (t) => ({
        ...t,
        original: latest,
        crlf: latestCrlf,
        preview: true,
        busy: false,
        remoteReloaded: externalChanged,
        notice: externalChanged ? tr("editor.reloadedChanged") : tr("editor.reloaded"),
      }));
      onDirty(hasAnyDirty(sid));
    } catch (e) {
      if (mountedRef.current) {
        updateTab(sid, tabKey, (t) => ({ ...t, error: remoteEditorError(e), busy: false }));
      }
    } finally {
      opLockRef.current = false;
      if (mountedRef.current) {
        updateTab(sid, tabKey, (t) => (t.busy ? { ...t, busy: false } : t));
        onBusy(hasAnyBusy(sid));
      }
    }
  }

  async function acceptRemoteVersion() {
    if (opLockRef.current) return;
    opLockRef.current = true;
    onBusy(true);
    const tabKey = activeTab.key;
    const remoteDoc = activeTab.original;
    updateTab(sid, tabKey, (t) => ({
      ...t,
      busy: true,
      draft: remoteDoc.text,
      crlf: detectCrlf(remoteDoc.text),
      preview: false,
      remoteReloaded: false,
      error: "",
      notice: tr("editor.accepted"),
    }));
    onDirty(hasAnyDirty(sid));
    await discardTabDraft(activeTab)
      .catch((e) => {
        if (mountedRef.current) {
          updateTab(sid, tabKey, (t) => ({
            ...t,
            draftStatus: tr("editor.acceptCleanupFailed", { error: remoteEditorError(e) }),
          }));
        }
      })
      .finally(() => {
        opLockRef.current = false;
        if (mountedRef.current) {
          updateTab(sid, tabKey, (t) => ({ ...t, busy: false }));
          onBusy(hasAnyBusy(sid));
        }
      });
  }

  async function openAdditionalFile(path: string) {
    const existing = tabs.find((t) => t.original.path === path);
    if (existing) {
      setActiveTab(sid, existing.key);
      setPickerOpen(false);
      return;
    }
    if (openingFile || !connected) return;
    setOpeningFile(true);
    onBusy(true);
    setGlobalError("");
    try {
      const doc = await ipc.sftpReadText(sid, path);
      if (!mountedRef.current) return;
      openTab(sid, doc);
      setPickerOpen(false);
    } catch (e) {
      if (mountedRef.current) setGlobalError(remoteEditorError(e));
    } finally {
      if (mountedRef.current) {
        setOpeningFile(false);
        onBusy(hasAnyBusy(sid));
      }
    }
  }

  const openPathSet = useMemo(() => new Set(tabs.map((t) => t.original.path)), [tabs]);
  const activeError = globalError || activeTab.error;

  return (
    <section
      inert={suspended}
      data-remote-editor
      className="flex min-h-0 flex-1 flex-col"
      aria-label={tr("editor.title")}
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing || e.keyCode === 229) return;
        const mod = e.metaKey || e.ctrlKey;
        const lower = e.key.toLowerCase();
        if (mod && lower === "s") {
          e.preventDefault();
          e.stopPropagation();
          if (activeDirty && !anyBusy) {
            updateTab(sid, activeTab.key, (t) => ({ ...t, preview: true, error: "" }));
          }
        } else if (mod && lower === "f" && !activeTab.preview) {
          e.preventDefault();
          e.stopPropagation();
          setFindOpen(true);
          requestAnimationFrame(() => findInputRef.current?.focus());
        } else if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          if (findOpen) {
            setFindOpen(false);
            requestAnimationFrame(() => contentRef.current?.focus());
          } else if (pickerOpen) {
            setPickerOpen(false);
          } else if (!anyBusy) {
            if (discardTarget) setDiscardTarget(null);
            else if (activeTab.preview) {
              updateTab(sid, activeTab.key, (t) => ({ ...t, preview: false }));
            } else {
              requestCloseAll();
            }
          }
        }
      }}
    >
      <div className="re-tabbar" role="tablist" aria-label={tr("editor.tabs")}>
        {tabs.map((tab) => {
          const isActive = tab.key === activeTab.key;
          const tabDirty = isTabDirty(tab);
          const tabLang = detectConfigLanguage(tab.original.path);
          const name = basenameOf(tab.original.path);
          return (
            <div key={tab.key} className={`re-tab${isActive ? " re-tab--active" : ""}`}>
              <button
                type="button"
                role="tab"
                aria-selected={isActive}
                title={tab.original.path}
                className="re-tab-trigger"
                onClick={() => {
                  setActiveTab(sid, tab.key);
                  setDiscardTarget(null);
                  setGlobalError("");
                }}
              >
                {tabDirty && (
                  <span
                    className="re-tab-dirty"
                    aria-label={tr("editor.unsaved")}
                    title={tr("editor.unsaved")}
                  />
                )}
                <span className="re-tab-name">{name}</span>
                {tabLang !== "plain" && <span className="re-lang-badge">{LANGUAGE_LABELS[tabLang]}</span>}
              </button>
              <button
                type="button"
                className="re-tab-close"
                aria-label={tr("editor.closeTab", { name })}
                disabled={anyBusy}
                onClick={(e) => {
                  e.stopPropagation();
                  requestCloseSingleTab(tab);
                }}
              >
                <X size={11} />
              </button>
            </div>
          );
        })}
        <button
          type="button"
          className="re-open-btn"
          aria-expanded={pickerOpen}
          disabled={!connected || anyBusy}
          onClick={() => setPickerOpen((v) => !v)}
        >
          <Plus size={11} aria-hidden="true" />
          {tr("editor.open")}
        </button>
      </div>

      {pickerOpen && (
        <RemoteEditorPicker
          sid={sid}
          initialDir={dirnameOf(activeTab.original.path)}
          connected={connected}
          openPaths={openPathSet}
          onSelectFile={(path) => void openAdditionalFile(path)}
          onClose={() => setPickerOpen(false)}
        />
      )}

      <div className="flex flex-wrap items-center gap-2 border-b border-edge px-3 py-2">
        <button
          className={button}
          disabled={anyBusy}
          onClick={requestCloseAll}
          aria-label={tr("editor.back")}
        >
          <ArrowLeft size={13} />
        </button>
        <span className="min-w-0 flex-1 truncate font-mono select-text" title={activeTab.original.path}>
          {activeTab.original.path}
          {activeDirty ? ` · ${tr("editor.unsaved")}` : ""}
        </span>
        <button className={button} disabled={anyBusy || !connected} onClick={() => void reloadActiveTab()}>
          {tr("editor.reload")}
        </button>
        <span className="text-weak">
          {lang !== "plain" ? `${LANGUAGE_LABELS[lang]} · ` : ""}
          {activeTab.encoding} · {activeTab.crlf ? "CRLF" : "LF"}
        </span>
        {!activeTab.preview && (
          <>
            <button
              type="button"
              className={`${button}${highlightEnabled ? " text-accent" : ""} inline-flex items-center gap-1`}
              aria-pressed={highlightEnabled}
              onClick={() => setHighlightEnabled((v) => !v)}
            >
              <Code2 size={12} aria-hidden="true" />
              {highlightEnabled ? tr("editor.highlight") : tr("editor.plain")}
            </button>
            <button
              type="button"
              className={`${button}${findOpen ? " text-accent" : ""} inline-flex items-center gap-1`}
              aria-label={tr("editor.find")}
              aria-pressed={findOpen}
              onClick={() => {
                setFindOpen((v) => {
                  const next = !v;
                  if (next) requestAnimationFrame(() => findInputRef.current?.focus());
                  return next;
                });
              }}
            >
              <Search size={12} aria-hidden="true" />
              {tr("editor.find")}
            </button>
          </>
        )}
        {activeTab.preview ? (
          <>
            <button
              className={button}
              disabled={anyBusy}
              onClick={() => updateTab(sid, activeTab.key, (t) => ({ ...t, preview: false }))}
            >
              {tr("editor.continue")}
            </button>
            <button
              className={`${button} text-accent`}
              disabled={!connected || anyBusy || !activeDirty}
              onClick={() => void saveActiveTab()}
            >
              {activeTab.busy ? tr("editor.saving") : tr("editor.save")}
            </button>
          </>
        ) : (
          <button
            className={button}
            disabled={!activeDirty || anyBusy || !connected}
            onClick={() => updateTab(sid, activeTab.key, (t) => ({ ...t, preview: true, error: "" }))}
          >
            {tr("editor.preview")}
          </button>
        )}
      </div>

      {discardTarget && (
        <div
          role="group"
          aria-label={tr("editor.unsavedActions")}
          className="flex flex-wrap items-center gap-2 border-b border-edge p-2 text-warn"
        >
          <span>
            {discardTarget.scope === "tab"
              ? tr("editor.fileUnsaved", {
                  name: basenameOf(tabs.find((t) => t.key === discardTarget.key)?.original.path ?? ""),
                })
              : tr("editor.unsavedRemote")}
          </span>
          <button
            ref={choiceRef}
            className={button}
            disabled={closing}
            onClick={() => void finishDiscardAction(true)}
          >
            {closing
              ? tr("editor.keeping")
              : discardTarget.scope === "tab"
                ? tr("editor.keepClose")
                : tr("editor.keepBack")}
          </button>
          <button className={button} disabled={closing} onClick={() => void finishDiscardAction(false)}>
            {tr("editor.discard")}
          </button>
          <button className={button} disabled={closing} onClick={() => setDiscardTarget(null)}>
            {tr("editor.continue")}
          </button>
        </div>
      )}

      {activeTab.recovered && (
        <div className="flex flex-wrap items-center gap-2 border-b border-edge p-2 text-warn">
          <span>
            {tr("editor.draftAvailable", {
              date: new Date(activeTab.recovered.updated_at * 1000).toLocaleString(),
            })}
          </span>
          <button
            className={button}
            onClick={() => {
              const oldKey = activeTab.key;
              const rec = activeTab.recovered!;
              const recKey = makeTabKey(rec.original.scope, rec.original.path);
              updateTab(sid, oldKey, (t) => ({
                ...t,
                key: recKey,
                original: rec.original,
                draft: rec.text,
                crlf: detectCrlf(rec.original.text),
                recovered: null,
                remoteReloaded: false,
                preview: true,
              }));
              if (oldKey !== recKey) {
                const oldTimer = autosaveTimersRef.current.get(oldKey);
                if (oldTimer !== undefined) {
                  clearTimeout(oldTimer);
                  autosaveTimersRef.current.delete(oldKey);
                }
                editedKeysRef.current.delete(oldKey);
              }
              editedKeysRef.current.add(recKey);
              onDirty(true);
            }}
          >
            {tr("editor.recover")}
          </button>
          <button
            className={button}
            onClick={() =>
              void discardTabDraft(activeTab).catch((e) =>
                updateTab(sid, activeTab.key, (t) => ({ ...t, error: remoteEditorError(e) })),
              )
            }
          >
            {tr("editor.deleteDraft")}
          </button>
        </div>
      )}

      {activeError && (
        <p role="alert" className="break-all border-b border-edge px-3 py-2 text-danger select-text">
          {activeError}
        </p>
      )}
      {!connected && (
        <p role="alert" className="px-3 py-2 text-warn">
          {tr("editor.disconnected")}
        </p>
      )}
      {activeTab.notice && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-2 break-all border-b border-edge px-3 py-2 text-ok select-text"
        >
          <span>{activeTab.notice}</span>
          {activeTab.remoteReloaded && (
            <button
              type="button"
              className={`${button} shrink-0 text-neutral-100`}
              disabled={anyBusy}
              onClick={() => void acceptRemoteVersion()}
            >
              {tr("editor.accept")}
            </button>
          )}
        </div>
      )}

      {activeTab.preview ? (
        <RemoteEditorDiff previewRef={previewRef} before={activeTab.original.text} after={content} />
      ) : (
        <RemoteEditorSurface
          draft={activeTab.draft}
          lang={lang}
          highlightEnabled={highlightEnabled}
          readOnly={activeTab.busy || closing || !activeTab.loaded || !!activeTab.recovered}
          findOpen={findOpen}
          findQuery={findQuery}
          findCase={findCase}
          findIdx={findIdx}
          contentRef={contentRef}
          findInputRef={findInputRef}
          onChangeDraft={(nextValue) => {
            const tabKey = activeTab.key;
            const nextContent = normalizeTabContent(nextValue, activeTab.crlf);
            const nextTabDirty = nextContent !== activeTab.original.text;
            editedKeysRef.current.add(tabKey);
            updateTab(sid, tabKey, (t) => ({ ...t, draft: nextValue, notice: "" }));
            onDirty(hasAnyDirty(sid));
            if (activeTab.loaded && !activeTab.recovered && !activeTab.busy) {
              scheduleAutosave(tabKey, nextTabDirty);
            }
          }}
          onFindQueryChange={(next) => {
            setFindQuery(next);
            setFindIdx(0);
          }}
          onFindCaseToggle={() => {
            setFindCase((v) => !v);
            setFindIdx(0);
          }}
          onFindIdxChange={setFindIdx}
          onFindClose={() => {
            setFindOpen(false);
            requestAnimationFrame(() => contentRef.current?.focus());
          }}
        />
      )}

      {activeTab.draftStatus && (
        <p role="status" className="border-t border-edge px-3 py-1 text-[11px] text-weak">
          {activeTab.draftStatus}
        </p>
      )}
    </section>
  );
}
