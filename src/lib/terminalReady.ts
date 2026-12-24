const readySessions = new Set<string>();
const waiters = new Map<string, Set<() => void>>();

/**
 * The backend starts producing PTY bytes as soon as `session_open` resolves on
 * the Rust side.  Tauri events are not buffered, so opening a session before
 * TerminalView has finished registering its listener loses the initial prompt.
 */
export function markTerminalReady(sid: string) {
  readySessions.add(sid);
  const pending = waiters.get(sid);
  if (!pending) return;
  waiters.delete(sid);
  for (const resolve of pending) resolve();
}

export function clearTerminalReady(sid: string) {
  readySessions.delete(sid);
}

export function waitForTerminalReady(sid: string, timeoutMs = 5000): Promise<void> {
  if (readySessions.has(sid)) return Promise.resolve();

  return new Promise((resolve, reject) => {
    let pending = waiters.get(sid);
    if (!pending) {
      pending = new Set();
      waiters.set(sid, pending);
    }

    const finish = () => {
      clearTimeout(timer);
      resolve();
    };
    pending.add(finish);

    const timer = window.setTimeout(() => {
      pending?.delete(finish);
      if (pending?.size === 0) waiters.delete(sid);
      reject(new Error("终端初始化超时"));
    }, timeoutMs);
  });
}
