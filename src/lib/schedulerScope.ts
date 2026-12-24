/**
 * Explicit scheduled job target-scope semantics shared across ScheduleJobDialog and SchedulerPanel.
 * Eliminates the ambiguity where an empty `targetIds` array meant both
 * "explicitly all active targets" and "previously selected target was deleted / missing".
 */
import type { ScheduledJob, ScheduleTargetKind } from "./ipc";

export type TargetScopeMode = "all_active" | "specific" | "missing";

export interface ResolvedTargetScope {
  mode: TargetScopeMode;
  validIds: string[];
  missingIds: string[];
}

export function isExplicitAllTargets(targetIds: string[], actionPayload?: Record<string, unknown>): boolean {
  if (actionPayload?.targetScopeMode === "all_active") return true;
  if (targetIds.some((id) => id.trim() === "*")) return true;
  return false;
}

export function hasInvalidatedTargetScope(
  job: Pick<ScheduledJob, "targetKind" | "targetIds" | "actionPayload">,
): boolean {
  if (job.targetKind === "local") return false;
  const mode = job.actionPayload?.targetScopeMode;
  if (mode === "missing" || job.actionPayload?.targetScopeInvalidated === true) return true;
  if (mode === "specific" && job.targetIds.length === 0) return true;
  return false;
}

/**
 * Resolves initial target IDs from a saved job or prefill against currently available hosts/contexts.
 */
export function resolveInitialTargetScope(opts: {
  targetKind: ScheduleTargetKind;
  rawTargetIds: string[];
  availableIds: Set<string>;
  actionPayload?: Record<string, unknown>;
  isPrefill?: boolean;
}): ResolvedTargetScope {
  const { targetKind, rawTargetIds, availableIds, actionPayload, isPrefill } = opts;
  if (targetKind === "local") {
    return { mode: "all_active", validIds: [], missingIds: [] };
  }

  const persistedMode = actionPayload?.targetScopeMode;
  const persistedMissing = Array.isArray(actionPayload?.missingTargetIds)
    ? actionPayload.missingTargetIds.map(String).filter(Boolean)
    : [];

  if (persistedMode === "missing" || actionPayload?.targetScopeInvalidated === true) {
    return { mode: "missing", validIds: [], missingIds: persistedMissing };
  }

  const cleaned = rawTargetIds.map((id) => id.trim()).filter(Boolean);
  if (cleaned.some((id) => id === "*")) {
    return { mode: "all_active", validIds: [], missingIds: [] };
  }

  if (cleaned.length === 0) {
    if (persistedMode === "specific") {
      return { mode: "missing", validIds: [], missingIds: persistedMissing };
    }
    return { mode: "all_active", validIds: [], missingIds: [] };
  }

  // Explicit target list was provided (either saved job or historical prefill).
  // When availableIds is populated (or even empty for prefill SSH hosts), check each ID strictly!
  const validIds: string[] = [];
  const missingIds: string[] = [];
  for (const id of cleaned) {
    if (availableIds.size === 0 && targetKind === "kube_contexts" && !isPrefill) {
      validIds.push(id);
    } else if (availableIds.has(id)) {
      validIds.push(id);
    } else {
      missingIds.push(id);
    }
  }

  if (validIds.length === 0 && missingIds.length > 0) {
    return { mode: "missing", validIds: [], missingIds };
  }

  return { mode: "specific", validIds, missingIds };
}
