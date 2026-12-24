export interface TemplateParam {
  name: string;
  defaultValue: string;
}

const PARAM_RE = /\{\{\s*([a-zA-Z0-9_.\-\u4e00-\u9fa5]+)(?::([^}]*))?\s*\}\}/g;

export function extractTemplateParams(command: string): TemplateParam[] {
  const seen = new Map<string, TemplateParam>();
  for (const match of command.matchAll(PARAM_RE)) {
    const name = match[1].trim();
    if (!name || seen.has(name)) continue;
    seen.set(name, { name, defaultValue: (match[2] ?? "").trim() });
  }
  return [...seen.values()];
}

export function renderSnippetTemplate(command: string, values: Record<string, string>): string {
  return command.replace(PARAM_RE, (_all, rawName: string, rawDef?: string) => {
    const name = rawName.trim();
    const provided = values[name];
    if (provided !== undefined && provided !== "") return provided;
    return (rawDef ?? "").trim();
  });
}

export interface FuzzyCommandHit {
  command: string;
  score: number;
}

/**
 * Multi-token fuzzy matcher for Ctrl+R terminal history search.
 * Scores exact prefix > contiguous substring > ordered token matches.
 */
export function fuzzyMatchCommands(history: string[], query: string, limit = 40): FuzzyCommandHit[] {
  const q = query.trim().toLowerCase();
  if (!q) {
    return history.slice(0, limit).map((command, idx) => ({
      command,
      score: 1000 - idx,
    }));
  }
  const tokens = q.split(/\s+/).filter(Boolean);
  const hits: FuzzyCommandHit[] = [];
  for (let i = 0; i < history.length; i++) {
    const cmd = history[i];
    const lower = cmd.toLowerCase();
    let score = 0;
    let matched = true;
    for (const tok of tokens) {
      const pos = lower.indexOf(tok);
      if (pos === -1) {
        // Fallback: subsequence match inside command
        let ti = 0;
        for (let ci = 0; ci < lower.length && ti < tok.length; ci++) {
          if (lower[ci] === tok[ti]) ti++;
        }
        if (ti < tok.length) {
          matched = false;
          break;
        }
        score += 10;
      } else {
        score += pos === 0 ? 80 : 40;
      }
    }
    if (matched) {
      // Slightly prefer more recent commands (earlier in history array)
      hits.push({ command: cmd, score: score + Math.max(0, 20 - i * 0.1) });
    }
  }
  hits.sort((a, b) => b.score - a.score);
  return hits.slice(0, limit);
}
