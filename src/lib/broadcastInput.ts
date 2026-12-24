import { create } from "zustand";
import { workspaceId, type Tab } from "../stores/session/types";
import { getHostEnv } from "./pasteGuard";

export type BroadcastGroup = "A" | "B" | "C" | "D";

export const BROADCAST_GROUPS: readonly BroadcastGroup[] = ["A", "B", "C", "D"] as const;

export const BROADCAST_GROUP_META: Record<
  BroadcastGroup,
  { label: string; badgeClass: string; dotClass: string }
> = {
  A: {
    label: "A",
    badgeClass: "border-ok/40 bg-ok/15 text-ok",
    dotClass: "bg-ok",
  },
  B: {
    label: "B",
    badgeClass: "border-warn/40 bg-warn/15 text-warn",
    dotClass: "bg-warn",
  },
  C: {
    label: "C",
    badgeClass: "border-neutral-400/40 bg-neutral-400/15 text-neutral-200",
    dotClass: "bg-neutral-300",
  },
  D: {
    label: "D",
    badgeClass: "border-danger/40 bg-danger/15 text-danger",
    dotClass: "bg-danger",
  },
};

interface BroadcastState {
  byWorkspace: Record<string, boolean>;
  allowProduction: Record<string, boolean>;
  groupByTab: Record<string, BroadcastGroup | null>;
  toggle: (wsId: string) => void;
  setEnabled: (wsId: string, enabled: boolean) => void;
  setAllowProduction: (wsId: string, allow: boolean) => void;
  setTabGroup: (tabId: string, group: BroadcastGroup | null) => void;
  clearTabGroup: (tabId: string) => void;
}

export const useBroadcastStore = create<BroadcastState>((set) => ({
  byWorkspace: {},
  allowProduction: {},
  groupByTab: {},
  toggle: (wsId) =>
    set((s) => ({
      byWorkspace: { ...s.byWorkspace, [wsId]: !s.byWorkspace[wsId] },
      // Turning broadcast off always resets the explicit production override back to safe default.
      allowProduction: s.byWorkspace[wsId] ? { ...s.allowProduction, [wsId]: false } : s.allowProduction,
    })),
  setEnabled: (wsId, enabled) =>
    set((s) => ({
      byWorkspace: { ...s.byWorkspace, [wsId]: enabled },
      allowProduction: enabled ? s.allowProduction : { ...s.allowProduction, [wsId]: false },
    })),
  setAllowProduction: (wsId, allow) =>
    set((s) => ({
      allowProduction: { ...s.allowProduction, [wsId]: allow },
    })),
  setTabGroup: (tabId, group) =>
    set((s) => ({
      groupByTab: { ...s.groupByTab, [tabId]: group },
    })),
  clearTabGroup: (tabId) =>
    set((s) => {
      if (!(tabId in s.groupByTab)) return s;
      const next = { ...s.groupByTab };
      delete next[tabId];
      return { groupByTab: next };
    }),
}));

export function isProductionTab(tab: Pick<Tab, "hostId"> | undefined): boolean {
  return !!tab?.hostId && getHostEnv(tab.hostId) === "prod";
}

/**
 * Detect interactive secret / password / passphrase / OTP prompts so broadcast
 * automatically pauses and never leaks credentials to sibling terminals.
 */
const PASSWORD_PROMPT_RE =
  /(?:(?:^|\s)(?:\[sudo\]\s*)?(?:password|passphrase|enter\s+pin|verification\s+code|one-time\s+code|otp|token|secret)(?:\s+for\s+[^\n:：]+)?|(?:密码|口令))\s*[:：]\s*$/i;

export function isPasswordPromptLine(line: string): boolean {
  const trimmed = line.trim();
  if (!trimmed || trimmed.length > 180) return false;
  return PASSWORD_PROMPT_RE.test(trimmed);
}

/**
 * Translate keyboard backspace byte (`0x7F` DEL vs `0x08` BS) per target host preference.
 */
export function applyBackspaceSequence(data: string, sequence?: "del" | "bs" | string): string {
  if (!data || !sequence) return data;
  const normalized = sequence.toLowerCase();
  if (normalized === "bs" || normalized === "ctrl_h" || normalized === "0x08") {
    return data.replace(/\x7f/g, "\x08");
  }
  if (normalized === "del" || normalized === "0x7f") {
    return data;
  }
  return data;
}

/**
 * Return all peer open shell-mode session IDs that should receive mirrored keyboard input.
 * - If the source tab belongs to a color-coded Broadcast Group (A/B/C/D), routes to all
 *   other open shell tabs in that same group (respecting production-host protection).
 * - Otherwise, falls back to same-workspace split broadcast when `enabled` is true.
 */
export function resolveBroadcastPeers(
  tabs: Tab[],
  sourceTab: Tab | undefined,
  enabled: boolean,
  allowProduction = false,
  groupByTab?: Record<string, BroadcastGroup | null>,
): string[] {
  if (!sourceTab || sourceTab.view !== "shell" || sourceTab.status !== "open") return [];
  const groups = groupByTab ?? useBroadcastStore.getState().groupByTab;
  const sourceGroup = groups[sourceTab.id] ?? null;

  if (sourceGroup) {
    return tabs
      .filter(
        (t) =>
          t.sessionId !== sourceTab.sessionId &&
          groups[t.id] === sourceGroup &&
          t.view === "shell" &&
          t.status === "open" &&
          (allowProduction || !isProductionTab(t)),
      )
      .map((t) => t.sessionId);
  }

  if (!enabled) return [];
  const ws = workspaceId(sourceTab);
  return tabs
    .filter(
      (t) =>
        t.sessionId !== sourceTab.sessionId &&
        workspaceId(t) === ws &&
        t.view === "shell" &&
        t.status === "open" &&
        (allowProduction || !isProductionTab(t)),
    )
    .map((t) => t.sessionId);
}

/** Count open shell peer tabs currently protected (excluded) because they are tagged production. */
export function countExcludedProdPeers(
  tabs: Tab[],
  sourceTab: Tab | undefined,
  enabled: boolean,
  allowProduction = false,
  groupByTab?: Record<string, BroadcastGroup | null>,
): number {
  if (allowProduction || !sourceTab || sourceTab.view !== "shell" || sourceTab.status !== "open") return 0;
  const groups = groupByTab ?? useBroadcastStore.getState().groupByTab;
  const sourceGroup = groups[sourceTab.id] ?? null;
  if (sourceGroup) {
    return tabs.filter(
      (t) =>
        t.sessionId !== sourceTab.sessionId &&
        groups[t.id] === sourceGroup &&
        t.view === "shell" &&
        t.status === "open" &&
        isProductionTab(t),
    ).length;
  }
  if (!enabled) return 0;
  const ws = workspaceId(sourceTab);
  return tabs.filter(
    (t) =>
      t.sessionId !== sourceTab.sessionId &&
      workspaceId(t) === ws &&
      t.view === "shell" &&
      t.status === "open" &&
      isProductionTab(t),
  ).length;
}
