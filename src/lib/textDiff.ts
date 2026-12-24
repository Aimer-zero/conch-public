import { diffLines } from "diff";

// Backwards-compatible linear change window for Kubernetes previews.
export function textDiff(before: string, after: string) {
  const a = before.split("\n"),
    b = after.split("\n");
  let start = 0,
    endA = a.length,
    endB = b.length;
  while (start < endA && start < endB && a[start] === b[start]) start++;
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) {
    endA--;
    endB--;
  }
  return { start: start + 1, before: a.slice(start, endA), after: b.slice(start, endB) };
}

export type DiffRowKind = "context" | "added" | "removed";

export interface DiffRow {
  kind: DiffRowKind;
  oldLine: number | null;
  newLine: number | null;
  text: string;
}

export interface SideBySideCell {
  lineNumber: number | null;
  text: string;
  kind: "context" | "added" | "removed" | "empty";
}

export interface SideBySideRow {
  left: SideBySideCell;
  right: SideBySideCell;
}

export interface DiffHunk {
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  header: string;
  omittedBefore: number;
  rows: DiffRow[];
  sideBySide: SideBySideRow[];
}

export interface MultiHunkDiff {
  hunks: DiffHunk[];
  added: number;
  removed: number;
  unchanged: number;
  omittedAfter: number;
}

function splitChangeLines(value: string): string[] {
  if (value === "") return [];
  const lines = value.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines.map((line) => (line.endsWith("\r") ? line.slice(0, -1) : line));
}

function buildSideBySide(rows: DiffRow[]): SideBySideRow[] {
  const result: SideBySideRow[] = [];
  let i = 0;
  while (i < rows.length) {
    const row = rows[i];
    if (row.kind === "context") {
      result.push({
        left: { lineNumber: row.oldLine, text: row.text, kind: "context" },
        right: { lineNumber: row.newLine, text: row.text, kind: "context" },
      });
      i++;
      continue;
    }
    const removed: DiffRow[] = [];
    const added: DiffRow[] = [];
    while (i < rows.length && rows[i].kind === "removed") {
      removed.push(rows[i++]);
    }
    while (i < rows.length && rows[i].kind === "added") {
      added.push(rows[i++]);
    }
    const pairCount = Math.max(removed.length, added.length);
    for (let k = 0; k < pairCount; k++) {
      const rem = removed[k];
      const add = added[k];
      result.push({
        left: rem
          ? { lineNumber: rem.oldLine, text: rem.text, kind: "removed" }
          : { lineNumber: null, text: "", kind: "empty" },
        right: add
          ? { lineNumber: add.newLine, text: add.text, kind: "added" }
          : { lineNumber: null, text: "", kind: "empty" },
      });
    }
  }
  return result;
}

/**
 * Computes real multi-hunk diffs with line numbers, unchanged context collapsing,
 * total +added/-removed counters, and unified + side-by-side row projections.
 */
export function computeMultiHunkDiff(before: string, after: string, contextLines = 3): MultiHunkDiff {
  const ctx = Math.max(0, Math.floor(contextLines));
  const changes = diffLines(before, after);
  const allRows: DiffRow[] = [];
  let oldLine = 1;
  let newLine = 1;
  let added = 0;
  let removed = 0;
  let unchanged = 0;

  for (const part of changes) {
    const lines = splitChangeLines(part.value);
    if (part.added) {
      for (const text of lines) {
        allRows.push({ kind: "added", oldLine: null, newLine: newLine++, text });
        added++;
      }
    } else if (part.removed) {
      for (const text of lines) {
        allRows.push({ kind: "removed", oldLine: oldLine++, newLine: null, text });
        removed++;
      }
    } else {
      for (const text of lines) {
        allRows.push({ kind: "context", oldLine: oldLine++, newLine: newLine++, text });
        unchanged++;
      }
    }
  }

  const changedIndices: number[] = [];
  for (let i = 0; i < allRows.length; i++) {
    if (allRows[i].kind !== "context") changedIndices.push(i);
  }
  if (changedIndices.length === 0) {
    return { hunks: [], added: 0, removed: 0, unchanged, omittedAfter: 0 };
  }

  // Build merged [start, end] ranges with contextLines around each change.
  const ranges: Array<[number, number]> = [];
  for (const idx of changedIndices) {
    const start = Math.max(0, idx - ctx);
    const end = Math.min(allRows.length - 1, idx + ctx);
    const prev = ranges[ranges.length - 1];
    if (prev && start <= prev[1] + 1) {
      prev[1] = Math.max(prev[1], end);
    } else {
      ranges.push([start, end]);
    }
  }

  const hunks: DiffHunk[] = [];
  let prevEnd = -1;
  for (const [start, end] of ranges) {
    const rows = allRows.slice(start, end + 1);
    const oldCount = rows.filter((r) => r.oldLine !== null).length;
    const newCount = rows.filter((r) => r.newLine !== null).length;
    const firstOld = rows.find((r) => r.oldLine !== null)?.oldLine;
    const firstNew = rows.find((r) => r.newLine !== null)?.newLine;
    const oldStart = firstOld ?? (start === 0 ? 0 : (allRows[start - 1]?.oldLine ?? 0));
    const newStart = firstNew ?? (start === 0 ? 0 : (allRows[start - 1]?.newLine ?? 0));
    hunks.push({
      oldStart,
      oldCount,
      newStart,
      newCount,
      header: `@@ -${oldStart},${oldCount} +${newStart},${newCount} @@`,
      omittedBefore: start - (prevEnd + 1),
      rows,
      sideBySide: buildSideBySide(rows),
    });
    prevEnd = end;
  }

  const omittedAfter = Math.max(0, allRows.length - 1 - prevEnd);
  return { hunks, added, removed, unchanged, omittedAfter };
}
