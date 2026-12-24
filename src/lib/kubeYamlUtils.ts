export interface RemovedManagedFieldsBlock {
  indent: number;
  lines: string[];
  previousLine: string | null;
}

export interface StripManagedFieldsResult {
  cleaned: string;
  removed: RemovedManagedFieldsBlock | null;
  removedLineCount: number;
}

function lineIndent(line: string): number {
  let i = 0;
  while (i < line.length && (line[i] === " " || line[i] === "\t")) i++;
  return i;
}

export function hasManagedFieldsYaml(yaml: string): boolean {
  return /^[ \t]+managedFields\s*:/m.test(yaml);
}

/**
 * Strips the Kubernetes `metadata.managedFields:` block from a YAML document
 * while returning enough context to restore it losslessly if the user turns the toggle off.
 */
export function stripManagedFieldsYaml(yaml: string): StripManagedFieldsResult {
  if (!yaml) return { cleaned: yaml, removed: null, removedLineCount: 0 };
  const hadTrailingNewline = yaml.endsWith("\n");
  const lines = (hadTrailingNewline ? yaml.slice(0, -1) : yaml).split("\n");
  const startIdx = lines.findIndex((line) => /^[ \t]+managedFields\s*:/.test(line));
  if (startIdx < 0) {
    return { cleaned: yaml, removed: null, removedLineCount: 0 };
  }
  const baseIndent = lineIndent(lines[startIdx]);
  let endIdx = startIdx + 1;
  while (endIdx < lines.length) {
    const line = lines[endIdx];
    const trimmed = line.trim();
    if (trimmed === "") {
      // Only include blank lines if followed by a deeper indented line
      let lookahead = endIdx + 1;
      while (lookahead < lines.length && lines[lookahead].trim() === "") lookahead++;
      if (lookahead < lines.length && lineIndent(lines[lookahead]) > baseIndent) {
        endIdx++;
        continue;
      }
      break;
    }
    const ind = lineIndent(line);
    if (ind > baseIndent || (ind === baseIndent && trimmed.startsWith("-"))) {
      endIdx++;
      continue;
    }
    break;
  }

  const removedLines = lines.slice(startIdx, endIdx);
  const keptLines = [...lines.slice(0, startIdx), ...lines.slice(endIdx)];
  const cleaned = keptLines.join("\n") + (hadTrailingNewline ? "\n" : "");
  return {
    cleaned,
    removed: {
      indent: baseIndent,
      lines: removedLines,
      previousLine: startIdx > 0 ? lines[startIdx - 1] : null,
    },
    removedLineCount: removedLines.length,
  };
}

/**
 * Re-attaches a previously stripped `managedFields:` block back into an edited YAML document.
 */
export function restoreManagedFieldsYaml(yaml: string, removed: RemovedManagedFieldsBlock | null): string {
  if (!removed || !removed.lines.length || hasManagedFieldsYaml(yaml)) return yaml;
  const hadTrailingNewline = yaml.endsWith("\n");
  const lines = (hadTrailingNewline ? yaml.slice(0, -1) : yaml).split("\n");

  // Prefer inserting immediately after the remembered anchor line if unique/present
  let insertAt = -1;
  if (removed.previousLine !== null) {
    const anchorIdx = lines.findIndex((line) => line === removed.previousLine);
    if (anchorIdx >= 0) insertAt = anchorIdx + 1;
  }

  // Fallback: insert at the end of top-level `metadata:` section
  if (insertAt < 0) {
    const metaIdx = lines.findIndex((line) => /^metadata\s*:/.test(line));
    if (metaIdx >= 0) {
      let i = metaIdx + 1;
      while (i < lines.length) {
        const trimmed = lines[i].trim();
        if (trimmed && lineIndent(lines[i]) === 0) break;
        i++;
      }
      insertAt = i;
    } else {
      insertAt = lines.length;
    }
  }

  const merged = [...lines.slice(0, insertAt), ...removed.lines, ...lines.slice(insertAt)];
  return merged.join("\n") + (hadTrailingNewline ? "\n" : "");
}
