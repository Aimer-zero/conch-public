/**
 * Unified scoped async & confirmation guard for Conch operations workspaces.
 *
 * Guarantees that switching connections, buckets, tables, collections, or editing inputs
 * immediately invalidates in-flight loads, post-mutation refreshes, and pending confirmations.
 */
import { useCallback, useEffect, useMemo, useRef } from "react";

export interface ScopeToken {
  readonly scopeKey: string;
  readonly epoch: number;
  readonly seq: number;
}

export interface BoundAction<T> {
  readonly payload: T;
  readonly token: ScopeToken;
}

export interface ScopedAsyncGuard {
  /** Current active scope identity key (e.g. `${connId}::${bucket}::${prefix}`). */
  scopeKey: () => string;
  /** Monotonic epoch incremented on every scopeKey change or explicit invalidate(). */
  epoch: () => number;
  /** Manually invalidate all in-flight operations and bound confirmations in the current scope. */
  invalidate: () => number;
  /** Begin a sequenced async operation in `channel`, superseding earlier calls in that channel. */
  begin: (channel?: string) => ScopeToken;
  /** True only if scopeKey + epoch still match `token` and no newer call in `channel` superseded it. */
  isCurrent: (token: ScopeToken, channel?: string) => boolean;
  /** Capture a point-in-time target payload bound to the active scopeKey + epoch (for confirm dialogs). */
  bind: <T>(payload: T) => BoundAction<T>;
  /** True only if `bound` was captured in the still-current scopeKey + epoch. */
  isBoundValid: (bound: { token: ScopeToken } | null | undefined) => boolean;
}

export function createScopedAsyncController(initialScopeKey: string): ScopedAsyncGuard & {
  setScopeKey: (nextScopeKey: string) => boolean;
} {
  let currentKey = initialScopeKey;
  let currentEpoch = 0;
  const channelSeq = new Map<string, number>();

  const bumpEpoch = () => {
    currentEpoch += 1;
    channelSeq.clear();
    return currentEpoch;
  };

  const setScopeKey = (nextScopeKey: string) => {
    if (nextScopeKey === currentKey) return false;
    currentKey = nextScopeKey;
    bumpEpoch();
    return true;
  };

  const begin = (channel = "default"): ScopeToken => {
    const nextSeq = (channelSeq.get(channel) ?? 0) + 1;
    channelSeq.set(channel, nextSeq);
    return { scopeKey: currentKey, epoch: currentEpoch, seq: nextSeq };
  };

  const isCurrent = (token: ScopeToken, channel = "default"): boolean => {
    if (token.scopeKey !== currentKey || token.epoch !== currentEpoch) return false;
    if (token.seq === 0) return true;
    return channelSeq.get(channel) === token.seq;
  };

  const bind = <T>(payload: T): BoundAction<T> => ({
    payload,
    token: { scopeKey: currentKey, epoch: currentEpoch, seq: 0 },
  });

  const isBoundValid = (bound: { token: ScopeToken } | null | undefined): boolean => {
    if (!bound) return false;
    return bound.token.scopeKey === currentKey && bound.token.epoch === currentEpoch;
  };

  return {
    scopeKey: () => currentKey,
    epoch: () => currentEpoch,
    invalidate: bumpEpoch,
    begin,
    isCurrent,
    bind,
    isBoundValid,
    setScopeKey,
  };
}

/**
 * React hook wrapping `createScopedAsyncController`:
 * synchronously bumps the epoch during render whenever `scopeKey` changes and on unmount,
 * so in-flight callbacks and bound confirmations are immediately invalidated without effect-timing gaps.
 */
export function useScopedAsync(scopeKey: string): ScopedAsyncGuard {
  const controllerRef = useRef<ReturnType<typeof createScopedAsyncController> | null>(null);
  if (!controllerRef.current) {
    controllerRef.current = createScopedAsyncController(scopeKey);
  }
  // Synchronously update scopeKey during render so even immediate post-render microtasks see the new epoch.
  controllerRef.current.setScopeKey(scopeKey);

  useEffect(() => {
    const ctrl = controllerRef.current;
    return () => {
      ctrl?.invalidate();
    };
  }, []);

  const getScopeKey = useCallback(() => controllerRef.current!.scopeKey(), []);
  const getEpoch = useCallback(() => controllerRef.current!.epoch(), []);
  const invalidate = useCallback(() => controllerRef.current!.invalidate(), []);
  const begin = useCallback((channel?: string) => controllerRef.current!.begin(channel), []);
  const isCurrent = useCallback(
    (token: ScopeToken, channel?: string) => controllerRef.current!.isCurrent(token, channel),
    [],
  );
  const bind = useCallback(<T>(payload: T) => controllerRef.current!.bind(payload), []);
  const isBoundValid = useCallback(
    (bound: { token: ScopeToken } | null | undefined) => controllerRef.current!.isBoundValid(bound),
    [],
  );

  return useMemo(
    () => ({
      scopeKey: getScopeKey,
      epoch: getEpoch,
      invalidate,
      begin,
      isCurrent,
      bind,
      isBoundValid,
    }),
    [getScopeKey, getEpoch, invalidate, begin, isCurrent, bind, isBoundValid],
  );
}
