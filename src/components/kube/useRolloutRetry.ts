import { useEffect, useState } from "react";
import { ipc } from "../../lib/ipc";
import type { KubePodRef, KubeRolloutExpectation, KubeRolloutStatus, KubeScope } from "../../lib/kube";
import { kubeWindowToolId } from "../../lib/kubeWorkspace";

export function rolloutRetryState(expected: KubeRolloutExpectation, live: KubeRolloutStatus) {
  if (!expected.current || expected.generation === null) return "unverified";
  if (live.generation !== expected.generation) return "superseded";
  if (live.observedGeneration !== expected.generation) return "progressing";
  if (live.current && live.current !== expected.current) return "superseded";
  if (live.aborted) return "aborted";
  if (live.phase === "Healthy" && live.current === expected.current && live.stable === expected.current)
    return "healthy";
  return live.phase === "Paused" ? "paused" : "progressing";
}

type RolloutObservation = {
  rollout?: KubeRolloutStatus;
  replaced?: boolean;
  error?: string;
  reconnecting?: string;
  expired?: boolean;
  analysisRun?: string;
};

function temporaryReadError(message: string) {
  return (
    /^(?:Error from server \((?:ServiceUnavailable|TooManyRequests|ServerTimeout|Timeout|InternalError|BadGateway|GatewayTimeout)\):|The connection to the server .+ was refused|kubectl 超时（)/m.test(
      message,
    ) ||
    /^(?:Unable to connect to the server: |Get "https?:\/\/)[^\n]*?(?:timeout|deadline exceeded|connection reset|connection refused|network is unreachable|no route to host|\bEOF\b)/im.test(
      message,
    )
  );
}

export function rolloutObservationState(expected: KubeRolloutExpectation, observation?: RolloutObservation) {
  if (observation?.error) return "error";
  if (observation?.replaced) return "superseded";
  const state = observation?.rollout ? rolloutRetryState(expected, observation.rollout) : "progressing";
  if (observation?.expired && (state === "progressing" || state === "paused")) return "expired";
  return observation?.reconnecting ? "reconnecting" : state;
}

export function rolloutObservationLabel(
  state: ReturnType<typeof rolloutObservationState>,
  rollback: boolean,
) {
  switch (state) {
    case "healthy":
      return rollback ? "回退完成，稳定版本已恢复" : "重试完成，目标版本已稳定";
    case "aborted":
      return rollback ? "回退后发布中止" : "重试后发布再次中止";
    case "superseded":
      return "发布已变更，结束跟踪";
    case "unverified":
      return "控制器未提供完整版本信息";
    case "expired":
      return "跟踪超时，可在 Rollout 详情继续查看";
    case "reconnecting":
      return "暂时无法读取控制器，正在重连";
    case "paused":
      return "发布已暂停，等待下一步";
    case "error":
      return "读取控制器状态失败";
    case "progressing":
      return "正在等待目标版本恢复";
  }
}

export function useRolloutRetry(
  { context, namespace, profile, connectionId }: KubeScope,
  { name, uid }: KubePodRef,
  expected: KubeRolloutExpectation | undefined,
  unavailable: boolean,
  timeoutMs = 45000,
) {
  const [observation, setObservation] = useState<RolloutObservation>();
  useEffect(() => {
    if (!expected || unavailable) return;
    const requested = expected;
    const scope = { context, namespace, profile, connectionId };
    const target = { name, uid };
    let active = true;
    let watchId: string | undefined;
    let analysisRun: string | undefined;
    let watchVerified = false;
    let hasSnapshot = false;
    let canProbe = true;
    let reading = false;
    let reopenOnRead = !expected.resourceVersion;
    let reopenedWithoutUpdate = false;
    let updates = 0;
    let readFailures = 0;
    let nextPoll: ReturnType<typeof setTimeout>;
    const quickReadsUntil = Date.now() + 4500;
    const deadline = setTimeout(() => {
      setObservation((current) => ({ ...current, expired: true }));
      finish();
    }, timeoutMs);

    function stopWatch() {
      if (!watchId) return;
      const id = watchId;
      watchId = undefined;
      watchVerified = false;
      void ipc.kubeWatchStop(id).catch(() => {});
    }

    function finish() {
      active = false;
      clearTimeout(deadline);
      clearTimeout(nextPoll);
      stopWatch();
    }

    function receive(rollout: KubeRolloutStatus) {
      hasSnapshot = true;
      const state = rolloutRetryState(requested, rollout);
      if (
        rollout.generation === requested.generation &&
        rollout.observedGeneration === requested.generation &&
        rollout.current === requested.current &&
        rollout.stepAnalysisRun &&
        rollout.stepAnalysisRun !== requested.stepAnalysisRun
      ) {
        analysisRun = rollout.stepAnalysisRun;
      }
      setObservation(analysisRun ? { rollout, analysisRun } : { rollout });
      if (state !== "progressing" && state !== "paused") finish();
    }

    function queueRead() {
      if (!active || reading || (watchVerified && hasSnapshot) || (watchId && !canProbe)) return;
      clearTimeout(nextPoll);
      const interval = Date.now() < quickReadsUntil ? 650 : timeoutMs > 45000 ? 2500 : 750;
      const delay = readFailures ? 500 * 2 ** (readFailures - 1) : reopenOnRead ? 0 : interval;
      nextPoll = setTimeout(poll, delay);
    }

    async function poll() {
      if (!active || reading) return;
      clearTimeout(nextPoll);
      reading = true;
      const before = updates;
      try {
        const { rollout } = await ipc.kubeObjectDocument(scope, "argoRollouts", target, true);
        if (!active || before !== updates) return;
        readFailures = 0;
        if (rollout) receive(rollout);
        if (!active) return;
        const resumeVersion = reopenOnRead && rollout?.resourceVersion;
        reopenOnRead = false;
        if (resumeVersion) {
          canProbe = true;
          watch(resumeVersion);
        }
      } catch (error) {
        if (!active || before !== updates) return;
        const message = error instanceof Error ? error.message : String(error);
        if (temporaryReadError(message)) {
          if (!watchVerified || !hasSnapshot) {
            readFailures = Math.min(readFailures + 1, 5);
            setObservation((current) => ({ ...current, reconnecting: message }));
          }
        } else if (watchId) canProbe = false;
        else {
          setObservation({ error: message });
          finish();
        }
      } finally {
        reading = false;
        queueRead();
      }
    }

    function watch(version: string) {
      const id = kubeWindowToolId("watch-");
      watchId = id;
      watchVerified = false;
      const fallback = (mayReopen: boolean) => {
        if (!active || watchId !== id) return;
        stopWatch();
        // Rejoin once during an outage. A real object update makes a later interruption eligible again.
        reopenOnRead = mayReopen && !reopenedWithoutUpdate;
        if (reopenOnRead) reopenedWithoutUpdate = true;
        void poll();
      };
      queueRead();
      void ipc
        .kubeWatch<KubeRolloutStatus>(
          id,
          scope,
          "argoRollouts",
          version,
          (event) => {
            if (watchId !== id || !active) return;
            if (event.type === "end") {
              // The server ends healthy watches periodically. Resume from its last version.
              if (watchVerified && event.version && !event.error && !event.denied && !event.expired) {
                stopWatch();
                watch(event.version);
              } else fallback(!event.denied);
              return;
            }
            watchVerified = true;
            if (hasSnapshot) clearTimeout(nextPoll);
            if (readFailures) {
              readFailures = 0;
              setObservation((current) => current && { ...current, reconnecting: undefined });
            }
            // A bookmark advances the cursor without superseding an in-flight object read.
            if (event.type !== "batch" || !event.changes.length) return;
            clearTimeout(nextPoll);
            updates++;
            reopenedWithoutUpdate = false;
            for (const change of event.changes) {
              if (change.uid !== uid || !change.item) {
                setObservation({ replaced: true });
                finish();
              } else receive(change.item);
              if (!active) break;
            }
          },
          target,
        )
        .then(
          () => {
            if (watchId !== id) void ipc.kubeWatchStop(id).catch(() => {});
          },
          () => fallback(false),
        );
    }

    setObservation(undefined);
    if (expected.resourceVersion) watch(expected.resourceVersion);
    else void poll();
    return finish;
  }, [context, namespace, profile, connectionId, name, uid, expected, unavailable, timeoutMs]);
  return observation;
}
