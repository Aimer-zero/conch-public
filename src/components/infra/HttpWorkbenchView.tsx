import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ConfirmDialog } from "../ConfirmDialog";
import {
  AlertCircle,
  Bot,
  Braces,
  CheckCircle2,
  Copy,
  Download,
  Minimize2,
  Play,
  Plus,
  Radio,
  Save,
  Server,
  Trash2,
  WrapText,
  X,
} from "lucide-react";
import {
  applyQueryParamsToUrl,
  formatByteSize,
  formatJsonText,
  isLikelyJson,
  minifyJsonText,
  parseUrlQueryParams,
  validateJsonText,
  type QueryParamRow,
} from "../../lib/httpFormat";
import { JsonCodeView } from "./JsonCodeView";

function methodBadgeTone(tag: string): string {
  switch (tag.toUpperCase()) {
    case "GET":
    case "HEAD":
      return "border-ok/30 bg-ok/10 text-ok";
    case "POST":
      return "border-white/20 bg-white/[0.08] text-neutral-100";
    case "PUT":
    case "PATCH":
      return "border-warn/35 bg-warn/10 text-warn";
    case "DELETE":
      return "border-danger/35 bg-danger/10 text-danger";
    default:
      return "border-edge bg-panel text-neutral-300";
  }
}

function formatResponseBody(raw: string, contentType: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  if (contentType.toLowerCase().includes("json") || trimmed.startsWith("{") || trimmed.startsWith("[")) {
    const formatted = formatJsonText(trimmed);
    return formatted.ok ? formatted.text : raw;
  }
  return raw;
}
import { askAi } from "../../lib/agent/askAi";
import { redactSensitiveText, sanitizeUrlForAi } from "../../lib/aiRedaction";
import {
  devOpsIpc,
  type GrpcCallResponse,
  type HttpSavedRequest,
  type HttpWorkbenchResponse,
  type KeyValueHeader,
  type WsExchangeResponse,
} from "../../lib/devOpsIpc";
import { useI18n } from "../../lib/i18n";
import type { Host } from "../../lib/types";
import { useToastStore } from "../../stores/toast";
import { Combobox } from "../Combobox";
import { Select } from "../Select";
import { useDialog } from "../../lib/useDialog";
import {
  getDefaultHeaderValue,
  getHeaderNameOptions,
  getHeaderValueOptions,
} from "../../lib/httpHeaderPresets";

interface Props {
  sshHosts: Host[];
  navSeq?: number;
  initialUrl?: string;
  initialChannel?: "direct" | "ssh" | "kube";
  initialSshHostId?: number | null;
  initialKubeContext?: string;
  initialKubeNamespace?: string;
  initialKubeService?: string;
  initialKubePort?: number;
}

function HttpCurlImportModal({
  title,
  cancelLabel,
  closeLabel,
  draft,
  onChangeDraft,
  onImport,
  onClose,
}: {
  title: string;
  cancelLabel: string;
  closeLabel: string;
  draft: string;
  onChangeDraft: (v: string) => void;
  onImport: () => void;
  onClose: () => void;
}) {
  const dialogRef = useDialog(onClose);
  return (
    <div
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      className="fixed inset-0 z-50 grid place-items-center bg-black/70 p-4 backdrop-blur-[2px]"
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabIndex={-1}
        className="ui-card w-full max-w-lg p-4 text-xs shadow-2xl outline-none"
      >
        <div className="mb-3 flex items-center justify-between">
          <span className="text-sm font-semibold text-neutral-100">{title}</span>
          <button
            type="button"
            aria-label={closeLabel}
            onClick={onClose}
            className="ui-icon-btn ui-icon-btn-sm"
          >
            <X size={13} aria-hidden="true" />
          </button>
        </div>
        <textarea
          value={draft}
          onChange={(e) => onChangeDraft(e.target.value)}
          rows={6}
          placeholder="curl -X POST https://api.internal/v1/test -H 'Authorization: Bearer ...' -d '{}'"
          className="ui-input w-full p-2.5 font-mono text-xs"
        />
        <div className="mt-3 flex justify-end gap-2">
          <button type="button" onClick={onClose} className="ui-btn ui-btn-secondary">
            {cancelLabel}
          </button>
          <button type="button" onClick={onImport} className="ui-btn ui-btn-primary">
            {title}
          </button>
        </div>
      </div>
    </div>
  );
}

export function HttpWorkbenchView({
  sshHosts,
  navSeq = 0,
  initialUrl,
  initialChannel,
  initialSshHostId,
  initialKubeContext,
  initialKubeNamespace,
  initialKubeService,
  initialKubePort,
}: Props) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [deleteTarget, setDeleteTarget] = useState<HttpSavedRequest | null>(null);
  const [saved, setSaved] = useState<HttpSavedRequest[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [name, setName] = useState("Health Check");
  const [protocol, setProtocol] = useState<"http" | "ws" | "grpc">("http");
  const [showResponse, setShowResponse] = useState(false);
  const [method, setMethod] = useState("GET");
  const [url, setUrl] = useState(initialUrl || "http://127.0.0.1:8080/health");
  const [headers, setHeaders] = useState<KeyValueHeader[]>([
    { key: "Accept", value: "application/json", enabled: true },
  ]);
  const [body, setBody] = useState("");
  const [authType, setAuthType] = useState<"none" | "bearer" | "basic" | "apikey">("none");
  const [authSecret, setAuthSecret] = useState("");
  const [channelKind, setChannelKind] = useState<"direct" | "ssh" | "kube">(initialChannel || "direct");
  const [sshHostId, setSshHostId] = useState<string>(initialSshHostId ? String(initialSshHostId) : "");
  const [kubeContext, setKubeContext] = useState("");
  const [kubeNamespace, setKubeNamespace] = useState("default");
  const [kubeService, setKubeService] = useState("");
  const [kubePort, setKubePort] = useState(8080);

  // gRPC specific
  const [grpcMethod, setGrpcMethod] = useState("");
  const [grpcPlaintext, setGrpcPlaintext] = useState(true);
  const [groupName, setGroupName] = useState("");
  const [envTag, setEnvTag] = useState("");
  const [extraOptions, setExtraOptions] = useState<Record<string, unknown>>({});

  const [sending, setSending] = useState(false);
  const [httpResp, setHttpResp] = useState<HttpWorkbenchResponse | null>(null);
  const [reqTab, setReqTab] = useState<"params" | "headers" | "body" | "auth">("headers");
  const [respTab, setRespTab] = useState<"pretty" | "raw" | "headers">("pretty");
  const [respWrap, setRespWrap] = useState(true);
  const [wsResp, setWsResp] = useState<WsExchangeResponse | null>(null);
  const [grpcResp, setGrpcResp] = useState<GrpcCallResponse | null>(null);
  const [error, setError] = useState("");
  const [lastSentFingerprint, setLastSentFingerprint] = useState<string | null>(null);
  const [curlModal, setCurlModal] = useState(false);
  const [curlDraft, setCurlDraft] = useState("");
  const sendSeqRef = useRef(0);
  const draftEpochRef = useRef(0);
  const listSeqRef = useRef(0);
  const curlSeqRef = useRef(0);
  const initialRenderRef = useRef(true);

  const deriveRequestName = (rawUrl: string, fallback: string): string => {
    const trimmed = rawUrl.trim();
    if (!trimmed) return fallback;
    try {
      const u = new URL(trimmed);
      const pathPart = u.pathname && u.pathname !== "/" ? u.pathname : "";
      return `${u.hostname}${pathPart}`.slice(0, 48) || fallback;
    } catch {
      return fallback;
    }
  };

  const resetDraft = useCallback(
    (overrides?: {
      activeId?: string | null;
      name?: string;
      protocol?: "http" | "ws" | "grpc";
      method?: string;
      url?: string;
      headers?: KeyValueHeader[];
      body?: string;
      authType?: "none" | "bearer" | "basic" | "apikey";
      authSecret?: string;
      channelKind?: "direct" | "ssh" | "kube";
      sshHostId?: string;
      kubeContext?: string;
      kubeNamespace?: string;
      kubeService?: string;
      kubePort?: number;
      grpcMethod?: string;
      grpcPlaintext?: boolean;
      groupName?: string;
      envTag?: string;
      extraOptions?: Record<string, unknown>;
    }) => {
      // Every draft switch/create/import invalidates any in-flight HTTP request and in-flight save
      // so stale timeouts or slow saves NEVER leak into or overwrite the new request.
      sendSeqRef.current += 1;
      draftEpochRef.current += 1;
      curlSeqRef.current += 1;
      setSending(false);
      setActiveId(overrides?.activeId ?? null);
      setName(overrides?.name ?? "New Request");
      setProtocol(overrides?.protocol ?? "http");
      setMethod(overrides?.method ?? "GET");
      setUrl(overrides?.url ?? "");
      setHeaders(overrides?.headers ?? [{ key: "Accept", value: "application/json", enabled: true }]);
      setBody(overrides?.body ?? "");
      setAuthType(overrides?.authType ?? "none");
      setAuthSecret(overrides?.authSecret ?? "");
      const nextChannel = overrides?.channelKind ?? "direct";
      setChannelKind(nextChannel);
      setSshHostId(nextChannel === "ssh" ? (overrides?.sshHostId ?? "") : "");
      setKubeContext(nextChannel === "kube" ? (overrides?.kubeContext ?? "") : "");
      setKubeNamespace(nextChannel === "kube" ? overrides?.kubeNamespace || "default" : "default");
      setKubeService(nextChannel === "kube" ? (overrides?.kubeService ?? "") : "");
      setKubePort(nextChannel === "kube" && overrides?.kubePort ? overrides.kubePort : 8080);
      setGrpcMethod(overrides?.grpcMethod ?? "");
      setGrpcPlaintext(overrides?.grpcPlaintext ?? true);
      setGroupName(overrides?.groupName ?? "");
      setEnvTag(overrides?.envTag ?? "");
      setExtraOptions(overrides?.extraOptions ?? {});
      setShowResponse(false);
      setHttpResp(null);
      setWsResp(null);
      setGrpcResp(null);
      setError("");
      setLastSentFingerprint(null);
    },
    [],
  );

  const formattedHttpBody = useMemo(
    () => (httpResp ? formatResponseBody(httpResp.body, httpResp.contentType) : ""),
    [httpResp],
  );

  useEffect(() => {
    const hasExplicitTarget = Boolean(
      initialUrl ||
        initialChannel ||
        initialSshHostId ||
        initialKubeContext ||
        initialKubeService ||
        initialKubePort,
    );
    if (initialRenderRef.current) {
      initialRenderRef.current = false;
      if (!hasExplicitTarget) return;
    } else if (!hasExplicitTarget && navSeq === 0) {
      return;
    }
    if (!hasExplicitTarget) return;

    const nextChannel = initialChannel || "direct";
    resetDraft({
      activeId: null,
      name: "Health Check",
      protocol: "http",
      method: "GET",
      url: initialUrl || "http://127.0.0.1:8080/health",
      channelKind: nextChannel,
      sshHostId: nextChannel === "ssh" && initialSshHostId ? String(initialSshHostId) : "",
      kubeContext: nextChannel === "kube" ? (initialKubeContext ?? "") : "",
      kubeNamespace: nextChannel === "kube" ? initialKubeNamespace || "default" : "default",
      kubeService: nextChannel === "kube" ? (initialKubeService ?? "") : "",
      kubePort: nextChannel === "kube" && initialKubePort ? initialKubePort : 8080,
    });
  }, [
    navSeq,
    initialUrl,
    initialChannel,
    initialSshHostId,
    initialKubeContext,
    initialKubeNamespace,
    initialKubeService,
    initialKubePort,
    resetDraft,
  ]);

  const loadSaved = useCallback(async () => {
    const seq = ++listSeqRef.current;
    try {
      const items = await devOpsIpc.httpSavedRequestList();
      if (listSeqRef.current === seq) setSaved(items);
    } catch {
      if (listSeqRef.current === seq) setSaved([]);
    }
  }, []);

  useEffect(() => {
    void loadSaved();
  }, [loadSaved]);

  function loadItem(item: HttpSavedRequest) {
    let parsedHeaders: KeyValueHeader[] = [];
    try {
      const parsed = JSON.parse(item.headersJson || "[]");
      parsedHeaders = Array.isArray(parsed) ? parsed : [];
    } catch {
      parsedHeaders = [];
    }
    let obj: Record<string, unknown> = {};
    try {
      const opts = item.optionsJson ? JSON.parse(item.optionsJson) : {};
      obj = opts && typeof opts === "object" && !Array.isArray(opts) ? opts : {};
    } catch {
      obj = {};
    }
    resetDraft({
      activeId: item.id,
      groupName: item.groupName || "",
      envTag: item.envTag || "",
      name: item.name,
      protocol: (item.protocol as "http" | "ws" | "grpc") || "http",
      method: item.method || "GET",
      url: item.url,
      headers: parsedHeaders,
      extraOptions: obj,
      grpcMethod: typeof obj.grpcMethod === "string" ? obj.grpcMethod : "",
      grpcPlaintext: typeof obj.grpcPlaintext === "boolean" ? obj.grpcPlaintext : true,
      body: item.body || "",
      authType: (item.authType as "none" | "bearer" | "basic" | "apikey") || "none",
      authSecret: "",
      channelKind: (item.channelKind as "direct" | "ssh" | "kube") || "direct",
      sshHostId: item.sshHostId ? String(item.sshHostId) : "",
      kubeContext: item.kubeContext || "",
      kubeNamespace: item.kubeNamespace || "default",
      kubeService: item.kubeService || "",
      kubePort: item.kubePort || 8080,
    });
  }

  async function saveCurrent() {
    if (!name.trim() || !url.trim()) return;
    const saveEpoch = draftEpochRef.current;
    try {
      const mergedOptions: Record<string, unknown> = {
        ...extraOptions,
        ...(protocol === "grpc"
          ? { grpcMethod: grpcMethod.trim(), grpcPlaintext }
          : { grpcMethod: undefined, grpcPlaintext: undefined }),
      };
      if (protocol !== "grpc") {
        delete mergedOptions.grpcMethod;
        delete mergedOptions.grpcPlaintext;
      }
      const rec = await devOpsIpc.httpSavedRequestSave({
        id: activeId,
        ...(groupName ? { groupName } : {}),
        ...(envTag ? { envTag } : {}),
        name: name.trim(),
        protocol,
        method,
        url: url.trim(),
        headersJson: JSON.stringify(headers),
        body,
        authType,
        authSecret: authSecret || null,
        channelKind,
        sshHostId: channelKind === "ssh" && sshHostId ? Number(sshHostId) : null,
        kubeContext: channelKind === "kube" ? kubeContext.trim() : "",
        kubeNamespace: channelKind === "kube" ? kubeNamespace.trim() : "",
        kubeService: channelKind === "kube" ? kubeService.trim() : "",
        kubePort: channelKind === "kube" ? Number(kubePort) || 80 : 0,
        optionsJson: JSON.stringify(mergedOptions),
      });
      // Guard against async race: if user started a new request, switched item, or imported cURL
      // while this save was in flight, never attach the older saved ID onto the new draft!
      if (draftEpochRef.current === saveEpoch) {
        setActiveId(rec.id);
        setExtraOptions(mergedOptions);
      }
      pushToast("success", t("db.savedToast"));
      void loadSaved();
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  async function deleteSavedRequest(item: HttpSavedRequest) {
    setDeleteTarget(null);
    try {
      await devOpsIpc.httpSavedRequestDelete(item.id);
      setActiveId((current) => {
        if (current === item.id) {
          draftEpochRef.current += 1;
          return null;
        }
        return current;
      });
      await loadSaved();
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  const currentRequestFingerprint = useMemo(
    () =>
      JSON.stringify({
        protocol,
        method,
        url: url.trim(),
        body,
        headers: headers
          .filter((h) => h.enabled && h.key.trim().length > 0)
          .map((h) => [h.key.trim().toLowerCase(), h.value]),
        authType,
        authSecret,
        channelKind,
        sshHostId: channelKind === "ssh" ? sshHostId : "",
        kubeContext: channelKind === "kube" ? kubeContext.trim() : "",
        kubeNamespace: channelKind === "kube" ? kubeNamespace.trim() : "",
        kubeService: channelKind === "kube" ? kubeService.trim() : "",
        kubePort: channelKind === "kube" ? Number(kubePort) || 80 : 0,
        grpcMethod: protocol === "grpc" ? grpcMethod.trim() : "",
        grpcPlaintext: protocol === "grpc" ? grpcPlaintext : false,
      }),
    [
      protocol,
      method,
      url,
      body,
      headers,
      authType,
      authSecret,
      channelKind,
      sshHostId,
      kubeContext,
      kubeNamespace,
      kubeService,
      kubePort,
      grpcMethod,
      grpcPlaintext,
    ],
  );

  async function sendRequest() {
    if (!url.trim()) return;
    const seq = ++sendSeqRef.current;
    const trimmedUrl = url.trim();
    const sentFingerprint = currentRequestFingerprint;
    setSending(true);
    setError("");
    setLastSentFingerprint(null);
    try {
      const ch = {
        channelKind,
        sshHostId: channelKind === "ssh" && sshHostId ? Number(sshHostId) : null,
        kubeContext: kubeContext.trim(),
        kubeNamespace: kubeNamespace.trim(),
        kubeService: kubeService.trim(),
        kubePort: Number(kubePort) || 80,
      };
      if (protocol === "http") {
        setWsResp(null);
        setGrpcResp(null);
        const res = await devOpsIpc.httpWorkbenchSend({
          savedId: activeId,
          method,
          url: trimmedUrl,
          headers,
          body,
          authType,
          authSecret: authSecret || null,
          allowInvalidCerts: false,
          ...ch,
        });
        if (sendSeqRef.current !== seq) return;
        setHttpResp(res);
      } else if (protocol === "ws") {
        setHttpResp(null);
        setGrpcResp(null);
        const res = await devOpsIpc.httpWorkbenchWsExchange({
          url: trimmedUrl,
          messages: body.trim() ? [body] : [],
          waitMs: 1500,
          ...ch,
        });
        if (sendSeqRef.current !== seq) return;
        setWsResp(res);
      } else {
        setHttpResp(null);
        setWsResp(null);
        const res = await devOpsIpc.httpWorkbenchGrpcCall({
          endpoint: trimmedUrl,
          method: grpcMethod.trim(),
          payloadJson: body,
          headers,
          plaintext: grpcPlaintext,
          ...ch,
        });
        if (sendSeqRef.current !== seq) return;
        setGrpcResp(res);
      }
      setLastSentFingerprint(sentFingerprint);
      setShowResponse(true);
    } catch (e) {
      if (sendSeqRef.current !== seq) return;
      // 窄窗口只显示一栏，请求失败时切到响应栏并清除上次成功的结果。
      setHttpResp(null);
      setWsResp(null);
      setGrpcResp(null);
      setError(String(e));
      setLastSentFingerprint(sentFingerprint);
      setShowResponse(true);
    } finally {
      if (sendSeqRef.current === seq) setSending(false);
    }
  }

  async function importCurl() {
    if (!curlDraft.trim()) return;
    const seq = ++curlSeqRef.current;
    try {
      const parsed = await devOpsIpc.httpWorkbenchParseCurl(curlDraft);
      if (curlSeqRef.current !== seq) return;
      // Importing a cURL starts a brand-new isolated direct HTTP request:
      // never keep the previous saved request's ID, SSH/K8s tunnel, auth, metadata, or response.
      resetDraft({
        activeId: null,
        name: deriveRequestName(parsed.url, "Imported cURL"),
        protocol: "http",
        method: parsed.method || "GET",
        url: parsed.url || "",
        headers: parsed.headers ?? [],
        body: parsed.body || "",
        authType: (parsed.authType as "none" | "bearer" | "basic" | "apikey") || "none",
        authSecret: parsed.authSecret || "",
        channelKind: "direct",
      });
      setCurlModal(false);
      setCurlDraft("");
      pushToast("success", "cURL imported");
    } catch (e) {
      if (curlSeqRef.current !== seq) return;
      pushToast("error", String(e));
    }
  }

  function copyAsCurl() {
    const parts = [`curl -X ${method} '${url}'`];
    for (const h of headers) {
      if (h.enabled && h.key.trim()) {
        parts.push(`-H '${h.key.trim()}: ${h.value.trim()}'`);
      }
    }
    if (body.trim()) parts.push(`-d '${body.replace(/'/g, "'\\''")}'`);
    void navigator.clipboard?.writeText(parts.join(" "));
    pushToast("success", "cURL copied");
  }

  function handleAskAi() {
    const trimmedUrl = url.trim();
    const safeUrl = sanitizeUrlForAi(trimmedUrl);
    const responseMatchesCurrentRequest =
      Boolean(lastSentFingerprint) && lastSentFingerprint === currentRequestFingerprint;
    const summary = !responseMatchesCurrentRequest
      ? "(no response yet)"
      : httpResp
        ? `HTTP ${httpResp.status} ${httpResp.statusText} (${httpResp.timing.totalMs}ms)\n${redactSensitiveText(httpResp.body).slice(0, 4000)}`
        : wsResp
          ? `WebSocket (${wsResp.totalMs}ms)\n${redactSensitiveText(wsResp.frames.map((f) => `[${f.direction}] ${f.payload}`).join("\n")).slice(0, 4000)}`
          : grpcResp
            ? `gRPC (${grpcResp.elapsedMs}ms)\n${redactSensitiveText(grpcResp.output).slice(0, 4000)}`
            : redactSensitiveText(error || "(no response yet)");
    askAi({
      prompt: `请分析通过 Conch 内网通道（${channelKind}）调用 ${protocol.toUpperCase()} ${method} ${safeUrl} 的结果与异常原因（已自动脱敏常见令牌，请在发送前确认或删改下方摘要）：`,
      selection: summary,
      autoSend: false,
    });
  }

  const newRequestButton = (
    <button
      type="button"
      aria-label={t("httpWb.newRequest")}
      title={t("httpWb.newRequest")}
      onClick={() => resetDraft({ name: "New Request", url: "" })}
      className="ui-icon-btn ui-icon-btn-sm"
    >
      <Plus size={13} aria-hidden="true" />
    </button>
  );

  const queryParams = useMemo(() => parseUrlQueryParams(url), [url]);
  const [paramRows, setParamRows] = useState<QueryParamRow[]>(() => parseUrlQueryParams(url));
  const lastUrlForParamsRef = useRef(url);
  useEffect(() => {
    if (url !== lastUrlForParamsRef.current) {
      lastUrlForParamsRef.current = url;
      setParamRows(parseUrlQueryParams(url));
    }
  }, [url]);

  const updateParamRows = useCallback(
    (updater: (prev: QueryParamRow[]) => QueryParamRow[]) => {
      setParamRows((prev) => {
        const next = updater(prev);
        const nextUrl = applyQueryParamsToUrl(url, next);
        lastUrlForParamsRef.current = nextUrl;
        setUrl(nextUrl);
        return next;
      });
    },
    [url],
  );

  const bodyJsonState = useMemo(() => validateJsonText(body), [body]);
  const respIsJson = useMemo(
    () => (httpResp ? isLikelyJson(httpResp.body, httpResp.contentType) : false),
    [httpResp],
  );
  const enabledHeadersCount = useMemo(
    () => headers.filter((h) => h.enabled && h.key.trim().length > 0).length,
    [headers],
  );
  const enabledParamsCount = useMemo(
    () => queryParams.filter((p) => p.enabled && p.key.trim().length > 0).length,
    [queryParams],
  );

  const handleFormatBodyJson = useCallback(() => {
    const res = formatJsonText(body);
    if (!res.ok) {
      pushToast("error", `${t("httpWb.jsonInvalid")}: ${res.error}`);
      return;
    }
    setBody(res.text);
    // Ensure Content-Type: application/json when formatting JSON body
    setHeaders((prev) => {
      const hasCt = prev.some((h) => h.key.trim().toLowerCase() === "content-type");
      return hasCt ? prev : [...prev, { key: "Content-Type", value: "application/json", enabled: true }];
    });
  }, [body, pushToast, t]);

  const handleMinifyBodyJson = useCallback(() => {
    const res = minifyJsonText(body);
    if (!res.ok) {
      pushToast("error", `${t("httpWb.jsonInvalid")}: ${res.error}`);
      return;
    }
    setBody(res.text);
  }, [body, pushToast, t]);

  return (
    <div className="flex min-h-0 flex-1 overflow-hidden">
      {/* Saved Requests Sidebar (desktop) */}
      {saved.length > 0 && (
        <aside className="hidden lg:flex w-48 xl:w-56 shrink-0 flex-col border-r border-edge bg-sidebar">
          <div className="flex h-10 shrink-0 items-center justify-between border-b border-edge px-3">
            <span className="text-xs font-medium text-neutral-100">{t("httpWb.savedRequests")}</span>
            {newRequestButton}
          </div>
          <div className="min-h-0 flex-1 space-y-1 overflow-y-auto p-2">
            {saved.map((item) => {
              const tag = item.protocol === "http" ? item.method : item.protocol;
              return (
                <div key={item.id} data-active={activeId === item.id} className="ui-sidebar-item group">
                  <button
                    type="button"
                    onClick={() => loadItem(item)}
                    className="flex min-w-0 flex-1 items-center gap-2 text-left"
                  >
                    <span
                      className={`shrink-0 rounded border px-1 py-0.5 font-mono text-[9px] font-medium uppercase ${methodBadgeTone(tag)}`}
                    >
                      {tag}
                    </span>
                    <span className="truncate">{item.name}</span>
                  </button>
                  <button
                    type="button"
                    aria-label={`${t("common.delete")} ${item.name}`}
                    title={t("common.delete")}
                    onClick={() => setDeleteTarget(item)}
                    className="ui-icon-btn shrink-0 text-weak hover:text-danger"
                  >
                    <Trash2 size={11} aria-hidden="true" />
                  </button>
                </div>
              );
            })}
          </div>
        </aside>
      )}

      {/* Request & Response Split */}
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        <div className="space-y-2 border-b border-edge bg-panel px-3.5 py-2.5">
          {/* Row 1: Request Name, Saved Switcher (< lg), Channel, Secondary Actions */}
          <div className="flex flex-wrap items-center gap-2 text-[11px]">
            {saved.length > 0 && (
              <div className="w-36 lg:hidden">
                <Select
                  aria-label={t("httpWb.savedRequests")}
                  value={activeId ?? ""}
                  className="w-full !h-7 !min-h-0 !py-0.5 !text-xs"
                  options={[
                    { value: "", label: t("httpWb.newRequest") },
                    ...saved.map((s) => ({
                      value: s.id,
                      label: `${s.protocol === "http" ? s.method : s.protocol.toUpperCase()} ${s.name}`,
                    })),
                  ]}
                  onValueChange={(id) => {
                    if (!id) {
                      resetDraft({ name: "New Request", url: "" });
                      return;
                    }
                    const found = saved.find((s) => s.id === id);
                    if (found) loadItem(found);
                  }}
                />
              </div>
            )}
            <input
              aria-label={t("db.name")}
              value={name}
              onChange={(e) => setName(e.target.value)}
              className="ui-input h-7 w-40 px-2.5 text-xs"
              placeholder="Request name"
            />
            <div className="flex items-center gap-1.5 text-weak">
              <Server size={12} aria-hidden="true" />
              <Select
                aria-label={t("db.channelKind")}
                value={channelKind}
                className="w-36 !h-7 !min-h-0 !py-0.5 !text-xs"
                options={[
                  { value: "direct", label: t("db.channelDirect") },
                  { value: "ssh", label: t("db.channelSsh") },
                  { value: "kube", label: t("db.channelKube") },
                ]}
                onValueChange={(v) => setChannelKind(v as "direct" | "ssh" | "kube")}
              />
            </div>
            {channelKind === "ssh" && (
              <Select
                aria-label={t("db.sshTunnel")}
                value={sshHostId}
                className="w-44 !h-7 !min-h-0 !py-0.5 !text-xs"
                options={[
                  { value: "", label: t("db.sshTunnelNone") },
                  ...sshHosts.map((h) => ({ value: String(h.id), label: `${h.alias} (${h.host})` })),
                ]}
                onValueChange={setSshHostId}
              />
            )}
            {channelKind === "kube" && (
              <>
                <input
                  value={kubeNamespace}
                  onChange={(e) => setKubeNamespace(e.target.value)}
                  placeholder="ns"
                  className="ui-input h-7 w-24 px-2 font-mono text-xs"
                />
                <input
                  value={kubeService}
                  onChange={(e) => setKubeService(e.target.value)}
                  placeholder="service-name"
                  className="ui-input h-7 w-36 px-2 font-mono text-xs"
                />
                <input
                  type="number"
                  value={kubePort}
                  onChange={(e) => setKubePort(Number(e.target.value) || 80)}
                  className="ui-input h-7 w-16 px-2 font-mono text-xs"
                />
              </>
            )}
            <div className="ml-auto flex flex-wrap items-center gap-1">
              {saved.length === 0 && newRequestButton}
              <button
                type="button"
                onClick={() => setCurlModal(true)}
                className="ui-btn ui-btn-ghost ui-btn-sm"
              >
                <Download size={12} aria-hidden="true" />
                {t("httpWb.importCurl")}
              </button>
              {protocol === "http" && (
                <button type="button" onClick={copyAsCurl} className="ui-btn ui-btn-ghost ui-btn-sm">
                  <Copy size={12} aria-hidden="true" />
                  {t("httpWb.copyCurl")}
                </button>
              )}
              <button
                type="button"
                onClick={() => void saveCurrent()}
                className="ui-btn ui-btn-secondary ui-btn-sm"
              >
                <Save size={12} aria-hidden="true" />
                {t("httpWb.saveRequest")}
              </button>
              <button type="button" onClick={handleAskAi} className="ui-btn ui-btn-ghost ui-btn-sm">
                <Bot size={12} aria-hidden="true" />
                {t("httpWb.askAi")}
              </button>
            </div>
          </div>

          <div className="flex items-center gap-2">
            <Select
              aria-label="Protocol"
              value={protocol}
              className="w-[84px] shrink-0 !h-9 !min-h-0 !py-1 !text-xs font-mono"
              options={[
                { value: "http", label: "HTTP" },
                { value: "ws", label: "WS" },
                { value: "grpc", label: "gRPC" },
              ]}
              onValueChange={(v) => {
                const next = v as "http" | "ws" | "grpc";
                setProtocol(next);
                if (next !== "http") setReqTab("body");
              }}
            />
            {protocol === "http" && (
              <Select
                aria-label="HTTP Method"
                value={method}
                className="w-[92px] shrink-0 !h-9 !min-h-0 !py-1 !text-xs font-mono font-semibold"
                options={["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"].map((m) => ({
                  value: m,
                  label: m,
                }))}
                onValueChange={(nextMethod) => {
                  setMethod(nextMethod);
                  if (nextMethod === "POST" || nextMethod === "PUT" || nextMethod === "PATCH") {
                    setReqTab("body");
                  }
                }}
              />
            )}
            <input
              aria-label="Target URL"
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              onKeyDown={(e) => {
                if ((e.key === "Enter" || (e.key === "Enter" && (e.metaKey || e.ctrlKey))) && !sending) {
                  void sendRequest();
                }
              }}
              placeholder={
                protocol === "ws"
                  ? "ws://10.0.0.5:8080/ws"
                  : protocol === "grpc"
                    ? "10.0.0.5:50051"
                    : "http://127.0.0.1:8080/actuator/health"
              }
              className="ui-input h-9 min-w-0 flex-1 px-3 font-mono text-xs"
            />
            <button
              type="button"
              disabled={sending}
              onClick={() => void sendRequest()}
              className="ui-btn ui-btn-primary !h-9 shrink-0 !px-4"
            >
              {protocol === "ws" ? (
                <Radio size={12} aria-hidden="true" />
              ) : (
                <Play size={12} aria-hidden="true" />
              )}
              {sending ? t("httpWb.sending") : t("httpWb.send")}
            </button>
          </div>

          {protocol === "grpc" && (
            <div className="flex flex-wrap items-center gap-2">
              <input
                value={grpcMethod}
                onChange={(e) => setGrpcMethod(e.target.value)}
                placeholder={t("httpWb.grpcService")}
                className="ui-input h-8 flex-1 px-2.5 font-mono text-xs"
              />
              <label className="flex items-center gap-1.5 text-[11px] text-neutral-300">
                <input
                  type="checkbox"
                  checked={grpcPlaintext}
                  onChange={(e) => setGrpcPlaintext(e.target.checked)}
                  className="accent-accent"
                />
                Plaintext
              </label>
            </div>
          )}
        </div>

        {/* Narrow Viewport Request / Response Switcher */}
        <div className="flex shrink-0 gap-1 border-b border-edge bg-sidebar px-3 py-1.5 lg:hidden">
          <div className="ui-segmented">
            <button
              type="button"
              className="ui-segmented-item"
              aria-pressed={!showResponse}
              onClick={() => setShowResponse(false)}
            >
              {t("httpWb.request")}
            </button>
            <button
              type="button"
              className="ui-segmented-item"
              aria-pressed={showResponse}
              onClick={() => setShowResponse(true)}
            >
              {t("httpWb.response")}
            </button>
          </div>
        </div>

        <div className="grid min-h-0 flex-1 grid-cols-1 divide-y divide-edge lg:grid-cols-2 lg:divide-x lg:divide-y-0">
          <div
            className={`${showResponse ? "hidden" : "flex"} min-h-0 min-w-0 flex-col overflow-hidden bg-bg lg:flex`}
          >
            {/* Request Sub-Tab Bar */}
            <div className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-edge bg-sidebar px-3 text-[11px]">
              <div className="flex min-w-0 items-center gap-1 overflow-x-auto">
                {protocol === "http" && (
                  <button
                    type="button"
                    aria-pressed={reqTab === "params"}
                    onClick={() => setReqTab("params")}
                    className={`inline-flex h-7 shrink-0 items-center gap-1 whitespace-nowrap rounded-md px-2.5 font-medium transition-colors ${
                      reqTab === "params"
                        ? "bg-raised text-neutral-100"
                        : "text-weak hover:bg-raised/40 hover:text-neutral-200"
                    }`}
                  >
                    <span>{t("httpWb.params")}</span>
                    {enabledParamsCount > 0 && (
                      <span className="rounded bg-white/10 px-1 font-mono text-[9.5px] text-neutral-200">
                        {enabledParamsCount}
                      </span>
                    )}
                  </button>
                )}
                <button
                  type="button"
                  aria-pressed={reqTab === "headers"}
                  onClick={() => setReqTab("headers")}
                  className={`inline-flex h-7 shrink-0 items-center gap-1 whitespace-nowrap rounded-md px-2.5 font-medium transition-colors ${
                    reqTab === "headers"
                      ? "bg-raised text-neutral-100"
                      : "text-weak hover:bg-raised/40 hover:text-neutral-200"
                  }`}
                >
                  <span>{t("httpWb.headers")}</span>
                  {enabledHeadersCount > 0 && (
                    <span className="rounded bg-white/10 px-1 font-mono text-[9.5px] text-neutral-200">
                      {enabledHeadersCount}
                    </span>
                  )}
                </button>
                <button
                  type="button"
                  aria-pressed={reqTab === "body"}
                  onClick={() => setReqTab("body")}
                  className={`inline-flex h-7 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md px-2.5 font-medium transition-colors ${
                    reqTab === "body"
                      ? "bg-raised text-neutral-100"
                      : "text-weak hover:bg-raised/40 hover:text-neutral-200"
                  }`}
                >
                  <span>{t("httpWb.body")}</span>
                  {body.trim().length > 0 && (
                    <span
                      className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                        bodyJsonState?.valid === false ? "bg-danger" : "bg-ok"
                      }`}
                      aria-hidden="true"
                    />
                  )}
                </button>
                {protocol === "http" && (
                  <button
                    type="button"
                    aria-pressed={reqTab === "auth"}
                    onClick={() => setReqTab("auth")}
                    className={`inline-flex h-7 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md px-2.5 font-medium transition-colors ${
                      reqTab === "auth"
                        ? "bg-raised text-neutral-100"
                        : "text-weak hover:bg-raised/40 hover:text-neutral-200"
                    }`}
                  >
                    <span>{t("httpWb.auth")}</span>
                    {authType !== "none" && (
                      <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-ok" aria-hidden="true" />
                    )}
                  </button>
                )}
              </div>

              {reqTab === "headers" && (
                <button
                  type="button"
                  onClick={() => setHeaders([...headers, { key: "", value: "", enabled: true }])}
                  className="ui-btn ui-btn-ghost ui-btn-sm shrink-0 whitespace-nowrap"
                >
                  <Plus size={11} aria-hidden="true" />
                  {t("httpWb.addHeader")}
                </button>
              )}
              {reqTab === "params" && protocol === "http" && (
                <button
                  type="button"
                  onClick={() => updateParamRows((prev) => [...prev, { key: "", value: "", enabled: true }])}
                  className="ui-btn ui-btn-ghost ui-btn-sm shrink-0 whitespace-nowrap"
                >
                  <Plus size={11} aria-hidden="true" />
                  {t("httpWb.addParam")}
                </button>
              )}
            </div>

            {/* Active Request Tab Content */}
            <div className="flex min-h-0 flex-1 flex-col overflow-auto p-3.5">
              {reqTab === "params" && protocol === "http" && (
                <div className="space-y-2">
                  {paramRows.length === 0 ? (
                    <p className="py-6 text-center text-xs text-weak">{t("httpWb.noParams")}</p>
                  ) : (
                    paramRows.map((p, idx) => (
                      <div
                        key={idx}
                        className={`flex items-center gap-1.5 transition-opacity ${p.enabled ? "" : "opacity-50"}`}
                      >
                        <input
                          type="checkbox"
                          checked={p.enabled}
                          aria-label={t("httpWb.paramKey")}
                          onChange={(e) =>
                            updateParamRows((prev) =>
                              prev.map((x, i) => (i === idx ? { ...x, enabled: e.target.checked } : x)),
                            )
                          }
                          className="size-3.5 shrink-0 cursor-pointer accent-neutral-200"
                        />
                        <input
                          aria-label={t("httpWb.paramKey")}
                          value={p.key}
                          onChange={(e) =>
                            updateParamRows((prev) =>
                              prev.map((x, i) => (i === idx ? { ...x, key: e.target.value } : x)),
                            )
                          }
                          placeholder={t("httpWb.paramKey")}
                          className="ui-input h-8 w-[38%] shrink-0 px-2.5 font-mono text-xs"
                        />
                        <input
                          aria-label={t("httpWb.paramValue")}
                          value={p.value}
                          onChange={(e) =>
                            updateParamRows((prev) =>
                              prev.map((x, i) => (i === idx ? { ...x, value: e.target.value } : x)),
                            )
                          }
                          placeholder={t("httpWb.paramValue")}
                          className="ui-input h-8 min-w-0 flex-1 px-2.5 font-mono text-xs"
                        />
                        <button
                          type="button"
                          aria-label={t("common.delete")}
                          onClick={() => updateParamRows((prev) => prev.filter((_, i) => i !== idx))}
                          className="ui-icon-btn ui-icon-btn-sm shrink-0 hover:text-danger"
                        >
                          <X size={11} aria-hidden="true" />
                        </button>
                      </div>
                    ))
                  )}
                </div>
              )}

              {reqTab === "headers" && (
                <div className="space-y-2">
                  {headers.map((h, idx) => (
                    <div
                      key={idx}
                      className={`flex items-center gap-1.5 transition-opacity ${h.enabled ? "" : "opacity-50"}`}
                    >
                      <input
                        type="checkbox"
                        aria-label={t("httpWb.toggleHeader")}
                        checked={h.enabled}
                        onChange={(e) =>
                          setHeaders((prev) =>
                            prev.map((x, i) => (i === idx ? { ...x, enabled: e.target.checked } : x)),
                          )
                        }
                        className="size-3.5 shrink-0 cursor-pointer accent-neutral-200"
                      />
                      <Combobox
                        aria-label={t("httpWb.headerName")}
                        toggleLabel={t("httpWb.chooseHeaderPreset")}
                        value={h.key}
                        options={getHeaderNameOptions(protocol)}
                        placeholder="Header"
                        className="w-[36%] min-w-[100px] shrink-0"
                        onChange={(nextKey) =>
                          setHeaders((prev) => prev.map((x, i) => (i === idx ? { ...x, key: nextKey } : x)))
                        }
                        onSelectOption={(pickedKey) => {
                          setHeaders((prev) =>
                            prev.map((x, i) => {
                              if (i !== idx) return x;
                              if (x.value.trim()) return { ...x, key: pickedKey };
                              const suggested = getDefaultHeaderValue(pickedKey);
                              return { ...x, key: pickedKey, value: suggested ?? x.value };
                            }),
                          );
                        }}
                      />
                      <Combobox
                        aria-label={t("httpWb.headerValue")}
                        toggleLabel={t("httpWb.chooseHeaderValuePreset")}
                        value={h.value}
                        options={getHeaderValueOptions(h.key)}
                        placeholder="Value"
                        className="min-w-0 flex-1"
                        onChange={(nextVal) =>
                          setHeaders((prev) => prev.map((x, i) => (i === idx ? { ...x, value: nextVal } : x)))
                        }
                      />
                      <button
                        type="button"
                        aria-label={t("httpWb.removeHeader")}
                        title={t("httpWb.removeHeader")}
                        onClick={() => setHeaders((prev) => prev.filter((_, i) => i !== idx))}
                        className="ui-icon-btn ui-icon-btn-sm shrink-0 hover:text-danger"
                      >
                        <X size={11} aria-hidden="true" />
                      </button>
                    </div>
                  ))}
                </div>
              )}

              {reqTab === "body" && (
                <div className="flex min-h-0 flex-1 flex-col gap-2">
                  <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-edge bg-panel/70 px-2.5 py-1.5 text-[11px]">
                    <div className="flex items-center gap-2">
                      <span className="font-mono text-[10.5px] font-medium text-neutral-300">JSON / Raw</span>
                      {bodyJsonState && (
                        <span
                          title={bodyJsonState.valid ? t("httpWb.jsonValid") : bodyJsonState.error}
                          className={`inline-flex items-center gap-1 whitespace-nowrap rounded border px-1.5 py-0.5 text-[10px] ${
                            bodyJsonState.valid
                              ? "border-ok/30 bg-ok/10 text-ok"
                              : "border-danger/35 bg-danger/10 text-danger"
                          }`}
                        >
                          {bodyJsonState.valid ? (
                            <CheckCircle2 size={10} aria-hidden="true" />
                          ) : (
                            <AlertCircle size={10} aria-hidden="true" />
                          )}
                          <span>{bodyJsonState.valid ? t("httpWb.jsonValid") : t("httpWb.jsonInvalid")}</span>
                        </span>
                      )}
                    </div>
                    <div className="flex items-center gap-1">
                      <button
                        type="button"
                        disabled={!body.trim()}
                        onClick={handleFormatBodyJson}
                        className="ui-btn ui-btn-ghost ui-btn-sm whitespace-nowrap"
                        title={t("httpWb.formatJson")}
                      >
                        <Braces size={11} aria-hidden="true" />
                        <span>{t("httpWb.formatJson")}</span>
                      </button>
                      <button
                        type="button"
                        disabled={!body.trim()}
                        onClick={handleMinifyBodyJson}
                        className="ui-btn ui-btn-ghost ui-btn-sm whitespace-nowrap"
                        title={t("httpWb.minifyJson")}
                      >
                        <Minimize2 size={11} aria-hidden="true" />
                        <span>{t("httpWb.minifyJson")}</span>
                      </button>
                    </div>
                  </div>
                  <textarea
                    aria-label={t("httpWb.body")}
                    value={body}
                    onChange={(e) => setBody(e.target.value)}
                    onKeyDown={(e) => {
                      if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === "f") {
                        e.preventDefault();
                        handleFormatBodyJson();
                      } else if ((e.metaKey || e.ctrlKey) && e.key === "Enter" && !sending) {
                        e.preventDefault();
                        void sendRequest();
                      }
                    }}
                    spellCheck={false}
                    placeholder='{"ping": true}'
                    className="ui-input min-h-[220px] w-full flex-1 resize-none p-3 font-mono text-xs leading-relaxed"
                  />
                  {bodyJsonState && !bodyJsonState.valid && (
                    <div className="rounded-md border border-danger/30 bg-danger/10 px-2.5 py-1.5 font-mono text-[11px] text-danger">
                      {bodyJsonState.error}
                    </div>
                  )}
                </div>
              )}

              {reqTab === "auth" && protocol === "http" && (
                <div className="max-w-md space-y-3">
                  <label className="block">
                    <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                      {t("httpWb.auth")}
                    </span>
                    <Select
                      aria-label={t("httpWb.auth")}
                      value={authType}
                      className="w-full"
                      options={[
                        { value: "none", label: "None" },
                        { value: "bearer", label: "Bearer Token" },
                        { value: "basic", label: "Basic Auth" },
                        { value: "apikey", label: "API Key (X-API-Key)" },
                      ]}
                      onValueChange={(v) => setAuthType(v as "none" | "bearer" | "basic" | "apikey")}
                    />
                  </label>
                  {authType !== "none" && (
                    <label className="block">
                      <span className="mb-1.5 block text-[11px] font-medium text-neutral-300">
                        {authType === "basic" ? "user:password" : "Token / Key"}
                      </span>
                      <input
                        type="password"
                        value={authSecret}
                        onChange={(e) => setAuthSecret(e.target.value)}
                        placeholder={authType === "basic" ? "user:password" : "token / key"}
                        className="ui-input h-9 w-full px-3 font-mono text-xs"
                      />
                    </label>
                  )}
                </div>
              )}
            </div>
          </div>

          <div
            className={`${showResponse ? "flex" : "hidden"} min-h-0 min-w-0 flex-col overflow-hidden bg-bg lg:flex`}
          >
            <div className="flex min-h-10 flex-wrap items-center justify-between gap-2 border-b border-edge bg-sidebar px-3.5 py-1.5 text-[11px]">
              <div className="flex items-center gap-2">
                {httpResp ? (
                  <div className="ui-segmented">
                    <button
                      type="button"
                      aria-pressed={respTab === "pretty"}
                      onClick={() => setRespTab("pretty")}
                      className="ui-segmented-item !h-6 !px-2 !text-[11px]"
                    >
                      {t("httpWb.pretty")}
                    </button>
                    <button
                      type="button"
                      aria-pressed={respTab === "raw"}
                      onClick={() => setRespTab("raw")}
                      className="ui-segmented-item !h-6 !px-2 !text-[11px]"
                    >
                      {t("httpWb.raw")}
                    </button>
                    <button
                      type="button"
                      aria-pressed={respTab === "headers"}
                      onClick={() => setRespTab("headers")}
                      className="ui-segmented-item !h-6 !px-2 !text-[11px]"
                    >
                      {t("httpWb.respHeaders")} ({httpResp.headers.length})
                    </button>
                  </div>
                ) : (
                  <span className="font-medium text-neutral-300">{t("httpWb.response")}</span>
                )}
              </div>
              {httpResp && (
                <div className="flex items-center gap-2 font-mono tabular-nums">
                  <span
                    className={`rounded border px-1.5 py-0.5 text-[10.5px] font-medium ${
                      httpResp.status < 300
                        ? "border-ok/30 bg-ok/10 text-ok"
                        : httpResp.status < 400
                          ? "border-warn/30 bg-warn/10 text-warn"
                          : "border-danger/30 bg-danger/10 text-danger"
                    }`}
                  >
                    {httpResp.status} {httpResp.statusText}
                  </span>
                  <span className="text-weak">
                    {httpResp.timing.totalMs}ms · {formatByteSize(httpResp.sizeBytes)}
                  </span>
                  {respTab !== "headers" && (
                    <button
                      type="button"
                      aria-pressed={respWrap}
                      onClick={() => setRespWrap((w) => !w)}
                      className={`ui-icon-btn ui-icon-btn-sm ${respWrap ? "text-neutral-100" : "text-weak"}`}
                      title={t("httpWb.wordWrap")}
                    >
                      <WrapText size={11} aria-hidden="true" />
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => {
                      const out = respTab === "raw" ? httpResp.body : formattedHttpBody || httpResp.body;
                      void navigator.clipboard?.writeText(out);
                      pushToast("success", t("httpWb.copyResp"));
                    }}
                    className="ui-icon-btn ui-icon-btn-sm"
                    title={t("httpWb.copyResp")}
                  >
                    <Copy size={11} aria-hidden="true" />
                  </button>
                </div>
              )}
              {wsResp && <span className="font-mono tabular-nums text-ok">WS · {wsResp.totalMs}ms</span>}
              {grpcResp && (
                <span className={`font-mono tabular-nums ${grpcResp.ok ? "text-ok" : "text-danger"}`}>
                  gRPC · {grpcResp.elapsedMs}ms
                </span>
              )}
            </div>

            {error && (
              <div
                role="alert"
                className="max-h-40 overflow-auto break-words border-b border-danger/30 bg-danger/10 px-3.5 py-2 text-xs text-danger"
              >
                {error}
              </div>
            )}

            <div className="min-h-0 flex-1 overflow-auto p-3.5">
              {httpResp ? (
                respTab === "headers" ? (
                  <div className="divide-y divide-edge/50 rounded-lg border border-edge bg-panel/60 font-mono text-[11px]">
                    {httpResp.headers.map((h, i) => (
                      <div key={`${h.key}-${i}`} className="grid grid-cols-[180px_1fr] gap-3 px-3 py-1.5">
                        <span className="truncate text-weak">{h.key}</span>
                        <span className="break-all text-neutral-100">{h.value}</span>
                      </div>
                    ))}
                  </div>
                ) : respTab === "pretty" && respIsJson ? (
                  <JsonCodeView text={formattedHttpBody || "(empty body)"} wrap={respWrap} />
                ) : (
                  <pre
                    className={`${
                      respWrap ? "whitespace-pre-wrap break-all" : "whitespace-pre"
                    } font-mono text-[11.5px] leading-relaxed text-neutral-200 select-text`}
                  >
                    {(respTab === "raw" ? httpResp.body : formattedHttpBody) || "(empty body)"}
                  </pre>
                )
              ) : wsResp ? (
                <div className="space-y-1.5 font-mono text-[11px]">
                  {wsResp.frames.map((f, idx) => (
                    <div key={idx} className="ui-card px-2.5 py-1.5">
                      <span
                        className={`mr-2 uppercase ${
                          f.direction === "sent"
                            ? "text-neutral-300"
                            : f.direction === "recv"
                              ? "text-ok"
                              : "text-weak"
                        }`}
                      >
                        [{f.direction} +{f.elapsedMs}ms]
                      </span>
                      <span className="break-all text-neutral-100">{f.payload}</span>
                    </div>
                  ))}
                </div>
              ) : grpcResp ? (
                isLikelyJson(grpcResp.output) ? (
                  <JsonCodeView
                    text={
                      formatJsonText(grpcResp.output).ok
                        ? (formatJsonText(grpcResp.output) as { ok: true; text: string }).text
                        : grpcResp.output
                    }
                    wrap={respWrap}
                  />
                ) : (
                  <pre className="whitespace-pre-wrap break-all font-mono text-[11.5px] leading-relaxed text-neutral-200 select-text">
                    {grpcResp.output || "(empty output)"}
                  </pre>
                )
              ) : (
                !error && (
                  <div
                    className="flex h-full flex-col items-center justify-center gap-2 text-center"
                    role="status"
                  >
                    <div className="flex h-10 w-10 items-center justify-center rounded-xl border border-edge bg-panel text-weak">
                      <Braces size={18} aria-hidden="true" />
                    </div>
                    <p className="text-xs font-medium text-neutral-300">
                      {sending ? t("httpWb.sending") : t("httpWb.responseHint")}
                    </p>
                  </div>
                )
              )}
            </div>
          </div>
        </div>
      </div>

      {deleteTarget && (
        <ConfirmDialog
          title={t("httpWb.deleteRequest")}
          message={deleteTarget.name}
          onCancel={() => setDeleteTarget(null)}
          onConfirm={() => void deleteSavedRequest(deleteTarget)}
        />
      )}
      {curlModal && (
        <HttpCurlImportModal
          title={t("httpWb.importCurl")}
          cancelLabel={t("common.cancel")}
          closeLabel={t("common.close")}
          draft={curlDraft}
          onChangeDraft={setCurlDraft}
          onImport={() => void importCurl()}
          onClose={() => {
            curlSeqRef.current += 1;
            setCurlModal(false);
          }}
        />
      )}
    </div>
  );
}
