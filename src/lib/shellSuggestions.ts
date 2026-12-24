const COMMON_COMMANDS = [
  "cd ..",
  "cd ~",
  "cd -",
  "ls",
  "ls -la",
  "pwd",
  "clear",
  "cat ",
  "tail -f ",
  "tail -n 100 ",
  "grep -n ",
  "grep -r ",
  "find . -name ",
  "head -n 20 ",
  "less ",
  "du -sh ",
  "df -h",
  "free -h",
  "ps aux",
  "top",
  "uname -a",
  "whoami",
  "docker ps",
  "docker ps -a",
  "docker images",
  "docker logs --tail 100 ",
  "docker logs -f ",
  "docker exec -it ",
  "docker inspect ",
  "docker stats",
  "docker compose ps",
  "docker compose logs -f",
  "docker compose config",
  "docker compose up -d",
  "git status",
  "git diff",
  "git log --oneline -20",
  "git branch",
  "git remote -v",
  "git pull",
  "git fetch",
  "systemctl status ",
  "systemctl list-units --type=service",
  "journalctl -u ",
  "journalctl -f",
  "journalctl --since today",
  "ss -tlnp",
  "ip addr",
  "curl -I ",
  "ping ",
  "ssh ",
  "scp ",
  "rsync -av ",
  "npm install",
  "npm run dev",
  "npm run build",
  "npm test",
  "pnpm install",
  "pnpm dev",
  "pnpm build",
  "pnpm test",
  "python3 ",
  "python3 -m venv .venv",
  "pip list",
  "chmod ",
  "mkdir -p ",
  "cp ",
  "mv ",
  "tar -tf ",
  "kubectl get pods",
  "kubectl get services",
  "kubectl get deployments",
  "kubectl get namespaces",
  "kubectl get nodes",
  "kubectl describe ",
  "kubectl logs ",
  "kubectl exec ",
  "kubectl config get-contexts",
  "kubectl config current-context",
  "kubectl config use-context ",
  "kubectl apply -f ",
  "kubectl rollout status ",
  "kubectl version",
];

/** Position against the rendered cursor and actual popup height. */
export function placeShellSuggestions(
  cursor: { top: number; left: number; lineHeight: number },
  popup: { width: number; height: number },
  viewport: { width: number; height: number },
) {
  if (cursor.top < 0 || cursor.top + cursor.lineHeight > viewport.height + 1) return null;
  const gap = 4;
  const below = Math.max(0, viewport.height - cursor.top - cursor.lineHeight - gap);
  const above = Math.max(0, cursor.top - gap);
  const down = popup.height <= below || below >= above;
  const maxHeight = Math.min(180, down ? below : above);
  return {
    top: down ? cursor.top + cursor.lineHeight + gap : cursor.top - gap - Math.min(popup.height, maxHeight),
    left: Math.max(0, Math.min(cursor.left, viewport.width - popup.width)),
    maxHeight,
  };
}

// ponytail: 仅识别常见单行 shell prompt；自定义/多行 prompt 和远端动态补全需 shell integration。
export function shellCommand(line: string): string | null {
  return line.match(/^PS [^\r\n]*> (.*)$/u)?.[1] ?? line.match(/^.*?[$#%❯] (.*)$/u)?.[1] ?? null;
}

export interface ShellSuggestionItem {
  value: string;
  source: "history" | "snippet" | "common";
}

export function shellSuggestionItems(
  command: string | null,
  history: string[],
  snippets: string[] = [],
  limit = 8,
): ShellSuggestionItem[] {
  const trimmed = command?.trim() ?? "";
  if (!command || trimmed.length < 2 || /[\x00-\x1f\x7f-\x9f\u2028\u2029]/.test(command)) return [];
  const seen = new Set<string>();
  const out: ShellSuggestionItem[] = [];
  const collect = (list: string[], source: ShellSuggestionItem["source"]) => {
    for (const value of list) {
      if (out.length >= limit) return;
      if (seen.has(value)) continue;
      if (
        value.length <= 4096 &&
        !/[\x00-\x1f\x7f-\x9f\u2028\u2029]/.test(value) &&
        value.startsWith(command) &&
        value !== command
      ) {
        seen.add(value);
        out.push({ value, source });
      }
    }
  };
  collect(history, "history");
  collect(snippets, "snippet");
  collect(COMMON_COMMANDS, "common");
  return out;
}

export function shellSuggestions(
  command: string | null,
  history: string[],
  snippets: string[] = [],
): string[] {
  return shellSuggestionItems(command, history, snippets).map((item) => item.value);
}

export function rememberCommand(history: string[], command: string | null): string[] {
  if (
    !command?.trim() ||
    /^\s/u.test(command) ||
    command.length > 4096 ||
    /[\x00-\x1f\x7f-\x9f\u2028\u2029]/.test(command) ||
    /password|passwd|token|secret|credential|authorization|bearer|api.key|private.key|\bexport\b/i.test(
      command,
    )
  )
    return history;
  return [command, ...history.filter((value) => value !== command)].slice(0, 200);
}
