export type ConfigLang =
  | "nginx"
  | "yaml"
  | "toml"
  | "json"
  | "ini"
  | "dockerfile"
  | "shell"
  | "sql"
  | "python"
  | "javascript"
  | "typescript"
  | "rust"
  | "go"
  | "xml"
  | "css"
  | "markdown"
  | "plain";

export type TokenKind = "comment" | "string" | "key" | "keyword" | "number" | "operator" | "plain";

export interface HighlightToken {
  kind: TokenKind;
  cls: string;
  text: string;
}

export const LANGUAGE_LABELS: Record<ConfigLang, string> = {
  nginx: "NGINX",
  yaml: "YAML",
  toml: "TOML",
  json: "JSON",
  ini: "INI",
  dockerfile: "DOCKER",
  shell: "SHELL",
  sql: "SQL",
  python: "PY",
  javascript: "JS",
  typescript: "TS",
  rust: "RUST",
  go: "GO",
  xml: "HTML/XML",
  css: "CSS",
  markdown: "MD",
  plain: "TEXT",
};

const TOKEN_CLS: Record<TokenKind, string> = {
  comment: "re-tok-comment text-neutral-500 italic",
  string: "re-tok-string text-emerald-300",
  key: "re-tok-key text-sky-300",
  keyword: "re-tok-keyword text-violet-300",
  number: "re-tok-number text-amber-300",
  operator: "re-tok-operator text-neutral-400",
  plain: "re-tok-plain text-neutral-200",
};

function tok(kind: TokenKind, text: string): HighlightToken {
  return { kind, cls: TOKEN_CLS[kind], text };
}

function pushMerged(out: HighlightToken[], kind: TokenKind, text: string) {
  if (!text) return;
  const last = out[out.length - 1];
  if (last && last.kind === kind) {
    last.text += text;
  } else {
    out.push(tok(kind, text));
  }
}

export function detectConfigLanguage(path: string): ConfigLang {
  const lower = path.toLowerCase();
  const base = lower.split("/").pop() ?? lower;

  if (
    base === "dockerfile" ||
    base.startsWith("dockerfile.") ||
    base.endsWith(".dockerfile") ||
    base === "containerfile"
  ) {
    return "dockerfile";
  }
  if (base === "nginx.conf" || base.endsWith(".conf")) {
    return "nginx";
  }
  if (base.endsWith(".yaml") || base.endsWith(".yml")) return "yaml";
  if (base.endsWith(".toml")) return "toml";
  if (base.endsWith(".json") || base.endsWith(".jsonc")) return "json";
  if (
    base.endsWith(".service") ||
    base.endsWith(".timer") ||
    base.endsWith(".socket") ||
    base.endsWith(".mount") ||
    base.endsWith(".target") ||
    base.endsWith(".ini") ||
    base.endsWith(".cfg") ||
    base.endsWith(".cnf") ||
    base.endsWith(".properties") ||
    base === ".env" ||
    base.startsWith(".env.") ||
    base.endsWith(".env")
  ) {
    return "ini";
  }
  if (
    base.endsWith(".sh") ||
    base.endsWith(".bash") ||
    base.endsWith(".zsh") ||
    base.endsWith(".ksh") ||
    base === ".bashrc" ||
    base === ".zshrc" ||
    base === ".bash_profile" ||
    base === ".profile"
  ) {
    return "shell";
  }
  if (base.endsWith(".sql")) return "sql";
  if (base.endsWith(".py") || base.endsWith(".pyw") || base.endsWith(".pyi")) return "python";
  if (base.endsWith(".ts") || base.endsWith(".tsx") || base.endsWith(".mts") || base.endsWith(".cts")) {
    return "typescript";
  }
  if (base.endsWith(".js") || base.endsWith(".jsx") || base.endsWith(".mjs") || base.endsWith(".cjs")) {
    return "javascript";
  }
  if (base.endsWith(".rs")) return "rust";
  if (base.endsWith(".go")) return "go";
  if (
    base.endsWith(".xml") ||
    base.endsWith(".html") ||
    base.endsWith(".htm") ||
    base.endsWith(".svg") ||
    base.endsWith(".xhtml")
  ) {
    return "xml";
  }
  if (base.endsWith(".css") || base.endsWith(".scss") || base.endsWith(".less")) return "css";
  if (base.endsWith(".md") || base.endsWith(".markdown") || base.endsWith(".mdx")) {
    return "markdown";
  }
  if (lower.includes("/nginx/")) {
    return "nginx";
  }
  return "plain";
}

function scanQuoted(line: string, start: number, quote: string): number {
  let i = start + 1;
  while (i < line.length) {
    const ch = line[i];
    if (ch === "\\" && quote !== "'") {
      i += 2;
      continue;
    }
    if (ch === quote) return i + 1;
    i++;
  }
  return line.length;
}

function scanNumber(line: string, start: number): number {
  const slice = line.slice(start);
  const m =
    /^(?:0x[0-9a-fA-F_]+|0b[01_]+|0o[0-7_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?)(?:px|rem|em|vh|vw|%|ms|s|m|h|k|K|M|G)?/.exec(
      slice,
    );
  return m ? start + m[0].length : start;
}

interface CodeScanConfig {
  lineComment?: string;
  altLineComment?: string;
  blockComment?: boolean;
  keywords: Set<string>;
  caseInsensitiveKeywords?: boolean;
  quotes: string;
  variablePrefix?: string;
  decoratorPrefix?: string;
}

function scanCodeLine(line: string, cfg: CodeScanConfig): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;
  const n = line.length;
  while (i < n) {
    const ch = line[i];

    // Whitespace
    if (ch === " " || ch === "\t") {
      let j = i + 1;
      while (j < n && (line[j] === " " || line[j] === "\t")) j++;
      pushMerged(out, "plain", line.slice(i, j));
      i = j;
      continue;
    }

    // Line comments
    if (
      (cfg.lineComment && line.startsWith(cfg.lineComment, i)) ||
      (cfg.altLineComment && line.startsWith(cfg.altLineComment, i))
    ) {
      pushMerged(out, "comment", line.slice(i));
      break;
    }

    // Inline block comments /* ... */
    if (cfg.blockComment && ch === "/" && line[i + 1] === "*") {
      const end = line.indexOf("*/", i + 2);
      const stop = end >= 0 ? end + 2 : n;
      pushMerged(out, "comment", line.slice(i, stop));
      i = stop;
      continue;
    }

    // Quoted strings
    if (cfg.quotes.includes(ch)) {
      const stop = scanQuoted(line, i, ch);
      pushMerged(out, "string", line.slice(i, stop));
      i = stop;
      continue;
    }

    // Variable / attribute prefix ($var, @decorator)
    if (cfg.variablePrefix && ch === cfg.variablePrefix) {
      const m = /^\$(?:\{[^}]+\}|[A-Za-z_][A-Za-z0-9_]*|\d+|[@*?#$-])/.exec(line.slice(i));
      if (m) {
        pushMerged(out, "key", m[0]);
        i += m[0].length;
        continue;
      }
    }
    if (cfg.decoratorPrefix && ch === cfg.decoratorPrefix) {
      const m = /^@[A-Za-z_][A-Za-z0-9_.-]*/.exec(line.slice(i));
      if (m) {
        pushMerged(out, "key", m[0]);
        i += m[0].length;
        continue;
      }
    }

    // Numbers
    if (
      (ch >= "0" && ch <= "9") ||
      (ch === "-" &&
        i + 1 < n &&
        line[i + 1] >= "0" &&
        line[i + 1] <= "9" &&
        (i === 0 || /[\s(,=:[{+-]/.test(line[i - 1])))
    ) {
      const start = ch === "-" ? i + 1 : i;
      const stop = scanNumber(line, start);
      if (stop > start) {
        pushMerged(out, "number", line.slice(i, stop));
        i = stop;
        continue;
      }
    }

    // Identifiers / keywords
    if (/[A-Za-z_]/.test(ch)) {
      let j = i + 1;
      while (j < n && /[A-Za-z0-9_-]/.test(line[j])) j++;
      // Keep hyphen only if allowed in shell flags or similar; for code languages stop before '-'
      if (cfg.blockComment || cfg.decoratorPrefix) {
        j = i + 1;
        while (j < n && /[A-Za-z0-9_]/.test(line[j])) j++;
      }
      const word = line.slice(i, j);
      const lookup = cfg.caseInsensitiveKeywords ? word.toUpperCase() : word;
      if (cfg.keywords.has(lookup)) {
        pushMerged(out, "keyword", word);
      } else {
        pushMerged(out, "plain", word);
      }
      i = j;
      continue;
    }

    // Operators & punctuation
    if (/[=<>!+\-*/%&|^~?:;{}()[\],.]/.test(ch)) {
      pushMerged(out, "operator", ch);
      i++;
      continue;
    }

    pushMerged(out, "plain", ch);
    i++;
  }
  return out.length ? out : [tok("plain", line)];
}

function tokenizeValueScalar(val: string, allowHashComment = true): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;
  const n = val.length;
  while (i < n) {
    const ch = val[i];
    if (ch === " " || ch === "\t") {
      let j = i + 1;
      while (j < n && (val[j] === " " || val[j] === "\t")) j++;
      pushMerged(out, "plain", val.slice(i, j));
      i = j;
      continue;
    }
    if (allowHashComment && ch === "#" && (i === 0 || /\s/.test(val[i - 1]))) {
      pushMerged(out, "comment", val.slice(i));
      break;
    }
    if (ch === '"' || ch === "'") {
      const stop = scanQuoted(val, i, ch);
      pushMerged(out, "string", val.slice(i, stop));
      i = stop;
      continue;
    }
    const rest = val.slice(i);
    const num = /^-?(?:0x[0-9a-fA-F_]+|\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)(?=$|[\s,\]}#;])/.exec(rest);
    if (num) {
      pushMerged(out, "number", num[0]);
      i += num[0].length;
      continue;
    }
    const lit = /^(?:true|false|null|yes|no|on|off)(?=$|[\s,\]}#;])/i.exec(rest);
    if (lit) {
      pushMerged(out, "keyword", lit[0]);
      i += lit[0].length;
      continue;
    }
    if (/[[\]{},:]/.test(ch)) {
      pushMerged(out, "operator", ch);
      i++;
      continue;
    }
    let j = i + 1;
    while (j < n && !/[\s"'[\]{},:#]/.test(val[j])) j++;
    pushMerged(out, "plain", val.slice(i, j));
    i = j;
  }
  return out;
}

const NGINX_DIRECTIVES = new Set([
  "server",
  "location",
  "upstream",
  "http",
  "events",
  "stream",
  "mail",
  "map",
  "types",
  "proxy_pass",
  "proxy_set_header",
  "proxy_http_version",
  "proxy_redirect",
  "proxy_read_timeout",
  "proxy_connect_timeout",
  "proxy_buffering",
  "fastcgi_pass",
  "uwsgi_pass",
  "grpc_pass",
  "listen",
  "server_name",
  "root",
  "alias",
  "index",
  "include",
  "try_files",
  "return",
  "rewrite",
  "add_header",
  "set",
  "if",
  "break",
  "ssl_certificate",
  "ssl_certificate_key",
  "ssl_protocols",
  "ssl_ciphers",
  "worker_processes",
  "worker_connections",
  "error_log",
  "access_log",
  "pid",
  "gzip",
  "gzip_types",
  "sendfile",
  "tcp_nopush",
  "keepalive_timeout",
  "client_max_body_size",
  "default_type",
  "expires",
  "allow",
  "deny",
  "limit_req",
  "limit_req_zone",
  "auth_basic",
]);

const DOCKER_KEYWORDS = new Set([
  "FROM",
  "RUN",
  "CMD",
  "LABEL",
  "MAINTAINER",
  "EXPOSE",
  "ENV",
  "ADD",
  "COPY",
  "ENTRYPOINT",
  "VOLUME",
  "USER",
  "WORKDIR",
  "ARG",
  "ONBUILD",
  "STOPSIGNAL",
  "HEALTHCHECK",
  "SHELL",
  "AS",
]);

const SHELL_KEYWORDS = new Set([
  "if",
  "then",
  "else",
  "elif",
  "fi",
  "for",
  "in",
  "do",
  "done",
  "while",
  "until",
  "case",
  "esac",
  "function",
  "return",
  "exit",
  "export",
  "local",
  "readonly",
  "unset",
  "set",
  "shift",
  "source",
  "echo",
  "printf",
  "cd",
  "pwd",
  "exec",
  "eval",
  "trap",
  "true",
  "false",
  "break",
  "continue",
]);

const SQL_KEYWORDS = new Set([
  "SELECT",
  "FROM",
  "WHERE",
  "JOIN",
  "LEFT",
  "RIGHT",
  "INNER",
  "OUTER",
  "FULL",
  "CROSS",
  "ON",
  "AS",
  "INSERT",
  "INTO",
  "VALUES",
  "UPDATE",
  "SET",
  "DELETE",
  "CREATE",
  "TABLE",
  "INDEX",
  "VIEW",
  "DROP",
  "ALTER",
  "ADD",
  "COLUMN",
  "GROUP",
  "BY",
  "ORDER",
  "ASC",
  "DESC",
  "HAVING",
  "LIMIT",
  "OFFSET",
  "DISTINCT",
  "AND",
  "OR",
  "NOT",
  "NULL",
  "IS",
  "IN",
  "EXISTS",
  "BETWEEN",
  "LIKE",
  "ILIKE",
  "CASE",
  "WHEN",
  "THEN",
  "ELSE",
  "END",
  "PRIMARY",
  "KEY",
  "FOREIGN",
  "REFERENCES",
  "UNIQUE",
  "DEFAULT",
  "CHECK",
  "CONSTRAINT",
  "UNION",
  "ALL",
  "BEGIN",
  "COMMIT",
  "ROLLBACK",
  "TRANSACTION",
  "EXPLAIN",
  "ANALYZE",
  "WITH",
  "RECURSIVE",
  "RETURNING",
  "IF",
  "COUNT",
  "SUM",
  "AVG",
  "MIN",
  "MAX",
  "TRUE",
  "FALSE",
]);

const PYTHON_KEYWORDS = new Set([
  "def",
  "class",
  "import",
  "from",
  "as",
  "return",
  "yield",
  "if",
  "elif",
  "else",
  "for",
  "while",
  "in",
  "not",
  "and",
  "or",
  "is",
  "try",
  "except",
  "finally",
  "raise",
  "with",
  "pass",
  "break",
  "continue",
  "lambda",
  "async",
  "await",
  "True",
  "False",
  "None",
  "global",
  "nonlocal",
  "assert",
  "del",
  "match",
  "case",
  "self",
]);

const JS_KEYWORDS = new Set([
  "const",
  "let",
  "var",
  "function",
  "return",
  "if",
  "else",
  "for",
  "while",
  "do",
  "switch",
  "case",
  "default",
  "break",
  "continue",
  "try",
  "catch",
  "finally",
  "throw",
  "new",
  "class",
  "extends",
  "import",
  "export",
  "from",
  "as",
  "async",
  "await",
  "true",
  "false",
  "null",
  "undefined",
  "this",
  "super",
  "typeof",
  "instanceof",
  "in",
  "of",
  "void",
  "delete",
  "yield",
]);

const TS_KEYWORDS = new Set([
  ...JS_KEYWORDS,
  "interface",
  "type",
  "enum",
  "implements",
  "readonly",
  "keyof",
  "infer",
  "declare",
  "namespace",
  "public",
  "private",
  "protected",
  "abstract",
  "override",
  "satisfies",
  "never",
  "unknown",
  "any",
  "string",
  "number",
  "boolean",
  "bigint",
  "symbol",
]);

const RUST_KEYWORDS = new Set([
  "fn",
  "let",
  "mut",
  "pub",
  "struct",
  "enum",
  "impl",
  "trait",
  "for",
  "in",
  "while",
  "loop",
  "if",
  "else",
  "match",
  "return",
  "use",
  "mod",
  "crate",
  "super",
  "self",
  "Self",
  "where",
  "async",
  "await",
  "move",
  "ref",
  "const",
  "static",
  "type",
  "unsafe",
  "extern",
  "as",
  "break",
  "continue",
  "true",
  "false",
  "Some",
  "None",
  "Ok",
  "Err",
  "dyn",
]);

const GO_KEYWORDS = new Set([
  "package",
  "import",
  "func",
  "return",
  "var",
  "const",
  "type",
  "struct",
  "interface",
  "map",
  "chan",
  "go",
  "defer",
  "select",
  "if",
  "else",
  "for",
  "range",
  "switch",
  "case",
  "default",
  "break",
  "continue",
  "fallthrough",
  "goto",
  "true",
  "false",
  "nil",
  "iota",
  "make",
  "new",
  "len",
  "cap",
  "append",
  "error",
  "string",
  "int",
  "int64",
  "uint",
  "bool",
  "byte",
  "any",
]);

function tokenizeYaml(line: string): HighlightToken[] {
  const trimmed = line.trimStart();
  if (trimmed.startsWith("#")) return [tok("comment", line)];
  if (/^\s*(?:---|\.\.\.)\s*$/.test(line)) return [tok("operator", line)];

  const m = /^(\s*(?:-\s+)?)([A-Za-z0-9_./@-]+)(\s*:\s*)(.*)$/.exec(line);
  if (m) {
    const out: HighlightToken[] = [];
    if (m[1]) {
      const dashIdx = m[1].indexOf("-");
      if (dashIdx >= 0) {
        pushMerged(out, "plain", m[1].slice(0, dashIdx));
        pushMerged(out, "operator", "-");
        pushMerged(out, "plain", m[1].slice(dashIdx + 1));
      } else {
        pushMerged(out, "plain", m[1]);
      }
    }
    pushMerged(out, "key", m[2]);
    pushMerged(out, "operator", m[3]);
    if (m[4]) {
      for (const t of tokenizeValueScalar(m[4], true)) pushMerged(out, t.kind, t.text);
    }
    return out;
  }

  const listItem = /^(\s*)(-\s+)(.*)$/.exec(line);
  if (listItem) {
    const out: HighlightToken[] = [];
    pushMerged(out, "plain", listItem[1]);
    pushMerged(out, "operator", listItem[2]);
    for (const t of tokenizeValueScalar(listItem[3], true)) pushMerged(out, t.kind, t.text);
    return out;
  }

  return tokenizeValueScalar(line, true);
}

function tokenizeJson(line: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;
  const n = line.length;
  while (i < n) {
    const ch = line[i];
    if (ch === " " || ch === "\t") {
      let j = i + 1;
      while (j < n && (line[j] === " " || line[j] === "\t")) j++;
      pushMerged(out, "plain", line.slice(i, j));
      i = j;
      continue;
    }
    if (ch === "/" && line[i + 1] === "/") {
      pushMerged(out, "comment", line.slice(i));
      break;
    }
    if (ch === '"') {
      const stop = scanQuoted(line, i, '"');
      let look = stop;
      while (look < n && (line[look] === " " || line[look] === "\t")) look++;
      const isKey = line[look] === ":";
      pushMerged(out, isKey ? "key" : "string", line.slice(i, stop));
      i = stop;
      continue;
    }
    const rest = line.slice(i);
    const num = /^-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(rest);
    if (num) {
      pushMerged(out, "number", num[0]);
      i += num[0].length;
      continue;
    }
    const lit = /^(?:true|false|null)\b/.exec(rest);
    if (lit) {
      pushMerged(out, "keyword", lit[0]);
      i += lit[0].length;
      continue;
    }
    if (/[{}[\]:,]/.test(ch)) {
      pushMerged(out, "operator", ch);
      i++;
      continue;
    }
    pushMerged(out, "plain", ch);
    i++;
  }
  return out.length ? out : [tok("plain", line)];
}

function tokenizeTomlOrIni(line: string, allowSemicolonComment: boolean): HighlightToken[] {
  const trimmed = line.trimStart();
  if (trimmed.startsWith("#") || (allowSemicolonComment && trimmed.startsWith(";"))) {
    return [tok("comment", line)];
  }
  if (/^\s*\[+[^\]]+\]+\s*(?:#.*)?$/.test(line)) {
    const hash = line.indexOf("#");
    if (hash >= 0) {
      return [tok("keyword", line.slice(0, hash)), tok("comment", line.slice(hash))];
    }
    return [tok("keyword", line)];
  }
  const m = /^(\s*)(export\s+)?([A-Za-z0-9_.-]+)(\s*=\s*)(.*)$/.exec(line);
  if (m) {
    const out: HighlightToken[] = [];
    pushMerged(out, "plain", m[1]);
    if (m[2]) pushMerged(out, "keyword", m[2]);
    pushMerged(out, "key", m[3]);
    pushMerged(out, "operator", m[4]);
    if (m[5]) {
      for (const t of tokenizeValueScalar(m[5], true)) pushMerged(out, t.kind, t.text);
    }
    return out;
  }
  return [tok("plain", line)];
}

function tokenizeNginx(line: string): HighlightToken[] {
  const trimmed = line.trimStart();
  if (trimmed.startsWith("#")) return [tok("comment", line)];
  const out: HighlightToken[] = [];
  let i = 0;
  const n = line.length;
  let seenDirective = false;
  while (i < n) {
    const ch = line[i];
    if (ch === " " || ch === "\t") {
      let j = i + 1;
      while (j < n && (line[j] === " " || line[j] === "\t")) j++;
      pushMerged(out, "plain", line.slice(i, j));
      i = j;
      continue;
    }
    if (ch === "#") {
      pushMerged(out, "comment", line.slice(i));
      break;
    }
    if (ch === '"' || ch === "'") {
      const stop = scanQuoted(line, i, ch);
      pushMerged(out, "string", line.slice(i, stop));
      i = stop;
      continue;
    }
    if (ch === "$") {
      const m = /^\$[A-Za-z_][A-Za-z0-9_]*/.exec(line.slice(i));
      if (m) {
        pushMerged(out, "key", m[0]);
        i += m[0].length;
        continue;
      }
    }
    if (/[{};]/.test(ch)) {
      pushMerged(out, "operator", ch);
      i++;
      continue;
    }
    if (!seenDirective && /[A-Za-z_]/.test(ch)) {
      const m = /^[A-Za-z_][A-Za-z0-9_]*/.exec(line.slice(i));
      if (m) {
        seenDirective = true;
        pushMerged(out, NGINX_DIRECTIVES.has(m[0]) ? "key" : "keyword", m[0]);
        i += m[0].length;
        continue;
      }
    }
    if (ch >= "0" && ch <= "9") {
      const stop = scanNumber(line, i);
      if (stop > i) {
        pushMerged(out, "number", line.slice(i, stop));
        i = stop;
        continue;
      }
    }
    let j = i + 1;
    while (j < n && !/[\s"'#{};$]/.test(line[j])) j++;
    pushMerged(out, "plain", line.slice(i, j));
    i = j;
  }
  return out.length ? out : [tok("plain", line)];
}

function tokenizeDockerfile(line: string): HighlightToken[] {
  const trimmed = line.trimStart();
  if (trimmed.startsWith("#")) return [tok("comment", line)];
  const m = /^(\s*)([A-Za-z]+)(.*)$/.exec(line);
  if (m && DOCKER_KEYWORDS.has(m[2].toUpperCase())) {
    const out: HighlightToken[] = [];
    pushMerged(out, "plain", m[1]);
    pushMerged(out, "keyword", m[2]);
    const rest = m[3];
    const restTokens = scanCodeLine(rest, {
      lineComment: "#",
      keywords: DOCKER_KEYWORDS,
      caseInsensitiveKeywords: true,
      quotes: "\"'",
      variablePrefix: "$",
    });
    for (const t of restTokens) pushMerged(out, t.kind, t.text);
    return out;
  }
  return scanCodeLine(line, {
    lineComment: "#",
    keywords: DOCKER_KEYWORDS,
    caseInsensitiveKeywords: true,
    quotes: "\"'",
    variablePrefix: "$",
  });
}

function tokenizeShell(line: string): HighlightToken[] {
  const trimmed = line.trimStart();
  if (trimmed.startsWith("#")) return [tok("comment", line)];
  const assign = /^(\s*)(export\s+|local\s+|readonly\s+)?([A-Za-z_][A-Za-z0-9_]*)(=)(.*)$/.exec(line);
  if (assign) {
    const out: HighlightToken[] = [];
    pushMerged(out, "plain", assign[1]);
    if (assign[2]) pushMerged(out, "keyword", assign[2]);
    pushMerged(out, "key", assign[3]);
    pushMerged(out, "operator", assign[4]);
    const rest = scanCodeLine(assign[5], {
      lineComment: "#",
      keywords: SHELL_KEYWORDS,
      quotes: "\"'`",
      variablePrefix: "$",
    });
    for (const t of rest) pushMerged(out, t.kind, t.text);
    return out;
  }
  return scanCodeLine(line, {
    lineComment: "#",
    keywords: SHELL_KEYWORDS,
    quotes: "\"'`",
    variablePrefix: "$",
  });
}

function tokenizeXml(line: string): HighlightToken[] {
  const out: HighlightToken[] = [];
  let i = 0;
  const n = line.length;
  while (i < n) {
    if (line.startsWith("<!--", i)) {
      const end = line.indexOf("-->", i + 4);
      const stop = end >= 0 ? end + 3 : n;
      pushMerged(out, "comment", line.slice(i, stop));
      i = stop;
      continue;
    }
    if (line[i] === "<") {
      const close = line.indexOf(">", i + 1);
      const end = close >= 0 ? close + 1 : n;
      const seg = line.slice(i, end);
      let j = 0;
      const openM = /^<\/?[A-Za-z_?!][A-Za-z0-9_.:-]*/.exec(seg);
      if (openM) {
        const prefixLen = openM[0].startsWith("</") ? 2 : 1;
        pushMerged(out, "operator", openM[0].slice(0, prefixLen));
        pushMerged(out, "keyword", openM[0].slice(prefixLen));
        j = openM[0].length;
      }
      while (j < seg.length) {
        const ch = seg[j];
        if (ch === " " || ch === "\t") {
          pushMerged(out, "plain", ch);
          j++;
        } else if (ch === '"' || ch === "'") {
          const stop = scanQuoted(seg, j, ch);
          pushMerged(out, "string", seg.slice(j, stop));
          j = stop;
        } else if (ch === "/" || ch === ">" || ch === "=" || ch === "?") {
          pushMerged(out, "operator", ch);
          j++;
        } else {
          const attr = /^[A-Za-z_:][A-Za-z0-9_.:-]*/.exec(seg.slice(j));
          if (attr) {
            pushMerged(out, "key", attr[0]);
            j += attr[0].length;
          } else {
            pushMerged(out, "plain", ch);
            j++;
          }
        }
      }
      i = end;
      continue;
    }
    const nextTag = line.indexOf("<", i);
    const stop = nextTag >= 0 ? nextTag : n;
    pushMerged(out, "plain", line.slice(i, stop));
    i = stop;
  }
  return out.length ? out : [tok("plain", line)];
}

function tokenizeCss(line: string): HighlightToken[] {
  const trimmed = line.trimStart();
  if (trimmed.startsWith("/*") || trimmed.startsWith("//")) {
    return [tok("comment", line)];
  }
  const prop = /^(\s*)(--?[A-Za-z0-9-]+|[a-z-]+)(\s*:\s*)(.*)$/.exec(line);
  if (prop) {
    const out: HighlightToken[] = [];
    pushMerged(out, "plain", prop[1]);
    pushMerged(out, "key", prop[2]);
    pushMerged(out, "operator", prop[3]);
    let i = 0;
    const val = prop[4];
    while (i < val.length) {
      const ch = val[i];
      if (ch === "/" && val[i + 1] === "*") {
        const end = val.indexOf("*/", i + 2);
        const stop = end >= 0 ? end + 2 : val.length;
        pushMerged(out, "comment", val.slice(i, stop));
        i = stop;
        continue;
      }
      if (ch === '"' || ch === "'") {
        const stop = scanQuoted(val, i, ch);
        pushMerged(out, "string", val.slice(i, stop));
        i = stop;
        continue;
      }
      if (ch === "#") {
        const hex = /^#[0-9a-fA-F]{3,8}\b/.exec(val.slice(i));
        if (hex) {
          pushMerged(out, "number", hex[0]);
          i += hex[0].length;
          continue;
        }
      }
      if (ch >= "0" && ch <= "9") {
        const stop = scanNumber(val, i);
        if (stop > i) {
          pushMerged(out, "number", val.slice(i, stop));
          i = stop;
          continue;
        }
      }
      if (/[();,]/.test(ch)) {
        pushMerged(out, "operator", ch);
        i++;
        continue;
      }
      pushMerged(out, "plain", ch);
      i++;
    }
    return out;
  }
  return scanCodeLine(line, {
    lineComment: "//",
    blockComment: true,
    keywords: new Set(["@media", "@import", "@keyframes", "@layer", "@theme", "@container", "!important"]),
    quotes: "\"'",
    decoratorPrefix: "@",
  });
}

function tokenizeMarkdown(line: string): HighlightToken[] {
  if (/^\s*#{1,6}\s/.test(line)) return [tok("keyword", line)];
  if (/^\s*```/.test(line)) return [tok("string", line)];
  if (/^\s*>/.test(line)) return [tok("comment", line)];

  const out: HighlightToken[] = [];
  let i = 0;
  const listM = /^(\s*(?:[-*+]|\d+\.)\s+)/.exec(line);
  if (listM) {
    pushMerged(out, "operator", listM[1]);
    i = listM[1].length;
  }
  while (i < line.length) {
    const ch = line[i];
    if (ch === "`") {
      const end = line.indexOf("`", i + 1);
      if (end > i) {
        pushMerged(out, "string", line.slice(i, end + 1));
        i = end + 1;
        continue;
      }
    }
    if (ch === "[") {
      const link = /^\[([^\]]+)\]\(([^)]+)\)/.exec(line.slice(i));
      if (link) {
        pushMerged(out, "operator", "[");
        pushMerged(out, "key", link[1]);
        pushMerged(out, "operator", "](");
        pushMerged(out, "string", link[2]);
        pushMerged(out, "operator", ")");
        i += link[0].length;
        continue;
      }
    }
    pushMerged(out, "plain", ch);
    i++;
  }
  return out.length ? out : [tok("plain", line)];
}

export function tokenizeConfigLine(line: string, lang: ConfigLang): HighlightToken[] {
  if (!line) return [tok("plain", "")];
  if (lang === "plain") return [tok("plain", line)];

  switch (lang) {
    case "yaml":
      return tokenizeYaml(line);
    case "json":
      return tokenizeJson(line);
    case "toml":
      return tokenizeTomlOrIni(line, false);
    case "ini":
      return tokenizeTomlOrIni(line, true);
    case "nginx":
      return tokenizeNginx(line);
    case "dockerfile":
      return tokenizeDockerfile(line);
    case "shell":
      return tokenizeShell(line);
    case "sql":
      return scanCodeLine(line, {
        lineComment: "--",
        altLineComment: "#",
        blockComment: true,
        keywords: SQL_KEYWORDS,
        caseInsensitiveKeywords: true,
        quotes: "'\"",
      });
    case "python":
      return scanCodeLine(line, {
        lineComment: "#",
        keywords: PYTHON_KEYWORDS,
        quotes: "\"'",
        decoratorPrefix: "@",
      });
    case "javascript":
      return scanCodeLine(line, {
        lineComment: "//",
        blockComment: true,
        keywords: JS_KEYWORDS,
        quotes: "\"'`",
      });
    case "typescript":
      return scanCodeLine(line, {
        lineComment: "//",
        blockComment: true,
        keywords: TS_KEYWORDS,
        quotes: "\"'`",
      });
    case "rust":
      return scanCodeLine(line, {
        lineComment: "//",
        blockComment: true,
        keywords: RUST_KEYWORDS,
        quotes: '"',
      });
    case "go":
      return scanCodeLine(line, {
        lineComment: "//",
        blockComment: true,
        keywords: GO_KEYWORDS,
        quotes: "\"'`",
      });
    case "xml":
      return tokenizeXml(line);
    case "css":
      return tokenizeCss(line);
    case "markdown":
      return tokenizeMarkdown(line);
  }
}
