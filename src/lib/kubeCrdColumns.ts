import type { KubeCrdColumnSpec } from "./kube";

const STORAGE_KEY = "conch.kube.crd-columns.v1";
export const MAX_CRD_CUSTOM_COLUMNS = 6;

export const CRD_JSONPATH_PRESETS: Array<{ labelZh: string; labelEn: string; spec: KubeCrdColumnSpec }> = [
  {
    labelZh: "Ready 状态",
    labelEn: "Ready Status",
    spec: { name: "Ready", jsonPath: '.status.conditions[?(@.type=="Ready")].status' },
  },
  {
    labelZh: "阶段 Phase",
    labelEn: "Phase",
    spec: { name: "Phase", jsonPath: ".status.phase" },
  },
  {
    labelZh: "副本数",
    labelEn: "Replicas",
    spec: { name: "Replicas", jsonPath: ".spec.replicas" },
  },
  {
    labelZh: "镜像",
    labelEn: "Image",
    spec: { name: "Image", jsonPath: ".spec.image" },
  },
  {
    labelZh: "Generation",
    labelEn: "Generation",
    spec: { name: "Gen", jsonPath: ".metadata.generation" },
  },
];

function readStore(): Record<string, KubeCrdColumnSpec[]> {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    return parsed as Record<string, KubeCrdColumnSpec[]>;
  } catch {
    return {};
  }
}

function writeStore(map: Record<string, KubeCrdColumnSpec[]>): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(map));
  } catch {
    // Ignore quota or private-mode errors
  }
}

export function sanitizeCrdColumnSpecs(cols: KubeCrdColumnSpec[]): KubeCrdColumnSpec[] {
  const out: KubeCrdColumnSpec[] = [];
  for (const item of cols) {
    if (!item || typeof item !== "object") continue;
    const name = String(item.name ?? "").trim();
    const jsonPath = String(item.jsonPath ?? "").trim();
    if (!name || !jsonPath) continue;
    if (name.length > 64 || jsonPath.length > 256) continue;
    out.push({ name, jsonPath });
    if (out.length >= MAX_CRD_CUSTOM_COLUMNS) break;
  }
  return out;
}

export function validateCrdColumnSpecs(cols: KubeCrdColumnSpec[], en = false): string | null {
  if (cols.length > MAX_CRD_CUSTOM_COLUMNS) {
    return en
      ? `Up to ${MAX_CRD_CUSTOM_COLUMNS} custom columns are supported.`
      : `最多支持配置 ${MAX_CRD_CUSTOM_COLUMNS} 个自定义列。`;
  }
  for (let i = 0; i < cols.length; i++) {
    const name = cols[i].name.trim();
    const jsonPath = cols[i].jsonPath.trim();
    if (!name || !jsonPath) {
      return en
        ? `Column #${i + 1}: both name and JSONPath are required.`
        : `第 ${i + 1} 列：列名和 JSONPath 表达式均不能为空。`;
    }
    if (name.length > 64 || jsonPath.length > 256) {
      return en ? `Column #${i + 1}: name or JSONPath is too long.` : `第 ${i + 1} 列：名称或表达式过长。`;
    }
  }
  return null;
}

export function getCrdCustomColumns(crdName: string): KubeCrdColumnSpec[] {
  if (!crdName) return [];
  const store = readStore();
  const list = store[crdName];
  if (!Array.isArray(list)) return [];
  return sanitizeCrdColumnSpecs(list);
}

export function setCrdCustomColumns(crdName: string, cols: KubeCrdColumnSpec[]): KubeCrdColumnSpec[] {
  if (!crdName) return [];
  const clean = sanitizeCrdColumnSpecs(cols);
  const store = readStore();
  if (clean.length === 0) {
    delete store[crdName];
  } else {
    store[crdName] = clean;
  }
  writeStore(store);
  return clean;
}

export function clearCrdCustomColumns(crdName: string): void {
  if (!crdName) return;
  const store = readStore();
  if (crdName in store) {
    delete store[crdName];
    writeStore(store);
  }
}
