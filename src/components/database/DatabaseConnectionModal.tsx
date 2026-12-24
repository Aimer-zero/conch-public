import { useEffect, useMemo, useRef, useState } from "react";
import {
  CheckCircle2,
  Eye,
  EyeOff,
  Link2,
  Loader2,
  Lock,
  Network,
  Server,
  Shield,
  SlidersHorizontal,
  X,
  XCircle,
} from "lucide-react";
import { useScopedAsync } from "../../lib/asyncScope";
import { buildDatabaseUriPreview, DB_DEFAULT_PORTS, parseDatabaseUri } from "../../lib/dbUri";
import { errMsg } from "../../lib/error";
import { useI18n } from "../../lib/i18n";
import { useDialog } from "../../lib/useDialog";
import type { Host } from "../../lib/types";
import {
  ultimateParityIpc,
  type DbConnectionInput,
  type DbConnectionRecord,
  type SqlDbType,
} from "../../lib/ultimateParityIpc";
import { Select } from "../Select";
import { DB_ENV_STYLE, parseDbMeta, patchDbMetaJson, type DbEnv, type DbMcpAccess } from "./dbMeta";

const ENGINE_ITEMS: { value: SqlDbType; label: string; short: string; defaultUser: string }[] = [
  { value: "mysql", label: "MySQL / MariaDB", short: "MySQL", defaultUser: "root" },
  { value: "postgres", label: "PostgreSQL", short: "PostgreSQL", defaultUser: "postgres" },
  { value: "mongodb", label: "MongoDB", short: "MongoDB", defaultUser: "" },
  { value: "redis", label: "Redis", short: "Redis", defaultUser: "" },
  { value: "clickhouse", label: "ClickHouse", short: "ClickHouse", defaultUser: "default" },
  { value: "sqlite", label: "SQLite", short: "SQLite", defaultUser: "" },
];

type ModalTab = "general" | "network" | "safety";
type ChannelKind = "direct" | "ssh" | "kube";

interface Props {
  editing: DbConnectionRecord | null;
  sshHosts: Host[];
  onSave: (input: DbConnectionInput) => Promise<void>;
  onClose: () => void;
}

export function DatabaseConnectionModal({ editing, sshHosts, onSave, onClose }: Props) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);

  const initialMeta = parseDbMeta(editing?.optionsJson);
  const initialEnv: DbEnv =
    editing?.envTag === "prod" || editing?.envTag === "staging" || editing?.envTag === "dev"
      ? editing.envTag
      : initialMeta.env;
  const initialChannel: ChannelKind = editing?.kubeService ? "kube" : editing?.sshHostId ? "ssh" : "direct";

  const [tab, setTab] = useState<ModalTab>("general");
  const [uriOpen, setUriOpen] = useState(false);
  const [uriInput, setUriInput] = useState("");
  const [uriFeedback, setUriFeedback] = useState<{ kind: "ok" | "error"; text: string } | null>(null);

  const [name, setName] = useState(editing?.name ?? "");
  const [dbType, setDbType] = useState<SqlDbType>(editing?.dbType ?? "mysql");
  const [host, setHost] = useState(editing?.host ?? "127.0.0.1");
  const [port, setPort] = useState(editing?.port ?? 3306);
  const [username, setUsername] = useState(editing?.username ?? "root");
  const [password, setPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [databaseName, setDatabaseName] = useState(editing?.databaseName ?? "");
  const [filePath, setFilePath] = useState(editing?.filePath ?? "");
  const [sslMode, setSslMode] = useState<"disable" | "prefer" | "require">(editing?.sslMode ?? "prefer");

  const [channel, setChannel] = useState<ChannelKind>(initialChannel);
  const [sshHostId, setSshHostId] = useState(editing?.sshHostId ? String(editing.sshHostId) : "");
  const [kubeContext, setKubeContext] = useState(editing?.kubeContext ?? "");
  const [kubeNamespace, setKubeNamespace] = useState(editing?.kubeNamespace ?? "default");
  const [kubeService, setKubeService] = useState(editing?.kubeService ?? "");
  const [kubePort, setKubePort] = useState(editing?.kubePort ?? 0);

  const [env, setEnv] = useState<DbEnv>(initialEnv);
  const [readOnly, setReadOnly] = useState<boolean>(Boolean(editing?.readOnly) || initialMeta.readOnly);
  const [mcpAccess, setMcpAccess] = useState<DbMcpAccess>(initialMeta.mcpAccess);
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<{ ok: boolean; text: string } | null>(null);
  const [uriClearedPassword, setUriClearedPassword] = useState(false);
  const nameAutoFilledRef = useRef(!editing?.name);

  const resolvedPort = Number(port) || DB_DEFAULT_PORTS[dbType];
  const kubeNamespaceValue = kubeNamespace.trim() || "default";
  const kubePortValue = Number(kubePort) || resolvedPort;
  const targetIdentityChanged = Boolean(
    editing &&
      (dbType !== editing.dbType ||
        (host.trim() || "127.0.0.1") !== editing.host ||
        resolvedPort !== editing.port ||
        username.trim() !== editing.username ||
        (channel === "ssh" && sshHostId ? Number(sshHostId) : null) !== (editing.sshHostId ?? null) ||
        (channel === "kube" ? kubeContext.trim() : "") !== (editing.kubeContext ?? "") ||
        (channel === "kube" ? kubeService.trim() : "") !== (editing.kubeService ?? "") ||
        (channel === "kube" &&
          (kubeNamespaceValue !== (editing.kubeNamespace?.trim() || "default") ||
            kubePortValue !== (editing.kubePort || editing.port)))),
  );

  const formScopeKey = `${dbType}|${host.trim()}|${port}|${username.trim()}|${password}|${databaseName.trim()}|${filePath.trim()}|${sslMode}|${channel}|${sshHostId}|${kubeContext.trim()}|${kubeNamespace.trim()}|${kubeService.trim()}|${kubePort}|${uriClearedPassword ? "1" : "0"}`;
  const testScope = useScopedAsync(formScopeKey);

  useEffect(() => {
    void formScopeKey;
    setTesting(false);
    setTestResult(null);
  }, [formScopeKey]);

  function selectEngine(next: SqlDbType) {
    setDbType(next);
    setPort(DB_DEFAULT_PORTS[next]);
    setTestResult(null);
    const meta = ENGINE_ITEMS.find((item) => item.value === next);
    if (!editing || !username.trim()) {
      setUsername(meta?.defaultUser ?? "");
    }
    if (next === "redis") {
      setSslMode("disable");
      if (!databaseName) setDatabaseName("db0");
    } else if (next === "clickhouse") {
      setSslMode("disable");
      if (!databaseName) setDatabaseName("default");
    } else if (next === "mongodb") {
      setSslMode("disable");
      if (!databaseName) setDatabaseName("admin");
    } else if (next === "mysql" || next === "postgres") {
      if (sslMode === "disable" && !editing) setSslMode("prefer");
    }
  }

  function applyParsedUri() {
    const parsed = parseDatabaseUri(uriInput);
    if (!parsed) {
      setUriFeedback({ kind: "error", text: t("db.parseUriInvalid") });
      return;
    }
    if (parsed.warnings?.length) {
      const fields = parsed.warnings.map((field) =>
        field === "username" ? t("db.username") : t("db.uriPassword"),
      );
      setUriFeedback({ kind: "error", text: t("db.uriConflict", { fields: fields.join(" / ") }) });
      return;
    }
    setUriInput("");
    setDbType(parsed.dbType);
    setHost(parsed.host);
    setPort(parsed.port);
    setUsername(parsed.username);
    setPassword(parsed.password);
    setUriClearedPassword(Boolean(editing && !parsed.password));
    setDatabaseName(parsed.databaseName);
    setFilePath(parsed.filePath);
    setSslMode(parsed.sslMode);
    if (!name.trim() || nameAutoFilledRef.current) {
      setName(parsed.suggestedName);
      nameAutoFilledRef.current = true;
    }
    setTestResult(null);
    setUriFeedback({ kind: "ok", text: t("db.parseUriApplied") });
  }

  function buildInput(): DbConnectionInput {
    const passwordPayload = password
      ? password
      : editing && (targetIdentityChanged || uriClearedPassword)
        ? ""
        : null;
    return {
      id: editing?.id ?? null,
      name: name.trim() || `${dbType}-${host.trim() || "local"}`,
      dbType,
      host: host.trim() || "127.0.0.1",
      port: resolvedPort,
      username: username.trim(),
      password: passwordPayload,
      databaseName: databaseName.trim(),
      filePath: filePath.trim(),
      sslMode,
      sshHostId: channel === "ssh" && sshHostId ? Number(sshHostId) : null,
      envTag: env === "prod" || env === "staging" || env === "dev" ? env : "",
      readOnly,
      kubeContext: channel === "kube" ? kubeContext.trim() : "",
      kubeNamespace: channel === "kube" ? kubeNamespaceValue : "",
      kubeService: channel === "kube" ? kubeService.trim() : "",
      kubePort: channel === "kube" ? kubePortValue : 0,
      optionsJson: patchDbMetaJson(editing?.optionsJson, { env, readOnly, mcpAccess }),
    };
  }

  const pendingImport = uriOpen && Boolean(uriInput.trim());

  async function handleTestConnection() {
    if (testing || pendingImport) return;
    const token = testScope.begin("test");
    setTesting(true);
    setTestResult(null);
    try {
      const res = await ultimateParityIpc.sqlTestConnectionDraft(buildInput());
      if (!testScope.isCurrent(token, "test")) return;
      setTestResult({
        ok: true,
        text: res.version
          ? `${t("db.testSuccess", { ms: res.elapsedMs })} · ${res.version}`
          : t("db.testSuccess", { ms: res.elapsedMs }),
      });
    } catch (e) {
      if (!testScope.isCurrent(token, "test")) return;
      setTestResult({ ok: false, text: errMsg(e) });
    } finally {
      if (testScope.isCurrent(token, "test")) setTesting(false);
    }
  }

  async function submit() {
    if (!name.trim() || saving || pendingImport) return;
    setSaving(true);
    try {
      await onSave(buildInput());
    } finally {
      setSaving(false);
    }
  }

  const uriPreview = useMemo(
    () =>
      buildDatabaseUriPreview({
        dbType,
        host,
        port,
        username,
        hasPassword: Boolean(password || (editing && !targetIdentityChanged && !uriClearedPassword)),
        databaseName,
        filePath,
        sslMode,
      }),
    [
      dbType,
      host,
      port,
      username,
      password,
      editing,
      targetIdentityChanged,
      uriClearedPassword,
      databaseName,
      filePath,
      sslMode,
    ],
  );

  const canTest = dbType === "sqlite" ? Boolean(filePath.trim()) : Boolean(host.trim() || kubeService.trim());
  const networkBadge =
    channel === "ssh"
      ? "SSH"
      : channel === "kube"
        ? "K8s"
        : sslMode !== "disable" && dbType !== "sqlite"
          ? "TLS"
          : null;

  return (
    <div
      className="fixed inset-0 z-50 grid place-items-center bg-black/75 p-4 backdrop-blur-[2px]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={editing ? t("db.editConnection") : t("db.newConnection")}
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-[600px] flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-2xl outline-none"
      >
        {/* Header */}
        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-edge bg-sidebar px-5 py-3.5">
          <div className="flex items-center gap-2.5">
            <h3 className="text-sm font-semibold text-neutral-100">
              {editing ? t("db.editConnection") : t("db.newConnection")}
            </h3>
            <span
              className={`rounded border px-1.5 py-0.5 font-mono text-[10px] font-medium ${DB_ENV_STYLE[env].badge}`}
            >
              {DB_ENV_STYLE[env].short}
            </span>
          </div>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => {
                setUriOpen((v) => !v);
                setUriInput("");
                setUriFeedback(null);
              }}
              className={`ui-btn ui-btn-sm ${uriOpen ? "ui-btn-secondary" : "ui-btn-ghost"}`}
            >
              <Link2 size={12} aria-hidden="true" />
              {t("db.parseUri")}
            </button>
            <button type="button" onClick={onClose} aria-label={t("common.close")} className="ui-icon-btn">
              <X size={14} />
            </button>
          </div>
        </div>

        {/* Collapsible URI Importer */}
        {uriOpen && (
          <div className="shrink-0 space-y-1.5 border-b border-edge bg-bg/80 px-5 py-3">
            <div className="flex items-center gap-2">
              <input
                type="password"
                autoComplete="off"
                spellCheck={false}
                aria-label={t("db.parseUri")}
                value={uriInput}
                onChange={(e) => {
                  setUriInput(e.target.value);
                  if (uriFeedback) setUriFeedback(null);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    applyParsedUri();
                  }
                }}
                placeholder={t("db.parseUriPlaceholder")}
                className="ui-input h-8 flex-1 px-2.5 font-mono text-xs"
              />
              <button
                type="button"
                disabled={!uriInput.trim()}
                onClick={applyParsedUri}
                className="ui-btn ui-btn-secondary ui-btn-sm shrink-0"
              >
                {t("db.parseUriApply")}
              </button>
            </div>
            {uriFeedback && (
              <p
                role={uriFeedback.kind === "error" ? "alert" : "status"}
                className={`text-[11px] ${uriFeedback.kind === "ok" ? "text-ok" : "text-danger"}`}
              >
                {uriFeedback.text}
              </p>
            )}
          </div>
        )}

        {/* Engine Selector Strip + Segmented Section Tabs */}
        <div className="shrink-0 space-y-3 border-b border-edge bg-sidebar/50 px-5 py-3">
          <div
            role="radiogroup"
            aria-label={t("db.type")}
            className="grid grid-cols-3 gap-1.5 sm:grid-cols-6"
          >
            {ENGINE_ITEMS.map((item) => {
              const active = dbType === item.value;
              return (
                <button
                  key={item.value}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  onClick={() => selectEngine(item.value)}
                  className={`flex h-8 items-center justify-center rounded-lg border px-2 text-[11px] font-medium transition-colors ${
                    active
                      ? "border-accent/60 bg-accent/15 text-neutral-100"
                      : "border-edge bg-bg/70 text-neutral-400 hover:border-white/15 hover:text-neutral-200"
                  }`}
                >
                  <span className="truncate">{item.short}</span>
                </button>
              );
            })}
          </div>

          <div className="ui-segmented w-full grid grid-cols-3">
            <button
              type="button"
              aria-pressed={tab === "general"}
              onClick={() => setTab("general")}
              className="ui-segmented-item justify-center"
            >
              <SlidersHorizontal size={11} aria-hidden="true" />
              <span>{t("db.tabGeneral")}</span>
            </button>
            <button
              type="button"
              aria-pressed={tab === "network"}
              onClick={() => setTab("network")}
              className="ui-segmented-item justify-center"
            >
              <Network size={11} aria-hidden="true" />
              <span>{t("db.tabNetwork")}</span>
              {networkBadge && (
                <span className="rounded bg-white/10 px-1 py-0.2 font-mono text-[9.5px] text-neutral-200">
                  {networkBadge}
                </span>
              )}
            </button>
            <button
              type="button"
              aria-pressed={tab === "safety"}
              onClick={() => setTab("safety")}
              className="ui-segmented-item justify-center"
            >
              <Shield size={11} aria-hidden="true" />
              <span>{t("db.tabSafety")}</span>
              {readOnly && <Lock size={10} className="text-warn" aria-hidden="true" />}
            </button>
          </div>
        </div>

        {/* Form Body */}
        <form
          className="flex min-h-0 flex-1 flex-col"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          <div className="min-h-0 flex-1 space-y-3.5 overflow-y-auto px-5 py-4">
            {tab === "general" && (
              <>
                <label className="block">
                  <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                    {t("db.name")}
                  </span>
                  <input
                    className="ui-input h-9 w-full px-3 text-xs"
                    value={name}
                    onChange={(e) => {
                      const next = e.target.value;
                      setName(next);
                      nameAutoFilledRef.current = next.trim().length === 0;
                    }}
                    placeholder="prod-mysql"
                    autoFocus
                  />
                </label>

                {dbType === "sqlite" ? (
                  <label className="block">
                    <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                      {t("db.filePath")}
                    </span>
                    <input
                      className="ui-input h-9 w-full px-3 font-mono text-xs"
                      value={filePath}
                      onChange={(e) => {
                        setFilePath(e.target.value);
                        setTestResult(null);
                      }}
                      placeholder="/path/to/database.db"
                    />
                  </label>
                ) : (
                  <>
                    <div className="grid grid-cols-[1fr_110px] gap-3">
                      <label className="block">
                        <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                          {t("db.host")}
                        </span>
                        <input
                          className="ui-input h-9 w-full px-3 font-mono text-xs"
                          value={host}
                          onChange={(e) => {
                            setHost(e.target.value);
                            setTestResult(null);
                          }}
                        />
                      </label>
                      <label className="block">
                        <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                          {t("db.port")}
                        </span>
                        <input
                          type="number"
                          className="ui-input h-9 w-full px-3 font-mono text-xs tabular-nums"
                          value={port}
                          onChange={(e) => {
                            setPort(Number(e.target.value) || 0);
                            setTestResult(null);
                          }}
                        />
                      </label>
                    </div>

                    <div className="grid grid-cols-2 gap-3">
                      <label className="block">
                        <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                          {t("db.username")}
                        </span>
                        <input
                          className="ui-input h-9 w-full px-3 font-mono text-xs"
                          value={username}
                          onChange={(e) => {
                            setUsername(e.target.value);
                            setTestResult(null);
                          }}
                        />
                      </label>
                      <label className="block">
                        <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                          {t("db.password")}
                        </span>
                        <div className="relative">
                          <input
                            type={showPassword ? "text" : "password"}
                            className="ui-input h-9 w-full pl-3 pr-8 font-mono text-xs"
                            value={password}
                            onChange={(e) => {
                              setPassword(e.target.value);
                              if (e.target.value) setUriClearedPassword(false);
                              setTestResult(null);
                            }}
                            placeholder={
                              editing && !targetIdentityChanged && !uriClearedPassword
                                ? t("db.passwordPlaceholder")
                                : ""
                            }
                          />
                          <button
                            type="button"
                            aria-label={showPassword ? t("db.hidePassword") : t("db.showPassword")}
                            onClick={() => setShowPassword((v) => !v)}
                            className="absolute right-2 top-1/2 -translate-y-1/2 text-weak hover:text-neutral-200"
                          >
                            {showPassword ? <EyeOff size={13} /> : <Eye size={13} />}
                          </button>
                        </div>
                      </label>
                    </div>

                    <label className="block">
                      <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                        {t("db.database")}
                      </span>
                      <input
                        className="ui-input h-9 w-full px-3 font-mono text-xs"
                        value={databaseName}
                        onChange={(e) => {
                          setDatabaseName(e.target.value);
                          setTestResult(null);
                        }}
                        placeholder={dbType === "redis" ? "db0" : dbType === "mongodb" ? "admin" : ""}
                      />
                    </label>
                  </>
                )}

                {/* Masked Connection String Preview */}
                <div className="rounded-lg border border-edge bg-bg/70 px-3 py-2">
                  <div className="mb-0.5 text-[10px] font-medium uppercase tracking-wide text-weak">
                    {t("db.uriPreview")}
                  </div>
                  <div className="truncate font-mono text-[11px] text-neutral-300" title={uriPreview}>
                    {uriPreview}
                  </div>
                </div>
              </>
            )}

            {tab === "network" && (
              <>
                <div className="space-y-1.5">
                  <span className="block text-[11px] font-medium text-neutral-300">
                    {t("db.channelKind")}
                  </span>
                  <div className="grid grid-cols-3 gap-2">
                    {(
                      [
                        { id: "direct", label: t("db.channelDirect") },
                        { id: "ssh", label: t("db.channelSsh") },
                        { id: "kube", label: t("db.channelKube") },
                      ] as const
                    ).map((opt) => (
                      <button
                        key={opt.id}
                        type="button"
                        aria-pressed={channel === opt.id}
                        onClick={() => {
                          setChannel(opt.id);
                          setTestResult(null);
                        }}
                        className={`h-8 rounded-lg border px-2.5 text-[11px] font-medium transition-colors ${
                          channel === opt.id
                            ? "border-accent/60 bg-accent/15 text-neutral-100"
                            : "border-edge bg-bg text-neutral-400 hover:border-white/15 hover:text-neutral-200"
                        }`}
                      >
                        {opt.label}
                      </button>
                    ))}
                  </div>
                </div>

                {channel === "ssh" && (
                  <label className="block">
                    <span className="mb-1.5 flex items-center gap-1 text-[11px] font-medium text-neutral-300">
                      <Server size={11} />
                      {t("db.sshTunnel")}
                    </span>
                    <Select
                      aria-label={t("db.sshTunnel")}
                      className="w-full"
                      value={sshHostId}
                      options={[
                        { value: "", label: t("db.sshTunnelNone") },
                        ...sshHosts.map((h) => ({
                          value: String(h.id),
                          label: `${h.alias} (${h.username}@${h.host}:${h.port})`,
                        })),
                      ]}
                      onValueChange={(v) => {
                        setSshHostId(v);
                        setTestResult(null);
                      }}
                    />
                  </label>
                )}

                {channel === "kube" && (
                  <div className="grid grid-cols-2 gap-3 rounded-lg border border-edge bg-bg/60 p-3">
                    <label className="col-span-2 block">
                      <span className="mb-1 block text-[11px] text-weak">{t("db.kubeContext")}</span>
                      <input
                        className="ui-input h-8 w-full px-2.5 font-mono text-xs"
                        value={kubeContext}
                        onChange={(e) => setKubeContext(e.target.value)}
                        placeholder="prod-cluster"
                      />
                    </label>
                    <label className="block">
                      <span className="mb-1 block text-[11px] text-weak">{t("db.kubeNamespace")}</span>
                      <input
                        className="ui-input h-8 w-full px-2.5 font-mono text-xs"
                        value={kubeNamespace}
                        onChange={(e) => setKubeNamespace(e.target.value)}
                        placeholder="default"
                      />
                    </label>
                    <label className="block">
                      <span className="mb-1 block text-[11px] text-weak">{t("db.kubePort")}</span>
                      <input
                        type="number"
                        className="ui-input h-8 w-full px-2.5 font-mono text-xs"
                        value={kubePort || port}
                        onChange={(e) => setKubePort(Number(e.target.value) || 0)}
                      />
                    </label>
                    <label className="col-span-2 block">
                      <span className="mb-1 block text-[11px] text-weak">{t("db.kubeService")}</span>
                      <input
                        className="ui-input h-8 w-full px-2.5 font-mono text-xs"
                        value={kubeService}
                        onChange={(e) => setKubeService(e.target.value)}
                        placeholder="mysql-primary"
                      />
                    </label>
                  </div>
                )}

                {dbType !== "sqlite" && (
                  <label className="block">
                    <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                      {t("db.sslMode")}
                    </span>
                    <Select
                      aria-label={t("db.sslMode")}
                      className="w-full"
                      value={sslMode}
                      options={[
                        { value: "disable", label: "Disable" },
                        { value: "prefer", label: "Prefer (TLS)" },
                        { value: "require", label: "Require (TLS)" },
                      ]}
                      onValueChange={(v) => {
                        setSslMode(v as "disable" | "prefer" | "require");
                        setTestResult(null);
                      }}
                    />
                  </label>
                )}
              </>
            )}

            {tab === "safety" && (
              <>
                <div className="space-y-1.5">
                  <span className="block text-[11px] font-medium text-neutral-300">{t("db.env")}</span>
                  <div className="grid grid-cols-4 gap-2">
                    {(
                      [
                        { id: "local", label: t("db.envLocal") },
                        { id: "dev", label: t("db.envDev") },
                        { id: "staging", label: t("db.envStaging") },
                        { id: "prod", label: t("db.envProd") },
                      ] as const
                    ).map((opt) => {
                      const active = env === opt.id;
                      const style = DB_ENV_STYLE[opt.id];
                      return (
                        <button
                          key={opt.id}
                          type="button"
                          aria-pressed={active}
                          onClick={() => {
                            setEnv(opt.id);
                            if (opt.id === "prod") setReadOnly(true);
                          }}
                          className={`flex h-9 items-center justify-center gap-1.5 rounded-lg border px-2 text-xs font-medium transition-colors ${
                            active
                              ? style.badge
                              : "border-edge bg-bg text-neutral-400 hover:border-white/15 hover:text-neutral-200"
                          }`}
                        >
                          <span className={`h-1.5 w-1.5 rounded-full ${style.dot}`} aria-hidden="true" />
                          <span className="truncate">{opt.label}</span>
                        </button>
                      );
                    })}
                  </div>
                </div>

                <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-edge bg-bg/70 px-3.5 py-3">
                  <span className="flex items-center gap-2 text-xs text-neutral-200">
                    <Lock size={13} className={readOnly ? "text-warn" : "text-weak"} />
                    <span>{t("db.readOnlyLock")}</span>
                  </span>
                  <input
                    type="checkbox"
                    checked={readOnly}
                    onChange={(e) => setReadOnly(e.target.checked)}
                    className="conch-switch"
                  />
                </label>

                <label className="block">
                  <span className="mb-1.5 flex items-center gap-1 text-[11px] font-medium text-neutral-300">
                    <Shield size={11} />
                    {t("db.mcpAccess")}
                  </span>
                  <Select
                    aria-label={t("db.mcpAccess")}
                    className="w-full"
                    value={mcpAccess}
                    options={[
                      { value: "inherit", label: t("db.mcpInherit") },
                      { value: "readonly", label: t("db.mcpReadonly") },
                      { value: "readwrite", label: t("db.mcpReadwrite") },
                      { value: "disabled", label: t("db.mcpDisabled") },
                    ]}
                    onValueChange={(v) => setMcpAccess(v as DbMcpAccess)}
                  />
                </label>
              </>
            )}

            {testResult && (
              <div
                role={testResult.ok ? "status" : "alert"}
                className={`flex items-start gap-2 rounded-lg border px-3 py-2 text-[11.5px] ${
                  testResult.ok
                    ? "border-ok/30 bg-ok/10 text-ok"
                    : "border-danger/35 bg-danger/10 text-danger"
                }`}
              >
                {testResult.ok ? (
                  <CheckCircle2 size={14} className="mt-0.5 shrink-0" />
                ) : (
                  <XCircle size={14} className="mt-0.5 shrink-0" />
                )}
                <span className="break-all">{testResult.text}</span>
              </div>
            )}
          </div>

          <div className="flex shrink-0 items-center justify-between gap-2 border-t border-edge bg-sidebar px-5 py-3">
            <button
              type="button"
              disabled={!canTest || testing || pendingImport}
              onClick={() => void handleTestConnection()}
              className="ui-btn ui-btn-secondary"
            >
              {testing ? (
                <Loader2 size={12} className="animate-spin" aria-hidden="true" />
              ) : (
                <CheckCircle2 size={12} aria-hidden="true" />
              )}
              <span>{testing ? t("db.testing") : t("db.test")}</span>
            </button>
            <div className="flex items-center gap-2">
              <button type="button" onClick={onClose} className="ui-btn ui-btn-secondary">
                {t("common.cancel")}
              </button>
              <button
                type="submit"
                disabled={!name.trim() || saving || pendingImport}
                className="ui-btn ui-btn-primary"
              >
                {saving && <Loader2 size={12} className="animate-spin" aria-hidden="true" />}
                <span>{t("common.save")}</span>
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
}
