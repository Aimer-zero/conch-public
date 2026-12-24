import type { Terminal } from "@xterm/xterm";
export interface Snippet {
  id: string;
  name: string;
  command: string;
}
export function validSnippet(s: Snippet): boolean {
  return (
    !!s.name.trim() &&
    s.name.length <= 80 &&
    !!s.command.trim() &&
    s.command.length <= 4096 &&
    !/[\x00-\x1f\x7f-\x9f\u2028\u2029]/.test(s.command)
  );
}
export interface TerminalMatch {
  row: number;
  col: number;
  length: number;
}
// Literal line search, mapping UTF-16 offsets back to terminal cells (wide CJK + emoji).
export function terminalMatches(term: Terminal, query: string, sensitive: boolean): TerminalMatch[] {
  if (!query || query.length > 256) return [];
  const needle = sensitive ? query : query.toLowerCase();
  // Unicode case folding can change length; exact-case mode remains available for those characters.
  if (needle.length !== query.length) return [];
  const b = term.buffer.active;
  const matches: TerminalMatch[] = [];
  for (let row = 0; row < b.length && matches.length < 500; row++) {
    const line = b.getLine(row);
    if (!line) continue;
    // Fast pre-filter via xterm's native translateToString to skip non-matching rows in O(1) without getCell() churn.
    if (typeof line.translateToString === "function") {
      const quickRaw = line.translateToString(true);
      if (!quickRaw) continue;
      const quickHaystack = sensitive ? quickRaw : quickRaw.toLowerCase();
      if (!quickHaystack.includes(needle)) continue;
    }
    let text = "";
    const starts: number[] = [];
    const ends: number[] = [];
    for (let col = 0; col < line.length; col++) {
      const cell = line.getCell(col);
      if (!cell || cell.getWidth() === 0) continue;
      const chars = cell.getChars() || " ";
      text += chars;
      for (let i = 0; i < chars.length; i++) {
        starts.push(col);
        ends.push(col + cell.getWidth());
      }
    }
    const haystack = sensitive ? text : text.toLowerCase();
    if (haystack.length !== text.length) continue;
    let from = 0;
    while (matches.length < 500) {
      const i = haystack.indexOf(needle, from);
      if (i < 0) break;
      matches.push({ row, col: starts[i], length: ends[i + needle.length - 1] - starts[i] });
      from = i + needle.length;
    }
  }
  return matches;
}
