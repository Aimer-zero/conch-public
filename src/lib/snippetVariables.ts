/**
 * Dynamic built-in variables & custom placeholder extraction for Conch Snippets
 * with dynamic dates, `{{name:default}}` and `{[name]}` placeholders.
 */

export const BUILTIN_SNIPPET_VAR_NAMES = [
  "now",
  "datetime",
  "date",
  "time",
  "timestamp",
  "epoch",
  "iso",
] as const;

export type BuiltinSnippetVarName = (typeof BUILTIN_SNIPPET_VAR_NAMES)[number];

const BUILTIN_SET = new Set<string>(BUILTIN_SNIPPET_VAR_NAMES);

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

export function resolveBuiltinSnippetVars(at = new Date()): Record<BuiltinSnippetVarName, string> {
  const yyyy = at.getFullYear();
  const mm = pad2(at.getMonth() + 1);
  const dd = pad2(at.getDate());
  const hh = pad2(at.getHours());
  const mi = pad2(at.getMinutes());
  const ss = pad2(at.getSeconds());
  const date = `${yyyy}-${mm}-${dd}`;
  const time = `${hh}-${mi}-${ss}`;
  return {
    now: `${date} ${hh}:${mi}:${ss}`,
    datetime: `${yyyy}${mm}${dd}-${hh}${mi}${ss}`,
    date,
    time,
    timestamp: String(at.getTime()),
    epoch: String(Math.floor(at.getTime() / 1000)),
    iso: at.toISOString(),
  };
}

export interface ExtractedSnippetVar {
  name: string;
  defaultValue: string;
}

/**
 * Extract user-prompted variables from `{{name}}`, `{{name:default}}`, and `{[name]}` placeholders,
 * excluding the 7 auto-expanded built-in dynamic variables.
 */
export function extractCustomSnippetVars(template: string): ExtractedSnippetVar[] {
  const seen = new Map<string, string>();
  const re = /\{\{\s*([a-zA-Z0-9_.-]+)(?::([^}]*))?\s*\}\}|\{\[\s*([a-zA-Z0-9_.-]+)\s*\]\}/g;
  let m = re.exec(template);
  while (m !== null) {
    const name = (m[1] || m[3] || "").trim();
    if (name && !BUILTIN_SET.has(name.toLowerCase())) {
      const def = (m[2] ?? "").trim();
      if (!seen.has(name) || (!seen.get(name) && def)) {
        seen.set(name, def);
      }
    }
    m = re.exec(template);
  }
  return Array.from(seen.entries()).map(([name, defaultValue]) => ({ name, defaultValue }));
}

/** Render a multi-line snippet template with both dynamic built-ins and user values. */
export function renderSnippetContent(
  template: string,
  values: Record<string, string> = {},
  at = new Date(),
): string {
  const builtins = resolveBuiltinSnippetVars(at);
  return template.replace(
    /\{\{\s*([a-zA-Z0-9_.-]+)(?::([^}]*))?\s*\}\}|\{\[\s*([a-zA-Z0-9_.-]+)\s*\]\}/g,
    (full, name1: string | undefined, def1: string | undefined, name2: string | undefined) => {
      const name = (name1 || name2 || "").trim();
      const lower = name.toLowerCase();
      if (BUILTIN_SET.has(lower)) {
        return builtins[lower as BuiltinSnippetVarName];
      }
      if (Object.prototype.hasOwnProperty.call(values, name) && values[name] !== undefined) {
        return values[name];
      }
      if (def1 !== undefined) return def1;
      return full;
    },
  );
}
