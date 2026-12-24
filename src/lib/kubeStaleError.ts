import { errMsg } from "./error";

const STALE_KUBE_TARGET_RE =
  /重建|替换|已被删除|已删除|不存在|recreat|replaced|uid\s*mismatch|mismatch\s*uid|not\s*found|\b404\b|deleted|gone/i;

/**
 * Returns true when a Kubernetes backend error indicates the target object's UID
 * is no longer valid (recreated, replaced, or deleted). Callers MUST NOT fall back
 * to generating AI prompts from stale cached client-side status when this is true.
 */
export function isStaleKubeTargetError(error: unknown): boolean {
  if (!error) return false;
  const text = typeof error === "string" ? error : errMsg(error);
  return STALE_KUBE_TARGET_RE.test(text);
}
