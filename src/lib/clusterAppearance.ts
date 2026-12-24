/**
 * Per-cluster visual identity (`cluster-appearance`) & Cluster Groups.
 *
 * Follows Conch's Pure Ink-Black discipline: curated muted accent swatches so
 * prod/staging/dev/region clusters are immediately distinguishable across the
 * sidebar, tabs, hotbar, and multi-cluster live resource table without neon glare.
 */

import { KUBE_CLUSTER_PREFS_EVENT, readClusterPrefs, saveClusterPrefs } from "./kubeClusterPrefs";
import type { KubeScope } from "./kube";

export const CLUSTER_APPEARANCE_GLOBAL_KEY = "conch.kube.clusterColorsEnabled.v1";

export const CLUSTER_ACCENT_SWATCHES = [
  { id: "graphite", label: "Titanium", hex: "#9ea4b0" },
  { id: "blue", label: "Apple Blue", hex: "#5b9bf8" },
  { id: "emerald", label: "Emerald", hex: "#4cc38a" },
  { id: "amber", label: "Amber", hex: "#d99b52" },
  { id: "crimson", label: "Crimson", hex: "#e56b6f" },
  { id: "teal", label: "Teal", hex: "#4db8b0" },
  { id: "indigo", label: "Slate Indigo", hex: "#7c8be8" },
  { id: "bronze", label: "Bronze", hex: "#b88962" },
] as const;

export function isClusterColorsEnabled(): boolean {
  try {
    return localStorage.getItem(CLUSTER_APPEARANCE_GLOBAL_KEY) !== "false";
  } catch {
    return true;
  }
}

export function setClusterColorsEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(CLUSTER_APPEARANCE_GLOBAL_KEY, enabled ? "true" : "false");
    window.dispatchEvent(new Event(KUBE_CLUSTER_PREFS_EVENT));
  } catch {
    // Ignore storage errors.
  }
}

export function deriveClusterColor(clusterId: string): string {
  let hash = 2166136261;
  for (let i = 0; i < clusterId.length; i += 1) {
    hash ^= clusterId.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  const idx = Math.abs(hash) % CLUSTER_ACCENT_SWATCHES.length;
  return CLUSTER_ACCENT_SWATCHES[idx].hex;
}

export function clusterMonogram(name: string): string {
  const clean = name.trim().replace(/^[^a-zA-Z0-9\u4e00-\u9fa5]+/, "");
  if (!clean) return "K8";
  const parts = clean.split(/[-_./:\s]+/).filter(Boolean);
  if (parts.length >= 2) {
    return (parts[0][0] + parts[1][0]).toUpperCase();
  }
  return clean.slice(0, 2).toUpperCase();
}

export interface ResolvedClusterAppearance {
  color: string;
  iconDataUrl?: string;
  groupName: string;
  monogram: string;
}

export function resolveClusterAppearance(
  scope: Pick<KubeScope, "context" | "profile" | "connectionId">,
  displayName?: string,
): ResolvedClusterAppearance {
  const prefs = readClusterPrefs(scope);
  const enabled = isClusterColorsEnabled();
  const baseKey = scope.connectionId || `${scope.profile ?? "local"}:${scope.context}`;
  const color = !enabled
    ? ""
    : prefs.accentColor?.trim() ||
      (prefs.production || prefs.env === "prod"
        ? "#e56b6f"
        : prefs.env === "staging"
          ? "#d99b52"
          : prefs.env === "dev"
            ? "#4cc38a"
            : deriveClusterColor(baseKey));
  return {
    color,
    iconDataUrl: prefs.iconDataUrl,
    groupName: prefs.groupName?.trim() ?? "",
    monogram: clusterMonogram(displayName || scope.context),
  };
}

export function saveClusterAppearance(
  scope: Pick<KubeScope, "context" | "profile" | "connectionId">,
  patch: { accentColor?: string; iconDataUrl?: string; groupName?: string },
): void {
  const safeIcon =
    patch.iconDataUrl !== undefined
      ? patch.iconDataUrl.startsWith("data:image/") && patch.iconDataUrl.length <= 96 * 1024
        ? patch.iconDataUrl
        : ""
      : undefined;
  saveClusterPrefs(scope, {
    ...(patch.accentColor !== undefined ? { accentColor: patch.accentColor || undefined } : {}),
    ...(safeIcon !== undefined ? { iconDataUrl: safeIcon || undefined } : {}),
    ...(patch.groupName !== undefined ? { groupName: patch.groupName.trim() || undefined } : {}),
  });
}
