export interface KubePaletteClusterEntry {
  key: string;
  label: string;
  context: string;
  connectionId?: string;
}

export interface KubePaletteSnapshot {
  clusters: KubePaletteClusterEntry[];
  activeClusterKey?: string;
  namespaces: string[];
}

export type KubePaletteAction =
  | { type: "openTool"; tool: "security" }
  | { type: "openResource"; resource: "cost" | "autoscalingOverview" | "validatingAdmissionPolicies" }
  | { type: "switchCluster"; clusterKey: string }
  | { type: "switchNamespace"; namespace: string };

export const KUBE_PALETTE_ACTION_EVENT = "conch:kube-palette-action";
export const KUBE_PALETTE_SNAPSHOT_EVENT = "conch:kube-palette-snapshot";

let currentSnapshot: KubePaletteSnapshot = { clusters: [], namespaces: [] };
let pendingAction: KubePaletteAction | null = null;

export function getKubePaletteSnapshot(): KubePaletteSnapshot {
  return currentSnapshot;
}

export function publishKubePaletteSnapshot(snapshot: KubePaletteSnapshot) {
  currentSnapshot = snapshot;
  window.dispatchEvent(new CustomEvent(KUBE_PALETTE_SNAPSHOT_EVENT));
}

export function dispatchKubePaletteAction(action: KubePaletteAction) {
  pendingAction = action;
  window.dispatchEvent(new CustomEvent<KubePaletteAction>(KUBE_PALETTE_ACTION_EVENT, { detail: action }));
}

export function consumePendingKubePaletteAction(): KubePaletteAction | null {
  const next = pendingAction;
  pendingAction = null;
  return next;
}
