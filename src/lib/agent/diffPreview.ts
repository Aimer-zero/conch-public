export interface CommandDiffPreview {
  targetPath: string;
  kind: "heredoc" | "sed" | "kubectl-apply";
  lines: { type: "add" | "del" | "ctx"; text: string }[];
}

/**
 * Extracts a structured visual diff/write preview for common config-mutating commands
 * (heredoc writes, `sed -i 's/old/new/'`, `kubectl apply -f - <<EOF`) so the user can
 * audit exact added/removed lines inside the pending approval card before clicking Execute.
 */
export function extractCommandDiffPreview(command: string): CommandDiffPreview | null {
  const cmd = command.trim();
  if (!cmd) return null;

  // 1. Heredoc write: cat <<'EOF' > /path, tee /path <<EOF, or kubectl apply -f - <<EOF (including <<- tab-indented)
  const heredocRe =
    /(?:(?:cat|tee(?:\s+-a)?|kubectl\s+[^\n]*\bapply\b)\s*(?:[^\n]*?))<<(-?)\s*['"]?([A-Za-z0-9_]+)['"]?[^\n]*\n([\s\S]*?)\n[ \t]*\2(?:\s|$)/;
  const hm = heredocRe.exec(cmd);
  if (hm) {
    const firstLine = cmd.slice(0, cmd.indexOf("\n"));
    const isKubectlApply = /\bkubectl\s+[^\n]*\bapply\b/.test(firstLine);
    const pathMatch = /(?:>>?\s*|tee(?:\s+-a)?\s+)(['"]?)(\/[^\s'"]+)\1/.exec(firstLine);
    const targetPath = pathMatch?.[2] ?? (isKubectlApply ? "Kubernetes Manifest (stdin)" : "目标文件");
    const stripTabs = hm[1] === "-";
    const bodyLines = hm[3]
      .split("\n")
      .slice(0, 60)
      .map((line) => (stripTabs ? line.replace(/^\t+/, "") : line));
    return {
      targetPath,
      kind: isKubectlApply ? "kubectl-apply" : "heredoc",
      lines: bodyLines.map((text) => ({ type: "add", text })),
    };
  }

  // 2. In-place sed substitution: sed -i 's/old/new/g' /path OR BSD sed -i '' 's/old/new/' /path OR sed -i.bak -e 's|old|new|' /path
  const sedRe =
    /\bsed\b[^\n]*?-i(?:\s*(?:''|""|\S+))?(?:\s+-e)?\s+(['"])s(.)((?:\\.|(?!\1|\2).)+?)\2((?:\\.|(?!\1|\2).)*?)\2[gip0-9]*\1\s+(['"]?)([^\s'"]+)\5/;
  const sm = sedRe.exec(cmd);
  if (sm) {
    return {
      targetPath: sm[6],
      kind: "sed",
      lines: [
        { type: "del", text: sm[3] },
        { type: "add", text: sm[4] },
      ],
    };
  }

  return null;
}
