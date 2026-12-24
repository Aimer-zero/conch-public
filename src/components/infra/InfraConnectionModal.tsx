import { useEffect, useState } from "react";
import { X } from "lucide-react";
import { devOpsIpc, type InfraConnection, type InfraConnectionInput } from "../../lib/devOpsIpc";
import { useI18n } from "../../lib/i18n";
import type { Host } from "../../lib/types";
import { Select } from "../Select";

export interface InfraKindOption {
  value: string;
  label: string;
  defaultPort: number;
  endpointPlaceholder: string;
  namespaceLabel?: string;
}

interface Props {
  category: "mq" | "observability" | "registry";
  title: string;
  kindLabel: string;
  kinds: InfraKindOption[];
  sshHosts: Host[];
  initial?: InfraConnection | null;
  onSaved: (conn: InfraConnection) => void;
  onClose: () => void;
}

export function InfraConnectionModal({
  category,
  title,
  kindLabel,
  kinds,
  sshHosts,
  initial,
  onSaved,
  onClose,
}: Props) {
  const { t } = useI18n();
  const [kind, setKind] = useState(initial?.kind || kinds[0]?.value || "");
  const activeMeta = kinds.find((k) => k.value === kind) ?? kinds[0];
  const [name, setName] = useState(initial?.name || "");
  const [endpoint, setEndpoint] = useState(initial?.endpoint || "");
  const [port, setPort] = useState(initial?.port || activeMeta?.defaultPort || 0);
  const [username, setUsername] = useState(initial?.username || "");
  const [secret, setSecret] = useState("");
  const [namespace, setNamespace] = useState(initial?.namespace || "");
  const [sslMode, setSslMode] = useState(initial?.sslMode || "prefer");
  const [channelKind, setChannelKind] = useState<"direct" | "ssh" | "kube">(
    (initial?.channelKind as "direct" | "ssh" | "kube") || "direct",
  );
  const [sshHostId, setSshHostId] = useState(initial?.sshHostId ? String(initial.sshHostId) : "");
  const [kubeContext, setKubeContext] = useState(initial?.kubeContext || "");
  const [kubeNamespace, setKubeNamespace] = useState(initial?.kubeNamespace || "default");
  const [kubeService, setKubeService] = useState(initial?.kubeService || "");
  const [kubePort, setKubePort] = useState(initial?.kubePort || activeMeta?.defaultPort || 80);
  const [envTag, setEnvTag] = useState(initial?.envTag || "");
  const [readOnly, setReadOnly] = useState(initial?.readOnly ?? false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  async function handleSave() {
    if (!name.trim() || !endpoint.trim()) {
      setError(`${t("db.name")} / Endpoint`);
      return;
    }
    setSaving(true);
    setError("");
    try {
      const payload: InfraConnectionInput = {
        id: initial?.id ?? null,
        category,
        kind,
        name: name.trim(),
        endpoint: endpoint.trim(),
        port: Number(port) || activeMeta?.defaultPort || 0,
        username: username.trim(),
        secret: secret || null,
        namespace: namespace.trim(),
        sslMode,
        channelKind,
        sshHostId: channelKind === "ssh" && sshHostId ? Number(sshHostId) : null,
        kubeContext: channelKind === "kube" ? kubeContext.trim() : "",
        kubeNamespace: channelKind === "kube" ? kubeNamespace.trim() : "",
        kubeService: channelKind === "kube" ? kubeService.trim() : "",
        kubePort: channelKind === "kube" ? Number(kubePort) || 0 : 0,
        envTag,
        readOnly,
        optionsJson: initial?.optionsJson || "{}",
      };
      const saved = await devOpsIpc.infraConnectionSave(payload);
      onSaved(saved);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={title}
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      className="fixed inset-0 z-50 grid place-items-center bg-black/70 p-4"
    >
      <div className="flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs text-neutral-200 shadow-2xl">
        <div className="flex shrink-0 items-center justify-between border-b border-edge px-4 py-3">
          <span className="text-sm font-semibold text-neutral-100">{title}</span>
          <button type="button" onClick={onClose} aria-label={t("common.close")} className="toolbar-button">
            <X size={13} />
          </button>
        </div>

        <div className="grid min-h-0 flex-1 grid-cols-1 gap-3 overflow-y-auto p-4 md:grid-cols-2">
          <label className="space-y-1">
            <span className="text-[11px] text-weak">{kindLabel}</span>
            <Select
              aria-label={kindLabel}
              value={kind}
              className="w-full"
              options={kinds.map((k) => ({ value: k.value, label: k.label }))}
              onValueChange={(v) => {
                setKind(v);
                const meta = kinds.find((k) => k.value === v);
                if (meta && !initial) {
                  setPort(meta.defaultPort);
                  setKubePort(meta.defaultPort);
                }
              }}
            />
          </label>
          <label className="space-y-1">
            <span className="text-[11px] text-weak">{t("db.name")}</span>
            <input
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="prod-cluster"
              className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 text-neutral-100"
            />
          </label>

          <label className="space-y-1">
            <span className="text-[11px] text-weak">Endpoint</span>
            <input
              value={endpoint}
              onChange={(e) => setEndpoint(e.target.value)}
              placeholder={activeMeta?.endpointPlaceholder || "127.0.0.1:9092"}
              className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
            />
          </label>
          <div className="grid grid-cols-2 gap-2">
            <label className="space-y-1">
              <span className="text-[11px] text-weak">{t("db.port")}</span>
              <input
                type="number"
                value={port}
                onChange={(e) => setPort(Number(e.target.value) || 0)}
                className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
              />
            </label>
            <label className="space-y-1">
              <span className="text-[11px] text-weak">
                {activeMeta?.namespaceLabel || "Namespace / VHost"}
              </span>
              <input
                value={namespace}
                onChange={(e) => setNamespace(e.target.value)}
                placeholder="/"
                className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
              />
            </label>
          </div>

          <label className="space-y-1">
            <span className="text-[11px] text-weak">{t("db.username")}</span>
            <input
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              placeholder="optional"
              className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
            />
          </label>
          <label className="space-y-1">
            <span className="text-[11px] text-weak">Password / Token (Keychain)</span>
            <input
              type="password"
              value={secret}
              onChange={(e) => setSecret(e.target.value)}
              placeholder={initial ? "•••••••• (unchanged)" : "optional"}
              className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
            />
          </label>

          <label className="space-y-1">
            <span className="text-[11px] text-weak">{t("db.channelKind")}</span>
            <Select
              aria-label={t("db.channelKind")}
              value={channelKind}
              className="w-full"
              options={[
                { value: "direct", label: t("db.channelDirect") },
                { value: "ssh", label: t("db.channelSsh") },
                { value: "kube", label: t("db.channelKube") },
              ]}
              onValueChange={(v) => setChannelKind(v as "direct" | "ssh" | "kube")}
            />
          </label>

          <div className="grid grid-cols-2 gap-2">
            <label className="space-y-1">
              <span className="text-[11px] text-weak">{t("db.envTag")}</span>
              <Select
                aria-label={t("db.envTag")}
                value={envTag}
                className="w-full"
                options={[
                  { value: "", label: t("db.envNone") },
                  { value: "dev", label: "DEV" },
                  { value: "staging", label: "STAGING" },
                  { value: "prod", label: "PROD" },
                ]}
                onValueChange={setEnvTag}
              />
            </label>
            <label className="space-y-1">
              <span className="text-[11px] text-weak">TLS / SSL</span>
              <Select
                aria-label="TLS Mode"
                value={sslMode}
                className="w-full"
                options={[
                  { value: "disable", label: "Disable" },
                  { value: "prefer", label: "Prefer" },
                  { value: "require", label: "Require" },
                ]}
                onValueChange={setSslMode}
              />
            </label>
          </div>

          {channelKind === "ssh" && (
            <label className="space-y-1 md:col-span-2">
              <span className="text-[11px] text-weak">{t("db.sshTunnel")}</span>
              <Select
                aria-label={t("db.sshTunnel")}
                value={sshHostId}
                className="w-full"
                options={[
                  { value: "", label: t("db.sshTunnelNone") },
                  ...sshHosts.map((h) => ({ value: String(h.id), label: `${h.alias} (${h.host})` })),
                ]}
                onValueChange={setSshHostId}
              />
            </label>
          )}

          {channelKind === "kube" && (
            <div className="grid grid-cols-4 gap-2 md:col-span-2">
              <input
                value={kubeContext}
                onChange={(e) => setKubeContext(e.target.value)}
                placeholder={t("db.kubeContext")}
                className="rounded-md border border-edge bg-bg px-2 py-1.5 font-mono text-neutral-100"
              />
              <input
                value={kubeNamespace}
                onChange={(e) => setKubeNamespace(e.target.value)}
                placeholder={t("db.kubeNamespace")}
                className="rounded-md border border-edge bg-bg px-2 py-1.5 font-mono text-neutral-100"
              />
              <input
                value={kubeService}
                onChange={(e) => setKubeService(e.target.value)}
                placeholder={t("db.kubeService")}
                className="rounded-md border border-edge bg-bg px-2 py-1.5 font-mono text-neutral-100"
              />
              <input
                type="number"
                value={kubePort}
                onChange={(e) => setKubePort(Number(e.target.value) || 0)}
                placeholder={t("db.kubePort")}
                className="rounded-md border border-edge bg-bg px-2 py-1.5 font-mono text-neutral-100"
              />
            </div>
          )}

          <label className="flex items-center gap-2 text-neutral-300 md:col-span-2">
            <input
              type="checkbox"
              checked={readOnly}
              onChange={(e) => setReadOnly(e.target.checked)}
              className="accent-neutral-200"
            />
            <span>{t("db.readOnlyGuard")}</span>
          </label>
        </div>

        {error && (
          <div className="mx-4 mb-3 rounded border border-danger/30 bg-danger/10 px-3 py-1.5 text-danger">
            {error}
          </div>
        )}

        <div className="flex justify-end gap-2 border-t border-edge px-4 py-3">
          <button
            type="button"
            onClick={onClose}
            className="rounded-md border border-edge px-3 py-1.5 text-weak hover:bg-raised"
          >
            {t("common.cancel")}
          </button>
          <button
            type="button"
            disabled={saving}
            onClick={() => void handleSave()}
            className="rounded-md border border-edge bg-raised px-3.5 py-1.5 font-medium text-neutral-100 hover:bg-neutral-700/60 disabled:opacity-50"
          >
            {t("common.save")}
          </button>
        </div>
      </div>
    </div>
  );
}
