import type { CommandReview } from "./agentPolicy";
import type { Verdict } from "./types";

// Parse literal arguments only. Shell operators/expansions never become a read-only check.
export function literalWords(command: string): string[] | null {
  const words: string[] = [];
  let word = "",
    quote = "",
    started = false;
  if (command.length > 12000 || /[\x00-\x1f\x7f-\x9f]/u.test(command)) return null;
  for (let i = 0; i < command.length; i++) {
    const c = command[i];
    if (quote === "'") {
      if (c === quote) quote = "";
      else word += c;
      continue;
    }
    if (quote === '"') {
      if (c === quote) quote = "";
      else if (c === "$" || c === "`" || c === "\\") return null;
      else word += c;
      continue;
    }
    if (c === '"' || c === "'") {
      quote = c;
      started = true;
    } else if (/\s/u.test(c)) {
      if (started) {
        words.push(word);
        word = "";
        started = false;
      }
    } else if (/[;&|<>$`(){}\\]/u.test(c)) return null;
    else {
      word += c;
      started = true;
    }
  }
  if (quote) return null;
  if (started) words.push(word);
  return words;
}

function nginxCommand(command: string, action: "test" | "reload") {
  const words = literalWords(command);
  if (!words?.length) return null;
  let i = 0;
  if (words[i] === "sudo") {
    if (words[++i] !== "-n") return null;
    i++;
    if (words[i] === "--") i++;
  }
  const binary = words[i++];
  if (
    ![
      "nginx",
      "/usr/sbin/nginx",
      "/usr/local/sbin/nginx",
      "/usr/local/nginx/sbin/nginx",
      "/opt/homebrew/bin/nginx",
    ].includes(binary)
  )
    return null;
  let config: string | undefined, prefix: string | undefined;
  const seen = new Set<string>();
  for (; i < words.length; i++) {
    const flag = words[i];
    if (seen.has(flag)) return null;
    seen.add(flag);
    if (flag === "-t" && action === "test") continue;
    if (flag === "-s" && action === "reload") {
      if (words[++i] !== "reload") return null;
      continue;
    }
    if (flag === "-c" || flag === "-p") {
      if (!words[++i]?.startsWith("/")) return null;
      if (flag === "-c") config = words[i];
      else prefix = words[i].replace(/\/+$/u, "") || "/";
    } else if (flag === "-e") {
      if (words[++i] !== "stderr") return null;
    } else return null;
  }
  return seen.has(action === "test" ? "-t" : "-s") ? { binary, config, prefix } : null;
}

// Config testing opens referenced files; it is verification requiring approval, not inspection.
export function isNginxConfigTest(command: string): boolean {
  return nginxCommand(command, "test") !== null;
}

function systemdNginxReload(command: string): boolean {
  let words = literalWords(command);
  if (!words) return false;
  if (words[0] === "sudo" && words[1] === "-n") words = words.slice(words[2] === "--" ? 3 : 2);
  if (!["systemctl", "/usr/bin/systemctl", "/bin/systemctl"].includes(words[0]) || words[1] !== "reload")
    return false;
  const service = words.slice(words[2] === "--" ? 3 : 2);
  return service.length === 1 && ["nginx", "nginx.service"].includes(service[0]);
}

export function isNginxReload(command: string): boolean {
  return nginxCommand(command, "reload") !== null || systemdNginxReload(command);
}

export function nginxReloadMatchesTest(command: string, test: string): boolean {
  const checked = nginxCommand(test, "test"),
    reload = nginxCommand(command, "reload");
  if (!checked) return false;
  if (reload)
    return (
      reload.binary === checked.binary && reload.config === checked.config && reload.prefix === checked.prefix
    );
  // Custom systemd units cannot establish their config path from this command alone.
  return (
    systemdNginxReload(command) &&
    !checked.prefix &&
    (!checked.config || checked.config === "/etc/nginx/nginx.conf")
  );
}

export function isHttpHealthCheck(command: string): boolean {
  const words = literalWords(command);
  if (!words || words[0] !== "curl" || !isInspection(command, { level: "cautious", reason: "" }))
    return false;
  const timeouts = words.flatMap((word, i) =>
    ["-m", "--max-time"].includes(word) ? [Number(words[i + 1])] : [],
  );
  return (
    words.some((word) => word === "-f" || word === "--fail") &&
    timeouts.length === 1 &&
    timeouts[0] > 0 &&
    timeouts[0] <= 30
  );
}

// Inspection and automatic approval are different decisions. These commands still
// require approval when the backend verdict is cautious (e.g. quoted templates/HTTP).
function splitUnquotedPipes(cmd: string): string[] | null {
  const parts: string[] = [];
  let cur = "";
  let quote: "'" | '"' | null = null;
  for (let i = 0; i < cmd.length; i++) {
    const ch = cmd[i];
    if (quote) {
      cur += ch;
      if (ch === "\\" && quote === '"' && i + 1 < cmd.length) {
        cur += cmd[++i];
      } else if (ch === quote) {
        quote = null;
      }
    } else if (ch === "'" || ch === '"') {
      quote = ch;
      cur += ch;
    } else if (ch === "`" || ch === "\n" || ch === "\r") {
      return null;
    } else if (ch === "$" && cmd[i + 1] === "(") {
      return null;
    } else if (ch === "|") {
      if (cmd[i + 1] === "|") return null;
      const seg = cur.trim();
      if (!seg) return null;
      parts.push(seg);
      cur = "";
    } else {
      cur += ch;
    }
  }
  if (quote) return null;
  const tail = cur.trim();
  if (!tail) return null;
  parts.push(tail);
  return parts;
}

/** Quote-aware split on unquoted `;` and `&&` (up to 4 statements), preserving `2>&1`. */
function splitUnquotedChain(cmd: string): string[] | null {
  if (!cmd.trim() || cmd.length > 12000 || /[\x00-\x09\x0b-\x1f\x7f-\x9f]/u.test(cmd)) return null;
  const statements: string[] = [];
  let cur = "";
  let quote: "'" | '"' | null = null;
  for (let i = 0; i < cmd.length; i++) {
    const ch = cmd[i];
    if (quote) {
      cur += ch;
      if (ch === "\\" && quote === '"' && i + 1 < cmd.length) {
        cur += cmd[++i];
      } else if (ch === quote) {
        quote = null;
      }
    } else if (ch === "'" || ch === '"') {
      quote = ch;
      cur += ch;
    } else if (ch === "`" || ch === "\n" || ch === "\r") {
      return null;
    } else if (ch === "$" && cmd[i + 1] === "(") {
      return null;
    } else if (ch === ";") {
      const seg = cur.trim();
      if (!seg) return null;
      statements.push(seg);
      cur = "";
    } else if (ch === "&") {
      if (cur.endsWith("2>") && cmd[i + 1] === "1") {
        cur += ch;
        continue;
      }
      if (cmd[i + 1] === "&") {
        const seg = cur.trim();
        if (!seg) return null;
        statements.push(seg);
        cur = "";
        i++;
      } else {
        return null;
      }
    } else {
      cur += ch;
    }
  }
  if (quote) return null;
  const tail = cur.trim();
  if (!tail) return null;
  statements.push(tail);
  return statements.length <= 4 ? statements : null;
}

/** Remove only safe stderr redirections (`2>/dev/null` and `2>&1`) outside quotes; return null on any other `<` or `>`. */
function stripSafeStderrRedirects(segment: string): string | null {
  let out = "";
  let quote: "'" | '"' | null = null;
  for (let i = 0; i < segment.length; i++) {
    const ch = segment[i];
    if (quote) {
      out += ch;
      if (ch === "\\" && quote === '"' && i + 1 < segment.length) {
        out += segment[++i];
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      out += ch;
      continue;
    }
    if (ch === "<") return null;
    if (ch === ">") {
      const is2 = out.endsWith("2") && (out.length === 1 || /\s/u.test(out[out.length - 2]));
      if (!is2) return null;
      let rest = "";
      let j = i + 1;
      while (j < segment.length && /\s/u.test(segment[j]) && segment[j] !== "&") j++;
      while (j < segment.length && !/\s/u.test(segment[j]) && segment[j] !== "|") {
        rest += segment[j++];
      }
      if (rest !== "/dev/null" && rest !== "&1") return null;
      out = out.slice(0, -1);
      i = j - 1;
      continue;
    }
    out += ch;
  }
  return quote ? null : out.trim();
}

function hasFlag(argv: string[], short: string, long: string[]): boolean {
  return argv.slice(1).some((a) => {
    if (a.startsWith("--")) {
      const name = a.slice(2).split("=")[0];
      return long.some((l) => (l.endsWith("*") ? name.startsWith(l.slice(0, -1)) : name === l));
    }
    if (a.startsWith("-") && a.length > 1 && !/^\d/u.test(a[1])) {
      return [...a.slice(1)].some((c) => short.includes(c));
    }
    return false;
  });
}

function safeAwkFilter(argv: string[]): boolean {
  let i = 1;
  let programSeen = false;
  while (i < argv.length) {
    const a = argv[i];
    if (a === "-v") {
      i += 2;
      continue;
    }
    if (a.startsWith("-F")) {
      i += a === "-F" ? 2 : 1;
      continue;
    }
    if (a.startsWith("-")) return false;
    if (!programSeen) {
      programSeen = true;
      const lower = a.toLowerCase();
      if (
        a.includes("|") ||
        a.includes(">") ||
        ["system", "getline", "close(", "fflush", "@load", "@include", 'printf("%c'].some((w) =>
          lower.includes(w),
        )
      ) {
        return false;
      }
    } else {
      return false;
    }
    i++;
  }
  return programSeen;
}

function safeSedFilter(argv: string[]): boolean {
  if (hasFlag(argv, "i", ["in-place*"])) return false;
  if (!hasFlag(argv, "n", ["quiet", "silent"])) return false;
  const scripts: string[] = [];
  for (let i = 1; i < argv.length; i++) {
    const a = argv[i];
    if (a === "-f" || a.startsWith("--file")) return false;
    if (a === "-e" || a === "--expression") {
      if (!argv[i + 1]) return false;
      scripts.push(argv[++i]);
    } else if (!a.startsWith("-")) {
      scripts.push(a);
    }
  }
  if (!scripts.length) return false;
  return scripts.every((s) => !/(?:^|[;\s}])(?:e|w|r|W|R)\b/u.test(s) && !/\/[a-zA-Z]*[ew]/u.test(s));
}

function isReadOnlyPipeFilter(segment: string): boolean {
  const clean = stripSafeStderrRedirects(segment);
  if (!clean) return false;
  const w = literalWords(clean);
  if (!w?.length) return false;
  switch (w[0]) {
    case "grep":
    case "egrep":
    case "fgrep":
    case "tail":
    case "head":
    case "wc":
    case "cut":
    case "tr":
    case "column":
      return !(w[0] === "tail" && hasFlag(w, "fF", ["follow*"]));
    case "sort":
      return !hasFlag(w, "oT", ["output*", "compress-program*", "temporary-directory*"]);
    case "uniq":
      return w.slice(1).every((a) => a.startsWith("-"));
    case "awk":
      return safeAwkFilter(w);
    case "sed":
      return safeSedFilter(w);
    default:
      return false;
  }
}

function safeDockerInspect(w: string[]): boolean {
  let format: string | null = null;
  let targets = 0;
  for (let i = 2; i < w.length; i++) {
    const v = w[i];
    if (v === "--format" || v === "-f") {
      if (!w[++i]) return false;
      format = w[i];
    } else if (v.startsWith("--format=")) {
      format = v.slice("--format=".length);
    } else if (v === "--type") {
      if (!w[++i]) return false;
    } else if (v.startsWith("-")) {
      if (v !== "--size" && v !== "-s") return false;
    } else if (!/^[\w./:-]+$/u.test(v)) {
      return false;
    } else {
      targets++;
    }
  }
  if (targets === 0 || !format) return false;
  if (/(?:^|[\s({|,])\.(?:[\s})|,]|$)/u.test(format)) return false;
  if (format.toLowerCase().includes("env")) return false;
  const allowed = [
    "State",
    "Name",
    "Id",
    "Image",
    "RestartCount",
    "Created",
    "Platform",
    "Driver",
    "Mounts",
    "NetworkSettings",
    "HostConfig.RestartPolicy",
    "HostConfig.NetworkMode",
    "HostConfig.Memory",
    "HostConfig.NanoCpus",
    "Config.Image",
    "Config.Labels",
    "Config.Healthcheck",
    "Config.ExposedPorts",
    "Config.User",
    "Config.WorkingDir",
    "RepoTags",
    "RepoDigests",
    "Size",
    "Architecture",
    "Os",
  ];
  const fields = [...format.matchAll(/\.([A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)*)/gu)].map(
    (m) => m[1],
  );
  return fields.length > 0 && fields.every((p) => allowed.some((a) => p === a || p.startsWith(`${a}.`)));
}

const KUBECTL_VALUE_FLAGS = new Set([
  "-n",
  "--namespace",
  "--context",
  "--kubeconfig",
  "--cluster",
  "--user",
  "-s",
  "--server",
  "--request-timeout",
]);

function isReadOnlyKubectl(w: string[]): boolean {
  let idx = 1;
  while (idx < w.length) {
    const a = w[idx];
    if (KUBECTL_VALUE_FLAGS.has(a)) {
      idx += 2;
      continue;
    }
    if (a.startsWith("--") && a.includes("=") && KUBECTL_VALUE_FLAGS.has(a.split("=")[0])) {
      idx += 1;
      continue;
    }
    if (a.startsWith("-")) return false;
    break;
  }
  const verb = w[idx];
  const rest = w.slice(idx + 1);
  const ok =
    ["get", "describe", "logs", "top", "events", "version", "api-resources", "explain"].includes(verb) ||
    (verb === "rollout" && ["status", "history"].includes(rest[0])) ||
    (verb === "config" && ["current-context", "get-contexts"].includes(rest[0]));
  if (!ok) return false;
  if (rest.some((a) => a === "--raw" || a.startsWith("--raw="))) return false;
  if (verb === "logs" && hasFlag(w.slice(idx), "f", ["follow*"])) return false;
  if (verb === "get" && hasFlag(w.slice(idx), "w", ["watch*"])) return false;
  const mentionsSecret = rest
    .filter((a) => !a.startsWith("-"))
    .some((a) =>
      a.split(",").some((r) => {
        const kind = r.split("/")[0].toLowerCase();
        return kind === "secret" || kind === "secrets" || kind === "all" || kind.startsWith("secrets.");
      }),
    );
  if (verb === "get" && mentionsSecret) {
    let output: string | undefined;
    for (let i = 0; i < rest.length; i++) {
      const a = rest[i];
      if (a === "-o" || a === "--output") output = rest[i + 1];
      else if (a.startsWith("--output=")) output = a.slice("--output=".length);
      else if (a.startsWith("-o") && a.length > 2) output = a.slice(2).replace(/^=/u, "");
    }
    if (output && !["wide", "name"].includes(output)) return false;
  }
  return true;
}

function isReadOnlySegment(segment: string): boolean {
  const clean = stripSafeStderrRedirects(segment);
  if (!clean) return false;
  const w = literalWords(clean);
  if (!w?.length) return false;
  const head = w[0];
  if (head === "kubectl") return isReadOnlyKubectl(w);
  if (head === "k3s" && w[1] === "kubectl") return isReadOnlyKubectl(w.slice(1));
  if (head === "pwd") return w.slice(1).every((v) => ["-L", "-P"].includes(v));
  if (head === "ls")
    return w
      .slice(1)
      .every((v) => !v.startsWith("-") || /^-[a-zA-Z]+$/u.test(v) || v.startsWith("--") || v === "--");
  if (head === "diff")
    return (
      w.length >= 3 &&
      w
        .slice(1)
        .every(
          (v) =>
            !v.startsWith("-") ||
            /^-[uqrsaBbwiE]+$/u.test(v) ||
            /^--(?:brief|unified|recursive|report-identical-files)$/u.test(v) ||
            v === "--",
        )
    );
  if (head === "docker") {
    const sub = w[1];
    if (sub === "compose") {
      let idx = 2;
      while (idx < w.length) {
        const a = w[idx];
        if (
          ["-f", "--file", "-p", "--project-name", "--project-directory", "--profile", "--env-file"].includes(
            a,
          )
        ) {
          idx += 2;
          continue;
        }
        if (
          a.startsWith("--") &&
          a.includes("=") &&
          ["--file", "--project-name", "--project-directory", "--profile", "--env-file"].includes(
            a.split("=")[0],
          )
        ) {
          idx += 1;
          continue;
        }
        if (a.startsWith("-")) return false;
        break;
      }
      const cSub = w[idx];
      if (cSub === "logs") return !hasFlag(w.slice(idx), "f", ["follow*"]);
      return ["ps", "ls", "top", "images"].includes(cSub);
    }
    if (sub === "ps" || sub === "images" || sub === "top" || sub === "info" || sub === "version") return true;
    if (sub === "logs") return !hasFlag(w.slice(1), "f", ["follow*"]);
    if (sub === "stats") return w.includes("--no-stream");
    if (sub === "inspect") return safeDockerInspect(w);
    if ((sub === "network" || sub === "volume") && w[2] === "ls") return true;
    if (sub === "system" && ["df", "info"].includes(w[2])) return true;
    return false;
  }
  if (head === "systemctl") {
    return ["status", "is-active", "is-enabled", "list-units", "list-unit-files", "cat"].includes(w[1]);
  }
  if (head === "journalctl") {
    return !hasFlag(w, "f", [
      "vacuum*",
      "rotate",
      "flush",
      "sync",
      "relinquish-var",
      "smart-relinquish-var",
      "setup-keys",
      "update-catalog",
      "follow*",
    ]);
  }
  if (head === "find") {
    return !w.some((a) =>
      ["-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls"].includes(
        a,
      ),
    );
  }
  if (head === "rg") return !hasFlag(w, "z", ["pre*", "search-zip"]);
  if (head === "dmesg")
    return !hasFlag(w, "cCDEnw", [
      "clear",
      "read-clear",
      "console-off",
      "console-on",
      "console-level*",
      "follow*",
    ]);
  if (head === "ss") return !hasFlag(w, "KD", ["kill", "diag*"]);
  if (head === "ip") {
    if (
      w.some((a) => ["-b", "-batch", "--batch", "-force", "--force", "-n", "-netns", "--netns"].includes(a))
    ) {
      return false;
    }
    const pos = w.slice(1).filter((a) => !a.startsWith("-"));
    if (pos.length === 0) return true;
    const [obj, action] = pos;
    return (
      ["addr", "address", "a", "link", "l", "route", "r", "neigh", "n", "rule", "ru"].includes(obj) &&
      (!action || ["show", "list", "ls", "s", "sh"].includes(action))
    );
  }
  if (head === "hostname") {
    const allowedFlags = new Set([
      "-f",
      "-s",
      "-i",
      "-I",
      "-A",
      "-d",
      "-a",
      "--fqdn",
      "--short",
      "--ip-address",
      "--all-ip-addresses",
    ]);
    return w.slice(1).every((a) => allowedFlags.has(a));
  }
  if (head === "command") {
    return w.length >= 3 && w[1] === "-v" && w.slice(2).every((a) => !!a && !a.startsWith("-"));
  }
  if (
    [
      "grep",
      "egrep",
      "fgrep",
      "cat",
      "head",
      "tail",
      "stat",
      "wc",
      "file",
      "readlink",
      "realpath",
      "ps",
      "top",
      "df",
      "du",
      "free",
      "uptime",
      "uname",
      "whoami",
      "id",
      "which",
      "netstat",
      "lsof",
      "nproc",
      "lscpu",
      "lsblk",
    ].includes(head)
  ) {
    if ((head === "tail" || head === "head") && hasFlag(w, "fF", ["follow*"])) return false;
    if (head === "top" && !hasFlag(w, "bl", ["batch*"])) return false;
    return true;
  }
  if (head === "curl") {
    let urls = 0;
    for (let i = 1; i < w.length; i++) {
      const v = w[i];
      if (
        [
          "-s",
          "-S",
          "-sS",
          "-sf",
          "-fs",
          "-fsS",
          "-sfS",
          "-sSf",
          "-sSfL",
          "-fsSL",
          "-I",
          "-i",
          "-k",
          "-L",
          "--head",
          "--include",
          "--insecure",
          "--location",
          "--silent",
          "--show-error",
          "--fail",
          "-f",
        ].includes(v)
      )
        continue;
      if (["-m", "--max-time", "--connect-timeout"].includes(v)) {
        if (!/^\d+(?:\.\d+)?$/u.test(w[++i] ?? "")) return false;
      } else if (["-X", "--request"].includes(v)) {
        const method = (w[++i] ?? "").toUpperCase();
        if (method !== "GET" && method !== "HEAD") return false;
      } else if (["-H", "--header", "--resolve"].includes(v)) {
        if (!w[++i]) return false;
      } else if (["-o", "--output"].includes(v)) {
        if (w[++i] !== "/dev/null") return false;
      } else if (["-w", "--write-out"].includes(v)) {
        if (!w[++i] || /%output|%header/iu.test(w[i])) return false;
      } else if (/^https?:\/\/[^\s@]+$/u.test(v)) urls++;
      else return false;
    }
    return urls === 1;
  }
  return false;
}

function isSafeCdPrefix(statement: string): boolean {
  const w = literalWords(statement);
  return !!w && w.length === 2 && w[0] === "cd" && !!w[1] && !w[1].startsWith("-");
}

function isReadOnlyPipeline(statement: string): boolean {
  const stages = splitUnquotedPipes(statement);
  if (!stages || stages.length === 0 || stages.length > 6) return false;
  return isReadOnlySegment(stages[0]) && stages.slice(1).every(isReadOnlyPipeFilter);
}

/** 面板诊断的 kubectl 范围要与入口一致。SSH 导入的 context 可能是本地别名，不能强制传给远端。 */
export function matchesKubeScope(
  command: string,
  scope: import("./kube").KubeScope | undefined,
  local: boolean,
): boolean {
  if (!scope || !/\bkubectl\b/u.test(command)) return true;
  const statements = splitUnquotedChain(command);
  if (!statements) return false;
  for (const statement of statements) {
    const segments = splitUnquotedPipes(statement);
    if (!segments) return false;
    for (const segment of segments) {
      const clean = stripSafeStderrRedirects(segment);
      const words = clean && literalWords(clean);
      if (!words) return false;
      const index = words.findIndex((word) => word === "kubectl" || word.endsWith("/kubectl"));
      if (index < 0 || ["type", "which", "command", "ls"].includes(words[0])) continue;
      const args = words.slice(index + 1);
      if (args.includes("config") && (args.includes("get-contexts") || args.includes("current-context")))
        continue;
      let context: string | undefined;
      let namespace: string | undefined;
      for (let i = 0; i < args.length; i++) {
        const arg = args[i];
        if (/^--(?:kubeconfig|cluster|server)(?:=|$)/u.test(arg)) return false;
        if (scope.namespace && /^(?:-A|--all-namespaces)(?:=|$)/u.test(arg)) return false;
        if (arg === "--context" || arg.startsWith("--context=")) {
          if (context !== undefined) return false;
          context = arg === "--context" ? args[++i] : arg.slice(10);
        }
        if (arg === "--namespace" || arg.startsWith("--namespace=") || arg.startsWith("-n")) {
          if (namespace !== undefined) return false;
          namespace =
            arg === "--namespace" || arg === "-n" ? args[++i] : arg.replace(/^(?:--namespace=|-n=?)/u, "");
        }
      }
      if (local && scope.context && context !== scope.context) return false;
      if (scope.namespace && namespace !== undefined && namespace !== scope.namespace) return false;
      if (
        scope.namespace &&
        !namespace &&
        args.some((a) =>
          /^(?:logs|events|pods?|po|deployments?|services?|svc|replicasets?|statefulsets?|daemonsets?|jobs?|cronjobs?|configmaps?|ingresses?|rollout)(?:$|\/)/u.test(
            a,
          ),
        )
      )
        return false;
    }
  }
  return true;
}

export function isInspection(command: string, verdict: Verdict, review?: CommandReview): boolean {
  if (verdict.level === "dangerous" || review?.blocked) return false;
  if (review?.readOnly || review?.readOnlyTool) return true;
  if (verdict.level === "safe") return true;
  const statements = splitUnquotedChain(command);
  if (!statements) return false;
  let sawInspect = false;
  for (let i = 0; i < statements.length; i++) {
    if (i + 1 < statements.length && isSafeCdPrefix(statements[i])) continue;
    if (!isReadOnlyPipeline(statements[i])) return false;
    sawInspect = true;
  }
  return sawInspect;
}
