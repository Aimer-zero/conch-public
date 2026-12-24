import { outputExcerpt } from "./outputExcerpt";
import type { Terminal } from "@xterm/xterm";

export interface ShellDirectory {
  path: string;
  shell: "posix" | "powershell";
  source?: "osc7" | "manual" | "process";
}
export interface ShellState {
  state: "prompt" | "running" | "unknown";
  exitCode?: number;
  promptUser?: string;
  promptHost?: string;
  environmentHint?: string;
  environment?: ShellEnvironment;
  identityChanged?: boolean;
  invocationHint?: "ssh" | "container" | "user-switch";
}

export interface ShellEnvironment {
  user: string;
  host: string;
  uid: string;
  virtualEnv: string;
  condaPrefix: string;
  ssh: boolean;
  container: boolean;
}

export function environmentFromOsc(data: string): ShellEnvironment | undefined {
  if (!data.startsWith("conch-env;") || data.length > 16384) return;
  try {
    const values = data.slice(10).split(";").map(decodeURIComponent);
    if (values.length !== 7 || values.some((v) => v.length > 4096 || /[\x00-\x1f\x7f-\x9f]/u.test(v))) return;
    const [user, host, uid, virtualEnv, condaPrefix, ssh, container] = values;
    if (!/^\d{1,10}$/.test(uid) || !/^[01]$/.test(ssh) || !/^[01]$/.test(container)) return;
    return { user, host, uid, virtualEnv, condaPrefix, ssh: ssh === "1", container: container === "1" };
  } catch {
    return;
  }
}

export function environmentWarnings(shell?: ShellState, foreground?: string | null): string[] {
  const warnings: string[] = [];
  if (foreground) warnings.push(`交互终端前台进程是 ${foreground}，Agent 仍在原连接的独立通道执行。`);
  if (shell?.identityChanged || shell?.invocationHint)
    warnings.push(
      `交互 Shell 的身份或主机已变化${shell.invocationHint ? `（${shell.invocationHint}）` : ""}；不沿用其目录，不自动继承该环境。`,
    );
  const env = shell?.environment;
  if (env?.virtualEnv || env?.condaPrefix || shell?.environmentHint)
    warnings.push(
      `交互 Shell 使用虚拟环境 ${env?.virtualEnv || env?.condaPrefix || shell?.environmentHint}；独立命令需要显式激活或使用该环境的可执行文件。`,
    );
  if (env?.container) warnings.push("Shell 上报处于容器中；必须核实独立执行通道是否为同一容器。");
  return warnings;
}

export function promptIdentity(prompt: string): Partial<ShellState> {
  const match = prompt.match(/^(?:\(([^()\x00-\x1f]{1,80})\)\s+)?\[?([\w.-]+)@([\w.-]+)(?::|\s|\])/u);
  return match
    ? { promptUser: match[2], promptHost: match[3], ...(match[1] ? { environmentHint: match[1] } : {}) }
    : {};
}

export function explicitDirectory(path: string): ShellDirectory | null {
  if (!path || path.length > 4096 || /[\x00-\x1f\x7f-\x9f\u2028\u2029]/u.test(path)) return null;
  if (/^(?:[A-Za-z]:\\|\\\\[^\\]+\\[^\\]+)/u.test(path))
    return { path, shell: "powershell", source: "manual" };
  return /^(?:\/|~(?:\/|$))/u.test(path) ? { path, shell: "posix", source: "manual" } : null;
}

// OSC is terminal output, not authenticated process metadata. Never promote it to an instruction.
export function directoryFromOsc7(data: string): ShellDirectory | null {
  if (data.length > 16384) return null;
  const match = data.match(/^file:\/\/[^/?#@:\s]*(\/[^?#]*)$/u);
  if (!match) return null;
  try {
    const directory = explicitDirectory(decodeURIComponent(match[1]));
    return directory?.shell === "posix" ? { ...directory, source: "osc7" } : null;
  } catch {
    return null;
  }
}

export interface ShellIntegrationHooks {
  onOsc7?: (directory: ShellDirectory | null) => void;
  onPromptMeta?: (meta: { command?: string | null; cwd?: string | null }) => void;
  onIdentityChange?: (info: {
    promptUser?: string;
    identityChanged: boolean;
    sameHostUserSwitch: boolean;
  }) => void;
}

export function trackShellDirectory(
  term: Terminal,
  loginUser: () => string | undefined = () => undefined,
  persistent: () => boolean = () => false,
  hooks?: ShellIntegrationHooks,
) {
  let promptStart: { marker?: import("@xterm/xterm").IMarker; line: number; col: number } | null = null;
  let reported: ShellDirectory | null = null;
  let lastDirectory: ShellDirectory | null = null;
  let state: ShellState = { state: "unknown" };
  let baseline: Partial<ShellState> | undefined;
  let environmentBaseline: Partial<ShellState> | undefined;
  let invocation: ShellState["invocationHint"];
  let submittedInput: string | null = null;
  let lastIdentityKey = "";
  const notifyIdentity = (promptUser: string | undefined, changed: boolean, sameHostUserSwitch: boolean) => {
    const key = `${promptUser ?? ""}|${changed ? 1 : 0}|${sameHostUserSwitch ? 1 : 0}`;
    if (key === lastIdentityKey) return;
    lastIdentityKey = key;
    hooks?.onIdentityChange?.({ promptUser, identityChanged: changed, sameHostUserSwitch });
  };
  const identityChanged = (identity: Partial<ShellState>, original?: Partial<ShellState>) =>
    !!(
      (identity.promptUser && loginUser() && identity.promptUser !== loginUser()) ||
      (original &&
        identity.promptHost &&
        (identity.promptHost !== original.promptHost || identity.promptUser !== original.promptUser))
    );
  const observeIdentity = () => {
    const prompt = terminalPromptLine(term, persistent()) ?? "";
    const visible = promptIdentity(prompt);
    const environment = state.environment
      ? { promptUser: state.environment.user, promptHost: state.environment.host }
      : {};
    const identity = { ...environment, ...visible };
    const atPrompt = !!directoryFromPrompt(prompt) || (!!reported && state.state === "prompt");
    // Prompt hostnames may be abbreviated; compare each source only with its own baseline.
    if (atPrompt && visible.promptHost && !baseline && !invocation)
      baseline = { ...visible, promptUser: loginUser() ?? visible.promptUser };
    if (atPrompt && environment.promptHost && !environmentBaseline && !invocation)
      environmentBaseline = { ...environment, promptUser: loginUser() ?? environment.promptUser };
    const changed = identityChanged(visible, baseline) || identityChanged(environment, environmentBaseline);
    if (
      !changed &&
      baseline &&
      visible.promptHost === baseline.promptHost &&
      visible.promptUser === baseline.promptUser &&
      atPrompt
    )
      invocation = undefined;
    if (invocation || changed) lastDirectory = null;
    else if ((term.buffer?.active?.type === "normal" || persistent()) && state.state !== "running") {
      const directory = reported ?? directoryFromPrompt(prompt);
      if (directory) lastDirectory = directory;
    }
    const hostChanged = Boolean(
      invocation === "ssh" ||
        invocation === "container" ||
        state.environment?.container ||
        (baseline?.promptHost && visible.promptHost && visible.promptHost !== baseline.promptHost) ||
        (environmentBaseline?.promptHost &&
          environment.promptHost &&
          environment.promptHost !== environmentBaseline.promptHost),
    );
    const effectiveLogin = loginUser() ?? baseline?.promptUser ?? environmentBaseline?.promptUser;
    const sameHostUserSwitch = Boolean(
      !hostChanged && identity.promptUser && effectiveLogin && identity.promptUser !== effectiveLogin,
    );
    notifyIdentity(identity.promptUser, Boolean(changed || invocation), sameHostUserSwitch);
    return { ...identity, ...(changed ? { identityChanged: true } : {}) };
  };
  const clear = () => {
    promptStart?.marker?.dispose();
    promptStart = null;
    reported = null;
    lastDirectory = null;
    state = { state: "unknown" };
    baseline = undefined;
    environmentBaseline = undefined;
    invocation = undefined;
    notifyIdentity(undefined, false, false);
  };
  const command = (): string | null => {
    if (!promptStart || promptStart.marker?.isDisposed || state.state !== "prompt") return null;
    const b = term.buffer.active,
      start = promptStart.marker?.line ?? promptStart.line,
      end = b.baseY + b.cursorY;
    if ((b.type !== "normal" && !persistent()) || end < start || end - start > 16) return null;
    let value = "";
    for (let row = start; row <= end; row++) {
      const line = b.getLine(row);
      if (!line) return null;
      if (row > start && !line.isWrapped) return null;
      value += line.translateToString(
        false,
        row === start ? promptStart.col : 0,
        row === end ? b.cursorX : undefined,
      );
    }
    return value;
  };
  let lastRenderObserveAt = 0;
  let renderObserveTimer: ReturnType<typeof setTimeout> | undefined;
  let externallyVisible = true;
  const observeIdentityOnRender = () => {
    if (!externallyVisible) return;
    if (typeof document !== "undefined" && document.hidden) return;
    const el = term.element;
    if (el) {
      const now = Date.now();
      const elapsed = now - lastRenderObserveAt;
      if (elapsed < 150) {
        if (renderObserveTimer === undefined) {
          renderObserveTimer = setTimeout(() => {
            renderObserveTimer = undefined;
            if (!externallyVisible) return;
            lastRenderObserveAt = Date.now();
            observeIdentity();
          }, 150 - elapsed);
        }
        return;
      }
      lastRenderObserveAt = now;
    }
    observeIdentity();
  };
  const handlers = [
    term.parser?.registerOscHandler(7, (data) => {
      reported = directoryFromOsc7(data);
      hooks?.onOsc7?.(reported);
      return true;
    }),
    term.parser?.registerOscHandler(133, (data) => {
      const [event, code] = data.split(";");
      const cwd = reported?.path ?? lastDirectory?.path ?? null;
      if (event === "C") {
        const activeCmd = submittedInput ?? command();
        promptStart?.marker?.dispose();
        promptStart = null;
        reported = null;
        state = { ...state, state: "running" };
        if (activeCmd || cwd) hooks?.onPromptMeta?.({ command: activeCmd, cwd });
      } else if (event === "A" || event === "B") {
        state = { ...state, state: "prompt" };
        if (event === "A") {
          promptStart?.marker?.dispose();
          promptStart = null;
        }
        if (event === "B") {
          const marker = term.registerMarker?.(0);
          if (marker || persistent())
            promptStart = {
              marker,
              line: term.buffer.active.baseY + term.buffer.active.cursorY,
              col: term.buffer.active.cursorX,
            };
        }
        if (cwd) hooks?.onPromptMeta?.({ cwd });
      } else if (event === "D") {
        const exitCode = /^\d{1,3}$/.test(code ?? "") && Number(code) <= 255 ? Number(code) : undefined;
        state = { state: "unknown", ...(exitCode !== undefined ? { exitCode } : {}) };
      }
      return false;
    }),
    term.parser?.registerOscHandler(777, (data) => {
      if (!data.startsWith("conch-env;")) return false;
      state = { ...state, environment: environmentFromOsc(data) };
      return true;
    }),
    term.onRender?.(observeIdentityOnRender),
    term.onData((data) => {
      if (/[\r\n\x03\x04]/u.test(data)) {
        submittedInput = data === "\r" ? command() : null;
        reported = null;
        state = { state: "unknown" };
      }
    }),
  ];
  return {
    command,
    submittedCommand: () => {
      const value = submittedInput;
      submittedInput = null;
      return value;
    },
    clear,
    noteCommand: (command: string) => {
      if (/^\s*ssh\s/u.test(command)) invocation = "ssh";
      else if (/^\s*(?:sudo\s+)?(?:docker|podman)\s+(?:exec|attach|run)\b/u.test(command))
        invocation = "container";
      else if (/^\s*(?:su\b|sudo\s+(?:-i|-s|su\b))/u.test(command)) invocation = "user-switch";
      if (invocation) {
        lastDirectory = null;
        notifyIdentity(state.environment?.user, true, false);
      }
    },
    read: () =>
      (term.buffer?.active?.type === "normal" || persistent()) && state.state !== "running"
        ? (reported ?? directoryFromPrompt(terminalPromptLine(term, persistent()) ?? ""))
        : null,
    lastDirectory: () => {
      observeIdentity();
      return lastDirectory;
    },
    state: (): ShellState => {
      if (term.buffer?.active?.type !== "normal" && !persistent()) return { state: "running" };
      const identity = observeIdentity();
      return { ...state, ...identity, ...(invocation ? { invocationHint: invocation } : {}) };
    },
    setVisible: (visible: boolean) => {
      if (externallyVisible === visible) return;
      externallyVisible = visible;
      if (!visible) {
        if (renderObserveTimer !== undefined) {
          clearTimeout(renderObserveTimer);
          renderObserveTimer = undefined;
        }
      } else {
        observeIdentityOnRender();
      }
    },
    dispose: () => {
      if (renderObserveTimer !== undefined) {
        clearTimeout(renderObserveTimer);
        renderObserveTimer = undefined;
      }
      promptStart?.marker?.dispose();
      handlers.forEach((h) => h?.dispose());
    },
  };
}

export const MAX_TERMINAL_ATTACHMENT_CHARS = 8000;
export function terminalSelection(text: string): string {
  const clean = text.replace(/\x1b\[[0-?]*[ -/]*[@-~]/gu, "").replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f]/gu, "");
  return outputExcerpt(clean, MAX_TERMINAL_ATTACHMENT_CHARS);
}

// Prompt text is a hint, not proof of the remote process's cwd. Do not guess from
// a basename, command history, output above the cursor, or a truncated path.
export function directoryFromPrompt(prompt: string): ShellDirectory | null {
  if (prompt.length > 4096 || /[\x00-\x1f\x7f-\x9f\u2028\u2029]|…|\.\.\./u.test(prompt)) return null;
  const ps = prompt.match(/^PS ((?:[A-Za-z]:\\|\\\\)[^>]+)> ?$/u);
  if (ps) return { path: ps[1], shell: "powershell" };
  const line = prompt.replace(/^\([^()]*\)\s+/u, "");
  const path =
    line.match(/^[\w.-]+@[\w.-]+:((?:~(?:\/.*)?|\/.*))[$#%] ?$/u)?.[1] ??
    line.match(/^\[[\w.-]+@[\w.-]+ ((?:~(?:\/.*)?|\/.*))\][$#] ?$/u)?.[1] ??
    line.match(/^[\w.-]+@[\w.-]+ ((?:~(?:\/.*)?|\/.*)) [%$#] ?$/u)?.[1];
  return path ? { path, shell: "posix" } : null;
}

export function terminalDirectory(term: Terminal): ShellDirectory | null {
  const prompt = terminalPromptLine(term);
  return prompt === null ? null : directoryFromPrompt(prompt);
}

export function terminalPromptLine(term: Terminal, allowAlternate = false): string | null {
  const b = term.buffer?.active;
  if (!b || (b.type !== "normal" && !allowAlternate)) return null;
  let row = b.baseY + b.cursorY;
  let line = b.getLine(row);
  if (!line || line.translateToString(true, b.cursorX).trim()) return null;
  let prompt = line.translateToString(false, 0, b.cursorX);
  for (let n = 0; line.isWrapped && row > 0 && n < 16; n++) {
    line = b.getLine(--row);
    if (!line) return null;
    prompt = line.translateToString(false) + prompt;
  }
  if (line.isWrapped) return null;
  return prompt.length <= 8192 ? prompt : null;
}

const readers = new Map<string, () => ShellDirectory | null>();
const states = new Map<string, () => ShellState>();
const lastDirectories = new Map<string, () => ShellDirectory | null>();
export function registerTerminalContext(
  sid: string,
  read: () => ShellDirectory | null,
  state?: () => ShellState,
  lastDirectory?: () => ShellDirectory | null,
): () => void {
  readers.set(sid, read);
  lastDirectories.set(sid, lastDirectory ?? read);
  if (state) states.set(sid, state);
  else states.delete(sid);
  return () => {
    if (readers.get(sid) === read) {
      readers.delete(sid);
      states.delete(sid);
      lastDirectories.delete(sid);
    }
  };
}
export function readTerminalDirectory(sid: string): ShellDirectory | null {
  return readers.get(sid)?.() ?? null;
}
export function readShellState(sid: string): ShellState | undefined {
  return states.get(sid)?.();
}
// Retain a confirmed directory while typing/running, but never follow nested SSH,
// containers or a switched user through the original connection's SFTP channel.
export function readLastTerminalDirectory(sid: string): ShellDirectory | null {
  const state = readShellState(sid);
  if (state?.identityChanged || state?.invocationHint) return null;
  return lastDirectories.get(sid)?.() ?? null;
}

export const MAX_OSC52_BYTES = 64 * 1024;

/**
 * Safely decodes an OSC 52 clipboard write payload (`<selection>;<base64>`).
 * Rejects read queries (`?`), oversized payloads (> 64 KiB), invalid base64,
 * and dangerous control characters (allowing `\t`, `\n`, `\r`).
 */
export function decodeOsc52Payload(data: string): string | null {
  const sep = data.indexOf(";");
  if (sep < 0) return null;
  const target = data.slice(0, sep);
  if (!/^[cps0-7]*$/.test(target)) return null;
  const rawPayload = data.slice(sep + 1).trim();
  if (!rawPayload || rawPayload === "?") return null;
  const compact = rawPayload.replace(/\s+/g, "");
  const maxEncoded = Math.ceil(MAX_OSC52_BYTES / 3) * 4 + 4;
  if (compact.length > maxEncoded || !/^[A-Za-z0-9+/]*={0,2}$/.test(compact)) return null;
  try {
    const bin = atob(compact);
    if (bin.length > MAX_OSC52_BYTES) return null;
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
    const decoded = new TextDecoder("utf-8", { fatal: false }).decode(bytes);
    if (/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/u.test(decoded)) return null;
    return decoded;
  } catch {
    return null;
  }
}

export function registerOsc52Handler(
  term: Terminal,
  isEnabled: () => boolean,
  writeClipboard?: (text: string) => Promise<void> | void,
): { dispose: () => void } {
  const disposable = term.parser?.registerOscHandler(52, (data) => {
    if (!isEnabled()) return true;
    const text = decodeOsc52Payload(data);
    if (text === null) return true;
    try {
      const writer = writeClipboard ?? ((value: string) => navigator.clipboard?.writeText(value));
      void Promise.resolve(writer(text)).catch(() => {});
    } catch {
      /* ignore clipboard permission denials */
    }
    return true;
  });
  return { dispose: () => disposable?.dispose() };
}

export function resumeDirectoryCommand(directory: ShellDirectory): string | null {
  if (directory.shell !== "posix" || explicitDirectory(directory.path)?.shell !== "posix") return null;
  const quote = (value: string) => `'${value.replace(/'/g, `'\\''`)}'`;
  const path = directory.path;
  return `cd -- ${path === "~" ? '"$HOME"' : path.startsWith("~/") ? `"$HOME"/${quote(path.slice(2))}` : quote(path)}\r`;
}
