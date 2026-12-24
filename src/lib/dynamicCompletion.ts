export interface CompletionQuery {
  kind: "files" | "containers" | "services" | "compose";
  directory: string;
  before: string;
  token: string;
  pathPrefix: string;
  directoriesOnly: boolean;
}
export function completionQuery(command: string | null, cwd: string | null): CompletionQuery | null {
  if (!command || !cwd || /[\x00-\x1f\x7f-\x9f;&|<>$`'"\\]/u.test(command)) return null;
  const match = command.match(/^(.*\s)([^\s'"\\]*)$/u);
  if (!match) return null;
  const before = match[1],
    token = match[2];
  const words = before.trim().split(/\s+/u);
  let kind: CompletionQuery["kind"] = "files";
  if (words[0] === "docker" && ["logs", "inspect", "start", "stop", "restart", "exec"].includes(words[1]))
    kind = "containers";
  else if (words[0] === "systemctl" && ["status", "restart", "stop", "start", "is-active"].includes(words[1]))
    kind = "services";
  else if (
    words[0] === "docker" &&
    words[1] === "compose" &&
    ["logs", "restart", "stop", "start"].includes(words[2])
  )
    kind = "compose";
  else if (
    ![
      "cd",
      "ls",
      "cat",
      "head",
      "tail",
      "less",
      "stat",
      "cp",
      "mv",
      "rm",
      "mkdir",
      "vim",
      "nano",
      "code",
    ].includes(words[0])
  )
    return null;
  if (token.startsWith("-")) return null;
  const cut = kind === "files" ? token.lastIndexOf("/") : -1;
  const pathPrefix = cut >= 0 ? token.slice(0, cut + 1) : "";
  return {
    kind,
    directory:
      kind === "files" && pathPrefix
        ? pathPrefix.startsWith("/") || pathPrefix.startsWith("~/")
          ? pathPrefix
          : `${cwd.replace(/\/$/u, "")}/${pathPrefix}`
        : cwd,
    before,
    token: cut >= 0 ? token.slice(cut + 1) : token,
    pathPrefix,
    directoriesOnly: words[0] === "cd",
  };
}
const escapeShellToken = (s: string) => s.replace(/([^\w\u0080-\uffff./~-])/gu, "\\$1");
export function completionValues(
  q: CompletionQuery,
  values: { name: string; directory: boolean }[],
): string[] {
  return values
    .filter(
      (v) =>
        v.name.startsWith(q.token) &&
        (!q.directoriesOnly || v.directory) &&
        (!v.name.startsWith(".") || q.token.startsWith(".")) &&
        !/[\x00-\x1f\x7f-\x9f/]/u.test(v.name),
    )
    .map((v) => q.before + q.pathPrefix + escapeShellToken(v.name) + (v.directory ? "/" : ""))
    .filter((v) => v !== q.before + q.pathPrefix + q.token)
    .slice(0, 8);
}
