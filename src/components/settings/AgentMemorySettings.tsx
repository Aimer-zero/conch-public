import { useEffect, useMemo, useState } from "react";
import { Brain, Check, Pencil, Plus, Trash2, X } from "lucide-react";
import {
  addMemory,
  deleteMemory,
  loadMemories,
  updateMemory,
  type MemoryItem,
  type MemoryKind,
} from "../../lib/agentMemory";
import { errMsg } from "../../lib/error";
import { useI18n, useI18nStore } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { useToastStore } from "../../stores/toast";
import { Select, type SelectOption } from "../Select";

const KIND_BADGE_CLS: Record<MemoryKind, string> = {
  env: "border-edge bg-raised text-neutral-200",
  playbook: "border-ok/30 bg-ok/12 text-ok",
  preference: "border-warn/30 bg-warn/12 text-warn",
};

const CUSTOM_SCOPE_SENTINEL = "__custom__";

const primaryBtnCls = "ui-btn ui-btn-primary";
const secondaryBtnCls = "ui-btn ui-btn-secondary";
const inputCls =
  "conch-input-glass w-full rounded-md px-3 py-1.5 text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50";

export function AgentMemorySettings({ locked }: { locked?: boolean }) {
  const { t } = useI18n();
  const [items, setItems] = useState<MemoryItem[]>([]);
  const [hosts, setHosts] = useState<{ alias: string; host: string; username: string }[]>([]);
  const [clusters, setClusters] = useState<string[]>([]);
  const [filter, setFilter] = useState<MemoryKind | "all">("all");
  const [adding, setAdding] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [customScopeMode, setCustomScopeMode] = useState(false);
  const [draft, setDraft] = useState<{ kind: MemoryKind; scope: string; title: string; content: string }>({
    kind: "env",
    scope: "global",
    title: "",
    content: "",
  });
  const [busy, setBusy] = useState(false);
  const push = useToastStore((s) => s.push);

  const kindLabel = useMemo<Record<MemoryKind, string>>(
    () => ({
      env: t("settings.memEnv"),
      playbook: t("settings.memPlaybook"),
      preference: t("settings.memPreference"),
    }),
    [t],
  );

  const kindOptions = useMemo<SelectOption[]>(
    () => [
      { value: "env", label: kindLabel.env },
      { value: "playbook", label: kindLabel.playbook },
      { value: "preference", label: kindLabel.preference },
    ],
    [kindLabel],
  );

  useEffect(() => {
    void loadMemories()
      .then(setItems)
      .catch((e) => push("error", useI18nStore.getState().t("settings.memLoadFailed", { error: errMsg(e) })));
    void ipc
      .hostList()
      .then((rows) => {
        if (Array.isArray(rows)) {
          setHosts(rows.map((h) => ({ alias: h.alias, host: h.host, username: h.username })));
        }
      })
      .catch(() => {});
    void ipc
      .kubeContexts()
      .then((res) => {
        const names = [...new Set((res?.contexts ?? []).map((c) => c.name).filter(Boolean))];
        setClusters(names);
      })
      .catch(() => {});
  }, [push]);

  const scopeOptions = useMemo<SelectOption[]>(() => {
    const opts: SelectOption[] = [
      { value: "global", label: t("settings.memScopeGlobalFull") },
      { value: "local", label: t("settings.memScopeLocal") },
    ];
    const seen = new Set(["global", "local"]);
    for (const h of hosts) {
      if (h.alias && !seen.has(h.alias)) {
        seen.add(h.alias);
        opts.push({
          value: h.alias,
          label: t("settings.memScopeSshHost", { alias: h.alias, username: h.username, host: h.host }),
        });
      }
    }
    for (const name of clusters) {
      if (!seen.has(name)) {
        seen.add(name);
        opts.push({ value: name, label: t("settings.memScopeK8sCluster", { name }) });
      }
    }
    for (const item of items) {
      if (item.scope && !seen.has(item.scope)) {
        seen.add(item.scope);
        opts.push({ value: item.scope, label: t("settings.memScopeExisting", { scope: item.scope }) });
      }
    }
    opts.push({ value: CUSTOM_SCOPE_SENTINEL, label: t("settings.memScopeCustomOption") });
    return opts;
  }, [hosts, clusters, items, t]);

  const scopeLabel = (scope: string) => {
    if (scope === "global") return t("settings.memScopeGlobalShort");
    if (scope === "local") return t("settings.memScopeLocal");
    return scope;
  };

  const visible = filter === "all" ? items : items.filter((m) => m.kind === filter);

  async function handleSaveNew() {
    if (!draft.title.trim() || !draft.content.trim()) return;
    setBusy(true);
    try {
      const created = await addMemory({
        ...draft,
        scope: draft.kind === "preference" ? "global" : draft.scope.trim() || "global",
      });
      setItems((prev) => [created, ...prev]);
      setAdding(false);
      setCustomScopeMode(false);
      setDraft({ kind: "env", scope: "global", title: "", content: "" });
      push("success", t("settings.memSaved"));
    } catch (e) {
      push("error", t("common.saveFailed", { error: errMsg(e) }));
    } finally {
      setBusy(false);
    }
  }

  async function handleSaveEdit(id: string) {
    if (!draft.title.trim() || !draft.content.trim()) return;
    setBusy(true);
    try {
      const next = await updateMemory(id, {
        kind: draft.kind,
        scope: draft.kind === "preference" ? "global" : draft.scope.trim() || "global",
        title: draft.title.trim(),
        content: draft.content.trim(),
      });
      setItems(next);
      setEditingId(null);
      setCustomScopeMode(false);
      push("success", t("settings.memUpdated"));
    } catch (e) {
      push("error", t("settings.memUpdateFailed", { error: errMsg(e) }));
    } finally {
      setBusy(false);
    }
  }

  async function handleDelete(id: string) {
    setBusy(true);
    try {
      setItems(await deleteMemory(id));
      push("success", t("settings.memDeleted"));
    } catch (e) {
      push("error", t("common.deleteFailed", { error: errMsg(e) }));
    } finally {
      setBusy(false);
    }
  }

  const renderScopeSelector = (ariaLabel: string) => {
    const isPref = draft.kind === "preference";
    const isKnown = scopeOptions.some((o) => o.value !== CUSTOM_SCOPE_SENTINEL && o.value === draft.scope);
    const selectVal = isPref ? "global" : customScopeMode || !isKnown ? CUSTOM_SCOPE_SENTINEL : draft.scope;
    return (
      <div className="space-y-2">
        <Select
          aria-label={ariaLabel}
          className="w-full"
          disabled={isPref || busy || locked}
          value={selectVal}
          options={scopeOptions}
          onValueChange={(v) => {
            if (v === CUSTOM_SCOPE_SENTINEL) {
              setCustomScopeMode(true);
              if (isKnown) setDraft((cur) => ({ ...cur, scope: "" }));
            } else {
              setCustomScopeMode(false);
              setDraft((cur) => ({ ...cur, scope: v }));
            }
          }}
        />
        {!isPref && (customScopeMode || !isKnown) && (
          <input
            aria-label={t("settings.memCustomScopeAria")}
            placeholder={t("settings.memCustomScopePlaceholder")}
            className={`${inputCls} font-mono`}
            value={draft.scope}
            onChange={(e) => setDraft((cur) => ({ ...cur, scope: e.target.value }))}
          />
        )}
      </div>
    );
  };

  return (
    <div className="space-y-4 text-xs">
      {/* Clean Filter Pill Bar & Action */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          className="inline-flex flex-wrap gap-0.5 rounded-md border border-edge bg-bg p-0.5"
          role="group"
          aria-label={t("settings.memFilterAria")}
        >
          {(["all", "env", "playbook", "preference"] as const).map((k) => {
            const active = filter === k;
            return (
              <button
                key={k}
                type="button"
                aria-pressed={active}
                className={`rounded px-2.5 py-1 text-xs transition-colors ${
                  active ? "bg-raised font-medium text-neutral-100" : "text-weak hover:text-neutral-200"
                }`}
                onClick={() => setFilter(k)}
              >
                {k === "all"
                  ? t("settings.memAllCount", { count: items.length })
                  : `${kindLabel[k]} (${items.filter((m) => m.kind === k).length})`}
              </button>
            );
          })}
        </div>

        <button
          type="button"
          className={primaryBtnCls}
          disabled={busy || locked}
          onClick={() => {
            setEditingId(null);
            setCustomScopeMode(false);
            setAdding(true);
            setDraft({ kind: filter === "all" ? "env" : filter, scope: "global", title: "", content: "" });
          }}
        >
          <Plus size={13} aria-hidden="true" />
          {t("settings.memAdd")}
        </button>
      </div>

      {/* Add Form Card */}
      {adding && (
        <div className="space-y-3.5 ui-card p-4">
          <div className="flex items-center gap-2 border-b border-edge pb-3">
            <Brain size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h3 className="text-xs font-semibold text-neutral-100">{t("settings.memAddTitle")}</h3>
          </div>

          <div className="grid gap-3.5 sm:grid-cols-2">
            <div className="space-y-1.5">
              <span className="block text-[11px] font-medium text-neutral-300">{t("settings.memType")}</span>
              <Select
                aria-label={t("settings.memTypeAria")}
                className="w-full"
                disabled={busy || locked}
                value={draft.kind}
                options={kindOptions}
                onValueChange={(v) => setDraft((cur) => ({ ...cur, kind: v as MemoryKind }))}
              />
            </div>
            <div className="space-y-1.5">
              <span className="block text-[11px] font-medium text-neutral-300">{t("settings.memScope")}</span>
              {renderScopeSelector(t("settings.memScope"))}
            </div>
          </div>

          <label className="block space-y-1.5">
            <span className="block text-[11px] font-medium text-neutral-300">{t("settings.memTitle")}</span>
            <input
              aria-label={t("settings.memTitleAria")}
              className={inputCls}
              placeholder={t("settings.memTitlePlaceholder")}
              value={draft.title}
              onChange={(e) => setDraft({ ...draft, title: e.target.value })}
            />
          </label>

          <label className="block space-y-1.5">
            <span className="block text-[11px] font-medium text-neutral-300">
              {t("settings.memContentLabel")}
            </span>
            <textarea
              aria-label={t("settings.memContentAria")}
              rows={3}
              className={`${inputCls} font-mono leading-5`}
              value={draft.content}
              onChange={(e) => setDraft({ ...draft, content: e.target.value })}
            />
          </label>

          <div className="flex justify-end gap-2 border-t border-edge pt-3">
            <button
              type="button"
              className={secondaryBtnCls}
              onClick={() => {
                setAdding(false);
                setCustomScopeMode(false);
              }}
            >
              <X size={13} aria-hidden="true" />
              {t("common.cancel")}
            </button>
            <button
              type="button"
              className={primaryBtnCls}
              disabled={busy || !draft.title.trim() || !draft.content.trim()}
              onClick={() => void handleSaveNew()}
            >
              <Check size={13} aria-hidden="true" />
              {t("settings.memSave")}
            </button>
          </div>
        </div>
      )}

      {/* Unified Memory Items Card */}
      {visible.length === 0 ? (
        <div className="ui-card px-4 py-8 text-center">
          <p className="text-xs text-weak">{t("settings.memEmpty")}</p>
        </div>
      ) : (
        <ul className="divide-y divide-edge overflow-hidden ui-card">
          {visible.map((m) => (
            <li key={m.id} className="px-4 py-3.5 transition-colors hover:bg-raised/35">
              {editingId === m.id ? (
                <div className="space-y-3">
                  <div className="grid gap-3 sm:grid-cols-2">
                    <Select
                      aria-label={t("settings.memEditTypeAria")}
                      className="w-full"
                      disabled={busy || locked}
                      value={draft.kind}
                      options={kindOptions}
                      onValueChange={(v) => setDraft((cur) => ({ ...cur, kind: v as MemoryKind }))}
                    />
                    {renderScopeSelector(t("settings.memEditScopeAria"))}
                  </div>
                  <input
                    aria-label={t("settings.memEditTitleAria")}
                    className={inputCls}
                    value={draft.title}
                    onChange={(e) => setDraft({ ...draft, title: e.target.value })}
                  />
                  <textarea
                    aria-label={t("settings.memEditContentAria")}
                    rows={3}
                    className={`${inputCls} font-mono leading-5`}
                    value={draft.content}
                    onChange={(e) => setDraft({ ...draft, content: e.target.value })}
                  />
                  <div className="flex justify-end gap-2 border-t border-edge pt-3">
                    <button
                      type="button"
                      className={secondaryBtnCls}
                      onClick={() => {
                        setEditingId(null);
                        setCustomScopeMode(false);
                      }}
                    >
                      <X size={13} aria-hidden="true" />
                      {t("common.cancel")}
                    </button>
                    <button
                      type="button"
                      className={primaryBtnCls}
                      disabled={busy || !draft.title.trim() || !draft.content.trim()}
                      onClick={() => void handleSaveEdit(m.id)}
                    >
                      <Check size={13} aria-hidden="true" />
                      {t("settings.memSave")}
                    </button>
                  </div>
                </div>
              ) : (
                <div className="flex items-start justify-between gap-4">
                  <div className="min-w-0 flex-1 space-y-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <span
                        className={`rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${KIND_BADGE_CLS[m.kind]}`}
                      >
                        {kindLabel[m.kind]}
                      </span>
                      <span className="font-semibold text-neutral-100">{m.title}</span>
                      <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                        {scopeLabel(m.scope)}
                      </span>
                    </div>
                    <p className="whitespace-pre-wrap break-words rounded-md border border-edge bg-bg px-3 py-2 font-mono text-[11px] leading-5 text-neutral-300">
                      {m.content}
                    </p>
                    <p className="text-[11px] text-weak">
                      {t("settings.memConfirmedAt", { time: new Date(m.confirmedAt).toLocaleString() })}
                    </p>
                  </div>
                  <div className="flex shrink-0 gap-1.5">
                    <button
                      type="button"
                      className="inline-flex h-7 w-7 items-center justify-center rounded-md border border-edge bg-raised/50 text-weak transition-colors hover:border-white/[0.18] hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
                      aria-label={t("settings.memEditItemAria", { title: m.title })}
                      disabled={busy || locked}
                      onClick={() => {
                        setAdding(false);
                        setCustomScopeMode(false);
                        setEditingId(m.id);
                        setDraft({ kind: m.kind, scope: m.scope, title: m.title, content: m.content });
                      }}
                    >
                      <Pencil size={12} aria-hidden="true" />
                    </button>
                    <button
                      type="button"
                      className="inline-flex h-7 w-7 items-center justify-center rounded-md border border-edge bg-raised/50 text-weak transition-colors hover:border-danger/30 hover:bg-danger/12 hover:text-danger disabled:opacity-40"
                      aria-label={t("settings.memDeleteItemAria", { title: m.title })}
                      disabled={busy || locked}
                      onClick={() => void handleDelete(m.id)}
                    >
                      <Trash2 size={12} aria-hidden="true" />
                    </button>
                  </div>
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
