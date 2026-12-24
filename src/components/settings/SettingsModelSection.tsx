import { useEffect, useRef, useState } from "react";
import {
  Check,
  Cpu,
  Globe,
  KeyRound,
  Network,
  Pencil,
  Plug,
  Plus,
  RefreshCw,
  Tag,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { Select } from "../Select";
import { AiProfilesSection } from "./AiProfilesSection";
import { ipc } from "../../lib/ipc";
import { tr, useI18nStore } from "../../lib/i18n";
import type { Profile } from "../../lib/preferences";
import type { ProviderInput, ProviderModelOption, ProviderProtocol, StreamEvent } from "../../lib/types";
import { useToastStore } from "../../stores/toast";
import {
  DEFAULT_AZURE_API_VERSION,
  DEFAULTS,
  MODEL_PRESETS,
  type ModelPreset,
  PROTOCOL_DEFAULT_URLS,
  PROTOCOL_LABELS,
  PROTOCOL_MODEL_PLACEHOLDERS,
  TEST_TIMEOUT_MS,
  errMsg,
  fieldCls,
  primaryButton,
  secondaryButton,
} from "./settingsCatalog";

export interface SettingsModelSectionProps {
  locked: boolean;
  shellBusy: boolean;
  onBusyChange: (busy: boolean) => void;
}

export function SettingsModelSection({ locked, shellBusy, onBusyChange }: SettingsModelSectionProps) {
  const { locale, t } = useI18nStore();
  const en = locale === "en";
  const formRef = useRef<HTMLFormElement>(null);
  const modelNameRef = useRef<HTMLInputElement>(null);

  const [feedback, setFeedback] = useState<{ kind: "success" | "error" | "info"; text: string } | null>(null);
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [selectedProfile, setSelectedProfile] = useState("");
  const [activeProfile, setActiveProfile] = useState("");
  const [editorOpen, setEditorOpen] = useState(true);
  const [deleteTarget, setDeleteTarget] = useState<string | null>(null);

  const [name, setName] = useState(DEFAULTS.name);
  const [baseUrl, setBaseUrl] = useState(DEFAULTS.base_url);
  const [model, setModel] = useState(DEFAULTS.model);
  const [apiKey, setApiKey] = useState("");
  const [protocol, setProtocol] = useState<ProviderProtocol>("openai");
  const [apiVersion, setApiVersion] = useState(DEFAULT_AZURE_API_VERSION);
  const [proxyUrl, setProxyUrl] = useState("");
  const [promptCaching, setPromptCaching] = useState(true);
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testingName, setTestingName] = useState<string | null>(null);
  const [fetchedModels, setFetchedModels] = useState<ProviderModelOption[]>([]);
  const [fetchingModels, setFetchingModels] = useState(false);
  const push = useToastStore((s) => s.push);

  useEffect(() => () => onBusyChange(false), [onBusyChange]);

  const loadProfiles = async (): Promise<Profile[]> => {
    try {
      const items = (await ipc.providerList()) ?? [];
      setProfiles(items);
      return items;
    } catch (e) {
      push("error", `${tr(en, "settings.failedToLoadModelProfiles")}${errMsg(e)}`);
      return [];
    }
  };

  const chooseProfile = (value: string, openEditor = false) => {
    setSelectedProfile(value);
    setApiKey("");
    setDeleteTarget(null);
    setFeedback(null);
    setFetchedModels([]);
    const p = profiles.find((v) => v.name === value);
    setName(p?.name ?? "");
    setBaseUrl(p?.base_url ?? DEFAULTS.base_url);
    setModel(p?.model ?? "");
    setProtocol(p?.protocol ?? "openai");
    setApiVersion(p?.api_version ?? DEFAULT_AZURE_API_VERSION);
    setProxyUrl(p?.proxy_url ?? "");
    setPromptCaching(p?.prompt_caching ?? true);
    if (openEditor) setEditorOpen(true);
  };

  const applyPreset = (preset: ModelPreset) => {
    const presetNames = new Set(["", DEFAULTS.name, ...MODEL_PRESETS.map((p) => p.name)]);
    if (!selectedProfile || presetNames.has(name.trim())) setName(preset.name);
    setProtocol(preset.protocol);
    setBaseUrl(preset.baseUrl);
    setModel(preset.model);
    setFetchedModels([]);
    if (preset.protocol === "anthropic") setPromptCaching(true);
    setFeedback(null);
  };

  const switchProtocol = (next: ProviderProtocol) => {
    setProtocol(next);
    setFetchedModels([]);
    setFeedback(null);
    const knownDefaults = new Set([
      ...Object.values(PROTOCOL_DEFAULT_URLS),
      ...MODEL_PRESETS.map((p) => p.baseUrl),
    ]);
    if (!baseUrl.trim() || knownDefaults.has(baseUrl.trim())) setBaseUrl(PROTOCOL_DEFAULT_URLS[next]);
    if (next === "azure" && !apiVersion.trim()) setApiVersion(DEFAULT_AZURE_API_VERSION);
    if (next === "anthropic") setPromptCaching(true);
  };

  const fetchModels = async () => {
    if (busy || testing || fetchingModels || shellBusy || locked) return;
    const cleanUrl = baseUrl.trim();
    if (!/^https?:\/\/.+/i.test(cleanUrl)) {
      setFeedback({ kind: "error", text: tr(en, "settings.enterBaseUrlFirst") });
      return;
    }
    setFetchingModels(true);
    setFeedback(null);
    try {
      const list = await ipc.providerModels({
        name: selectedProfile || name.trim(),
        baseUrl: cleanUrl,
        apiKey: apiKey.trim() || null,
        protocol,
        apiVersion: protocol === "azure" ? apiVersion.trim() : "",
        proxyUrl: proxyUrl.trim(),
      });
      const nextList = Array.isArray(list) ? list : [];
      setFetchedModels(nextList);
      if (nextList.length > 0 && !model.trim()) {
        setModel(nextList[0].id);
      }
      setFeedback({
        kind: "success",
        text: tr(en, "settings.fetchedModelsCount", { count: nextList.length }),
      });
    } catch (e) {
      setFetchedModels([]);
      setFeedback({ kind: "error", text: tr(en, "settings.fetchModelsFailed", { error: errMsg(e) }) });
    } finally {
      setFetchingModels(false);
    }
  };

  const profileAction = async (action: "activate" | "delete", targetName = selectedProfile) => {
    if (busy || testing || shellBusy || locked || !targetName) return;
    setBusy(true);
    onBusyChange(true);
    try {
      if (action === "activate") {
        await ipc.providerActivate(targetName);
        setActiveProfile(targetName);
        setFeedback({
          kind: "success",
          text: tr(en, "settings.defaultModelUpdatedForThe"),
        });
      } else {
        await ipc.providerDelete(targetName);
        if (selectedProfile === targetName) chooseProfile("");
        setDeleteTarget(null);
        setFeedback({
          kind: "success",
          text: tr(en, "settings.modelProfileAndCredentialsDeleted"),
        });
      }
      const nextList = await loadProfiles();
      if (nextList.length === 0) setEditorOpen(true);
    } catch (e) {
      setFeedback({ kind: "error", text: errMsg(e) });
    } finally {
      setBusy(false);
      onBusyChange(false);
    }
  };

  useEffect(() => {
    void (async () => {
      try {
        const raw = await ipc.settingsGet("provider.default");
        if (raw) {
          const v = JSON.parse(raw);
          if (typeof v.name === "string" && v.name) {
            setName(v.name);
            setSelectedProfile(v.name);
            setActiveProfile(v.name);
          }
          if (typeof v.base_url === "string" && v.base_url) setBaseUrl(v.base_url);
          if (typeof v.model === "string" && v.model) setModel(v.model);
          if (
            v.protocol === "openai" ||
            v.protocol === "anthropic" ||
            v.protocol === "gemini" ||
            v.protocol === "azure"
          )
            setProtocol(v.protocol);
          if (typeof v.api_version === "string" && v.api_version) setApiVersion(v.api_version);
          if (typeof v.proxy_url === "string") setProxyUrl(v.proxy_url);
          if (typeof v.prompt_caching === "boolean") setPromptCaching(v.prompt_caching);
        }
      } catch {
        /* provider.default 非法 JSON 按默认预填 */
      } finally {
        const items = await loadProfiles();
        if (items.length > 0) setEditorOpen(false);
      }
    })();
  }, []);

  const persistProvider = async (override?: Profile) => {
    const cleanName = (override?.name ?? name).trim();
    const existing = profiles.find((v) => v.name === cleanName);
    const nextProto = override?.protocol ?? protocol;
    const nextApiVer = (override?.api_version ?? apiVersion).trim();
    const nextProxy = (override?.proxy_url ?? proxyUrl).trim();
    const input: ProviderInput = {
      name: cleanName,
      base_url: (override?.base_url ?? baseUrl).trim(),
      model: (override?.model ?? model).trim(),
      api_key: override ? null : apiKey.trim() || null,
    };
    if (nextProto !== "openai" || (existing?.protocol && existing.protocol !== "openai"))
      input.protocol = nextProto;
    if (nextProto === "azure" && nextApiVer) input.api_version = nextApiVer;
    if (nextProto === "anthropic") input.prompt_caching = override?.prompt_caching ?? promptCaching;
    if (nextProxy || existing?.proxy_url) input.proxy_url = nextProxy;
    await ipc.providerSave(input);
    setActiveProfile(cleanName);
    setSelectedProfile(cleanName);
    if (!override) setApiKey("");
    await loadProfiles();
  };

  const save = async () => {
    if (busy || testing || shellBusy || locked) return;
    setBusy(true);
    onBusyChange(true);
    setFeedback(null);
    try {
      await persistProvider();
      setFeedback({
        kind: "success",
        text: tr(en, "settings.modelProfileSavedAndSet"),
      });
    } catch (e) {
      setFeedback({ kind: "error", text: tr(en, "common.saveFailed", { error: errMsg(e) }) });
    } finally {
      setBusy(false);
      onBusyChange(false);
    }
  };

  const testConnection = async (override?: Profile) => {
    if (busy || testing || shellBusy || locked) return;
    if (!override && !formRef.current?.reportValidity()) return;
    const prevActive = activeProfile;
    const restoringPrev = Boolean(override && prevActive && prevActive !== override.name);
    setTesting(true);
    onBusyChange(true);
    setTestingName(override?.name ?? null);
    setFeedback(null);
    try {
      if (override) {
        await ipc.providerActivate(override.name);
      } else {
        await persistProvider();
      }
      setFeedback({
        kind: "info",
        text: tr(en, "settings.profileSavedAsDefaultTesting"),
      });
    } catch (e) {
      setFeedback({ kind: "error", text: tr(en, "common.saveFailed", { error: errMsg(e) }) });
      setTesting(false);
      setTestingName(null);
      onBusyChange(false);
      return;
    }
    const sid = `settings-test-${Date.now()}`;
    const holder: { un: (() => void) | null } = { un: null };
    try {
      await new Promise<void>((resolve, reject) => {
        let settled = false;
        let timer: number | undefined;
        const finish = (err: Error | null) => {
          if (settled) return;
          settled = true;
          if (timer !== undefined) window.clearTimeout(timer);
          if (err) {
            void ipc.llmAbort(sid).catch(() => {});
            reject(err);
          } else resolve();
        };
        const requestId = crypto.randomUUID();
        timer = window.setTimeout(
          () => finish(new Error(tr(en, "settings.connectionTestTimedOut"))),
          TEST_TIMEOUT_MS,
        );
        void listen(`llm://${sid}`, (e) => {
          try {
            const ev = (
              typeof e.payload === "string" ? JSON.parse(e.payload) : e.payload
            ) as StreamEvent | null;
            if (
              !ev ||
              ![
                "error",
                "delta",
                "reasoning_delta",
                "reply",
                "tool_call",
                "tool_batch",
                "memory_proposal",
                "usage",
                "done",
              ].includes(ev.type)
            ) {
              finish(new Error(tr(en, "settings.unrecognizedModelResponse")));
              return;
            }
            finish(ev.type === "error" ? new Error(ev.message) : null);
          } catch {
            finish(new Error(tr(en, "settings.malformedModelResponse")));
          }
        })
          .then((un) => {
            holder.un = un;
            if (settled) {
              un();
              holder.un = null;
              return;
            }
            ipc
              .llmChat(sid, [{ role: "user", content: "ping" }], requestId, undefined, true)
              .catch((e: unknown) => finish(e instanceof Error ? e : new Error(String(e))));
          })
          .catch((e: unknown) => finish(e instanceof Error ? e : new Error(String(e))));
      });
      setFeedback({
        kind: "success",
        text: tr(en, "settings.connectedSuccessfullyCurrentProfileS"),
      });
    } catch (e) {
      setFeedback({
        kind: "error",
        text: tr(en, "settings.profileSavedButConnectionFailed", { error: errMsg(e) }),
      });
    } finally {
      holder.un?.();
      void ipc.llmAbort(sid).catch(() => {});
      if (restoringPrev && prevActive) {
        await ipc.providerActivate(prevActive).catch(() => {});
        setActiveProfile(prevActive);
        await loadProfiles().catch(() => {});
      }
      setTesting(false);
      setTestingName(null);
      onBusyChange(false);
    }
  };

  const modelDisabled = busy || testing || shellBusy || locked;
  const feedbackBanner = feedback && (
    <p
      role={feedback.kind === "error" ? "alert" : "status"}
      className={`rounded-lg border px-3.5 py-2 break-words text-xs leading-5 ${feedback.kind === "error" ? "border-danger/30 bg-danger/12 text-danger" : feedback.kind === "success" ? "border-ok/30 bg-ok/12 text-ok" : "border-edge bg-raised/60 text-weak"}`}
    >
      {feedback.text}
    </p>
  );
  const deleteBanner = deleteTarget && (
    <div
      className="flex flex-wrap items-center gap-3 rounded-lg border border-danger/35 bg-danger/12 p-3 text-xs"
      role="alert"
    >
      <span className="min-w-0 break-words">{tr(en, "settings.deleteAndItsApiKey", { deleteTarget })}</span>
      <button
        type="button"
        className="font-medium text-danger hover:underline"
        disabled={modelDisabled}
        onClick={() => void profileAction("delete", deleteTarget)}
      >
        {tr(en, "common.confirmDelete")}
      </button>
      <button
        type="button"
        className="text-weak hover:text-neutral-200"
        disabled={modelDisabled}
        onClick={() => setDeleteTarget(null)}
      >
        {tr(en, "settings.keep")}
      </button>
    </div>
  );

  return (
    <>
      <section
        aria-labelledby="settings-profiles-title"
        className="settings-profiles min-w-0 overflow-hidden ui-card"
      >
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge px-4 py-2.5">
          <div className="flex min-w-0 items-center gap-2">
            <Plug size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h3 id="settings-profiles-title" className="text-[12.5px] font-semibold text-neutral-100">
              {tr(en, "settings.savedProfiles")}
            </h3>
          </div>
          <button
            type="button"
            className={editorOpen && !selectedProfile ? secondaryButton : primaryButton}
            disabled={modelDisabled}
            onClick={() => {
              chooseProfile("", true);
              window.requestAnimationFrame(() => modelNameRef.current?.focus());
            }}
          >
            <Plus size={12} aria-hidden="true" />
            {tr(en, "settings.newProfile")}
          </button>
        </div>

        {!editorOpen && (deleteBanner || feedbackBanner) && (
          <div className="space-y-2 border-b border-edge px-4 py-3">
            {deleteBanner}
            {feedbackBanner}
          </div>
        )}

        {profiles.length ? (
          <ul
            className="settings-profile-list divide-y divide-edge"
            aria-label={tr(en, "settings.savedModelProfiles")}
          >
            {profiles.map((profile) => {
              const isSelected = editorOpen && selectedProfile === profile.name;
              const isDefault = profile.name === activeProfile;
              return (
                <li
                  key={profile.name}
                  className={`flex min-w-0 flex-wrap items-center justify-between gap-3 px-4 py-2.5 transition-colors ${
                    isSelected ? "bg-raised/70" : "hover:bg-raised/35"
                  }`}
                >
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span
                        className="truncate text-[12.5px] font-medium text-neutral-100"
                        title={profile.name}
                      >
                        {profile.name}
                      </span>
                      <span className="rounded border border-edge px-1.5 py-0.5 text-[10px] text-weak">
                        {PROTOCOL_LABELS[profile.protocol ?? "openai"]}
                      </span>
                      {profile.proxy_url && (
                        <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
                          Proxy
                        </span>
                      )}
                      {isDefault && (
                        <span className="inline-flex shrink-0 items-center gap-1 rounded-md border border-ok/30 bg-ok/12 px-1.5 py-0.5 text-[10px] font-medium text-ok">
                          <Check size={10} aria-hidden="true" />
                          {tr(en, "sidebar.defaultGroup")}
                        </span>
                      )}
                    </div>
                    <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 font-mono text-[11px]">
                      <span className="truncate text-neutral-200" title={profile.model}>
                        {profile.model}
                      </span>
                      <span aria-hidden="true" className="text-weak/50">
                        ·
                      </span>
                      <span className="truncate text-weak" title={profile.base_url}>
                        {profile.base_url}
                      </span>
                    </div>
                  </div>
                  <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                    {!isDefault && (
                      <button
                        type="button"
                        className="ui-btn ui-btn-secondary ui-btn-sm"
                        disabled={modelDisabled}
                        onClick={() => void profileAction("activate", profile.name)}
                      >
                        <Check size={11} aria-hidden="true" />
                        {tr(en, "settings.setDefault")}
                      </button>
                    )}
                    <button
                      type="button"
                      className="ui-btn ui-btn-secondary ui-btn-sm"
                      disabled={modelDisabled}
                      onClick={() => void testConnection(profile)}
                    >
                      <Zap size={11} aria-hidden="true" className="text-weak" />
                      {testing && testingName === profile.name
                        ? t("settings.testing")
                        : t("settings.testConnection")}
                    </button>
                    <button
                      type="button"
                      className="ui-btn ui-btn-secondary ui-btn-sm"
                      disabled={modelDisabled}
                      onClick={() => chooseProfile(profile.name, true)}
                    >
                      <Pencil size={11} aria-hidden="true" />
                      {tr(en, "common.edit")}
                    </button>
                    {!isDefault && (
                      <button
                        type="button"
                        className="ui-btn ui-btn-danger ui-btn-sm"
                        disabled={modelDisabled}
                        onClick={() => setDeleteTarget(profile.name)}
                      >
                        <Trash2 size={11} aria-hidden="true" />
                        {tr(en, "common.delete")}
                      </button>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="px-4 py-6 text-center text-xs text-weak">{tr(en, "settings.noSavedProfilesYet")}</p>
        )}
      </section>

      {editorOpen && (
        <form
          ref={formRef}
          className="min-w-0 ui-card p-5"
          onSubmit={(e) => {
            e.preventDefault();
            void save();
          }}
        >
          <div className="-mx-5 -mt-5 mb-4 flex flex-wrap items-center justify-between gap-2 border-b border-edge px-5 py-2.5">
            <div className="flex items-center gap-2">
              <Cpu size={14} className="shrink-0 text-weak" aria-hidden="true" />
              <h3 className="text-[12.5px] font-semibold text-neutral-100">
                {selectedProfile ? tr(en, "settings.editModelProfile") : tr(en, "settings.newModelProfile")}
              </h3>
            </div>
            <div className="flex flex-wrap items-center gap-2 text-xs">
              {selectedProfile && selectedProfile !== activeProfile && (
                <>
                  <button
                    type="button"
                    className={secondaryButton}
                    disabled={modelDisabled}
                    onClick={() => void profileAction("activate")}
                  >
                    {tr(en, "settings.setDefault")}
                  </button>
                  <button
                    type="button"
                    className="ui-btn ui-btn-danger"
                    disabled={modelDisabled}
                    onClick={() => setDeleteTarget(selectedProfile)}
                  >
                    {tr(en, "settings.deleteProfile")}
                  </button>
                </>
              )}
              {profiles.length > 0 && (
                <button
                  type="button"
                  className={secondaryButton}
                  disabled={modelDisabled}
                  onClick={() => setEditorOpen(false)}
                >
                  <X size={12} aria-hidden="true" />
                  {tr(en, "settings.collapse")}
                </button>
              )}
            </div>
          </div>

          {deleteBanner && <div className="mb-4">{deleteBanner}</div>}

          <div className="mb-5 flex flex-wrap items-center gap-x-3 gap-y-2">
            <span className="text-[11.5px] font-medium text-neutral-300">
              {tr(en, "settings.quickProviderPresets")}
            </span>
            <div className="flex flex-wrap gap-1.5">
              {MODEL_PRESETS.map((preset) => {
                const matched = baseUrl.trim() === preset.baseUrl && protocol === preset.protocol;
                return (
                  <button
                    key={preset.id}
                    type="button"
                    disabled={modelDisabled}
                    onClick={() => applyPreset(preset)}
                    aria-pressed={matched}
                    className="settings-chip"
                  >
                    {en ? preset.enLabel : preset.zhLabel}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="grid gap-x-5 gap-y-4 sm:grid-cols-2">
            <div className="space-y-1.5 sm:col-span-2">
              <span className="block text-[11.5px] font-medium text-neutral-300">
                {tr(en, "settings.apiProtocol")}
              </span>
              <Select
                aria-label={tr(en, "settings.apiProtocol")}
                className="w-full"
                value={protocol}
                disabled={modelDisabled}
                onValueChange={(v) => switchProtocol(v as ProviderProtocol)}
                options={[
                  { value: "openai", label: tr(en, "settings.openaiCompatible") },
                  {
                    value: "anthropic",
                    label: tr(en, "settings.anthropicNativePromptCaching"),
                  },
                  { value: "gemini", label: "Google Gemini" },
                  { value: "azure", label: "Azure OpenAI" },
                ]}
              />
            </div>
            <label className="block space-y-1.5">
              <span className="block text-[11.5px] font-medium text-neutral-300">{t("settings.name")}</span>
              <div className="relative flex items-center">
                <Tag
                  size={13}
                  className="pointer-events-none absolute left-2.5 text-weak"
                  aria-hidden="true"
                />
                <input
                  ref={modelNameRef}
                  aria-label={t("settings.name")}
                  className={fieldCls}
                  value={name}
                  placeholder="openai"
                  onChange={(e) => {
                    setName(e.target.value);
                    setFeedback(null);
                  }}
                  required
                  disabled={modelDisabled}
                />
              </div>
            </label>
            <div className="block space-y-1.5">
              <div className="flex items-center justify-between gap-2">
                <label
                  htmlFor="settings-model-input"
                  className="block text-[11.5px] font-medium text-neutral-300"
                >
                  {t("settings.modelName")}
                </label>
                <button
                  type="button"
                  disabled={modelDisabled || fetchingModels || !baseUrl.trim()}
                  onClick={() => void fetchModels()}
                  className="ui-btn ui-btn-ghost ui-btn-sm -my-1 h-5 px-1.5 text-[10.5px]"
                >
                  <RefreshCw size={10} className={fetchingModels ? "animate-spin" : ""} aria-hidden="true" />
                  <span>
                    {fetchingModels ? tr(en, "settings.fetchingModels") : tr(en, "settings.fetchModels")}
                  </span>
                </button>
              </div>
              <div className="relative flex items-center">
                <Cpu
                  size={13}
                  className="pointer-events-none absolute left-2.5 text-weak"
                  aria-hidden="true"
                />
                <input
                  id="settings-model-input"
                  aria-label={t("settings.modelName")}
                  className={`${fieldCls} font-mono`}
                  value={model}
                  placeholder={PROTOCOL_MODEL_PLACEHOLDERS[protocol]}
                  onChange={(e) => {
                    setModel(e.target.value);
                    setFeedback(null);
                  }}
                  required
                  disabled={modelDisabled}
                />
              </div>
              {fetchedModels.length > 0 && (
                <Select
                  aria-label={tr(en, "settings.selectProviderModel")}
                  searchLabel={tr(en, "settings.searchModelsPlaceholder")}
                  className="w-full font-mono text-[11.5px]"
                  value={fetchedModels.some((item) => item.id === model) ? model : ""}
                  valueLabel={
                    fetchedModels.some((item) => item.id === model)
                      ? undefined
                      : tr(en, "settings.fetchedModelsCount", { count: fetchedModels.length })
                  }
                  disabled={modelDisabled}
                  onValueChange={(nextId) => {
                    setModel(nextId);
                    setFeedback(null);
                  }}
                  options={fetchedModels.map((item) => ({
                    value: item.id,
                    label: item.label ? `${item.id} · ${item.label}` : item.id,
                  }))}
                />
              )}
            </div>
            <label className="block space-y-1.5">
              <span className="block text-[11.5px] font-medium text-neutral-300">Base URL</span>
              <div className="relative flex items-center">
                <Globe
                  size={13}
                  className="pointer-events-none absolute left-2.5 text-weak"
                  aria-hidden="true"
                />
                <input
                  aria-label="Base URL"
                  type="url"
                  pattern="https?://.+"
                  className={`${fieldCls} font-mono`}
                  value={baseUrl}
                  placeholder={PROTOCOL_DEFAULT_URLS[protocol]}
                  onChange={(e) => {
                    setBaseUrl(e.target.value);
                    setFetchedModels([]);
                    setFeedback(null);
                  }}
                  required
                  disabled={modelDisabled}
                />
              </div>
            </label>
            <label className="block space-y-1.5">
              <span className="block text-[11.5px] font-medium text-neutral-300">API Key</span>
              <div className="relative flex items-center">
                <KeyRound
                  size={13}
                  className="pointer-events-none absolute left-2.5 text-weak"
                  aria-hidden="true"
                />
                <input
                  aria-label="API Key"
                  type="password"
                  className={`${fieldCls} font-mono`}
                  value={apiKey}
                  placeholder={t("settings.apiKeyPlaceholder")}
                  autoComplete="new-password"
                  onChange={(e) => {
                    setApiKey(e.target.value);
                    setFeedback(null);
                  }}
                  disabled={modelDisabled}
                />
              </div>
            </label>
            {protocol === "azure" && (
              <label className="block space-y-1.5">
                <span className="block text-[11.5px] font-medium text-neutral-300">API Version</span>
                <input
                  aria-label="API Version"
                  className="conch-input-glass w-full rounded-md px-3 py-1.5 font-mono text-xs text-neutral-100 disabled:opacity-50"
                  value={apiVersion}
                  placeholder={DEFAULT_AZURE_API_VERSION}
                  onChange={(e) => {
                    setApiVersion(e.target.value);
                    setFeedback(null);
                  }}
                  disabled={modelDisabled}
                />
              </label>
            )}
            <label className={`block space-y-1.5 ${protocol === "azure" ? "" : "sm:col-span-2"}`}>
              <span className="block text-[11.5px] font-medium text-neutral-300">
                {tr(en, "settings.httpSocks5ProxyUrlOptional")}
              </span>
              <div className="relative flex items-center">
                <Network
                  size={13}
                  className="pointer-events-none absolute left-2.5 text-weak"
                  aria-hidden="true"
                />
                <input
                  aria-label={tr(en, "settings.httpSocks5ProxyUrl")}
                  className={`${fieldCls} font-mono`}
                  value={proxyUrl}
                  placeholder="http://127.0.0.1:7890"
                  onChange={(e) => {
                    setProxyUrl(e.target.value);
                    setFeedback(null);
                  }}
                  disabled={modelDisabled}
                />
              </div>
            </label>
            {protocol === "anthropic" && (
              <label
                title={tr(en, "settings.cacheSystemPromptHistoryTo")}
                className="flex cursor-pointer items-center justify-between gap-4 border-t border-edge pt-3.5 sm:col-span-2"
              >
                <span className="block text-xs font-medium text-neutral-100">Prompt Caching</span>
                <input
                  type="checkbox"
                  aria-label={tr(en, "settings.promptCaching")}
                  checked={promptCaching}
                  disabled={modelDisabled}
                  onChange={(e) => {
                    setPromptCaching(e.target.checked);
                    setFeedback(null);
                  }}
                  className="conch-switch conch-switch-ok shrink-0"
                />
              </label>
            )}
          </div>

          <footer className="-mx-5 mt-5 -mb-5 space-y-3 border-t border-edge bg-bg/30 px-5 py-3">
            {feedbackBanner}
            <div className="flex flex-wrap items-center justify-end gap-2">
              <button
                type="button"
                disabled={modelDisabled}
                onClick={() => void testConnection()}
                className={secondaryButton}
              >
                {testing && !testingName ? t("settings.testing") : t("settings.testConnection")}
              </button>
              <button type="submit" disabled={modelDisabled} className={primaryButton}>
                {busy ? t("settings.saving") : t("settings.save")}
              </button>
            </div>
          </footer>
        </form>
      )}
      <AiProfilesSection providers={profiles} />
    </>
  );
}
