import { tr } from "./i18n";

export type BastionRecipeId =
  | "linux-perf"
  | "mysql-diag"
  | "redis-diag"
  | "jvm-diag"
  | "docker-diag"
  | "kube-diag";

export type BastionRecipeParamKey = "host" | "port" | "user" | "container" | "pid" | "namespace";

export interface BastionRecipeParams {
  host?: string;
  port?: string | number;
  user?: string;
  container?: string;
  pid?: string | number;
  namespace?: string;
}

export interface SanitizedBastionParams {
  host?: string;
  port?: string;
  user?: string;
  container?: string;
  pid?: string;
  namespace?: string;
}

export interface BastionRecipeMeta {
  id: BastionRecipeId;
  labelKey: string;
  descKey: string;
  params: readonly BastionRecipeParamKey[];
}

export interface BastionEvidenceSection {
  name: string;
  content: string;
  lineCount: number;
}

export interface BastionEvidenceBundle {
  recipeId: BastionRecipeId;
  rawBody: string;
  redactedBody: string;
  sections: BastionEvidenceSection[];
  lineCount: number;
  redactedCount: number;
}

export const BASTION_EVIDENCE_START_PREFIX = "===CONCH_EVIDENCE_V1:";
export const BASTION_EVIDENCE_END_MARKER = "===END_CONCH_EVIDENCE_V1===";

export const BASTION_RECIPES: readonly BastionRecipeMeta[] = [
  {
    id: "linux-perf",
    labelKey: "bastion.recipe.linuxPerf",
    descKey: "bastion.recipe.linuxPerfDesc",
    params: [],
  },
  {
    id: "mysql-diag",
    labelKey: "bastion.recipe.mysqlDiag",
    descKey: "bastion.recipe.mysqlDiagDesc",
    params: ["host", "port", "user", "container"],
  },
  {
    id: "redis-diag",
    labelKey: "bastion.recipe.redisDiag",
    descKey: "bastion.recipe.redisDiagDesc",
    params: ["host", "port", "container"],
  },
  {
    id: "jvm-diag",
    labelKey: "bastion.recipe.jvmDiag",
    descKey: "bastion.recipe.jvmDiagDesc",
    params: ["pid"],
  },
  {
    id: "docker-diag",
    labelKey: "bastion.recipe.dockerDiag",
    descKey: "bastion.recipe.dockerDiagDesc",
    params: ["container"],
  },
  {
    id: "kube-diag",
    labelKey: "bastion.recipe.kubeDiag",
    descKey: "bastion.recipe.kubeDiagDesc",
    params: ["namespace"],
  },
] as const;

const RECIPE_MAP = new Map<BastionRecipeId, BastionRecipeMeta>(
  BASTION_RECIPES.map((recipe) => [recipe.id, recipe]),
);

const HOST_RE = /^[a-zA-Z0-9:][a-zA-Z0-9.:_-]{0,127}$/;
const PORT_RE = /^[1-9][0-9]{0,4}$/;
const USER_RE = /^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,63}$/;
const CONTAINER_RE = /^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,127}$/;
const NAMESPACE_RE = /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,62}$/;
const PID_RE = /^[1-9][0-9]{0,6}$/;

/** POSIX ERE inline redaction pipeline compatible with GNU, BusyBox, and BSD sed. */
const INLINE_SED_REDACTION =
  "sed -E 's/((password|passwd|token|secret|api_key|PASSWORD|PASSWD|TOKEN|SECRET|API_KEY)[\"'\\'']?[[:space:]]*[:=][[:space:]]*[\"'\\'']?)[^[:space:]\"'\\'',;}]+/\\1[REDACTED]/g; s/((Authorization|authorization):[[:space:]]*(Bearer|bearer)[[:space:]]+)[^[:space:]\"'\\'',;}]+/\\1[REDACTED]/g'";

export function getBastionRecipeMeta(recipeId: BastionRecipeId): BastionRecipeMeta {
  return RECIPE_MAP.get(recipeId) ?? BASTION_RECIPES[0];
}

export function isBastionRecipeId(value: string): value is BastionRecipeId {
  return RECIPE_MAP.has(value as BastionRecipeId);
}

/**
 * Strictly validate an optional parameter against an allowlist.
 * Returns `undefined` for empty or unsafe values (blocks shell metacharacters & leading `-` flag injection).
 */
export function sanitizeBastionParam(key: BastionRecipeParamKey, raw?: string | number): string | undefined {
  if (raw === undefined || raw === null) return undefined;
  const trimmed = String(raw).trim();
  if (!trimmed) return undefined;
  switch (key) {
    case "host":
      return HOST_RE.test(trimmed) ? trimmed : undefined;
    case "port": {
      if (!PORT_RE.test(trimmed)) return undefined;
      const num = Number(trimmed);
      return num >= 1 && num <= 65535 ? trimmed : undefined;
    }
    case "user":
      return USER_RE.test(trimmed) ? trimmed : undefined;
    case "container":
      return CONTAINER_RE.test(trimmed) ? trimmed : undefined;
    case "namespace":
      return NAMESPACE_RE.test(trimmed) ? trimmed : undefined;
    case "pid":
      return PID_RE.test(trimmed) ? trimmed : undefined;
  }
}

export function sanitizeBastionParams(params?: BastionRecipeParams): SanitizedBastionParams {
  if (!params) return {};
  return {
    host: sanitizeBastionParam("host", params.host),
    port: sanitizeBastionParam("port", params.port),
    user: sanitizeBastionParam("user", params.user),
    container: sanitizeBastionParam("container", params.container),
    pid: sanitizeBastionParam("pid", params.pid),
    namespace: sanitizeBastionParam("namespace", params.namespace),
  };
}

/** Returns true if any non-empty user parameter was rejected by strict allowlist sanitization. */
export function hasRejectedBastionParams(recipeId: BastionRecipeId, params?: BastionRecipeParams): boolean {
  if (!params) return false;
  const meta = getBastionRecipeMeta(recipeId);
  return meta.params.some((key) => {
    const raw = params[key];
    if (raw === undefined || raw === null) return false;
    const trimmed = String(raw).trim();
    return trimmed.length > 0 && sanitizeBastionParam(key, trimmed) === undefined;
  });
}

function shSingleQuote(value: string): string {
  return `'${value.replace(/'/g, "'\\''")}'`;
}

function wrapEvidenceCommand(recipeId: BastionRecipeId, body: string): string {
  const startMarker = `${BASTION_EVIDENCE_START_PREFIX}${recipeId}===`;
  return `printf '%s\\n' ${shSingleQuote(startMarker)}; ( ${body} ) 2>&1 | ${INLINE_SED_REDACTION}; printf '%s\\n' ${shSingleQuote(BASTION_EVIDENCE_END_MARKER)}`;
}

/**
 * Build a single-line, zero-external-dependency POSIX read-only diagnostic command
 * wrapped in `===CONCH_EVIDENCE_V1:<recipeId>===` ... `===END_CONCH_EVIDENCE_V1===`
 * with inline `sed` redaction so secrets are scrubbed before leaving the Web Bastion.
 */
export function buildBastionCommand(recipeId: BastionRecipeId, params?: BastionRecipeParams): string {
  const safe = sanitizeBastionParams(params);

  switch (recipeId) {
    case "linux-perf": {
      const body = [
        "echo '--- system ---'; uname -a; uptime",
        "echo '--- memory ---'; free -m || true",
        "echo '--- disk ---'; df -h || true",
        "echo '--- top-cpu ---'; ps -eo pid,ppid,%cpu,%mem,stat,comm --sort=-%cpu 2>/dev/null | head -n 9 || ps aux | head -n 9 || true",
        "echo '--- top-mem ---'; ps -eo pid,ppid,%cpu,%mem,stat,comm --sort=-%mem 2>/dev/null | head -n 9 || true",
        "echo '--- network ---'; (ss -s; ss -tulpn 2>/dev/null | head -n 25) 2>/dev/null || netstat -tulpn 2>/dev/null | head -n 25 || true",
        "echo '--- kernel-oom ---'; (dmesg -T 2>/dev/null || dmesg 2>/dev/null) | grep -Ei 'oom|out of memory|segfault|i/o error|panic' | tail -n 25 || true",
      ].join("; ");
      return wrapEvidenceCommand(recipeId, body);
    }

    case "mysql-diag": {
      const cliParts = safe.container
        ? ["docker", "exec", shSingleQuote(safe.container), "mysql"]
        : ["mysql"];
      if (safe.host) cliParts.push("-h", shSingleQuote(safe.host));
      if (safe.port) cliParts.push("-P", shSingleQuote(safe.port));
      if (safe.user) cliParts.push("-u", shSingleQuote(safe.user));
      const cli = cliParts.join(" ");
      const body = [
        `echo '--- processlist ---'; ${cli} -e "SHOW FULL PROCESSLIST;" | head -n 60 || true`,
        `echo '--- threads-status ---'; ${cli} -e "SHOW GLOBAL STATUS LIKE 'Threads_%'; SHOW GLOBAL STATUS LIKE 'Slow_queries'; SHOW GLOBAL STATUS LIKE 'Aborted_%';" || true`,
        `echo '--- slow-query-vars ---'; ${cli} -e "SHOW VARIABLES LIKE 'slow_query%'; SHOW VARIABLES LIKE 'long_query_time'; SHOW VARIABLES LIKE 'max_connections';" || true`,
        `echo '--- innodb-status ---'; ${cli} -e "SHOW ENGINE INNODB STATUS\\\\G" | tail -n 80 || true`,
      ].join("; ");
      return wrapEvidenceCommand(recipeId, body);
    }

    case "redis-diag": {
      const cliParts = safe.container
        ? ["docker", "exec", shSingleQuote(safe.container), "redis-cli"]
        : ["redis-cli"];
      if (safe.host) cliParts.push("-h", shSingleQuote(safe.host));
      if (safe.port) cliParts.push("-p", shSingleQuote(safe.port));
      const cli = cliParts.join(" ");
      const body = [
        `echo '--- info-memory ---'; ${cli} INFO memory | head -n 45 || true`,
        `echo '--- info-stats ---'; ${cli} INFO stats | head -n 45 || true`,
        `echo '--- info-clients ---'; ${cli} INFO clients | head -n 30 || true`,
        `echo '--- slowlog ---'; ${cli} SLOWLOG GET 15 | head -n 60 || true`,
        `echo '--- latency ---'; ${cli} LATENCY LATEST | head -n 30 || true`,
      ].join("; ");
      return wrapEvidenceCommand(recipeId, body);
    }

    case "jvm-diag": {
      const pidInit = safe.pid
        ? `P=${shSingleQuote(safe.pid)}`
        : `P=$(jps -l 2>/dev/null | awk '$2!="sun.tools.jps.Jps" && $2!="jdk.jcmd/sun.tools.jps.Jps"{print $1; exit}')`;
      const body = [
        pidInit,
        "echo '--- jps ---'; jps -lv | head -n 20 || true",
        `echo '--- gcutil ---'; if [ -n "$P" ]; then jstat -gcutil "$P" 1000 3 || true; else echo 'no_jvm_pid'; fi`,
        `echo '--- top-threads ---'; if [ -n "$P" ]; then ps -L -p "$P" -o pid,tid,%cpu,%mem,stat,comm --sort=-%cpu 2>/dev/null | head -n 16 || ps -p "$P" -o pid,%cpu,%mem,stat,comm 2>/dev/null || true; fi`,
        `echo '--- thread-blocks ---'; if [ -n "$P" ]; then jstack "$P" | grep -E 'BLOCKED|deadlock|waiting to lock' -A 4 | head -n 80 || true; fi`,
      ].join("; ");
      return wrapEvidenceCommand(recipeId, body);
    }

    case "docker-diag": {
      const logsCmd = safe.container
        ? `docker logs --tail 100 ${shSingleQuote(safe.container)} || true`
        : `for c in $(docker ps -a --filter 'status=exited' --filter 'status=restarting' -q 2>/dev/null | head -n 2); do echo "[container:$c]"; docker logs --tail 100 "$c" || true; done`;
      const body = [
        "echo '--- containers ---'; docker ps -a --format 'table {{.ID}}\\t{{.Names}}\\t{{.Status}}\\t{{.RunningFor}}' | head -n 40 || true",
        "echo '--- stats ---'; docker stats --no-stream --format 'table {{.Name}}\\t{{.CPUPerc}}\\t{{.MemUsage}}\\t{{.MemPerc}}\\t{{.PIDs}}' | head -n 30 || true",
        `echo '--- logs ---'; ${logsCmd}`,
      ].join("; ");
      return wrapEvidenceCommand(recipeId, body);
    }

    case "kube-diag": {
      const nsFlag = safe.namespace ? `-n ${shSingleQuote(safe.namespace)}` : "--all-namespaces";
      const logsCmd = safe.namespace
        ? `for p in $(kubectl get pods -n ${shSingleQuote(safe.namespace)} --no-headers 2>/dev/null | awk '$3 ~ /CrashLoopBackOff|Error|OOMKilled|ImagePullBackOff/ {print $1}' | head -n 3); do echo "[pod:$p]"; kubectl logs -n ${shSingleQuote(safe.namespace)} "$p" --tail=60 || true; done`
        : `kubectl get pods --all-namespaces --no-headers 2>/dev/null | awk '$4 ~ /CrashLoopBackOff|Error|OOMKilled|ImagePullBackOff/ {print $1, $2}' | head -n 3 | while read -r ns pod; do echo "[pod:$ns/$pod]"; kubectl logs -n "$ns" "$pod" --tail=60 || true; done`;
      const body = [
        "echo '--- nodes ---'; kubectl get nodes -o wide | head -n 40 || true",
        `echo '--- abnormal-pods ---'; kubectl get pods ${nsFlag} --field-selector=status.phase!=Running,status.phase!=Succeeded | head -n 50 || true`,
        `echo '--- warning-events ---'; kubectl get events ${nsFlag} --field-selector=type=Warning --sort-by=.lastTimestamp | tail -n 40 || true`,
        `echo '--- crash-logs ---'; ${logsCmd}`,
      ].join("; ");
      return wrapEvidenceCommand(recipeId, body);
    }
  }
}

const KV_SECRET_KEYS =
  "(?:[A-Z0-9_-]*[_-])?(?:password|passwd|pwd|secret|token|api[_-]?key|apikey|access[_-]?key|access[_-]?token|auth[_-]?token|refresh[_-]?token|private[_-]?key|client[_-]?secret|client-key-data|db_pass)";

const DOUBLE_QUOTED_KV_RE = new RegExp(
  `(["']?\\b${KV_SECRET_KEYS}\\b["']?\\s*[:=]\\s*")((?:[^"\\\\]|\\\\.)+)(")`,
  "gi",
);
const SINGLE_QUOTED_KV_RE = new RegExp(
  `(["']?\\b${KV_SECRET_KEYS}\\b["']?\\s*[:=]\\s*')((?:[^'\\\\]|\\\\.)+)(')`,
  "gi",
);
const UNQUOTED_KV_RE = new RegExp(
  `(["']?\\b${KV_SECRET_KEYS}\\b["']?\\s*[:=]\\s*)(\\[REDACTED(?::[A-Z_]+)?\\]|[^\\s"'\`,;}\\]\\n]+)`,
  "gi",
);

function isAlreadyRedacted(value: string): boolean {
  return /^\[REDACTED(?::[A-Z_]+)?\]$/i.test(value.trim());
}

/**
 * Client-side defense-in-depth redaction for pasted diagnostic evidence:
 * masks PEM private keys, Authorization / standalone Bearer tokens, JWTs,
 * AWS/provider API keys, URL credentials, and sensitive KV pairs.
 */
export function redactEvidenceText(text: string): string {
  if (!text) return text;
  return text
    .replace(
      /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g,
      "[REDACTED:PRIVATE_KEY]",
    )
    .replace(/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*/g, "[REDACTED:PRIVATE_KEY]")
    .replace(
      /(["']?authorization["']?\s*[:=]\s*["']?(?:bearer|basic|token)\s+)(\[REDACTED(?::[A-Z_]+)?\]|[^\s"',;}\]]+)/gi,
      (_m, prefix: string, val: string) => (isAlreadyRedacted(val) ? _m : `${prefix}[REDACTED]`),
    )
    .replace(/(\bBearer\s+)([A-Za-z0-9._~+/=-]{6,})/gi, (_m, prefix: string, val: string) =>
      isAlreadyRedacted(val) ? _m : `${prefix}[REDACTED]`,
    )
    .replace(/\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/g, "[REDACTED:JWT]")
    .replace(/\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/g, "[REDACTED:AWS_KEY]")
    .replace(
      /\b(?:sk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{20,}|(?:ghp|gho|ghu|ghs|ghr|github_pat)_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{20,}|xox[baprs]-[A-Za-z0-9-]{10,})\b/g,
      "[REDACTED:API_KEY]",
    )
    .replace(/([a-zA-Z][a-zA-Z0-9+.-]{1,15}:\/\/[^:/\s@"']{1,64}:)([^@\s/'"]{2,})(@)/g, "$1[REDACTED]$3")
    .replace(DOUBLE_QUOTED_KV_RE, (_m, prefix: string, val: string, quote: string) =>
      isAlreadyRedacted(val) ? _m : `${prefix}[REDACTED]${quote}`,
    )
    .replace(SINGLE_QUOTED_KV_RE, (_m, prefix: string, val: string, quote: string) =>
      isAlreadyRedacted(val) ? _m : `${prefix}[REDACTED]${quote}`,
    )
    .replace(UNQUOTED_KV_RE, (_m, prefix: string, val: string) =>
      isAlreadyRedacted(val) ? _m : `${prefix}[REDACTED]`,
    );
}

const EVIDENCE_BLOCK_RE = /===CONCH_EVIDENCE_V1:([a-z0-9-]+)===([\s\S]*?)===END_CONCH_EVIDENCE_V1===/;
const SECTION_HEADER_RE = /^---\s*([a-zA-Z0-9._ -]+?)\s*---$/;

function countRedactionMarkers(text: string): number {
  return (text.match(/\[REDACTED(?::[A-Z_]+)?\]/g) ?? []).length;
}

function parseEvidenceSections(body: string): BastionEvidenceSection[] {
  if (!body.trim()) return [];
  const lines = body.split(/\r?\n/);
  const sections: BastionEvidenceSection[] = [];
  let currentName: string | null = null;
  let buffer: string[] = [];

  const flush = () => {
    if (currentName === null && buffer.every((line) => !line.trim())) {
      buffer = [];
      return;
    }
    const content = buffer.join("\n").trim();
    sections.push({
      name: currentName ?? "output",
      content,
      lineCount: content ? content.split(/\r?\n/).length : 0,
    });
    buffer = [];
  };

  for (const line of lines) {
    const header = line.match(SECTION_HEADER_RE);
    if (header) {
      if (currentName !== null || buffer.some((l) => l.trim().length > 0)) {
        flush();
      }
      currentName = header[1].trim();
    } else {
      buffer.push(line);
    }
  }
  if (currentName !== null || buffer.some((l) => l.trim().length > 0)) {
    flush();
  }
  return sections;
}

/**
 * Detect a `===CONCH_EVIDENCE_V1:<recipe>=== ... ===END_CONCH_EVIDENCE_V1===` bundle
 * inside pasted text, parse sections, count lines, and apply client-side redaction.
 */
export function detectBastionEvidence(text: string): BastionEvidenceBundle | null {
  if (!text) return null;
  const match = text.match(EVIDENCE_BLOCK_RE);
  if (!match) return null;
  const recipeRaw = match[1];
  if (!isBastionRecipeId(recipeRaw)) return null;

  const rawBody = match[2].replace(/^\r?\n/, "").replace(/\r?\n$/, "");
  const redactedBody = redactEvidenceText(rawBody);
  const sections = parseEvidenceSections(redactedBody);
  const lineCount = redactedBody.trim() ? redactedBody.split(/\r?\n/).length : 0;
  const redactedCount = Math.max(
    countRedactionMarkers(redactedBody),
    countRedactionMarkers(redactedBody) - countRedactionMarkers(rawBody),
  );

  return {
    recipeId: recipeRaw,
    rawBody,
    redactedBody,
    sections,
    lineCount,
    redactedCount,
  };
}

/**
 * Wrap raw unframed terminal output with `===CONCH_EVIDENCE_V1:<recipeId>===` boundaries
 * and parse/redact it into a `BastionEvidenceBundle`.
 */
export function parseOrWrapBastionEvidence(
  text: string,
  fallbackRecipeId: BastionRecipeId,
): BastionEvidenceBundle | null {
  const existing = detectBastionEvidence(text);
  if (existing) return existing;
  const trimmed = text.trim();
  if (!trimmed) return null;
  const wrapped = `${BASTION_EVIDENCE_START_PREFIX}${fallbackRecipeId}===\n${trimmed}\n${BASTION_EVIDENCE_END_MARKER}`;
  return detectBastionEvidence(wrapped);
}

/**
 * Format a detected/redacted evidence bundle into a clean, structured Agent prompt.
 * Keeps the redacted evidence envelope intact inside the fenced block so downstream
 * UI badges and follow-up parsers continue to recognize it reliably.
 */
export function formatEvidenceForAgent(
  bundle: BastionEvidenceBundle,
  userQuestion = "",
  en = false,
  maxChars = 7600,
): string {
  const meta = getBastionRecipeMeta(bundle.recipeId);
  const recipeLabel = tr(en, meta.labelKey);
  const header = tr(en, "bastion.promptHeader", {
    recipe: recipeLabel,
    lines: bundle.lineCount,
  });
  const sectionNames = bundle.sections.map((s) => s.name).join(", ");
  const sectionsLine = sectionNames ? tr(en, "bastion.promptSections", { sections: sectionNames }) : "";
  const contextNote = tr(en, "bastion.promptContextNote");
  const trimmedQuestion = userQuestion.trim();
  const questionBlock = trimmedQuestion ? `${tr(en, "bastion.promptQuestionLabel")} ${trimmedQuestion}` : "";

  const startMarker = `${BASTION_EVIDENCE_START_PREFIX}${bundle.recipeId}===`;
  const prefixLines = [header, sectionsLine, contextNote, questionBlock].filter(Boolean);
  const prefix = `${prefixLines.join("\n")}\n\n\`\`\`text\n${startMarker}\n`;
  const suffix = `\n${BASTION_EVIDENCE_END_MARKER}\n\`\`\``;

  const available = Math.max(200, maxChars - prefix.length - suffix.length);
  let body = bundle.redactedBody;
  if (body.length > available) {
    const truncatedNotice = `\n${tr(en, "bastion.promptTruncated")}`;
    const sliceLen = Math.max(80, available - truncatedNotice.length);
    body = `${body.slice(0, sliceLen)}${truncatedNotice}`;
  }

  return `${prefix}${body}${suffix}`;
}
