import { useCallback, useEffect, useReducer, useRef, useState, type SetStateAction } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Globe,
  LoaderCircle,
  PlugZap,
  Shield,
  SlidersHorizontal,
  X,
} from "lucide-react";
import { ipc } from "../lib/ipc";
import { requestJumpServerLogin } from "../lib/jumpServer";
import {
  shellParityIpc,
  type CredentialRecord,
  type SerialConfig,
  type SerialPortInfo,
} from "../lib/shellParityIpc";
import type { ExpectRule, RdpOptions, VncOptions } from "../lib/ultimateParityIpc";
import { HostRemoteDesktopFields } from "./host/HostRemoteDesktopFields";
import { HostSerialFields } from "./host/HostSerialFields";
import { HostSshAuthSection } from "./host/HostSshAuthSection";
import { HostTagsSection } from "./host/HostTagsSection";
import { HostAdvancedSection } from "./host/HostAdvancedSection";
import { HostNetworkSecuritySection } from "./host/HostNetworkSecuritySection";
import {
  buildHostInputFromDraft,
  canKeepSavedProxyPassword,
  createInitialHostDraft,
  hasAdvancedConfig,
  hasNetworkSecurityConfig,
  HOST_FIELD_CLS,
  HOST_LABEL_TITLE_CLS,
  hostDraftReducer,
  validateHostDraft,
  type HostDraft,
} from "./host/hostFormDraft";
import { useDialog } from "../lib/useDialog";
import { useI18n } from "../lib/i18n";
import { formatActionableError } from "../lib/actionableErrors";
import { Select } from "./Select";
import type { Host, HostInput, HostTelnetLineEnding, KeyInspection } from "../lib/types";
import type { HostEnv } from "../lib/pasteGuard";
import type { HostColorTag } from "../lib/hostTags";

interface Props {
  host?: Host;
  quick?: boolean;
  onSubmit: (input: HostInput) => Promise<void>;
  onEnvSelect?: (env: HostEnv) => void;
  onColorSelect?: (color: HostColorTag) => void;
  onCancel: () => void;
}

export function HostForm({ host, onSubmit, onEnvSelect, onColorSelect, onCancel, quick = false }: Props) {
  const { t } = useI18n();
  const [draft, dispatch] = useReducer(hostDraftReducer, host, createInitialHostDraft);

  const [credentials, setCredentials] = useState<CredentialRecord[]>([]);
  const [serialPorts, setSerialPorts] = useState<SerialPortInfo[]>([]);
  const [savedHosts, setSavedHosts] = useState<Host[]>([]);
  const [keyInspect, setKeyInspect] = useState<KeyInspection | null>(null);
  const [certInspect, setCertInspect] = useState<KeyInspection | null>(null);
  const [showAdv, setShowAdv] = useState(false);
  const [showNetSec, setShowNetSec] = useState(false);

  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState(false);
  const [pickingKey, setPickingKey] = useState(false);
  const [error, setError] = useState("");
  const [testResult, setTestResult] = useState<{ ok: boolean; message: string; fingerprint?: string } | null>(
    null,
  );
  const testRequest = useRef(0);
  const dialogRef = useDialog(onCancel, busy || pickingKey || testing);

  const patchDraft = useCallback((patch: Partial<HostDraft>) => {
    dispatch({ type: "patch", patch });
  }, []);
  const patchSerial = useCallback((patch: Partial<SerialConfig>) => {
    dispatch({ type: "patchSerial", patch });
  }, []);
  const setRdpOptions = useCallback((value: SetStateAction<RdpOptions>) => {
    dispatch({ type: "setRdpOptions", value });
  }, []);
  const setVncOptions = useCallback((value: SetStateAction<VncOptions>) => {
    dispatch({ type: "setVncOptions", value });
  }, []);
  const setExpectRules = useCallback((value: SetStateAction<ExpectRule[]>) => {
    dispatch({ type: "setExpectRules", value });
  }, []);

  useEffect(() => {
    if (draft.authType !== "key" || !draft.keyPath.trim() || typeof ipc.sshKeyInspect !== "function") {
      setKeyInspect(null);
      return;
    }
    let alive = true;
    void Promise.resolve(ipc.sshKeyInspect(draft.keyPath.trim()))
      .then((info) => {
        if (alive) setKeyInspect(info ?? null);
      })
      .catch(() => {
        if (alive) setKeyInspect(null);
      });
    return () => {
      alive = false;
    };
  }, [draft.authType, draft.keyPath]);

  useEffect(() => {
    if (
      draft.authType !== "key" ||
      !draft.certificatePath.trim() ||
      typeof ipc.sshKeyInspect !== "function"
    ) {
      setCertInspect(null);
      return;
    }
    let alive = true;
    void Promise.resolve(ipc.sshKeyInspect(draft.certificatePath.trim()))
      .then((info) => {
        if (alive) setCertInspect(info ?? null);
      })
      .catch(() => {
        if (alive) setCertInspect(null);
      });
    return () => {
      alive = false;
    };
  }, [draft.authType, draft.certificatePath]);

  useEffect(() => {
    let alive = true;
    void shellParityIpc
      .credentialList()
      .then((list) => {
        if (alive && Array.isArray(list)) setCredentials(list);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const scanSerialPorts = useCallback(async () => {
    try {
      const ports = await shellParityIpc.serialListPorts();
      if (Array.isArray(ports)) {
        setSerialPorts(ports);
        if (ports[0]) {
          dispatch({ type: "setSerialPortIfEmpty", portName: ports[0].path });
        }
      }
    } catch {
      // ignore if unavailable in web preview
    }
  }, []);

  useEffect(() => {
    if (draft.protocol === "serial") void scanSerialPorts();
  }, [draft.protocol, scanSerialPorts]);

  useEffect(() => {
    if (!showAdv) return;
    let alive = true;
    void ipc
      .hostList()
      .then((hosts) => {
        if (alive) setSavedHosts(hosts);
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, [showAdv]);

  useEffect(() => {
    setTestResult(null);
  }, [
    draft.hostAddr,
    draft.port,
    draft.username,
    draft.authType,
    draft.keyPath,
    draft.certificatePath,
    draft.password,
    draft.passphrase,
    draft.jumpHostId,
    draft.kaEnabled,
    draft.kaInterval,
    draft.kaMax,
    draft.connTimeout,
    draft.authTimeout,
    draft.forwardAgent,
    draft.forwardX11,
    draft.legacyCrypto,
    draft.proxyType,
    draft.proxyHost,
    draft.proxyPort,
    draft.proxyCommand,
    draft.proxyUsername,
    draft.proxyPassword,
  ]);

  useEffect(
    () => () => {
      testRequest.current++;
    },
    [],
  );

  async function chooseKey() {
    setPickingKey(true);
    setError("");
    try {
      const selected = await ipc.hostPickKey(draft.keyPath || null);
      if (selected !== null) patchDraft({ keyPath: selected });
    } catch (e) {
      setError(t("hosts.failedToSelectPrivateKey", { error: String(e) }));
    } finally {
      setPickingKey(false);
    }
  }

  async function chooseCert() {
    setPickingKey(true);
    setError("");
    try {
      const selected = await ipc.hostPickKey(draft.certificatePath || draft.keyPath || null);
      if (selected !== null) patchDraft({ certificatePath: selected });
    } catch (e) {
      setError(t("hosts.failedToSelectCert", { error: String(e) }));
    } finally {
      setPickingKey(false);
    }
  }

  const { portError, advError, netSecError } = validateHostDraft(draft, host, t);
  const canKeepProxyPassword = canKeepSavedProxyPassword(draft, host);
  const hasAdvConfig = hasAdvancedConfig(draft);
  const hasNetSecConfig = hasNetworkSecurityConfig(draft);
  const hiddenValidationError = (!showAdv ? advError : null) ?? (!showNetSec ? netSecError : null);
  const titleText = quick
    ? t("tabbar.quickConnect")
    : host
      ? t("hosts.editConnection")
      : t("hosts.newConnection");

  async function testConnection(expectedFingerprint?: string) {
    if (busy || testing || pickingKey) return;
    const invalid =
      portError ??
      advError ??
      netSecError ??
      (!draft.hostAddr.trim() ? t("hosts.testHostRequired") : null) ??
      (!draft.username.trim() ? t("hosts.pleaseEnterTheServerLogin") : null) ??
      (!draft.credentialId && draft.authType === "key" && !draft.keyPath.trim()
        ? t("hosts.pleaseSelectAPrivateKey")
        : null) ??
      (!draft.credentialId && draft.authType === "password" && !draft.password
        ? t("hosts.testPasswordRequired")
        : null);
    if (invalid) {
      setError("");
      setTestResult({ ok: false, message: invalid });
      return;
    }
    const request = ++testRequest.current;
    setTesting(true);
    setError("");
    setTestResult(null);
    const started = performance.now();
    try {
      const result = await ipc.hostTestDraft(
        buildHostInputFromDraft(draft, { host, quick, forTest: true }),
        expectedFingerprint,
      );
      if (testRequest.current !== request) return;
      if (!result.ok && result.message.startsWith("HOSTKEY_UNKNOWN:")) {
        setTestResult({
          ok: false,
          message: t("hosts.testFingerprintHint"),
          fingerprint: result.message.slice("HOSTKEY_UNKNOWN:".length),
        });
      } else {
        setTestResult({
          ok: result.ok,
          message: result.ok
            ? t("hosts.testSucceeded", { ms: Math.round(performance.now() - started) })
            : formatActionableError(result.message).formatted,
        });
      }
    } catch (e) {
      if (testRequest.current === request)
        setTestResult({ ok: false, message: formatActionableError(e).formatted });
    } finally {
      if (testRequest.current === request) setTesting(false);
    }
  }

  async function handleSubmit(e: React.FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (
      busy ||
      testing ||
      pickingKey ||
      (draft.protocol !== "serial" && portError) ||
      advError ||
      netSecError
    ) {
      return;
    }
    const loginUser = draft.username.trim();
    if (draft.protocol === "serial") {
      if (!draft.serialConfig.portName.trim()) {
        setError(t("shellParity.serialPort"));
        return;
      }
    } else if (draft.protocol === "ssh") {
      if (!loginUser) {
        setError(t("hosts.pleaseEnterTheServerLogin"));
        return;
      }
      if (!draft.credentialId && draft.authType === "key" && !draft.keyPath) {
        setError(t("hosts.pleaseSelectAPrivateKey"));
        return;
      }
    }
    setBusy(true);
    setError("");
    try {
      if (!quick) {
        onEnvSelect?.(draft.hostEnv);
        onColorSelect?.(draft.hostColor);
      }
      await onSubmit(buildHostInputFromDraft(draft, { host, quick }));
    } catch (err) {
      const message = String(err);
      setError(
        /SSH_(?:PROXY_AUTH|CREDENTIAL_)/.test(message) ? formatActionableError(err).formatted : message,
      );
    } finally {
      setBusy(false);
    }
  }

  const actionsDisabled = busy || pickingKey || testing;

  return (
    <div
      ref={dialogRef}
      role="dialog"
      aria-modal="true"
      aria-label={titleText}
      tabIndex={-1}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !actionsDisabled) onCancel();
      }}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm"
    >
      <form
        className="conch-glass-modal relative flex max-h-[90vh] w-[520px] max-w-[95vw] flex-col overflow-hidden rounded-xl text-sm"
        onSubmit={(e) => void handleSubmit(e)}
      >
        <header className="relative flex shrink-0 items-center justify-between gap-3 border-b border-edge px-5 py-3.5">
          <div className="min-w-0">
            <h2 className="truncate text-[13.5px] font-semibold tracking-tight text-neutral-100">
              {titleText}
            </h2>
            {quick && (
              <p className="mt-0.5 text-[11px] leading-4 text-weak">
                {t("hosts.sessionOnlyConnectionNotSaved")}
              </p>
            )}
          </div>
          {!host && (
            <button
              type="button"
              disabled={actionsDisabled}
              onClick={() => {
                onCancel();
                requestJumpServerLogin();
              }}
              className="ui-btn ui-btn-sm ml-auto shrink-0"
            >
              <Shield size={13} aria-hidden="true" />
              {t("jumpServer.entry")}
            </button>
          )}
          <button
            type="button"
            tabIndex={-1}
            disabled={actionsDisabled}
            onClick={onCancel}
            aria-label={t("hosts.closeDialog")}
            className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-100 disabled:opacity-40"
          >
            <X size={15} aria-hidden="true" />
          </button>
        </header>

        <div className="relative min-h-0 flex-1 overflow-y-auto">
          <fieldset disabled={testing} className="min-w-0 border-0 p-0">
            {/* Section 1: Core Connection & Credentials */}
            <section className="space-y-3 px-5 py-3.5">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-1.5 text-[10.5px] font-semibold uppercase tracking-[0.07em] text-weak">
                  <Globe size={12} className="text-neutral-400" aria-hidden="true" />
                  <span>{t("hosts.connectionAuth")}</span>
                </div>
                <div
                  role="group"
                  aria-label={t("shellParity.protocolLabel")}
                  className="inline-flex rounded-md border border-edge bg-bg p-0.5 text-[10.5px]"
                >
                  {(
                    [
                      { id: "ssh", label: t("shellParity.protocolSsh") },
                      { id: "telnet", label: t("shellParity.protocolTelnet") },
                      { id: "serial", label: t("shellParity.protocolSerial") },
                      ...(!quick
                        ? ([
                            { id: "vnc", label: "VNC" },
                            { id: "rdp", label: "RDP" },
                          ] as const)
                        : []),
                    ] as const
                  ).map((item) => (
                    <button
                      key={item.id}
                      type="button"
                      aria-pressed={draft.protocol === item.id}
                      onClick={() => dispatch({ type: "setProtocol", protocol: item.id, isNewHost: !host })}
                      className={`rounded px-2 py-0.5 transition-colors ${
                        draft.protocol === item.id
                          ? "bg-raised font-medium text-neutral-100"
                          : "text-weak hover:text-neutral-200"
                      }`}
                    >
                      {item.label}
                    </button>
                  ))}
                </div>
              </div>

              {!quick && (
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-5">
                  <label className="block sm:col-span-3">
                    <span className={HOST_LABEL_TITLE_CLS}>{t("hosts.alias")}</span>
                    <input
                      className={HOST_FIELD_CLS}
                      value={draft.alias}
                      placeholder={t("hosts.eGProdApi01")}
                      onChange={(e) => patchDraft({ alias: e.target.value })}
                      required
                    />
                  </label>
                  <label className="block sm:col-span-2">
                    <span className={HOST_LABEL_TITLE_CLS}>{t("hosts.group")}</span>
                    <input
                      className={HOST_FIELD_CLS}
                      value={draft.groupName}
                      placeholder={t("sidebar.defaultGroup")}
                      onChange={(e) => patchDraft({ groupName: e.target.value })}
                    />
                  </label>
                </div>
              )}

              {draft.protocol === "serial" ? (
                <HostSerialFields
                  serialConfig={draft.serialConfig}
                  serialPorts={serialPorts}
                  onPatchSerial={patchSerial}
                  onScanPorts={() => void scanSerialPorts()}
                />
              ) : (
                <>
                  <div className="flex gap-3">
                    <label className="min-w-0 flex-1">
                      <span className={HOST_LABEL_TITLE_CLS}>{t("common.host")}</span>
                      <input
                        className={`${HOST_FIELD_CLS} font-mono`}
                        value={draft.hostAddr}
                        placeholder="10.0.0.1"
                        autoCapitalize="none"
                        spellCheck={false}
                        onChange={(e) => patchDraft({ hostAddr: e.target.value })}
                        required
                      />
                    </label>
                    <label className="w-24 shrink-0">
                      <span className={HOST_LABEL_TITLE_CLS}>{t("common.port")}</span>
                      <input
                        type="number"
                        className={`conch-input-glass mt-1 h-8 w-full rounded-md px-2.5 font-mono text-[13px] text-neutral-100 ${
                          portError ? "!border-danger/80" : ""
                        }`}
                        value={draft.port}
                        onChange={(e) => patchDraft({ port: Number(e.target.value) })}
                        required
                      />
                      {portError && <p className="mt-1 text-[11px] text-danger">{portError}</p>}
                    </label>
                  </div>

                  {draft.protocol === "vnc" || draft.protocol === "rdp" ? (
                    <HostRemoteDesktopFields
                      protocol={draft.protocol}
                      isEditing={Boolean(host)}
                      username={draft.username}
                      setUsername={(username) => patchDraft({ username })}
                      password={draft.password}
                      setPassword={(password) => patchDraft({ password })}
                      vncOptions={draft.vncOptions}
                      setVncOptions={setVncOptions}
                      rdpOptions={draft.rdpOptions}
                      setRdpOptions={setRdpOptions}
                      fieldCls={HOST_FIELD_CLS}
                      labelTitleCls={HOST_LABEL_TITLE_CLS}
                    />
                  ) : draft.protocol === "telnet" ? (
                    <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                      <label className="block">
                        <span className={HOST_LABEL_TITLE_CLS}>{t("hosts.username")}</span>
                        <input
                          className={`${HOST_FIELD_CLS} font-mono`}
                          value={draft.username}
                          autoCapitalize="none"
                          spellCheck={false}
                          onChange={(e) => patchDraft({ username: e.target.value })}
                        />
                      </label>
                      <label className="block">
                        <span className={HOST_LABEL_TITLE_CLS}>{t("shellParity.telnetLineEnding")}</span>
                        <Select
                          aria-label={t("shellParity.telnetLineEnding")}
                          className="mt-1 w-full"
                          value={draft.telnetLineEnding}
                          onValueChange={(v) => patchDraft({ telnetLineEnding: v as HostTelnetLineEnding })}
                          options={[
                            { value: "CRLF", label: "CRLF (\\r\\n)" },
                            { value: "LF", label: "LF (\\n)" },
                            { value: "CR", label: "CR (\\r)" },
                          ]}
                        />
                      </label>
                    </div>
                  ) : (
                    <>
                      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                        <label className="block">
                          <span className={HOST_LABEL_TITLE_CLS}>{t("hosts.username")}</span>
                          <input
                            className={`${HOST_FIELD_CLS} font-mono`}
                            value={draft.username}
                            autoCapitalize="none"
                            spellCheck={false}
                            onChange={(e) => patchDraft({ username: e.target.value })}
                            required
                          />
                        </label>
                        <label className="block">
                          <span className={HOST_LABEL_TITLE_CLS}>{t("hosts.authentication")}</span>
                          <Select
                            aria-label={t("hosts.authentication")}
                            className="mt-1 w-full"
                            value={draft.authType}
                            onValueChange={(authType) => patchDraft({ authType })}
                            options={[
                              { value: "password", label: t("common.password") },
                              { value: "key", label: t("hosts.privateKey") },
                              { value: "agent", label: "ssh-agent" },
                              {
                                value: "keyboard-interactive",
                                label: t("hosts.keyboardInteractiveOtp"),
                              },
                            ]}
                          />
                        </label>
                      </div>
                      {credentials.length > 0 && (
                        <label className="block">
                          <span className={HOST_LABEL_TITLE_CLS}>{t("shellParity.credentialRefLabel")}</span>
                          <Select
                            aria-label={t("shellParity.credentialRefLabel")}
                            className="mt-1 w-full"
                            value={draft.credentialId}
                            onValueChange={(credentialId) => patchDraft({ credentialId })}
                            options={[
                              { value: "", label: t("shellParity.credentialInline") },
                              ...credentials.map((c) => ({
                                value: c.id,
                                label: `${c.name} (${c.credentialType} · ${c.username || "—"})`,
                              })),
                            ]}
                          />
                        </label>
                      )}
                    </>
                  )}
                </>
              )}

              {draft.protocol === "ssh" && !draft.credentialId && (
                <HostSshAuthSection
                  isEditing={Boolean(host)}
                  draft={draft}
                  keyInspect={keyInspect}
                  certInspect={certInspect}
                  pickingKey={pickingKey}
                  disabled={actionsDisabled}
                  onPatch={patchDraft}
                  onChooseKey={() => void chooseKey()}
                  onChooseCert={() => void chooseCert()}
                />
              )}
            </section>

            {/* Section 2: Environment Tag Pills & Color Dot Selector */}
            {!quick && (
              <HostTagsSection
                hostEnv={draft.hostEnv}
                hostColor={draft.hostColor}
                onChangeEnv={(hostEnv) => patchDraft({ hostEnv })}
                onChangeColor={(hostColor) => patchDraft({ hostColor })}
              />
            )}

            {/* Section 3: Collapsible Advanced Panels */}
            <section className="space-y-3 border-t border-edge px-5 py-3.5">
              <div className="grid grid-cols-2 gap-0.5 rounded-md border border-edge bg-bg p-0.5">
                <button
                  type="button"
                  aria-expanded={showAdv}
                  className={`flex items-center justify-between gap-2 rounded-[4px] px-2.5 py-1.5 text-xs transition-colors ${
                    showAdv
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:bg-white/[0.04] hover:text-neutral-200"
                  }`}
                  onClick={() => setShowAdv((v) => !v)}
                >
                  <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
                    <SlidersHorizontal size={12} className="shrink-0 text-neutral-400" aria-hidden="true" />
                    <span className="truncate">{t("hosts.advancedJumpHost")}</span>
                    {hasAdvConfig && (
                      <span aria-hidden="true" className="h-1.5 w-1.5 shrink-0 rounded-full bg-neutral-300" />
                    )}
                  </span>
                  {showAdv ? (
                    <ChevronDown size={13} aria-hidden="true" />
                  ) : (
                    <ChevronRight size={13} aria-hidden="true" />
                  )}
                </button>

                <button
                  type="button"
                  aria-expanded={showNetSec}
                  className={`flex items-center justify-between gap-2 rounded-[4px] px-2.5 py-1.5 text-xs transition-colors ${
                    showNetSec
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:bg-white/[0.04] hover:text-neutral-200"
                  }`}
                  onClick={() => setShowNetSec((v) => !v)}
                >
                  <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
                    <Shield size={12} className="shrink-0 text-neutral-400" aria-hidden="true" />
                    <span className="truncate">{t("hosts.networkSecurity")}</span>
                    {hasNetSecConfig && (
                      <span aria-hidden="true" className="h-1.5 w-1.5 shrink-0 rounded-full bg-neutral-300" />
                    )}
                  </span>
                  {showNetSec ? (
                    <ChevronDown size={13} aria-hidden="true" />
                  ) : (
                    <ChevronRight size={13} aria-hidden="true" />
                  )}
                </button>
              </div>

              {showAdv && (
                <HostAdvancedSection
                  currentHostId={host?.id}
                  savedHosts={savedHosts}
                  draft={draft}
                  advError={advError}
                  onPatch={patchDraft}
                  onAddJumpHostId={(id) => dispatch({ type: "addJumpHostId", id })}
                  onRemoveJumpHostIndex={(index) => dispatch({ type: "removeJumpHostIndex", index })}
                />
              )}

              {showNetSec && (
                <HostNetworkSecuritySection
                  draft={draft}
                  canKeepProxyPassword={canKeepProxyPassword}
                  netSecError={netSecError}
                  onPatch={patchDraft}
                  setExpectRules={setExpectRules}
                />
              )}
            </section>
          </fieldset>

          {error && (
            <div className="px-5 pb-3.5">
              <p
                role="alert"
                className="flex items-start gap-2 rounded-md border border-danger/35 bg-danger/10 px-3 py-2 text-xs text-danger"
              >
                <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
                <span>{error}</span>
              </p>
            </div>
          )}
        </div>

        {testResult && (
          <div className="max-h-[35vh] shrink-0 overflow-y-auto border-t border-edge bg-panel px-5 py-3.5">
            <div
              role="status"
              aria-live="polite"
              className={`rounded-md border px-3 py-2 text-xs ${
                testResult.fingerprint
                  ? "border-warn/35 bg-warn/10 text-warn"
                  : testResult.ok
                    ? "border-ok/35 bg-ok/10 text-ok"
                    : "border-danger/35 bg-danger/10 text-danger"
              }`}
            >
              <p className="flex items-start gap-2 whitespace-pre-wrap break-words">
                {testResult.ok ? (
                  <CheckCircle2 size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
                ) : (
                  <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
                )}
                <span className="min-w-0">{testResult.message}</span>
              </p>
              {testResult.fingerprint && (
                <>
                  <code className="mt-2 block break-all rounded bg-bg px-2 py-1.5 font-mono text-neutral-200">
                    {testResult.fingerprint}
                  </code>
                  <button
                    type="button"
                    disabled={testing}
                    onClick={() => void testConnection(testResult.fingerprint)}
                    className="mt-2 rounded-md border border-edge bg-panel px-2.5 py-1.5 text-xs text-neutral-200 hover:bg-raised disabled:opacity-50"
                  >
                    {t("hosts.testConfirmFingerprint")}
                  </button>
                </>
              )}
            </div>
          </div>
        )}

        <footer className="relative flex shrink-0 flex-wrap items-center justify-between gap-3 border-t border-edge bg-sidebar/80 px-5 py-3">
          <div className="min-w-0 truncate text-[11px] text-weak">
            {hiddenValidationError ? (
              <span className="text-danger">{hiddenValidationError}</span>
            ) : (
              <span className="font-mono text-[10.5px] text-weak/85">
                {draft.protocol === "serial"
                  ? `SERIAL · ${draft.serialConfig.portName.trim() || "/dev/ttyUSB0"} @ ${draft.serialConfig.baudRate || 115200}`
                  : `${draft.protocol.toUpperCase()} · ${draft.username.trim() ? `${draft.username.trim()}@` : ""}${draft.hostAddr.trim() || "host"}:${draft.port || 22}`}
              </span>
            )}
          </div>
          <div className="ml-auto flex shrink-0 items-center gap-2">
            {draft.protocol === "ssh" && (
              <button
                type="button"
                disabled={actionsDisabled}
                onClick={() => void testConnection()}
                className="ui-btn ui-btn-secondary"
              >
                {testing ? (
                  <LoaderCircle size={13} className="animate-spin" aria-hidden="true" />
                ) : (
                  <PlugZap size={13} aria-hidden="true" />
                )}
                {testing ? t("hosts.testingConnection") : t("hosts.testConnection")}
              </button>
            )}
            <button
              type="button"
              disabled={actionsDisabled}
              onClick={onCancel}
              className="ui-btn ui-btn-secondary"
            >
              {t("common.cancel")}
            </button>
            <button type="submit" disabled={actionsDisabled} className="ui-btn ui-btn-primary">
              {busy ? t("hosts.saving") : quick ? t("common.connect") : t("hosts.save")}
            </button>
          </div>
        </footer>
      </form>
    </div>
  );
}
