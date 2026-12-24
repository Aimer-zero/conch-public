export type HelmFieldKind = "boolean" | "number" | "string";

export interface HelmFormField {
  path: string;
  section: string;
  key: string;
  kind: HelmFieldKind;
  value: string;
  lineIndex: number;
  indent: number;
}

/**
 * Extracts editable scalar fields (top-level and 1-level nested YAML mappings)
 * from a Helm `values.yaml` document for instant visual form editing.
 */
export function extractHelmFormFields(yaml: string, maxFields = 40): HelmFormField[] {
  const lines = yaml.replace(/\r\n/g, "\n").split("\n");
  const fields: HelmFormField[] = [];
  let currentSection = "";

  for (let i = 0; i < lines.length && fields.length < maxFields; i++) {
    const raw = lines[i];
    const trimmed = raw.trim();
    if (!trimmed || trimmed.startsWith("#") || trimmed.startsWith("---")) continue;
    const indent = raw.length - raw.trimStart().length;
    if (indent === 0) {
      currentSection = "";
    }
    if (trimmed.startsWith("- ")) continue;

    const colon = trimmed.indexOf(":");
    if (colon <= 0) continue;
    const key = trimmed.slice(0, colon).trim();
    if (!/^[A-Za-z0-9_.-]+$/.test(key)) continue;

    const rest = trimmed.slice(colon + 1).trim();
    // Section header (e.g. `image:` or `service:`)
    if (!rest || rest.startsWith("#")) {
      if (indent === 0) currentSection = key;
      continue;
    }
    // Skip block scalars, inline objects/arrays
    if (rest.startsWith("|") || rest.startsWith(">") || rest.startsWith("{") || rest.startsWith("[")) {
      continue;
    }
    // Only extract top-level (indent 0) or direct children of a top-level section (indent 2..4)
    if (indent > 4 || (indent > 0 && !currentSection)) continue;

    // Strip inline comment when unquoted
    let cleaned = rest;
    if (!cleaned.startsWith('"') && !cleaned.startsWith("'")) {
      const hashIdx = cleaned.indexOf(" #");
      if (hashIdx >= 0) cleaned = cleaned.slice(0, hashIdx).trim();
    }
    let kind: HelmFieldKind = "string";
    let unquoted = cleaned;
    if (cleaned === "true" || cleaned === "false") {
      kind = "boolean";
    } else if (/^-?\d+(?:\.\d+)?$/.test(cleaned)) {
      kind = "number";
    } else if (
      (cleaned.startsWith('"') && cleaned.endsWith('"') && cleaned.length >= 2) ||
      (cleaned.startsWith("'") && cleaned.endsWith("'") && cleaned.length >= 2)
    ) {
      unquoted = cleaned.slice(1, -1);
    } else if (cleaned === "null" || cleaned === "~") {
      unquoted = "";
    }

    const section = indent > 0 ? currentSection : "";
    const path = section ? `${section}.${key}` : key;
    fields.push({ path, section, key, kind, value: unquoted, lineIndex: i, indent });
  }
  return fields;
}

/**
 * Applies a single field edit back into the YAML string in place, preserving
 * surrounding comments, order, and formatting.
 */
export function applyHelmFormField(yaml: string, field: HelmFormField, nextValue: string): string {
  const lines = yaml.replace(/\r\n/g, "\n").split("\n");
  if (field.lineIndex < 0 || field.lineIndex >= lines.length) return yaml;
  const prefix = " ".repeat(field.indent);
  let serialized = nextValue;
  if (field.kind === "boolean") {
    serialized = nextValue === "true" ? "true" : "false";
  } else if (field.kind === "number") {
    serialized = /^-?\d+(?:\.\d+)?$/.test(nextValue.trim()) ? nextValue.trim() : "0";
  } else {
    const needsQuotes =
      nextValue === "" ||
      nextValue === "true" ||
      nextValue === "false" ||
      nextValue === "null" ||
      /[:#{}[\],&*?|>!%@`'"\s]/.test(nextValue);
    serialized = needsQuotes ? JSON.stringify(nextValue) : nextValue;
  }
  lines[field.lineIndex] = `${prefix}${field.key}: ${serialized}`;
  return lines.join("\n");
}
