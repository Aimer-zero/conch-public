/**
 * Redacts sensitive tokens/credentials from HTTP/infra excerpts before sending or prefilling into AI chat.
 */
const SENSITIVE_KEY_GROUP =
  "(?:authorization|proxy-authorization|cookie|set-cookie|x-api-key|api[-_]?key|access[-_]?token|refresh[-_]?token|id[-_]?token|token|secret|password|passwd|pwd|private[-_]?key)";

const SECRET_PATTERNS: [RegExp, string][] = [
  // Quoted JSON / YAML / key-value secrets (redacts full string value including spaces & escaped quotes)
  [new RegExp(`(["']?${SENSITIVE_KEY_GROUP}["']?\\s*[:=]\\s*)"(?:\\\\.|[^"\\\\])*"`, "gi"), '$1"[REDACTED]"'],
  [new RegExp(`(["']?${SENSITIVE_KEY_GROUP}["']?\\s*[:=]\\s*)'(?:\\\\.|[^'\\\\])*'`, "gi"), "$1'[REDACTED]'"],
  // Bearer / Basic / Token headers
  [/\b(Bearer|Basic|Token)\s+[A-Za-z0-9._~+/=-]{6,}/gi, "$1 [REDACTED]"],
  // Standalone JWTs (header.payload.signature)
  [/\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\b/g, "[REDACTED]"],
  // Unquoted key-value secrets: password=..., api_key: ...
  [new RegExp(`(["']?${SENSITIVE_KEY_GROUP}["']?\\s*[:=]\\s*)([^\\s"',;}\\r\\n]{4,})`, "gi"), "$1[REDACTED]"],
  // URL query parameter secrets
  [
    /([?&](?:token|access_token|api_key|apikey|key|secret|password|auth|sig|signature)=)([^&\s#]+)/gi,
    "$1[REDACTED]",
  ],
];

export function redactSensitiveText(input: string): string {
  let out = input;
  for (const [pattern, replacement] of SECRET_PATTERNS) {
    out = out.replace(pattern, replacement);
  }
  return out;
}

export function sanitizeUrlForAi(rawUrl: string): string {
  const trimmed = rawUrl.trim();
  if (!trimmed) return "";
  try {
    const parsed = new URL(trimmed);
    if (parsed.username || parsed.password) {
      parsed.username = parsed.username ? "[REDACTED]" : "";
      parsed.password = parsed.password ? "[REDACTED]" : "";
    }
    for (const [k] of parsed.searchParams.entries()) {
      if (/(token|key|secret|password|auth|sig|credential)/i.test(k)) {
        parsed.searchParams.set(k, "[REDACTED]");
      }
    }
    return parsed.toString();
  } catch {
    return redactSensitiveText(trimmed);
  }
}
