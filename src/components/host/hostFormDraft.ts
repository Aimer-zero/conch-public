import type { SerialConfig } from "../../lib/shellParityIpc";
import type { ExpectRule, RdpOptions, VncOptions } from "../../lib/ultimateParityIpc";
import { parseVncOptions } from "../../lib/vnc/rfbProtocol";
import type {
  CertInspection,
  Host,
  HostBackspaceSequence,
  HostFileTransferMode,
  HostForwardX11Mode,
  HostInput,
  HostMoshMode,
  HostProtocol,
  HostProxyType,
  HostSessionLogMode,
  HostTelnetLineEnding,
  KeyInspection,
} from "../../lib/types";
import { getHostEnv, type HostEnv } from "../../lib/pasteGuard";
import { getHostColor, type HostColorTag } from "../../lib/hostTags";

export type HostTranslateFn = (key: string, params?: Record<string, string | number>) => string;

export const HOST_FIELD_CLS =
  "conch-input-glass mt-1 h-8 w-full rounded-md px-2.5 text-[13px] text-neutral-100 placeholder:text-weak/70";
export const HOST_LABEL_TITLE_CLS = "text-[11.5px] font-medium text-neutral-300";

export const ENV_PILLS: Array<{
  value: HostEnv;
  zh: string;
  en: string;
  dotClass?: string;
  activeClass: string;
}> = [
  {
    value: "",
    zh: "无",
    en: "None",
    activeClass: "border-white/[0.18] bg-raised text-neutral-100",
  },
  {
    value: "dev",
    zh: "DEV",
    en: "DEV",
    dotClass: "bg-ok",
    activeClass: "border-ok/40 bg-ok/15 text-ok",
  },
  {
    value: "staging",
    zh: "STAGING",
    en: "STAGING",
    dotClass: "bg-warn",
    activeClass: "border-warn/45 bg-warn/15 text-warn",
  },
  {
    value: "prod",
    zh: "PROD",
    en: "PROD",
    dotClass: "bg-danger",
    activeClass: "border-danger/45 bg-danger/15 text-danger",
  },
];

const DEFAULT_SERIAL_CONFIG: SerialConfig = {
  portName: "",
  baudRate: 115200,
  dataBits: 8,
  stopBits: 1,
  parity: "none",
  flowControl: "none",
  dtr: true,
  rts: true,
  encoding: "UTF-8",
};

const DEFAULT_RDP_OPTIONS: RdpOptions = {
  dynamicResize: true,
  ignoreCert: true,
  clipboard: true,
};

export interface HostDraft {
  protocol: HostProtocol;
  rdpOptions: RdpOptions;
  vncOptions: VncOptions;
  expectRules: ExpectRule[];
  credentialId: string;
  jumpHostIds: number[];
  encoding: string;
  backspaceSeq: HostBackspaceSequence;
  disableMonitoring: boolean;
  sessionLogMode: HostSessionLogMode;
  sessionLogDir: string;
  sessionLogAutoFilename: boolean;
  preConnectCmd: string;
  postConnectCmd: string;
  preDisconnectCmd: string;
  telnetLineEnding: HostTelnetLineEnding;
  serialConfig: SerialConfig;
  alias: string;
  hostAddr: string;
  port: number;
  username: string;
  authType: string;
  groupName: string;
  hostEnv: HostEnv;
  hostColor: HostColorTag;
  keyPath: string;
  certificatePath: string;
  passphrase: string;
  password: string;
  jumpHostId: number | null;
  kaEnabled: boolean;
  kaInterval: number;
  kaMax: number;
  connTimeout: number;
  authTimeout: number;
  forwardAgent: boolean;
  autoRecord: boolean;
  legacyCrypto: boolean;
  bastionSinglePty: boolean;
  moshMode: HostMoshMode;
  forwardX11: HostForwardX11Mode;
  fileTransferMode: HostFileTransferMode;
  proxyType: HostProxyType;
  proxyHost: string;
  proxyPort: number;
  proxyCommand: string;
  proxyUsername: string;
  proxyPassword: string;
}

export type HostDraftAction =
  | { type: "patch"; patch: Partial<HostDraft> }
  | { type: "setProtocol"; protocol: HostProtocol; isNewHost: boolean }
  | { type: "patchSerial"; patch: Partial<SerialConfig> }
  | { type: "setSerialPortIfEmpty"; portName: string }
  | { type: "addJumpHostId"; id: number }
  | { type: "removeJumpHostIndex"; index: number }
  | { type: "setRdpOptions"; value: RdpOptions | ((prev: RdpOptions) => RdpOptions) }
  | { type: "setVncOptions"; value: VncOptions | ((prev: VncOptions) => VncOptions) }
  | { type: "setExpectRules"; value: ExpectRule[] | ((prev: ExpectRule[]) => ExpectRule[]) };

function parseSerialConfig(raw?: string | null): SerialConfig {
  if (!raw) return { ...DEFAULT_SERIAL_CONFIG };
  try {
    const parsed = JSON.parse(raw) as Partial<SerialConfig>;
    return { ...DEFAULT_SERIAL_CONFIG, ...parsed };
  } catch {
    return { ...DEFAULT_SERIAL_CONFIG };
  }
}

function parseRdpOptions(raw?: string | null): RdpOptions {
  if (!raw) return { ...DEFAULT_RDP_OPTIONS };
  try {
    return JSON.parse(raw) as RdpOptions;
  } catch {
    return { ...DEFAULT_RDP_OPTIONS };
  }
}

function parseExpectRules(raw?: string | null): ExpectRule[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? (parsed as ExpectRule[]) : [];
  } catch {
    return [];
  }
}

function parseJumpHostIdsList(raw?: string | null): number[] {
  if (!raw || !raw.trim()) return [];
  const trimmed = raw.trim();
  try {
    const parsed = JSON.parse(trimmed);
    if (Array.isArray(parsed)) {
      return parsed.map(Number).filter((n) => Number.isInteger(n) && n > 0);
    }
  } catch {
    // fallback to comma-separated ids
  }
  return trimmed
    .split(",")
    .map((s) => Number(s.trim()))
    .filter((n) => Number.isInteger(n) && n > 0);
}

function normalizeProtocol(v?: HostProtocol): HostProtocol {
  return v === "telnet" || v === "serial" || v === "vnc" || v === "rdp" ? v : "ssh";
}

function normalizeMoshMode(v?: HostMoshMode): HostMoshMode {
  return v === "auto" || v === "force" ? v : "off";
}

function normalizeForwardX11(v?: HostForwardX11Mode): HostForwardX11Mode {
  return v === "untrusted" || v === "trusted" ? v : "off";
}

function normalizeFileTransferMode(v?: HostFileTransferMode): HostFileTransferMode {
  return v === "sftp" || v === "scp" ? v : "auto";
}

function normalizeProxyType(v?: HostProxyType): HostProxyType {
  return v === "http" || v === "socks5" || v === "command" ? v : "";
}

export function createInitialHostDraft(host?: Host): HostDraft {
  return {
    protocol: normalizeProtocol(host?.protocol),
    rdpOptions: parseRdpOptions(host?.rdp_options),
    vncOptions: parseVncOptions(host?.vnc_options),
    expectRules: parseExpectRules(host?.expect_rules),
    credentialId: host?.credential_id ?? "",
    jumpHostIds: parseJumpHostIdsList(host?.jump_host_ids),
    encoding: host?.encoding ?? "UTF-8",
    backspaceSeq: host?.backspace_sequence === "BS" ? "BS" : "DEL",
    disableMonitoring: Boolean(host?.disable_monitoring),
    sessionLogMode:
      host?.session_log_mode === "printable" || host?.session_log_mode === "all"
        ? host.session_log_mode
        : "disabled",
    sessionLogDir: host?.session_log_dir ?? "",
    sessionLogAutoFilename: host?.session_log_auto_filename !== false,
    preConnectCmd: host?.local_cmd_pre_connect ?? "",
    postConnectCmd: host?.local_cmd_post_connect ?? "",
    preDisconnectCmd: host?.local_cmd_pre_disconnect ?? "",
    telnetLineEnding:
      host?.telnet_line_ending === "LF" || host?.telnet_line_ending === "CR"
        ? host.telnet_line_ending
        : "CRLF",
    serialConfig: parseSerialConfig(host?.serial_config),
    alias: host?.alias ?? "",
    hostAddr: host?.host ?? "",
    port: host?.port ?? 22,
    username: host?.username ?? "root",
    authType: host?.auth_type ?? "password",
    groupName: host?.group_name ?? "",
    hostEnv:
      host?.env === "prod" || host?.env === "staging" || host?.env === "dev"
        ? host.env
        : getHostEnv(host?.id),
    hostColor: getHostColor(host?.id),
    keyPath: host?.key_path ?? "",
    certificatePath: host?.certificate_path ?? "",
    passphrase: "",
    password: "",
    jumpHostId: host?.jump_host_id ?? null,
    kaEnabled: host?.keepalive_enabled ?? true,
    kaInterval: host?.keepalive_interval_secs ?? 30,
    kaMax: host?.keepalive_max ?? 3,
    connTimeout: host?.connect_timeout_secs ?? 15,
    authTimeout: host?.auth_timeout_secs ?? 30,
    forwardAgent: host?.forward_agent ?? false,
    autoRecord: host?.auto_record ?? false,
    legacyCrypto: host?.legacy_crypto ?? false,
    bastionSinglePty: host?.bastion_single_pty ?? false,
    moshMode: normalizeMoshMode(host?.mosh_mode),
    forwardX11: normalizeForwardX11(host?.forward_x11),
    fileTransferMode: normalizeFileTransferMode(host?.file_transfer_mode),
    proxyType: normalizeProxyType(host?.proxy_type),
    proxyHost: host?.proxy_host ?? "",
    proxyPort: host?.proxy_port && host.proxy_port > 0 ? host.proxy_port : 7890,
    proxyCommand: host?.proxy_command ?? "",
    proxyUsername: host?.proxy_username ?? "",
    proxyPassword: "",
  };
}

export function hostDraftReducer(state: HostDraft, action: HostDraftAction): HostDraft {
  switch (action.type) {
    case "patch":
      return { ...state, ...action.patch };
    case "setProtocol": {
      let nextPort = state.port;
      if (action.isNewHost) {
        if (action.protocol === "telnet" && [22, 5900, 3389].includes(state.port)) nextPort = 23;
        if (action.protocol === "ssh" && [23, 5900, 3389].includes(state.port)) nextPort = 22;
        if (action.protocol === "vnc" && [22, 23, 3389].includes(state.port)) nextPort = 5900;
        if (action.protocol === "rdp" && [22, 23, 5900].includes(state.port)) nextPort = 3389;
      }
      return { ...state, protocol: action.protocol, port: nextPort };
    }
    case "patchSerial":
      return { ...state, serialConfig: { ...state.serialConfig, ...action.patch } };
    case "setSerialPortIfEmpty":
      if (state.serialConfig.portName) return state;
      return { ...state, serialConfig: { ...state.serialConfig, portName: action.portName } };
    case "addJumpHostId":
      if (!action.id || state.jumpHostIds.includes(action.id) || state.jumpHostIds.length >= 8) {
        return state;
      }
      return { ...state, jumpHostIds: [...state.jumpHostIds, action.id] };
    case "removeJumpHostIndex":
      return {
        ...state,
        jumpHostIds: state.jumpHostIds.filter((_, i) => i !== action.index),
      };
    case "setRdpOptions":
      return {
        ...state,
        rdpOptions: typeof action.value === "function" ? action.value(state.rdpOptions) : action.value,
      };
    case "setVncOptions":
      return {
        ...state,
        vncOptions: typeof action.value === "function" ? action.value(state.vncOptions) : action.value,
      };
    case "setExpectRules":
      return {
        ...state,
        expectRules: typeof action.value === "function" ? action.value(state.expectRules) : action.value,
      };
  }
}

export function canKeepSavedProxyPassword(draft: HostDraft, host?: Host): boolean {
  return (
    !!host?.proxy_username &&
    host.proxy_username === draft.proxyUsername &&
    host.proxy_type === draft.proxyType &&
    host.proxy_host === draft.proxyHost.trim() &&
    host.proxy_port === draft.proxyPort
  );
}

export interface HostDraftValidation {
  portError: string | null;
  advError: string | null;
  netSecError: string | null;
}

export function validateHostDraft(
  draft: HostDraft,
  host: Host | undefined,
  t: HostTranslateFn,
): HostDraftValidation {
  const portError =
    !Number.isInteger(draft.port) || draft.port < 1 || draft.port > 65535 ? t("hosts.portRange165535") : null;

  let advError: string | null = null;
  if (draft.kaEnabled && (draft.kaInterval < 5 || draft.kaInterval > 600)) {
    advError = t("hosts.keepaliveIntervalMustBe5");
  } else if (draft.kaEnabled && (draft.kaMax < 1 || draft.kaMax > 100)) {
    advError = t("hosts.maxMissedProbesMustBe");
  } else if (draft.connTimeout < 3 || draft.connTimeout > 300) {
    advError = t("hosts.connectTimeoutMustBe3");
  } else if (draft.authTimeout < 3 || draft.authTimeout > 300) {
    advError = t("hosts.authTimeoutMustBe3");
  }

  let netSecError: string | null = null;
  const canKeep = canKeepSavedProxyPassword(draft, host);
  if (draft.proxyType === "http" || draft.proxyType === "socks5") {
    if (!draft.proxyHost.trim()) netSecError = t("hosts.pleaseEnterProxyHost");
    else if (!Number.isInteger(draft.proxyPort) || draft.proxyPort < 1 || draft.proxyPort > 65535)
      netSecError = t("hosts.proxyPortRange165535");
    else if (draft.proxyPassword && !draft.proxyUsername) netSecError = t("hosts.proxyUsernameRequired");
    else if (draft.proxyUsername && !draft.proxyPassword && !canKeep)
      netSecError = t("hosts.proxyPasswordRequired");
  } else if (draft.proxyType === "command" && !draft.proxyCommand.trim()) {
    netSecError = t("hosts.pleaseEnterProxycommand");
  }

  return { portError, advError, netSecError };
}

export function hasAdvancedConfig(draft: HostDraft): boolean {
  return (
    draft.jumpHostId !== null ||
    draft.jumpHostIds.length > 0 ||
    draft.encoding !== "UTF-8" ||
    draft.backspaceSeq !== "DEL" ||
    draft.disableMonitoring ||
    draft.sessionLogMode !== "disabled" ||
    Boolean(draft.preConnectCmd.trim() || draft.postConnectCmd.trim() || draft.preDisconnectCmd.trim()) ||
    !draft.kaEnabled ||
    draft.kaInterval !== 30 ||
    draft.kaMax !== 3 ||
    draft.connTimeout !== 15 ||
    draft.authTimeout !== 30
  );
}

export function hasNetworkSecurityConfig(draft: HostDraft): boolean {
  return (
    draft.forwardAgent ||
    draft.autoRecord ||
    draft.legacyCrypto ||
    draft.bastionSinglePty ||
    draft.moshMode !== "off" ||
    draft.forwardX11 !== "off" ||
    draft.fileTransferMode !== "auto" ||
    draft.proxyType !== ""
  );
}

export function buildHostInputFromDraft(
  draft: HostDraft,
  options: { host?: Host; quick: boolean; forTest?: boolean },
): HostInput {
  const { host, quick, forTest = false } = options;
  const loginUser = draft.username.trim();
  const includeProxy =
    draft.proxyType !== "" ||
    (host?.proxy_type !== undefined && host.proxy_type !== "" && host.proxy_type !== "none");
  const trimmedCertPath = draft.certificatePath.trim();
  const effectiveCertPath = draft.authType === "key" && trimmedCertPath !== "" ? trimmedCertPath : null;
  const effectiveHost =
    draft.protocol === "serial" ? draft.serialConfig.portName.trim() || "serial" : draft.hostAddr.trim();
  const effectivePort = draft.protocol === "serial" ? 22 : draft.port;
  const effectiveUser = draft.protocol === "ssh" ? loginUser : loginUser || draft.protocol;

  return {
    id: host?.id ?? null,
    alias: quick || (forTest && !draft.alias.trim()) ? `${effectiveUser}@${effectiveHost}` : draft.alias,
    host: effectiveHost,
    port: effectivePort,
    username: effectiveUser,
    auth_type: draft.protocol === "ssh" ? draft.authType : "password",
    group_name: draft.groupName,
    jump_host_id: draft.jumpHostId,
    // 非密钥认证不持久化残留的 key_path（编辑时切换认证方式的场景）
    key_path:
      draft.protocol === "ssh" && draft.authType === "key" && draft.keyPath !== "" ? draft.keyPath : null,
    password: draft.password === "" ? null : draft.password,
    // 口令与 key_path 同门控：留空 = 不修改（null）
    passphrase:
      draft.protocol === "ssh" && draft.authType === "key" && draft.passphrase !== ""
        ? draft.passphrase
        : null,
    // M4-1：禁用 keepalive 时 interval/max 仍提交，后端只看 enabled 开关
    keepalive_enabled: draft.kaEnabled,
    keepalive_interval_secs: draft.kaInterval,
    keepalive_max: draft.kaMax,
    connect_timeout_secs: draft.connTimeout,
    auth_timeout_secs: draft.authTimeout,
    ...(!quick && !forTest && (draft.hostEnv !== "" || Boolean(host?.env) || getHostEnv(host?.id) !== "")
      ? { env: draft.hostEnv }
      : {}),
    ...(draft.protocol !== "ssh" || host?.protocol !== undefined ? { protocol: draft.protocol } : {}),
    ...(draft.credentialId || host?.credential_id ? { credential_id: draft.credentialId } : {}),
    ...(draft.jumpHostIds.length > 0 || (host?.jump_host_ids && host.jump_host_ids.trim() !== "")
      ? { jump_host_ids: draft.jumpHostIds.length > 0 ? draft.jumpHostIds.join(",") : "" }
      : {}),
    ...(draft.encoding !== "UTF-8" || host?.encoding !== undefined ? { encoding: draft.encoding } : {}),
    ...(draft.backspaceSeq !== "DEL" || host?.backspace_sequence !== undefined
      ? { backspace_sequence: draft.backspaceSeq }
      : {}),
    ...(draft.disableMonitoring || host?.disable_monitoring !== undefined
      ? { disable_monitoring: draft.disableMonitoring }
      : {}),
    ...(draft.sessionLogMode !== "disabled" || host?.session_log_mode !== undefined
      ? {
          session_log_mode: draft.sessionLogMode,
          session_log_dir: draft.sessionLogDir.trim(),
          session_log_auto_filename: draft.sessionLogAutoFilename,
        }
      : {}),
    ...(draft.preConnectCmd.trim() || host?.local_cmd_pre_connect
      ? { local_cmd_pre_connect: draft.preConnectCmd.trim() }
      : {}),
    ...(draft.postConnectCmd.trim() || host?.local_cmd_post_connect
      ? { local_cmd_post_connect: draft.postConnectCmd.trim() }
      : {}),
    ...(draft.preDisconnectCmd.trim() || host?.local_cmd_pre_disconnect
      ? { local_cmd_pre_disconnect: draft.preDisconnectCmd.trim() }
      : {}),
    ...(draft.protocol === "telnet" || host?.telnet_line_ending !== undefined
      ? { telnet_line_ending: draft.telnetLineEnding }
      : {}),
    ...(draft.protocol === "serial" || host?.serial_config
      ? {
          serial_config:
            draft.protocol === "serial"
              ? JSON.stringify({ ...draft.serialConfig, encoding: draft.encoding })
              : "",
        }
      : {}),
    ...(draft.protocol === "rdp" || host?.rdp_options
      ? { rdp_options: draft.protocol === "rdp" ? JSON.stringify(draft.rdpOptions) : "" }
      : {}),
    ...(draft.protocol === "vnc" || host?.vnc_options
      ? { vnc_options: draft.protocol === "vnc" ? JSON.stringify(draft.vncOptions) : "" }
      : {}),
    ...(draft.expectRules.length > 0 || (host?.expect_rules && host.expect_rules.trim() !== "")
      ? { expect_rules: draft.expectRules.length > 0 ? JSON.stringify(draft.expectRules) : "" }
      : {}),
    ...(effectiveCertPath !== null || host?.certificate_path !== undefined
      ? { certificate_path: effectiveCertPath }
      : {}),
    ...(draft.forwardAgent || host?.forward_agent !== undefined ? { forward_agent: draft.forwardAgent } : {}),
    ...(draft.autoRecord || host?.auto_record !== undefined ? { auto_record: draft.autoRecord } : {}),
    ...(draft.legacyCrypto || host?.legacy_crypto !== undefined ? { legacy_crypto: draft.legacyCrypto } : {}),
    ...(draft.bastionSinglePty || host?.bastion_single_pty !== undefined
      ? { bastion_single_pty: draft.bastionSinglePty }
      : {}),
    ...(draft.moshMode !== "off" || host?.mosh_mode !== undefined ? { mosh_mode: draft.moshMode } : {}),
    ...(draft.forwardX11 !== "off" || host?.forward_x11 !== undefined
      ? { forward_x11: draft.forwardX11 }
      : {}),
    ...(draft.fileTransferMode !== "auto" || host?.file_transfer_mode !== undefined
      ? { file_transfer_mode: draft.fileTransferMode }
      : {}),
    ...(includeProxy
      ? {
          proxy_type: draft.proxyType === "" ? "none" : draft.proxyType,
          proxy_host:
            draft.proxyType === "http" || draft.proxyType === "socks5" ? draft.proxyHost.trim() : "",
          proxy_port: draft.proxyType === "http" || draft.proxyType === "socks5" ? draft.proxyPort : 0,
          proxy_command: draft.proxyType === "command" ? draft.proxyCommand.trim() : "",
          ...(draft.proxyUsername || host?.proxy_username
            ? {
                proxy_username:
                  draft.proxyType === "http" || draft.proxyType === "socks5" ? draft.proxyUsername : "",
                ...((draft.proxyType === "http" || draft.proxyType === "socks5") &&
                draft.proxyUsername &&
                draft.proxyPassword
                  ? { proxy_password: draft.proxyPassword }
                  : {}),
              }
            : {}),
        }
      : {}),
  };
}

export function formatKeyFormat(format: KeyInspection["format"], t: HostTranslateFn): string {
  switch (format) {
    case "ppk-v2":
      return t("hosts.keyFormatPpkV2");
    case "ppk-v3":
      return t("hosts.keyFormatPpkV3");
    case "pem":
      return t("hosts.keyFormatPem");
    case "openssh-cert":
      return t("hosts.keyFormatOpensshCert");
    default:
      return t("hosts.keyFormatOpenssh");
  }
}

export function formatCertParts(cert: CertInspection, t: HostTranslateFn): string {
  const parts: string[] = [cert.certType === "host" ? t("hosts.certMetaHost") : t("hosts.certMetaUser")];
  if (cert.keyId) parts.push(cert.keyId);
  if (cert.principals.length > 0) parts.push(cert.principals.join(", "));
  parts.push(cert.isExpired ? t("hosts.certMetaExpired") : t("hosts.certMetaValid"));
  return parts.join(" · ");
}
