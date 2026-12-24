import { useEffect, useRef } from "react";
import { b64ToBytes } from "../../../lib/base64";
import { useI18nStore } from "../../../lib/i18n";
import { ipc } from "../../../lib/ipc";
import { kubeLogRetryDelay, resumeKubeLogs, type KubeLogCursor, type KubeScope } from "../../../lib/kube";
import { kubeWindowToolId } from "../../../lib/kubeWorkspace";

import {
  characterLimit,
  cursorLimit,
  emptyBatch,
  lineLimit,
  liveLimit,
  type LiveStream,
  type LogResult,
  logRows,
  logRowSize,
  type LogStreamSource,
  mergeLogRows,
  podSource,
} from "./aggregateLogModel";
interface Input {
  scope: KubeScope;
  mode: string;
  connected: boolean;
  pairKey: string;
  revision: number;
  expectedClusterUid?: string;
  setResult: React.Dispatch<React.SetStateAction<LogResult>>;
  setErrors: React.Dispatch<React.SetStateAction<Record<string, string>>>;
}
export function useLiveLogStreams({
  scope,
  mode,
  connected,
  pairKey,
  revision,
  expectedClusterUid,
  setResult,
  setErrors,
}: Input) {
  const { context, namespace, profile, connectionId } = scope;
  const streams = useRef(new Map<string, LiveStream>());
  const cursors = useRef(new Map<string, KubeLogCursor>());
  const pending = useRef(emptyBatch());

  useEffect(() => {
    if (mode !== "live") return;
    const interval = setInterval(() => {
      const batch = pending.current;
      if (!batch.items.length && !batch.limited) return;
      pending.current = emptyBatch();
      setResult((current) => {
        const merged = mergeLogRows([...current.items, ...batch.items]);
        return { ...merged, limited: current.limited || batch.limited || merged.limited };
      });
    }, 125);
    const active = streams.current;
    return () => {
      clearInterval(interval);
      active.forEach((stream) => stream.stop());
      active.clear();
      cursors.current.clear();
      pending.current = emptyBatch();
    };
  }, [mode]);

  useEffect(() => {
    if (mode !== "live") return;
    const selected: LogStreamSource[] = JSON.parse(pairKey);
    // shortcut: cap simultaneous streams per tab, increase after adding bounded multiplexing in the backend.
    const targets = new Map(
      (connected && selected.length <= liveLimit ? selected : []).map((item) => [
        JSON.stringify([item.uid, item.container]),
        item,
      ]),
    );
    const active = streams.current;
    for (const [key, stream] of active) {
      if (targets.has(key) && (!stream.ended || stream.revision === revision)) {
        stream.revision = revision;
        continue;
      }
      stream.stop();
      active.delete(key);
    }
    for (const [streamKey, { name, uid, container, namespace: sourceNamespace }] of targets) {
      if (active.has(streamKey)) continue;
      const key = `${podSource(name, sourceNamespace)} / ${container}`;
      let id: string | undefined;
      let timer: ReturnType<typeof setTimeout>;
      let failures = 0;
      const stop = (session: string) => {
        void ipc.kubeStopLogs(session).catch(() => {});
      };
      const stream: LiveStream = {
        ended: false,
        revision,
        stop() {
          clearTimeout(timer);
          if (id) stop(id);
          id = undefined;
        },
      };
      active.set(streamKey, stream);
      const recent = cursors.current;
      const cursor = recent.get(streamKey) ?? { messages: new Map<string, number>() };
      recent.delete(streamKey);
      recent.set(streamKey, cursor);
      // shortcut: evicted sources restart from the latest 100 lines, increase the cache only if needed.
      if (recent.size > cursorLimit) {
        for (const cached of recent.keys()) {
          if (!active.has(cached) && !targets.has(cached)) {
            recent.delete(cached);
            break;
          }
        }
      }
      const clearError = () => {
        setErrors((current) => {
          if (!(key in current)) return current;
          const next = { ...current };
          delete next[key];
          return next;
        });
      };
      function start() {
        const session = kubeWindowToolId("kube-log-");
        id = session;
        const current = () => active.get(streamKey) === stream && id === session;
        const decoder = new TextDecoder();
        const resume = resumeKubeLogs(cursor);
        let carry = "";
        let skippingLine = false;
        function fail(reason: string) {
          if (!current()) return;
          id = undefined;
          const delay = kubeLogRetryDelay(reason, failures);
          stream.ended = delay === undefined;
          if (delay !== undefined) {
            failures++;
            timer = setTimeout(start, delay);
          }
          setErrors((errors) => ({
            ...errors,
            [key]:
              delay === undefined
                ? reason
                : useI18nStore.getState().locale === "en"
                  ? `Reconnecting logs… ${reason}`
                  : `正在重连日志… ${reason}`,
          }));
        }
        void ipc
          .kubeFollowLogs(
            {
              context,
              namespace: sourceNamespace ?? namespace,
              profile,
              ...(connectionId ? { connectionId } : {}),
            },
            { name, uid },
            container,
            session,
            (chunk) => {
              if (!current()) return;
              if (chunk.ended && chunk.error) {
                fail(chunk.error);
                return;
              }
              let text = chunk.data ? decoder.decode(b64ToBytes(chunk.data), { stream: true }) : "";
              if (chunk.data && failures) {
                failures = 0;
                clearError();
              }
              if (chunk.ended) {
                text += decoder.decode() + "\n";
                fail(useI18nStore.getState().locale === "en" ? "Log stream ended" : "日志流已结束");
              }
              if (skippingLine) {
                const next = text.indexOf("\n");
                if (next < 0) return;
                text = text.slice(next + 1);
                skippingLine = false;
              }
              const buffer = carry + text;
              const end = buffer.lastIndexOf("\n") + 1;
              carry = buffer.slice(end);
              const batch = pending.current;
              if (carry.length > characterLimit) {
                carry = "";
                skippingLine = true;
                batch.limited = true;
              }
              if (end) {
                for (const row of logRows(buffer.slice(0, end), name, container, sourceNamespace)) {
                  if (!resume.accept(row.time, row.message)) continue;
                  batch.items.push(row);
                  batch.size += logRowSize(row);
                }
                if (batch.items.length > 2 * lineLimit || batch.size > 2 * characterLimit) {
                  const compact = mergeLogRows(batch.items);
                  pending.current = {
                    ...compact,
                    limited: batch.limited || compact.limited,
                    size: compact.items.reduce((sum, row) => sum + logRowSize(row), 0),
                  };
                }
              }
            },
            resume.since,
            expectedClusterUid,
          )
          .then(() => {
            if (!current()) stop(session);
          })
          .catch((reason) => fail(String(reason)));
      }
      clearError();
      start();
    }
  }, [mode, connected, pairKey, context, namespace, profile, connectionId, expectedClusterUid, revision]);
}
