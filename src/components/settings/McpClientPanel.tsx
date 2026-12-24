import { useEffect, useState } from "react";
import {
  Globe,
  KeyRound,
  Pencil,
  Plug,
  Plus,
  RefreshCw,
  Search,
  ShieldAlert,
  ShieldCheck,
  Terminal,
  Trash2,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { errMsg } from "../../lib/error";
import { useI18n } from "../../lib/i18n";
import type { McpClientServer, McpClientServerInput, McpRemoteTool } from "../../lib/types";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { ConfirmDialog } from "../ConfirmDialog";

/** Parse space-separated CLI arguments while honoring single/double quotes. */
export function parseArgsString(raw: string): string[] {
  const result: string[] = [];
  let cur = "";
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (quote) {
      if (ch === quote) quote = null;
      else cur += ch;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (/\s/.test(ch)) {
      if (cur) {
        result.push(cur);
        cur = "";
      }
    } else {
      cur += ch;
    }
  }
  if (cur) result.push(cur);
  return result;
}

function parseEnvKeysList(raw: string): string[] {
  return Array.from(
    new Set(
      raw
        .split(/[\r\n,]+/)
        .map((line) => line.trim())
        .filter((line) => line && !line.startsWith("#"))
        .map((line) => (line.includes("=") ? line.slice(0, line.indexOf("=")).trim() : line))
        .filter(Boolean),
    ),
  );
}

function parseReadonlyList(raw: string): string[] {
  return Array.from(
    new Set(
      raw
        .split(/[\n,]+/)
        .map((s) => s.trim())
        .filter(Boolean),
    ),
  );
}

const inputCls =
  "conch-input-glass w-full rounded-md px-3 py-1.5 text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50";
const primaryBtnCls = "ui-btn ui-btn-primary";
const secondaryBtnCls = "ui-btn ui-btn-secondary";

export function McpClientPanel({ onBusy }: { onBusy?: (busy: boolean) => void } = {}) {
  const { t } = useI18n();
  const push = useToastStore((s) => s.push);
  const [servers, setServers] = useState<McpClientServer[]>([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [discoveringId, setDiscoveringId] = useState<string | null>(null);
  const [discoveredByServer, setDiscoveredByServer] = useState<Record<string, McpRemoteTool[]>>({});
  const [deleteTarget, setDeleteTarget] = useState<McpClientServer | null>(null);

  // Add / Edit form state
  const [formOpen, setFormOpen] = useState(false);
  const [editId, setEditId] = useState<string | undefined>(undefined);
  const [name, setName] = useState("");
  const [transport, setTransport] = useState<"stdio" | "http">("stdio");
  const [command, setCommand] = useState("");
  const [argsText, setArgsText] = useState("");
  const [envText, setEnvText] = useState("");
  const [existingEnvKeys, setExistingEnvKeys] = useState<string[]>([]);
  const [url, setUrl] = useState("");
  const [authToken, setAuthToken] = useState("");
  const [hasExistingToken, setHasExistingToken] = useState(false);
  const [enabled, setEnabled] = useState(true);
  const [requireApproval, setRequireApproval] = useState(true);
  const [readonlyToolsText, setReadonlyToolsText] = useState("");

  const setWorking = (next: boolean) => {
    setBusy(next);
    onBusy?.(next);
  };

  const loadServers = async () => {
    try {
      const list = await ipc.mcpClientList();
      setServers(Array.isArray(list) ? list : []);
    } catch (e) {
      push("error", t("mcp.failedToLoadExternalMcp", { error: errMsg(e) }));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void loadServers();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const resetForm = () => {
    setFormOpen(false);
    setEditId(undefined);
    setName("");
    setTransport("stdio");
    setCommand("");
    setArgsText("");
    setEnvText("");
    setExistingEnvKeys([]);
    setUrl("");
    setAuthToken("");
    setHasExistingToken(false);
    setEnabled(true);
    setRequireApproval(true);
    setReadonlyToolsText("");
  };

  const openCreate = () => {
    resetForm();
    setFormOpen(true);
  };

  const openEdit = (srv: McpClientServer) => {
    setEditId(srv.id);
    setName(srv.name);
    setTransport(srv.transport);
    setCommand(srv.command || "");
    setArgsText((srv.args ?? []).join(" "));
    setEnvText((srv.envKeys ?? []).join(", "));
    setExistingEnvKeys(srv.envKeys ?? []);
    setUrl(srv.url || "");
    setAuthToken("");
    setHasExistingToken(Boolean(srv.hasAuthToken));
    setEnabled(srv.enabled);
    setRequireApproval(srv.requireApproval);
    setReadonlyToolsText((srv.readonlyTools ?? []).join(", "));
    setFormOpen(true);
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const cleanName = name.trim();
    if (!cleanName) {
      push("error", t("mcp.pleaseEnterAnExternalMcp"));
      return;
    }
    if (transport === "stdio" && !command.trim()) {
      push("error", t("mcp.stdioTransportRequiresALaunch"));
      return;
    }
    if (transport === "http" && !/^https?:\/\/.+/i.test(url.trim())) {
      push("error", t("mcp.httpTransportRequiresAValid"));
      return;
    }
    const parsedEnvKeys = parseEnvKeysList(envText);
    const input: McpClientServerInput = {
      ...(editId ? { id: editId } : {}),
      name: cleanName,
      transport,
      ...(transport === "stdio"
        ? {
            command: command.trim(),
            args: parseArgsString(argsText),
            ...(parsedEnvKeys.length > 0 ? { envKeys: parsedEnvKeys } : {}),
          }
        : {
            url: url.trim(),
            ...(authToken.trim() ? { authToken: authToken.trim() } : {}),
          }),
      enabled,
      requireApproval,
      readonlyTools: parseReadonlyList(readonlyToolsText),
    };

    setWorking(true);
    try {
      await ipc.mcpClientSave(input);
      push(
        "success",
        editId ? t("mcp.updatedExternalMcp", { cleanName }) : t("mcp.addedExternalMcp", { cleanName }),
      );
      resetForm();
      await loadServers();
    } catch (err) {
      push("error", t("mcp.failedToSaveExternalMcp", { error: errMsg(err) }));
    } finally {
      setWorking(false);
    }
  };

  const handleToggleEnabled = async (srv: McpClientServer) => {
    if (busy) return;
    setWorking(true);
    try {
      const updated = await ipc.mcpClientSave({
        id: srv.id,
        name: srv.name,
        transport: srv.transport,
        command: srv.command,
        args: srv.args,
        url: srv.url,
        enabled: !srv.enabled,
        requireApproval: srv.requireApproval,
        readonlyTools: srv.readonlyTools,
        envKeys: srv.envKeys,
      });
      setServers((prev) => prev.map((x) => (x.id === srv.id ? updated : x)));
    } catch (err) {
      push("error", t("mcp.failedToUpdateStatus", { error: errMsg(err) }));
    } finally {
      setWorking(false);
    }
  };

  const handleDiscover = async (srv: McpClientServer) => {
    if (discoveringId) return;
    setDiscoveringId(srv.id);
    try {
      const tools = await ipc.mcpClientDiscover(srv.id);
      const list = Array.isArray(tools) ? tools : [];
      setDiscoveredByServer((prev) => ({ ...prev, [srv.id]: list }));
      push("success", t("mcp.discoveredToolSOn", { count: list.length, name: srv.name }));
    } catch (err) {
      push("error", t("mcp.failedToDiscoverToolsOn", { name: srv.name, error: errMsg(err) }));
    } finally {
      setDiscoveringId(null);
    }
  };

  const handleDelete = async (srv: McpClientServer) => {
    setWorking(true);
    try {
      await ipc.mcpClientDelete(srv.id);
      setServers((prev) => prev.filter((x) => x.id !== srv.id));
      setDiscoveredByServer((prev) => {
        const next = { ...prev };
        delete next[srv.id];
        return next;
      });
      if (editId === srv.id) resetForm();
      push("success", t("mcp.deletedExternalMcp", { name: srv.name }));
    } catch (err) {
      push("error", t("common.deleteFailed", { error: errMsg(err) }));
    } finally {
      setWorking(false);
    }
  };

  return (
    <section aria-label={t("mcp.externalMcpClientManagement")} className="space-y-4 text-xs">
      {/* Clean top bar */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
          <Plug size={14} className="shrink-0 text-weak" aria-hidden="true" />
          <h3 className="text-xs font-semibold text-neutral-100">
            {t("mcp.externalMcpClientsConnectExternal")}
          </h3>
          <span className="rounded-md border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] text-weak">
            {t("mcp.configured", { count: servers.length })}
          </span>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={() => void loadServers()}
            className={secondaryBtnCls}
          >
            <RefreshCw size={12} aria-hidden="true" />
            {t("common.refresh")}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => (formOpen ? resetForm() : openCreate())}
            className={primaryBtnCls}
          >
            <Plus size={13} aria-hidden="true" />
            {formOpen ? t("mcp.closeForm") : t("mcp.addMcpServer")}
          </button>
        </div>
      </div>

      {formOpen && (
        <form onSubmit={(e) => void handleSave(e)} className="space-y-4 ui-card p-4">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge pb-3">
            <h4 className="text-xs font-semibold text-neutral-100">
              {editId ? t("mcp.editExternalMcp", { name }) : t("mcp.addExternalMcpServer")}
            </h4>
            <span className="inline-flex items-center gap-1 rounded-md border border-edge bg-raised px-2 py-0.5 text-[10px] font-medium text-neutral-300">
              <KeyRound size={10} aria-hidden="true" />
              {t("mcp.tokensSensitiveEnvVarsStored")}
            </span>
          </div>

          <div className="grid gap-3.5 sm:grid-cols-2">
            <label className="space-y-1.5">
              <span className="block text-[11px] font-medium text-neutral-300">{t("mcp.serverName")}</span>
              <input
                aria-label={t("mcp.serverName")}
                required
                value={name}
                disabled={busy}
                onChange={(e) => setName(e.currentTarget.value)}
                placeholder={t("mcp.eGPrometheusGithub")}
                className={inputCls}
              />
            </label>
            <div className="space-y-1.5">
              <span className="block text-[11px] font-medium text-neutral-300">
                {t("mcp.transportProtocol")}
              </span>
              <Select
                aria-label={t("mcp.transportProtocol")}
                className="w-full"
                value={transport}
                disabled={busy}
                onValueChange={(v) => setTransport(v as "stdio" | "http")}
                options={[
                  {
                    value: "stdio",
                    label: t("mcp.stdioSubprocessLocalCommand"),
                  },
                  {
                    value: "http",
                    label: t("mcp.streamableHttpRemoteUrl"),
                  },
                ]}
              />
            </div>
          </div>

          {transport === "stdio" ? (
            <div className="space-y-3.5">
              <div className="grid gap-3.5 sm:grid-cols-2">
                <label className="space-y-1.5">
                  <span className="block text-[11px] font-medium text-neutral-300">{t("mcp.command")}</span>
                  <input
                    aria-label={t("mcp.command")}
                    required
                    value={command}
                    disabled={busy}
                    onChange={(e) => setCommand(e.currentTarget.value)}
                    placeholder={t("mcp.eGNpxOrUvx")}
                    className={`${inputCls} font-mono`}
                  />
                </label>
                <label className="space-y-1.5">
                  <span className="block text-[11px] font-medium text-neutral-300">
                    {t("mcp.argumentsSpaceSeparated")}
                  </span>
                  <input
                    aria-label={t("mcp.arguments")}
                    value={argsText}
                    disabled={busy}
                    onChange={(e) => setArgsText(e.currentTarget.value)}
                    placeholder="-y @modelcontextprotocol/server-github"
                    className={`${inputCls} font-mono`}
                  />
                </label>
              </div>
              <label className="block space-y-1.5">
                <span className="block text-[11px] font-medium text-neutral-300">
                  {t("mcp.passThroughEnvVarNames")}
                </span>
                <textarea
                  aria-label={t("mcp.environmentVariables")}
                  rows={2}
                  value={envText}
                  disabled={busy}
                  onChange={(e) => setEnvText(e.currentTarget.value)}
                  placeholder="GITHUB_PERSONAL_ACCESS_TOKEN, PROMETHEUS_URL"
                  className={`${inputCls} font-mono`}
                />
                {existingEnvKeys.length > 0 && (
                  <span className="block text-[10px] text-weak">
                    {t("mcp.configuredEnvKeys", { value: existingEnvKeys.join(", ") })}
                  </span>
                )}
              </label>
            </div>
          ) : (
            <div className="grid gap-3.5 sm:grid-cols-2">
              <label className="space-y-1.5">
                <span className="block text-[11px] font-medium text-neutral-300">{t("mcp.serverUrl")}</span>
                <input
                  aria-label={t("mcp.serverUrl")}
                  type="url"
                  required
                  value={url}
                  disabled={busy}
                  onChange={(e) => setUrl(e.currentTarget.value)}
                  placeholder="https://mcp.example.com/mcp"
                  className={`${inputCls} font-mono`}
                />
              </label>
              <label className="space-y-1.5">
                <span className="block text-[11px] font-medium text-neutral-300">
                  {t("mcp.bearerTokenOptionalStoredIn")}
                </span>
                <input
                  aria-label="Bearer Token"
                  type="password"
                  autoComplete="new-password"
                  value={authToken}
                  disabled={busy}
                  onChange={(e) => setAuthToken(e.currentTarget.value)}
                  placeholder={
                    hasExistingToken ? t("mcp.leaveBlankToKeepExisting") : t("mcp.bearerTokenOptional")
                  }
                  className={`${inputCls} font-mono`}
                />
              </label>
            </div>
          )}

          <label className="block space-y-1.5">
            <span className="block text-[11px] font-medium text-neutral-300">
              {t("mcp.readOnlyToolAllowlistComma")}
            </span>
            <input
              aria-label={t("mcp.readOnlyToolAllowlist")}
              value={readonlyToolsText}
              disabled={busy}
              onChange={(e) => setReadonlyToolsText(e.currentTarget.value)}
              placeholder={t("mcp.eGQueryMetricsList")}
              className={`${inputCls} font-mono`}
            />
          </label>

          <div className="grid gap-3.5 border-t border-edge pt-3.5 sm:grid-cols-2">
            <label className="flex cursor-pointer items-center justify-between gap-3 text-xs text-neutral-200">
              <span>{t("mcp.enableThisServer")}</span>
              <input
                type="checkbox"
                checked={enabled}
                disabled={busy}
                onChange={(e) => setEnabled(e.currentTarget.checked)}
                className="conch-switch conch-switch-ok shrink-0"
              />
            </label>
            <label className="flex cursor-pointer items-center justify-between gap-3 text-xs text-neutral-200">
              <span>{t("mcp.requireHumanApprovalForNon")}</span>
              <input
                type="checkbox"
                checked={requireApproval}
                disabled={busy}
                onChange={(e) => setRequireApproval(e.currentTarget.checked)}
                className="conch-switch conch-switch-warn shrink-0"
              />
            </label>
          </div>

          <div className="flex justify-end gap-2 border-t border-edge pt-3">
            <button type="button" disabled={busy} onClick={resetForm} className={secondaryBtnCls}>
              {t("common.cancel")}
            </button>
            <button type="submit" disabled={busy} className={primaryBtnCls}>
              {busy ? t("common.saving") : editId ? t("mcp.saveChanges") : t("mcp.saveServer")}
            </button>
          </div>
        </form>
      )}

      {loading ? (
        <div className="ui-card py-8 text-center text-[11px] text-weak">
          {t("mcp.loadingExternalMcpServers")}
        </div>
      ) : servers.length === 0 ? (
        <div className="ui-card px-4 py-8 text-center">
          <p className="text-xs font-medium text-neutral-200">{t("mcp.noExternalMcpServersConfigured")}</p>
        </div>
      ) : (
        <div className="divide-y divide-edge overflow-hidden ui-card">
          {servers.map((srv) => {
            const tools = discoveredByServer[srv.id];
            const discovering = discoveringId === srv.id;
            return (
              <article key={srv.id} className="space-y-3 px-4 py-3.5 transition-colors hover:bg-raised/35">
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span
                        className={`h-2 w-2 rounded-full ${srv.enabled ? "bg-ok" : "bg-neutral-500"}`}
                        aria-hidden="true"
                      />
                      <span className="text-xs font-semibold text-neutral-100">{srv.name}</span>
                      <span className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] uppercase text-weak">
                        {srv.transport === "stdio" ? (
                          <Terminal size={10} aria-hidden="true" />
                        ) : (
                          <Globe size={10} aria-hidden="true" />
                        )}
                        {srv.transport}
                      </span>
                      {srv.requireApproval ? (
                        <span className="inline-flex items-center gap-1 rounded-md border border-warn/30 bg-warn/12 px-1.5 py-0.5 text-[10px] text-warn">
                          <ShieldAlert size={10} aria-hidden="true" />
                          {t("mcp.approvalRequired")}
                        </span>
                      ) : (
                        <span className="rounded-md border border-edge bg-raised px-1.5 py-0.5 text-[10px] text-weak">
                          {t("mcp.autoAllow")}
                        </span>
                      )}
                      {srv.hasAuthToken && (
                        <span className="rounded-md border border-edge bg-raised px-1.5 py-0.5 text-[10px] text-neutral-300">
                          Keychain Token
                        </span>
                      )}
                    </div>
                    <p className="truncate font-mono text-[11px] text-weak">
                      {srv.transport === "stdio"
                        ? [srv.command, ...(srv.args ?? [])].filter(Boolean).join(" ")
                        : srv.url}
                    </p>
                    {srv.readonlyTools?.length > 0 && (
                      <p className="text-[10.5px] text-weak">
                        {t("mcp.readOnlyAllowlist")}
                        <span className="font-mono text-neutral-300">{srv.readonlyTools.join(", ")}</span>
                      </p>
                    )}
                  </div>

                  <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                    <button
                      type="button"
                      disabled={busy || discovering}
                      onClick={() => void handleDiscover(srv)}
                      className="inline-flex h-7 items-center gap-1 rounded-md border border-edge bg-raised/60 px-2.5 text-[11px] font-medium text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-raised disabled:opacity-40"
                    >
                      <Search size={11} aria-hidden="true" />
                      {discovering ? t("mcp.discovering") : t("mcp.discoverTools")}
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void handleToggleEnabled(srv)}
                      className="inline-flex h-7 items-center rounded-md border border-edge bg-raised/50 px-2.5 text-[11px] text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-raised disabled:opacity-40"
                    >
                      {srv.enabled ? t("common.disable") : t("common.enable")}
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      aria-label={t("mcp.edit", { name: srv.name })}
                      onClick={() => openEdit(srv)}
                      className="inline-flex h-7 w-7 items-center justify-center rounded-md border border-edge bg-raised/50 text-weak transition-colors hover:border-white/[0.18] hover:bg-raised hover:text-neutral-100 disabled:opacity-40"
                    >
                      <Pencil size={12} aria-hidden="true" />
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      aria-label={t("mcp.delete", { name: srv.name })}
                      onClick={() => setDeleteTarget(srv)}
                      className="inline-flex h-7 w-7 items-center justify-center rounded-md border border-edge bg-raised/50 text-weak transition-colors hover:border-danger/30 hover:bg-danger/12 hover:text-danger disabled:opacity-40"
                    >
                      <Trash2 size={12} aria-hidden="true" />
                    </button>
                  </div>
                </div>

                {tools && (
                  <div className="space-y-2 border-t border-edge pt-3">
                    <div className="flex items-center justify-between text-[11px] text-weak">
                      <span>{t("mcp.discoveredTools", { count: tools.length })}</span>
                    </div>
                    {tools.length === 0 ? (
                      <p className="text-[11px] text-weak">{t("mcp.thisServerCurrentlyExposesNo")}</p>
                    ) : (
                      <div className="grid gap-2 sm:grid-cols-2">
                        {tools.map((tool) => {
                          const isReadOnly =
                            tool.readOnlyHint ||
                            srv.readonlyTools.some((r) => r.toLowerCase() === tool.toolName.toLowerCase());
                          return (
                            <div
                              key={tool.namespacedName || tool.toolName}
                              className="rounded-md border border-edge bg-bg/70 px-3 py-2"
                            >
                              <div className="flex items-center justify-between gap-2">
                                <code className="truncate font-mono text-[11px] font-medium text-neutral-100">
                                  {tool.toolName}
                                </code>
                                {isReadOnly ? (
                                  <span className="inline-flex shrink-0 items-center gap-1 rounded-md border border-ok/30 bg-ok/12 px-1.5 py-0.5 text-[10px] font-medium text-ok">
                                    <ShieldCheck size={10} aria-hidden="true" />
                                    {t("mcp.readOnly")}
                                  </span>
                                ) : (
                                  <span className="inline-flex shrink-0 items-center gap-1 rounded-md border border-warn/30 bg-warn/12 px-1.5 py-0.5 text-[10px] font-medium text-warn">
                                    <ShieldAlert size={10} aria-hidden="true" />
                                    {t("mcp.approval")}
                                  </span>
                                )}
                              </div>
                              {tool.description && (
                                <p className="mt-1 line-clamp-2 text-[11px] text-weak">{tool.description}</p>
                              )}
                              <p className="mt-1 truncate font-mono text-[10px] text-neutral-500">
                                {tool.namespacedName}
                              </p>
                            </div>
                          );
                        })}
                      </div>
                    )}
                  </div>
                )}
              </article>
            );
          })}
        </div>
      )}

      {deleteTarget && (
        <ConfirmDialog
          title={t("mcp.deleteExternalMcpServer")}
          message={t("mcp.deleteAndItsCredentialsStored", { name: deleteTarget.name })}
          confirmLabel={t("common.delete2")}
          cancelLabel={t("common.cancel")}
          onCancel={() => setDeleteTarget(null)}
          onConfirm={() => {
            const target = deleteTarget;
            setDeleteTarget(null);
            void handleDelete(target);
          }}
        />
      )}
    </section>
  );
}
