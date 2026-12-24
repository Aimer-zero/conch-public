import type { ComboboxOption } from "../components/Combobox";

export const HTTP_HEADER_NAME_OPTIONS: ComboboxOption[] = [
  { value: "Accept", hint: "MIME" },
  { value: "Content-Type", hint: "Body MIME" },
  { value: "Authorization", hint: "Bearer / Basic" },
  { value: "Cache-Control", hint: "Cache" },
  { value: "User-Agent", hint: "Client" },
  { value: "X-Api-Key", hint: "API Key" },
  { value: "X-Request-Id", hint: "Trace" },
  { value: "X-Correlation-Id", hint: "Trace" },
  { value: "Accept-Encoding", hint: "Compression" },
  { value: "Accept-Language", hint: "Locale" },
  { value: "X-Forwarded-For", hint: "Proxy IP" },
  { value: "X-Forwarded-Proto", hint: "http / https" },
  { value: "Origin", hint: "CORS" },
  { value: "Referer", hint: "Source URL" },
  { value: "Cookie", hint: "Session" },
  { value: "If-None-Match", hint: "ETag" },
  { value: "Connection", hint: "Keep-Alive" },
  { value: "Pragma", hint: "Cache" },
  { value: "X-Requested-With", hint: "AJAX" },
  { value: "Host", hint: "Virtual Host" },
];

export const GRPC_HEADER_NAME_OPTIONS: ComboboxOption[] = [
  { value: "authorization", hint: "Bearer token" },
  { value: "x-request-id", hint: "Trace" },
  { value: "x-api-key", hint: "API Key" },
  { value: "grpc-timeout", hint: "Deadline" },
  { value: "x-tenant-id", hint: "Tenant" },
  { value: "x-trace-id", hint: "Trace" },
  { value: "content-type", hint: "application/grpc" },
  { value: "user-agent", hint: "Client" },
];

const HEADER_VALUE_PRESETS: Record<string, ComboboxOption[]> = {
  accept: [
    { value: "application/json" },
    { value: "*/*" },
    { value: "text/plain" },
    { value: "text/html" },
    { value: "text/event-stream", hint: "SSE" },
    { value: "application/xml" },
    { value: "application/octet-stream" },
    { value: "application/grpc" },
  ],
  "content-type": [
    { value: "application/json" },
    { value: "application/json; charset=utf-8" },
    { value: "application/x-www-form-urlencoded" },
    { value: "multipart/form-data" },
    { value: "text/plain; charset=utf-8" },
    { value: "application/xml" },
    { value: "application/octet-stream" },
    { value: "application/grpc" },
  ],
  authorization: [
    { value: "Bearer ", hint: "JWT / OAuth2" },
    { value: "Basic ", hint: "Base64 user:pass" },
    { value: "ApiKey ", hint: "Key" },
    { value: "Token ", hint: "Token" },
  ],
  "cache-control": [
    { value: "no-cache" },
    { value: "no-store" },
    { value: "max-age=0" },
    { value: "max-age=3600" },
    { value: "must-revalidate" },
    { value: "private" },
  ],
  "accept-encoding": [
    { value: "gzip, deflate, br" },
    { value: "gzip, deflate" },
    { value: "gzip" },
    { value: "identity" },
  ],
  "accept-language": [{ value: "zh-CN,zh;q=0.9,en;q=0.8" }, { value: "en-US,en;q=0.9" }, { value: "*" }],
  connection: [{ value: "keep-alive" }, { value: "close" }, { value: "Upgrade" }],
  "user-agent": [{ value: "Conch/3.0.0" }, { value: "curl/8.7.1" }, { value: "Mozilla/5.0" }],
  pragma: [{ value: "no-cache" }],
  "x-requested-with": [{ value: "XMLHttpRequest" }],
  "x-forwarded-proto": [{ value: "https" }, { value: "http" }],
  "grpc-timeout": [{ value: "5S" }, { value: "10S" }, { value: "30S" }, { value: "500m" }],
};

const FALLBACK_VALUE_OPTIONS: ComboboxOption[] = [
  { value: "application/json" },
  { value: "text/plain" },
  { value: "no-cache" },
  { value: "true" },
  { value: "false" },
];

export function getHeaderNameOptions(protocol: "http" | "ws" | "grpc"): ComboboxOption[] {
  return protocol === "grpc" ? GRPC_HEADER_NAME_OPTIONS : HTTP_HEADER_NAME_OPTIONS;
}

export function getHeaderValueOptions(headerName: string): ComboboxOption[] {
  const normalized = headerName.trim().toLowerCase();
  if (!normalized) return FALLBACK_VALUE_OPTIONS;
  return HEADER_VALUE_PRESETS[normalized] ?? FALLBACK_VALUE_OPTIONS;
}

export function getDefaultHeaderValue(headerName: string): string | null {
  const normalized = headerName.trim().toLowerCase();
  const list = HEADER_VALUE_PRESETS[normalized];
  if (!list || list.length === 0) return null;
  return list[0].value;
}
