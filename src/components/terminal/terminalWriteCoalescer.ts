import type { Terminal } from "@xterm/xterm";

export interface PtyPacketMeta {
  epoch: number;
  end: number;
}

export interface TerminalWriteCoalescerOptions {
  term: Terminal;
  initialForeground?: boolean;
  maxSliceBytes?: number;
  backgroundSliceBytes?: number;
  frameBudgetMs?: number;
  backgroundIntervalMs?: number;
  now?: () => number;
  onBacklog?: (pendingBytes: number) => void;
  onWriteComplete: (batchBytes: number, epoch: number, ackEpoch: number | null, ackEnd: number) => void;
}

export interface TerminalWriteCoalescer {
  enqueueBytes: (bytes: Uint8Array, epoch: number, packet: PtyPacketMeta | null) => void;
  writeImmediateString: (
    payload: string,
    byteLen: number,
    epoch: number,
    packet: PtyPacketMeta | null,
  ) => void;
  setForeground: (isForeground: boolean) => void;
  flush: () => void;
  dispose: () => void;
}

interface QueuedChunk {
  bytes: Uint8Array;
  offset: number;
  epoch: number;
  ackEpoch: number | null;
  ackEnd: number;
}

export const DEFAULT_FOREGROUND_SLICE_BYTES = 32 * 1024;
export const DEFAULT_BACKGROUND_SLICE_BYTES = 32 * 1024;
export const DEFAULT_FRAME_BUDGET_MS = 4.2;
export const DEFAULT_BACKGROUND_INTERVAL_MS = 120;
const BACKLOG_WARN_BYTES = 256 * 1024;

/**
 * Foreground-first, time-budgeted terminal writer inspired by native schedulers:
 * - Foreground idle small chunks (<= 32 KiB) write immediately for 0ms keystroke echo latency.
 * - Large bursts slice into 32 KiB chunks bounded by a ~4.2ms frame parse budget, yielding via rAF
 *   so Ctrl+C, typing, and painting stay responsive during 100k-line log floods.
 * - Background tabs throttle to a low-frequency timer (120ms) and flush immediately when focused.
 * - Never mixes stream epochs in one write and only emits PTY acks once the covering slice drains.
 */
export function createTerminalWriteCoalescer({
  term,
  initialForeground = true,
  maxSliceBytes = DEFAULT_FOREGROUND_SLICE_BYTES,
  backgroundSliceBytes = DEFAULT_BACKGROUND_SLICE_BYTES,
  frameBudgetMs = DEFAULT_FRAME_BUDGET_MS,
  backgroundIntervalMs = DEFAULT_BACKGROUND_INTERVAL_MS,
  now = () => (typeof performance !== "undefined" ? performance.now() : Date.now()),
  onBacklog,
  onWriteComplete,
}: TerminalWriteCoalescerOptions): TerminalWriteCoalescer {
  let disposed = false;
  let isForeground = initialForeground;
  let outputPending = 0;
  let inFlightCount = 0;
  const queue: QueuedChunk[] = [];
  let queueHead = 0;
  let pendingBytes = 0;
  let writeRaf: number | undefined;
  let writeTimer: ReturnType<typeof setTimeout> | undefined;
  let frameBudgetUsedMs = 0;
  let slicesInCurrentFrame = 0;

  const hasQueued = () => queueHead < queue.length;

  const compactQueueIfNeeded = () => {
    if (queueHead === 0) return;
    if (queueHead >= queue.length) {
      queue.length = 0;
      queueHead = 0;
    } else if (queueHead >= 8 && queueHead * 2 >= queue.length) {
      queue.splice(0, queueHead);
      queueHead = 0;
    }
  };

  const cancelScheduled = () => {
    if (writeRaf !== undefined) {
      cancelAnimationFrame(writeRaf);
      writeRaf = undefined;
    }
    if (writeTimer !== undefined) {
      clearTimeout(writeTimer);
      writeTimer = undefined;
    }
  };

  const scheduleNext = () => {
    if (disposed || !hasQueued()) return;
    if (!isForeground) {
      if (writeTimer === undefined) {
        writeTimer = setTimeout(() => {
          writeTimer = undefined;
          frameBudgetUsedMs = 0;
          slicesInCurrentFrame = 0;
          drainOneSlice();
        }, backgroundIntervalMs);
      }
      return;
    }
    if (writeRaf === undefined) {
      writeRaf = requestAnimationFrame(() => {
        writeRaf = undefined;
        frameBudgetUsedMs = 0;
        slicesInCurrentFrame = 0;
        drainOneSlice();
      });
    }
    if (typeof document !== "undefined" && document.hidden && writeTimer === undefined) {
      writeTimer = setTimeout(() => {
        writeTimer = undefined;
        frameBudgetUsedMs = 0;
        slicesInCurrentFrame = 0;
        drainOneSlice();
      }, 32);
    }
  };

  const completeBatch = (
    batchBytes: number,
    epoch: number,
    ackEpoch: number | null,
    ackEnd: number,
    startedAtMs: number,
  ) => {
    inFlightCount = Math.max(0, inFlightCount - 1);
    outputPending = Math.max(0, outputPending - batchBytes);
    const elapsed = Math.max(0, now() - startedAtMs);
    frameBudgetUsedMs += elapsed;
    slicesInCurrentFrame += 1;
    onWriteComplete(batchBytes, epoch, ackEpoch, ackEnd);

    if (disposed || !hasQueued() || inFlightCount > 0) return;
    if (isForeground && frameBudgetUsedMs < frameBudgetMs && slicesInCurrentFrame < 2) {
      drainOneSlice(false);
    } else {
      scheduleNext();
    }
  };

  const drainOneSlice = (force = false) => {
    cancelScheduled();
    if (disposed || (!force && inFlightCount > 0)) return;
    if (!hasQueued()) {
      queue.length = 0;
      queueHead = 0;
      pendingBytes = 0;
      return;
    }

    const sliceLimit = isForeground ? maxSliceBytes : backgroundSliceBytes;
    const batchEpoch = queue[queueHead].epoch;
    let ackEpoch: number | null = null;
    let ackEnd = 0;
    let remainingBudget = sliceLimit;
    const parts: Uint8Array[] = [];
    let batchBytes = 0;

    while (queueHead < queue.length && remainingBudget > 0) {
      const head = queue[queueHead];
      if (head.epoch !== batchEpoch) break;
      if (ackEpoch !== null && head.ackEpoch !== null && head.ackEpoch !== ackEpoch) break;

      const available = head.bytes.length - head.offset;
      if (available <= remainingBudget) {
        const piece = head.offset === 0 ? head.bytes : head.bytes.subarray(head.offset);
        parts.push(piece);
        batchBytes += available;
        remainingBudget -= available;
        if (head.ackEpoch !== null) {
          ackEpoch = head.ackEpoch;
          if (head.ackEnd > ackEnd) ackEnd = head.ackEnd;
        }
        // Release consumed Uint8Array reference immediately for WebKit GC.
        queue[queueHead] = undefined as unknown as QueuedChunk;
        queueHead += 1;
      } else {
        const piece = head.bytes.subarray(head.offset, head.offset + remainingBudget);
        parts.push(piece);
        head.offset += remainingBudget;
        batchBytes += remainingBudget;
        remainingBudget = 0;
      }
    }

    pendingBytes = Math.max(0, pendingBytes - batchBytes);
    compactQueueIfNeeded();

    if (batchBytes === 0) return;

    let payload: Uint8Array;
    if (parts.length === 1) {
      payload = parts[0];
    } else {
      payload = new Uint8Array(batchBytes);
      let off = 0;
      for (let i = 0; i < parts.length; i++) {
        payload.set(parts[i], off);
        off += parts[i].length;
      }
    }

    const startedAtMs = now();
    inFlightCount += 1;
    term.write(payload, () => completeBatch(batchBytes, batchEpoch, ackEpoch, ackEnd, startedAtMs));
  };

  const trackPending = (byteLen: number) => {
    outputPending += byteLen;
    if (outputPending > BACKLOG_WARN_BYTES) onBacklog?.(outputPending);
  };

  return {
    enqueueBytes(bytes, epoch, packet) {
      if (disposed || bytes.length === 0) return;
      trackPending(bytes.length);

      // Foreground leading-edge fast path: 0ms latency for interactive keystrokes/small chunks
      if (isForeground && inFlightCount === 0 && !hasQueued() && bytes.length <= maxSliceBytes) {
        const startedAtMs = now();
        frameBudgetUsedMs = 0;
        slicesInCurrentFrame = 0;
        inFlightCount += 1;
        term.write(bytes, () =>
          completeBatch(
            bytes.length,
            epoch,
            packet ? packet.epoch : null,
            packet ? packet.end : 0,
            startedAtMs,
          ),
        );
        return;
      }

      const epochChanged =
        hasQueued() &&
        (queue[queue.length - 1].epoch !== epoch ||
          (packet !== null &&
            queue[queue.length - 1].ackEpoch !== null &&
            queue[queue.length - 1].ackEpoch !== packet.epoch));

      if (epochChanged && isForeground) {
        frameBudgetUsedMs = 0;
        slicesInCurrentFrame = 0;
        drainOneSlice(true);
      }

      queue.push({
        bytes,
        offset: 0,
        epoch,
        ackEpoch: packet ? packet.epoch : null,
        ackEnd: packet ? packet.end : 0,
      });
      pendingBytes += bytes.length;

      if (isForeground && inFlightCount === 0 && pendingBytes >= maxSliceBytes) {
        frameBudgetUsedMs = 0;
        slicesInCurrentFrame = 0;
        drainOneSlice(false);
        return;
      }
      scheduleNext();
    },

    writeImmediateString(payload, byteLen, epoch, packet) {
      if (disposed) return;
      trackPending(byteLen);
      while (hasQueued()) {
        drainOneSlice(true);
      }
      const startedAtMs = now();
      inFlightCount += 1;
      term.write(payload, () =>
        completeBatch(byteLen, epoch, packet ? packet.epoch : null, packet ? packet.end : 0, startedAtMs),
      );
    },

    setForeground(nextForeground) {
      if (disposed || isForeground === nextForeground) return;
      isForeground = nextForeground;
      if (isForeground && hasQueued()) {
        cancelScheduled();
        frameBudgetUsedMs = 0;
        slicesInCurrentFrame = 0;
        if (inFlightCount === 0) {
          drainOneSlice(false);
        } else {
          scheduleNext();
        }
      } else if (!isForeground && hasQueued()) {
        cancelScheduled();
        scheduleNext();
      }
    },

    flush() {
      frameBudgetUsedMs = 0;
      slicesInCurrentFrame = 0;
      drainOneSlice(true);
    },

    dispose() {
      disposed = true;
      cancelScheduled();
      queue.length = 0;
      queueHead = 0;
      pendingBytes = 0;
    },
  };
}
