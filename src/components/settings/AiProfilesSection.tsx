import { useEffect, useMemo, useState } from "react";
import { Check, Layers, Plus, Sparkles, Trash2 } from "lucide-react";
import {
  AI_PROFILES_CHANGED_EVENT,
  groupAiProfiles,
  loadAiProfiles,
  saveCustomAiProfiles,
  setActiveAiProfileId,
  type AiProfile,
} from "../../lib/aiProfiles";
import { useI18n } from "../../lib/i18n";
import type { Profile as ProviderProfile } from "../../lib/preferences";
import { Select } from "../Select";

export function AiProfilesSection({ providers }: { providers: ProviderProfile[] }) {
  const { t } = useI18n();
  const [profiles, setProfiles] = useState<AiProfile[]>([]);
  const [activeId, setActiveId] = useState("");
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState("");
  const [group, setGroup] = useState("Kubernetes");
  const [providerName, setProviderName] = useState("");
  const [temperature, setTemperature] = useState("0.2");
  const [systemPrompt, setSystemPrompt] = useState("");

  useEffect(() => {
    let mounted = true;
    const refresh = () => {
      void loadAiProfiles().then((res) => {
        if (!mounted) return;
        setProfiles(res.profiles);
        setActiveId(res.activeId);
      });
    };
    refresh();
    window.addEventListener(AI_PROFILES_CHANGED_EVENT, refresh);
    return () => {
      mounted = false;
      window.removeEventListener(AI_PROFILES_CHANGED_EVENT, refresh);
    };
  }, []);

  const grouped = useMemo(() => groupAiProfiles(profiles), [profiles]);
  const providerOptions = useMemo(
    () => [
      { value: "", label: t("settings.aiProfiles.providerDefault") },
      ...providers.map((p) => ({ value: p.name, label: `${p.name} (${p.model})` })),
    ],
    [providers, t],
  );

  const handleActivate = async (id: string) => {
    setActiveId(id);
    await setActiveAiProfileId(id);
  };

  const handleCreate = async () => {
    const cleanName = name.trim();
    if (!cleanName) return;
    const parsedTemp = Number.parseFloat(temperature);
    const tempNum = Math.min(1, Math.max(0, Number.isFinite(parsedTemp) ? parsedTemp : 0.2));
    const created: AiProfile = {
      id: `custom-${Date.now().toString(36)}`,
      name: cleanName,
      group: group.trim() || "General",
      ...(providerName ? { providerName } : {}),
      temperature: Number(tempNum.toFixed(2)),
      systemPrompt: systemPrompt.trim(),
    };
    const next = [...profiles, created];
    setProfiles(next);
    await saveCustomAiProfiles(next);
    await handleActivate(created.id);
    setCreating(false);
    setName("");
    setSystemPrompt("");
  };

  const handleDelete = async (id: string) => {
    const next = profiles.filter((p) => p.id !== id || p.builtin);
    setProfiles(next);
    await saveCustomAiProfiles(next);
    if (activeId === id && next[0]) {
      await handleActivate(next[0].id);
    }
  };

  return (
    <section aria-label={t("settings.aiProfiles.title")} className="space-y-3 ui-card p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <Sparkles size={14} className="shrink-0 text-accent" aria-hidden="true" />
          <h3 className="text-xs font-semibold text-neutral-100">{t("settings.aiProfiles.title")}</h3>
        </div>
        <button
          type="button"
          onClick={() => setCreating((v) => !v)}
          className="ui-btn ui-btn-secondary shrink-0"
        >
          <Plus size={12} aria-hidden="true" />
          {t("settings.aiProfiles.add")}
        </button>
      </div>

      {creating && (
        <div className="space-y-3 rounded-lg border border-edge bg-bg p-3 text-xs">
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="space-y-1">
              <span className="block text-[11px] text-weak">{t("settings.aiProfiles.name")}</span>
              <input
                type="text"
                value={name}
                onChange={(e) => setName(e.currentTarget.value)}
                placeholder="e.g. Prod Incident Commander"
                className="conch-input-glass w-full rounded-md px-2.5 py-1.5 text-xs text-neutral-100"
              />
            </label>
            <label className="space-y-1">
              <span className="block text-[11px] text-weak">{t("settings.aiProfiles.group")}</span>
              <input
                type="text"
                value={group}
                onChange={(e) => setGroup(e.currentTarget.value)}
                className="conch-input-glass w-full rounded-md px-2.5 py-1.5 text-xs text-neutral-100"
              />
            </label>
            <div className="space-y-1">
              <span className="block text-[11px] text-weak">{t("settings.aiProfiles.provider")}</span>
              <Select
                aria-label={t("settings.aiProfiles.provider")}
                value={providerName}
                options={providerOptions}
                onValueChange={setProviderName}
              />
            </div>
            <label className="space-y-1">
              <span className="block text-[11px] text-weak">{t("settings.aiProfiles.temperature")}</span>
              <input
                type="number"
                step="0.1"
                min="0"
                max="1"
                value={temperature}
                onChange={(e) => setTemperature(e.currentTarget.value)}
                className="conch-input-glass w-full rounded-md px-2.5 py-1.5 font-mono text-xs text-neutral-100"
              />
            </label>
          </div>
          <label className="block space-y-1">
            <span className="block text-[11px] text-weak">{t("settings.aiProfiles.systemPrompt")}</span>
            <textarea
              rows={3}
              value={systemPrompt}
              onChange={(e) => setSystemPrompt(e.currentTarget.value)}
              className="conch-input-glass w-full rounded-md px-2.5 py-1.5 text-xs text-neutral-100"
            />
          </label>
          <div className="flex items-center justify-end gap-2">
            <button type="button" onClick={() => setCreating(false)} className="ui-btn ui-btn-secondary">
              {t("settings.aiProfiles.cancel")}
            </button>
            <button
              type="button"
              disabled={!name.trim()}
              onClick={() => void handleCreate()}
              className="rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
            >
              {t("settings.aiProfiles.save")}
            </button>
          </div>
        </div>
      )}

      <div className="space-y-3">
        {grouped.map(([grpName, items]) => (
          <div key={grpName} className="space-y-1.5">
            <div className="flex items-center gap-1.5 text-[11px] font-medium text-weak">
              <Layers size={11} aria-hidden="true" />
              <span>{grpName}</span>
            </div>
            <div className="grid gap-2 sm:grid-cols-2">
              {items.map((profile) => {
                const isActive = profile.id === activeId;
                return (
                  <div
                    key={profile.id}
                    className={`rounded-lg border p-2.5 transition-colors ${
                      isActive
                        ? "border-accent/45 bg-accent/10"
                        : "border-edge bg-bg/60 hover:border-white/[0.14]"
                    }`}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex min-w-0 items-center gap-1.5">
                        <span className="truncate text-xs font-semibold text-neutral-100">
                          {profile.name}
                        </span>
                        {profile.builtin && (
                          <span className="shrink-0 rounded border border-edge bg-panel px-1.5 py-0.5 text-[10px] text-weak">
                            {t("settings.aiProfiles.builtin")}
                          </span>
                        )}
                      </div>
                      <div className="flex shrink-0 items-center gap-1">
                        {isActive ? (
                          <span className="inline-flex items-center gap-1 rounded border border-accent/40 bg-accent/15 px-1.5 py-0.5 text-[10px] font-medium text-accent">
                            <Check size={10} aria-hidden="true" />
                            {t("settings.aiProfiles.active")}
                          </span>
                        ) : (
                          <button
                            type="button"
                            onClick={() => void handleActivate(profile.id)}
                            className="rounded border border-edge bg-panel px-1.5 py-0.5 text-[10px] text-neutral-200 transition-colors hover:border-accent/40 hover:text-accent"
                          >
                            {t("settings.aiProfiles.use")}
                          </button>
                        )}
                        {!profile.builtin && (
                          <button
                            type="button"
                            aria-label={`${t("settings.aiProfiles.delete")} ${profile.name}`}
                            onClick={() => void handleDelete(profile.id)}
                            className="rounded p-1 text-weak transition-colors hover:text-danger"
                          >
                            <Trash2 size={11} aria-hidden="true" />
                          </button>
                        )}
                      </div>
                    </div>
                    <p className="mt-1 line-clamp-2 text-[11px] leading-4 text-weak">
                      {profile.systemPrompt}
                    </p>
                    <div className="mt-1.5 flex items-center gap-2 font-mono text-[10px] text-weak">
                      <span>T={profile.temperature}</span>
                      {profile.providerName && <span>· {profile.providerName}</span>}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        ))}
      </div>
    </section>
  );
}
