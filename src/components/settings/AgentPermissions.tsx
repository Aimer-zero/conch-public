import { useEffect, useState } from "react";
import { AlertTriangle, Ban, CheckCircle2, Plus, Server, ShieldAlert, Trash2 } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n, useI18nStore } from "../../lib/i18n";
import {
  emptyPolicy,
  type AgentPolicies,
  type AgentPolicy,
  type EffectivePolicy,
  type PermissionMode,
  type ResourcePermission,
} from "../../lib/agentPolicy";
import type { Host } from "../../lib/types";
import { useSessionStore } from "../../stores/sessions";
import { Select } from "../Select";

const modeDotCls: Record<PermissionMode, string> = {
  confirm: "bg-neutral-400",
  inspect: "bg-ok",
  authorized: "bg-warn",
};

const inputCls =
  "conch-input-glass mt-1.5 w-full rounded-md px-3 py-1.5 text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50";
const secondaryBtnCls = "ui-btn ui-btn-secondary";
const primaryBtnCls = "ui-btn ui-btn-primary";

export function AgentPermissions({ locked, onBusy }: { locked: boolean; onBusy: (value: boolean) => void }) {
  const { t } = useI18n();
  const labels: Record<PermissionMode, string> = {
    confirm: t("settings.permModeConfirm"),
    inspect: t("settings.permModeInspect"),
    authorized: t("settings.permModeAuthorized"),
  };

  const [all, setAll] = useState<AgentPolicies | null>(null);
  const [hosts, setHosts] = useState<Host[]>([]);
  const [scope, setScope] = useState("global");
  const [draft, setDraft] = useState<AgentPolicy>(emptyPolicy);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState("");
  const [consent, setConsent] = useState(false);
  const [effective, setEffective] = useState<EffectivePolicy | null>(null);
  const tabs = useSessionStore((s) => s.tabs);
  const hostId = scope.startsWith("host:") ? Number(scope.slice(5)) : undefined;
  const connection = tabs.find((tab) => tab.hostId === hostId && tab.kind === "ssh" && tab.status === "open");
  const group = scope.startsWith("group:") ? scope.slice(6) : undefined;

  useEffect(() => {
    let alive = true;
    void Promise.all([ipc.agentPolicyGet(), ipc.hostList()])
      .then(([p, h]) => {
        if (!p?.global || !Array.isArray(h)) {
          throw new Error(useI18nStore.getState().t("settings.permLoadFailed"));
        }
        if (alive) {
          setAll(p);
          setHosts(h);
          setDraft({ ...emptyPolicy(), ...p.global });
        }
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    let alive = true;
    setEffective(null);
    if (connection) {
      void ipc
        .agentPolicyEffective(connection.sessionId)
        .then((p) => {
          if (alive) setEffective(p);
        })
        .catch((e) => {
          if (alive) setError(String(e));
        });
    }
    return () => {
      alive = false;
    };
  }, [connection?.sessionId, all?.revision]);

  const select = (value: string) => {
    if (!all) return;
    setScope(value);
    setSaved("");
    setError("");
    setConsent(false);
    const policy =
      value === "global"
        ? all.global
        : value.startsWith("host:")
          ? all.hosts[value.slice(5)]
          : all.groups[value.slice(6)];
    setDraft({
      ...emptyPolicy(),
      ...policy,
      resources:
        policy?.resources.map((r) => ({ ...r, names: [...r.names], operations: [...r.operations] })) ?? [],
    });
  };

  async function save() {
    if (!all || busy || locked) return;
    setBusy(true);
    onBusy(true);
    setError("");
    setSaved("");
    try {
      const next = await ipc.agentPolicySave(
        hostId !== undefined ? "host" : group !== undefined ? "group" : "global",
        { ...draft, resources: draft.resources.map((r) => ({ ...r, names: r.names.map((n) => n.trim()) })) },
        all.revision,
        hostId,
        group,
        connection?.sessionId,
      );
      setAll(next);
      setConsent(false);
      setSaved(t("settings.permSavedNotice"));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
      onBusy(false);
    }
  }

  const resource = (i: number, patch: Partial<ResourcePermission>) => {
    setConsent(false);
    setDraft((d) => ({ ...d, resources: d.resources.map((r, j) => (j === i ? { ...r, ...patch } : r)) }));
  };

  const inherited: PermissionMode = all
    ? ((hostId !== undefined
        ? all.groups[hosts.find((h) => h.id === hostId)?.group_name ?? ""]?.mode
        : undefined) ??
      all.global.mode ??
      "confirm")
    : "confirm";
  const activeMode: PermissionMode = draft.mode ?? inherited;
  const requiresConsent = activeMode !== "confirm" || draft.resources.length > 0;
  const sourceText = draft.mode
    ? t("settings.permSourceCurrent")
    : scope === "global"
      ? t("settings.permScopeGlobal")
      : t("settings.permSourceInherited");

  return (
    <section
      className="space-y-4 border-t border-edge pt-3.5 text-xs"
      aria-label={t("settings.permSectionAria")}
    >
      {/* Scope & Mode 2-col grid */}
      <div className="grid gap-3.5 sm:grid-cols-2">
        <div className="space-y-1.5">
          <span className="block text-[11px] font-medium text-neutral-300">{t("settings.permScope")}</span>
          <Select
            aria-label={t("settings.permScope")}
            className="w-full"
            value={scope}
            disabled={busy || locked || !all}
            onValueChange={select}
            options={[
              { value: "global", label: t("settings.permScopeGlobal") },
              ...[...new Set(hosts.map((h) => h.group_name).filter(Boolean))].map((g) => ({
                value: `group:${g}`,
                label: t("settings.permScopeGroup", { group: g }),
              })),
              ...hosts.map((h) => ({
                value: `host:${h.id}`,
                label: t("settings.permScopeHost", { alias: h.alias, username: h.username }),
              })),
            ]}
          />
        </div>

        <div className="space-y-1.5">
          <span className="block text-[11px] font-medium text-neutral-300">{t("settings.permExecMode")}</span>
          <Select
            aria-label={t("settings.permExecMode")}
            className="w-full"
            value={draft.mode ?? "inherit"}
            disabled={busy || locked || !all}
            onValueChange={(v) => {
              setConsent(false);
              setDraft({ ...draft, mode: v === "inherit" ? null : (v as PermissionMode) });
            }}
            options={[
              ...(scope !== "global"
                ? [{ value: "inherit", label: t("settings.permInheritParent", { mode: labels[inherited] }) }]
                : [{ value: "inherit", label: t("settings.permDefaultConfirm") }]),
              ...Object.entries(labels).map(([value, label]) => ({ value, label })),
            ]}
          />
        </div>
      </div>

      {all?.revision === 0 && (
        <p className="flex items-center gap-2 rounded-lg border border-warn/30 bg-warn/10 px-3.5 py-2 text-[11px] text-warn">
          <ShieldAlert size={13} className="shrink-0" aria-hidden="true" />
          <span>{t("settings.permLegacyNotice")}</span>
        </p>
      )}

      {/* Effective status pill strip */}
      <div className="flex flex-wrap items-center gap-2 text-[11px]">
        <span className="inline-flex items-center gap-1.5 rounded-md border border-edge bg-raised px-2 py-0.5 text-neutral-200">
          <span aria-hidden="true" className={`h-1.5 w-1.5 rounded-full ${modeDotCls[activeMode]}`} />
          <span>{t("settings.permEffectiveLabel", { mode: labels[activeMode], source: sourceText })}</span>
        </span>
        {effective && (
          <span
            className={`inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 ${
              effective.requiresReconfirmation
                ? "border-warn/30 bg-warn/12 text-warn"
                : "border-ok/30 bg-ok/12 text-ok"
            }`}
          >
            <CheckCircle2 size={11} aria-hidden="true" />
            <span>
              {t("settings.permConnectionStatus", {
                mode: labels[effective.mode],
                source: effective.source,
              })}
              {effective.requiresReconfirmation ? t("settings.permReconfirmSuffix") : ""}
            </span>
          </span>
        )}
      </div>

      {/* Host-scoped resource permissions */}
      {hostId !== undefined && (
        <div className="space-y-3 border-t border-edge pt-3.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Server size={13} className="text-weak" aria-hidden="true" />
              <h4 className="text-xs font-semibold text-neutral-200">
                {t("settings.permAuthorizedResources")}
              </h4>
            </div>
            <button
              type="button"
              className={secondaryBtnCls}
              disabled={busy || locked || !connection || draft.resources.length >= 50}
              onClick={() => {
                setConsent(false);
                setDraft({
                  ...draft,
                  resources: [
                    ...draft.resources,
                    { kind: "docker", directory: "", names: [], operations: ["inspect"] },
                  ],
                });
              }}
            >
              <Plus size={12} aria-hidden="true" />
              {t("settings.permAddResource")}
            </button>
          </div>

          {!connection && (
            <p className="rounded-md border border-dashed border-edge bg-bg/50 px-3.5 py-2.5 text-[11px] text-weak">
              {t("settings.permConnectHostHint")}
            </p>
          )}

          {draft.resources.length > 0 && (
            <div className="divide-y divide-edge rounded-lg border border-edge bg-bg/50">
              {draft.resources.map((r, i) => (
                <fieldset key={i} className="space-y-3.5 p-3.5" disabled={busy || locked}>
                  <legend className="sr-only">{t("settings.permResourceN", { n: i + 1 })}</legend>
                  <div className="flex items-center justify-between gap-2">
                    <span className="inline-flex items-center gap-1.5 rounded border border-edge bg-raised px-2 py-0.5 font-mono text-[11px] font-medium text-neutral-200">
                      {t("settings.permResourceN", { n: i + 1 })}
                    </span>
                    <button
                      type="button"
                      className="inline-flex items-center gap-1 rounded-md border border-danger/30 bg-danger/10 px-2.5 py-1 text-[11px] text-danger transition-colors hover:bg-danger/15 disabled:opacity-40"
                      onClick={() => {
                        setConsent(false);
                        setDraft({ ...draft, resources: draft.resources.filter((_, j) => i !== j) });
                      }}
                    >
                      <Trash2 size={11} aria-hidden="true" />
                      {t("settings.permRemoveResource")}
                    </button>
                  </div>

                  <div className="space-y-1.5">
                    <span className="block text-[11px] text-weak">{t("settings.permResourceType")}</span>
                    <Select
                      aria-label={t("settings.permResourceTypeAria", { n: i + 1 })}
                      className="w-full"
                      value={r.kind}
                      onValueChange={(kind) => resource(i, { kind: kind as ResourcePermission["kind"] })}
                      options={[
                        { value: "docker", label: t("settings.permKindDocker") },
                        { value: "compose", label: t("settings.permKindCompose") },
                        { value: "systemd", label: t("settings.permKindSystemd") },
                      ]}
                    />
                  </div>

                  <div className="grid gap-3.5 sm:grid-cols-2">
                    <label className="block text-[11px] text-weak">
                      <span>{t("settings.permProjectDir")}</span>
                      <input
                        className={`${inputCls} font-mono`}
                        value={r.directory}
                        placeholder="/srv/app"
                        onChange={(e) => resource(i, { directory: e.target.value })}
                      />
                    </label>
                    <label className="block text-[11px] text-weak">
                      <span>{t("settings.permServiceNames")}</span>
                      <input
                        className={`${inputCls} font-mono`}
                        value={r.names.join(",")}
                        placeholder="api, worker"
                        onChange={(e) => resource(i, { names: e.target.value.split(",") })}
                      />
                    </label>
                  </div>

                  <div className="space-y-1.5">
                    <span className="block text-[11px] text-weak">{t("settings.permAllowedOps")}</span>
                    <div className="flex flex-wrap gap-2">
                      {[
                        ["inspect", t("settings.permOpInspect")],
                        ["restart", t("settings.permOpRestart")],
                        ["start", t("settings.permOpStart")],
                        ["stop", t("settings.permOpStop")],
                        ...(r.kind === "compose" ? [["deploy", t("settings.permOpDeploy")]] : []),
                      ].map(([value, label]) => {
                        const checked = r.operations.includes(value);
                        return (
                          <label
                            key={value}
                            className={`inline-flex cursor-pointer items-center gap-1.5 rounded-md border px-2.5 py-1 text-xs transition-colors ${
                              checked
                                ? "border-neutral-200/40 bg-raised text-neutral-100"
                                : "border-edge bg-panel text-weak hover:border-white/[0.18] hover:text-neutral-200"
                            }`}
                          >
                            <input
                              type="checkbox"
                              checked={checked}
                              onChange={(e) =>
                                resource(i, {
                                  operations: e.target.checked
                                    ? [...r.operations, value]
                                    : r.operations.filter((v) => v !== value),
                                })
                              }
                            />
                            <span>{label}</span>
                          </label>
                        );
                      })}
                    </div>
                  </div>
                </fieldset>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Deny regex list */}
      <label className="block border-t border-edge pt-3.5">
        <span className="flex items-center gap-1.5 text-[11px] font-medium text-neutral-300">
          <Ban size={12} className="text-danger" aria-hidden="true" />
          {t("settings.permDenyListLabel")}
        </span>
        <textarea
          className={`${inputCls} min-h-20 font-mono leading-5`}
          disabled={busy || locked || !all}
          placeholder={t("settings.permDenyPlaceholder")}
          value={draft.deny.join("\n")}
          onChange={(e) => setDraft({ ...draft, deny: e.target.value ? e.target.value.split("\n") : [] })}
        />
      </label>

      {/* Consent confirmation banner */}
      {requiresConsent && (
        <label className="flex cursor-pointer items-start gap-2.5 rounded-lg border border-warn/30 bg-warn/10 px-3.5 py-2.5 text-xs text-neutral-200">
          <input
            type="checkbox"
            className="mt-0.5"
            checked={consent}
            disabled={busy || locked}
            onChange={(e) => setConsent(e.target.checked)}
          />
          <span className="leading-5">
            <AlertTriangle size={12} className="mr-1 inline -translate-y-0.5 text-warn" aria-hidden="true" />
            {t("settings.permConsentText")}
          </span>
        </label>
      )}

      <div className="flex flex-wrap items-center justify-end gap-3 pt-0.5">
        <button
          type="button"
          className={primaryBtnCls}
          disabled={busy || locked || !all || (requiresConsent && !consent)}
          onClick={() => void save()}
        >
          {busy ? t("settings.permSaving") : t("settings.permSave")}
        </button>
      </div>

      {saved && (
        <p role="status" className="rounded-lg border border-ok/30 bg-ok/12 px-3.5 py-2 text-xs text-ok">
          {saved}
        </p>
      )}
      {error && (
        <p
          role="alert"
          className="rounded-lg border border-danger/30 bg-danger/12 px-3.5 py-2 text-xs text-danger"
        >
          {error}
        </p>
      )}
    </section>
  );
}
