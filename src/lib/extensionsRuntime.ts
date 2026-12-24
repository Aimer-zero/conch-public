/**
 * Runtime loader & safe evaluator for Conch Declarative UI Extensions.
 *
 * Bridges enabled manifests (`~/.conch/extensions/<id>/manifest.json`) into:
 * - Extra columns on Kubernetes resource tables (`KubernetesResourceTable`)
 * - Extra key-value sections on Kubernetes resource drawers (`KubernetesDrawer`)
 * - Custom Command Palette (`⌘K`) actions (`useAppPaletteActions`)
 */

import { useEffect, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { PaletteAction } from "../components/CommandPalette";
import { dispatchConchDeepLink, mapDeepLinkTypeToKubeView, parseConchDeepLink } from "./deepLinks";
import type { KubeResourceRow } from "./kube";
import {
  workspaceToolsIpc,
  type ExtensionDetailsSection,
  type ExtensionPage,
  type ExtensionRowAction,
  type ExtensionTableColumn,
  type InstalledExtension,
} from "./workspaceToolsIpc";

export const EXTENSIONS_CHANGED_EVENT = "conch:extensions-changed";

let cachedExtensions: InstalledExtension[] = [];
let cachedSafeMode = false;
let loadedOnce = false;
let inflight: Promise<InstalledExtension[]> | null = null;

export function getCachedExtensions(): InstalledExtension[] {
  return cachedExtensions;
}

export function isExtensionsSafeMode(): boolean {
  return cachedSafeMode;
}

export function notifyExtensionsChanged(next?: {
  extensions: InstalledExtension[];
  safeMode?: boolean;
}): void {
  if (next) {
    cachedExtensions = Array.isArray(next.extensions) ? next.extensions : [];
    cachedSafeMode = Boolean(next.safeMode);
    loadedOnce = true;
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(EXTENSIONS_CHANGED_EVENT));
  }
}

export async function refreshInstalledExtensions(): Promise<InstalledExtension[]> {
  if (inflight) return inflight;
  inflight = Promise.resolve()
    .then(() => workspaceToolsIpc.extensionsList())
    .then((overview) => {
      if (overview && Array.isArray(overview.extensions)) {
        cachedExtensions = overview.extensions;
        cachedSafeMode = Boolean(overview.safeMode);
        loadedOnce = true;
      }
      if (typeof window !== "undefined") {
        window.dispatchEvent(new CustomEvent(EXTENSIONS_CHANGED_EVENT));
      }
      return cachedExtensions;
    })
    .catch(() => cachedExtensions)
    .finally(() => {
      inflight = null;
    });
  return inflight;
}

export function useInstalledExtensions(): InstalledExtension[] {
  const [items, setItems] = useState<InstalledExtension[]>(() => cachedExtensions);

  useEffect(() => {
    const sync = () => setItems([...cachedExtensions]);
    window.addEventListener(EXTENSIONS_CHANGED_EVENT, sync);
    if (!loadedOnce) {
      void refreshInstalledExtensions();
    }
    return () => {
      window.removeEventListener(EXTENSIONS_CHANGED_EVENT, sync);
    };
  }, []);

  return items;
}

export function matchesExtensionKind(declaredKind: string, actualKind: string): boolean {
  const raw = declaredKind.trim();
  if (!raw) return false;
  if (raw === "*") return true;
  if (raw.toLowerCase() === actualKind.toLowerCase()) return true;
  return mapDeepLinkTypeToKubeView(raw).toLowerCase() === actualKind.toLowerCase();
}

/**
 * Safely evaluates a declarative dot-path expression against a Kubernetes resource row.
 * Supported paths: `name`, `namespace`, `uid`, `attention`, `columns.0`..`2`, `details.<Key>`.
 */
export function extractExtensionField(row: KubeResourceRow, fieldPath: string): string {
  const path = fieldPath.trim();
  if (!path) return "—";
  const lower = path.toLowerCase();
  if (lower === "name") return row.name || "—";
  if (lower === "namespace") return row.namespace || "—";
  if (lower === "uid") return row.uid || "—";
  if (lower === "attention") return row.attention ? "warning" : "ok";

  if (lower.startsWith("columns.")) {
    const idx = Number.parseInt(lower.slice("columns.".length), 10);
    if (Number.isInteger(idx) && idx >= 0 && idx < row.columns.length) {
      const val = row.columns[idx]?.trim();
      return val ? val.slice(0, 240) : "—";
    }
    return "—";
  }

  const detailKey = lower.startsWith("details.") ? path.slice("details.".length).trim() : path;
  if (detailKey && Array.isArray(row.details)) {
    const needle = detailKey.toLowerCase();
    const exact = row.details.find(([k]) => k.trim().toLowerCase() === needle);
    if (exact && exact[1]?.trim()) {
      return exact[1].trim().slice(0, 240);
    }
    const partial = row.details.find(([k]) => k.trim().toLowerCase().includes(needle));
    if (partial && partial[1]?.trim()) {
      return partial[1].trim().slice(0, 240);
    }
  }
  return "—";
}

export interface ActiveExtensionColumn {
  extensionId: string;
  extensionName: string;
  column: ExtensionTableColumn;
}

export interface ActiveExtensionDetailsSection {
  extensionId: string;
  extensionName: string;
  section: ExtensionDetailsSection;
}

export function getExtensionColumnsForKind(
  extensions: InstalledExtension[],
  kind: string,
): ActiveExtensionColumn[] {
  const out: ActiveExtensionColumn[] = [];
  for (const ext of extensions) {
    if (!ext.enabled || !ext.manifest?.tableColumns?.length) continue;
    for (const column of ext.manifest.tableColumns) {
      if (matchesExtensionKind(column.tableKind, kind)) {
        out.push({
          extensionId: ext.manifest.id,
          extensionName: ext.manifest.name,
          column,
        });
      }
    }
  }
  return out;
}

export function getExtensionDetailsSectionsForKind(
  extensions: InstalledExtension[],
  kind: string,
): ActiveExtensionDetailsSection[] {
  const out: ActiveExtensionDetailsSection[] = [];
  for (const ext of extensions) {
    if (!ext.enabled || !ext.manifest?.detailsSections?.length) continue;
    for (const section of ext.manifest.detailsSections) {
      if (matchesExtensionKind(section.resourceKind, kind)) {
        out.push({
          extensionId: ext.manifest.id,
          extensionName: ext.manifest.name,
          section,
        });
      }
    }
  }
  return out;
}

export interface ActiveExtensionPage {
  extensionId: string;
  extensionName: string;
  page: ExtensionPage;
}

export interface ActiveExtensionRowAction {
  extensionId: string;
  extensionName: string;
  action: ExtensionRowAction;
}

export function getExtensionPages(extensions: InstalledExtension[]): ActiveExtensionPage[] {
  const out: ActiveExtensionPage[] = [];
  for (const ext of extensions) {
    if (!ext.enabled || !ext.manifest?.pages?.length) continue;
    for (const page of ext.manifest.pages) {
      out.push({
        extensionId: ext.manifest.id,
        extensionName: ext.manifest.name,
        page,
      });
    }
  }
  return out;
}

export function getExtensionRowActionsForKind(
  extensions: InstalledExtension[],
  kind: string,
): ActiveExtensionRowAction[] {
  const out: ActiveExtensionRowAction[] = [];
  for (const ext of extensions) {
    if (!ext.enabled || !ext.manifest?.rowActions?.length) continue;
    for (const action of ext.manifest.rowActions) {
      if (matchesExtensionKind(action.resourceKind, kind)) {
        out.push({
          extensionId: ext.manifest.id,
          extensionName: ext.manifest.name,
          action,
        });
      }
    }
  }
  return out;
}

export function interpolateExtensionTarget(
  template: string,
  vars: { cluster?: string; namespace?: string; name?: string; kind?: string },
): string {
  return template
    .replace(/\{cluster\}/g, encodeURIComponent(vars.cluster ?? ""))
    .replace(/\{namespace\}/g, encodeURIComponent(vars.namespace ?? ""))
    .replace(/\{name\}/g, encodeURIComponent(vars.name ?? ""))
    .replace(/\{kind\}/g, encodeURIComponent(vars.kind ?? ""));
}

export function executeExtensionTarget(extensionId: string, target: string): void {
  const trimmed = target.trim();
  if (!trimmed.startsWith("conch://") && !trimmed.startsWith("https://")) return;
  try {
    if (trimmed.startsWith("conch://")) {
      const parsed = parseConchDeepLink(trimmed);
      if (!parsed) throw new Error(`Invalid conch:// deep-link: ${trimmed}`);
      dispatchConchDeepLink(parsed);
    } else {
      void openUrl(trimmed).catch(() => {
        window.open(trimmed, "_blank", "noopener,noreferrer");
      });
    }
  } catch (err) {
    void workspaceToolsIpc
      .extensionsReportCrash(extensionId, String(err))
      .then((next) => notifyExtensionsChanged(next))
      .catch(() => {});
  }
}

export function buildExtensionPaletteActions(
  extensions: InstalledExtension[],
  groupLabel: string,
): PaletteAction[] {
  const actions: PaletteAction[] = [];
  for (const ext of extensions) {
    if (!ext.enabled || !ext.manifest?.commands?.length) continue;
    for (const cmd of ext.manifest.commands) {
      const target = cmd.target.trim();
      if (!target.startsWith("conch://") && !target.startsWith("https://")) continue;
      actions.push({
        id: `ext-${ext.manifest.id}-${cmd.id}`,
        label: cmd.title,
        hint: `${ext.manifest.name} · ${target.startsWith("conch://") ? "conch://" : "https://"}`,
        keywords: `${ext.manifest.id} ${ext.manifest.name} ${cmd.id} extension`,
        group: groupLabel,
        run: () => executeExtensionTarget(ext.manifest.id, target),
      });
    }
  }
  return actions;
}
