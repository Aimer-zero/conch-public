import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import {
  AlertTriangle,
  ChevronDown,
  ChevronUp,
  Clock,
  Download,
  FileText,
  Film,
  HardDrive,
  Image,
  Pause,
  Play,
  RefreshCw,
  RotateCcw,
  Search,
  ShieldCheck,
  Square,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { useI18nStore, tr } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { Terminal } from "@xterm/xterm";
import { CONCH_TERMINAL_CONTRAST, CONCH_TERMINAL_THEME } from "../../lib/terminalTheme";
import { Select } from "../Select";
import { ipc } from "../../lib/ipc";
import { shellParityIpc } from "../../lib/shellParityIpc";
import { renderCastToGif } from "../../lib/recordingGif";
import { bytes } from "../../lib/monitor";
import { useDialog } from "../../lib/useDialog";
import { getHostEnv } from "../../lib/pasteGuard";

export interface RecordingInfo {
  id: string;
  title: string;
  timestamp: number;
  bytes: number;
  duration?: number;
  redacted?: boolean;
}
export interface RecordingStatus {
  id: string | null;
  message: string;
}
export interface Cast {
  width: number;
  height: number;
  events: [number, string, string][];
}

const glassBtn =
  "inline-flex items-center gap-1 rounded-md border border-white/[0.09] bg-white/[0.04] px-2.5 py-1 text-xs text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.09] hover:text-white disabled:opacity-40";
const primaryCta =
  "inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40";

function stripAnsi(input: string): string {
  return input
    .replace(/\x1b\[[0-?]*[ -/]*[@-~]/gu, "")
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/gu, "")
    .replace(/[\x00-\x08\x0b-\x1f\x7f]/gu, "");
}

function fmtSec(sec: number): string {
  const s = Math.max(0, sec);
  const mins = Math.floor(s / 60);
  const rem = s - mins * 60;
  return mins > 0 ? `${mins}:${rem.toFixed(1).padStart(4, "0")}` : `${rem.toFixed(1)}s`;
}

export function RecordingPlayer({
  cast,
  title,
  onClose,
}: {
  cast: Cast;
  title: string;
  onClose: () => void;
}) {
  const en = useI18nStore((s) => s.locale === "en");
  const dialogRef = useDialog(onClose);
  const mount = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const index = useRef(0);
  const elapsed = useRef(0);
  const seekSeq = useRef(0);

  const [playing, setPlaying] = useState(false);
  const [speed, setSpeed] = useState(1);
  const [time, setTime] = useState(0);
  const [searchQuery, setSearchQuery] = useState("");
  const [matchCursor, setMatchCursor] = useState(0);

  const duration = cast.events[cast.events.length - 1]?.[0] ?? 0;

  const matches = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return [];
    const results: { eventIdx: number; time: number; snippet: string }[] = [];
    for (let i = 0; i < cast.events.length && results.length < 100; i += 1) {
      const [ts, kind, value] = cast.events[i];
      if (kind !== "o") continue;
      const clean = stripAnsi(value);
      const pos = clean.toLowerCase().indexOf(q);
      if (pos >= 0) {
        const start = Math.max(0, pos - 24);
        const end = Math.min(clean.length, pos + q.length + 40);
        const snippet = clean.slice(start, end).replace(/\s+/g, " ").trim();
        results.push({ eventIdx: i, time: ts, snippet });
      }
    }
    return results;
  }, [cast.events, searchQuery]);

  useEffect(() => {
    setMatchCursor(0);
  }, [searchQuery]);

  useEffect(() => {
    const t = new Terminal({
      cols: cast.width,
      rows: cast.height,
      disableStdin: true,
      cursorBlink: false,
      cursorInactiveStyle: "none",
      fontSize: 12,
      minimumContrastRatio: CONCH_TERMINAL_CONTRAST,
      theme: {
        ...CONCH_TERMINAL_THEME,
        background:
          getComputedStyle(document.documentElement).getPropertyValue("--color-bg").trim() ||
          CONCH_TERMINAL_THEME.background,
      },
    });
    t.open(mount.current!);
    term.current = t;
    index.current = 0;
    elapsed.current = 0;
    setTime(0);
    return () => {
      term.current = null;
      t.dispose();
    };
  }, [cast]);

  const seekTo = useCallback(
    async (targetSeconds: number) => {
      const t = term.current;
      const clamped = Math.max(0, Math.min(duration, targetSeconds));
      const seq = ++seekSeq.current;
      elapsed.current = clamped;
      setTime(clamped);
      if (!t) {
        let nextIdx = 0;
        while (nextIdx < cast.events.length && cast.events[nextIdx][0] <= clamped) nextIdx += 1;
        index.current = nextIdx;
        return;
      }
      if (typeof t.reset === "function") t.reset();
      else if (typeof t.clear === "function") t.clear();
      t.resize(cast.width, cast.height);

      let i = 0;
      let pendingOutput = "";
      const flushOutput = async () => {
        if (!pendingOutput) return;
        const chunk = pendingOutput;
        pendingOutput = "";
        await new Promise<void>((resolve) => t.write(chunk, resolve));
      };

      while (i < cast.events.length && cast.events[i][0] <= clamped) {
        if (seq !== seekSeq.current) return;
        const [, kind, value] = cast.events[i++];
        if (kind === "r") {
          await flushOutput();
          if (seq !== seekSeq.current) return;
          const [cols, rows] = value.split("x").map(Number);
          if (cols > 0 && rows > 0) t.resize(cols, rows);
        } else {
          pendingOutput += value;
          if (pendingOutput.length >= 65536) {
            await flushOutput();
          }
        }
      }
      await flushOutput();
      if (seq === seekSeq.current) {
        index.current = i;
        if (i >= cast.events.length) setPlaying(false);
      }
    },
    [cast, duration],
  );

  useEffect(() => {
    if (!playing) return;
    let last = performance.now();
    let disposed = false;
    let busy = false;
    const timer = setInterval(async () => {
      if (busy || disposed) return;
      busy = true;
      const now = performance.now();
      elapsed.current += ((now - last) / 1000) * speed;
      last = now;
      const t = term.current;
      if (!t) {
        busy = false;
        return;
      }
      let count = 0;
      while (
        !disposed &&
        index.current < cast.events.length &&
        cast.events[index.current][0] <= elapsed.current &&
        count++ < 200
      ) {
        const [, kind, value] = cast.events[index.current++];
        if (kind === "r") {
          const [cols, rows] = value.split("x").map(Number);
          if (cols > 0 && rows > 0) t.resize(cols, rows);
        } else {
          await new Promise<void>((resolve) => t.write(value, resolve));
        }
      }
      if (!disposed) {
        setTime(Math.min(duration, elapsed.current));
        if (index.current >= cast.events.length) setPlaying(false);
      }
      busy = false;
    }, 50);
    return () => {
      disposed = true;
      clearInterval(timer);
    };
  }, [playing, speed, cast, duration]);

  function jumpToMatch(nextIdx: number) {
    if (!matches.length) return;
    const wrapped = (nextIdx + matches.length) % matches.length;
    setMatchCursor(wrapped);
    setPlaying(false);
    void seekTo(matches[wrapped].time);
  }

  return (
    <div
      ref={dialogRef}
      role="dialog"
      aria-modal="true"
      aria-label={tr(en, "hosts.terminalRecordingPlayback")}
      tabIndex={-1}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm"
    >
      <div className="conch-glass-modal flex max-h-[90vh] w-[960px] max-w-full flex-col overflow-hidden rounded-xl text-xs">
        <div className="conch-glass-header flex flex-wrap items-center justify-between gap-2 px-4 py-3">
          <div className="flex min-w-0 items-center gap-2">
            <Film size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h3 className="truncate font-semibold text-neutral-100">{tr(en, "hosts.playback", { title })}</h3>
            <span
              aria-hidden="true"
              className="hidden rounded-full border border-white/[0.08] bg-white/[0.04] px-2 py-0.5 font-mono text-[10px] text-weak sm:inline-flex"
            >
              {cast.width}×{cast.height}
            </span>
            <span
              aria-hidden="true"
              className="hidden items-center gap-1 rounded-full border border-white/[0.08] bg-white/[0.04] px-2 py-0.5 font-mono text-[10px] tabular-nums text-neutral-300 sm:inline-flex"
            >
              <Clock size={10} className="text-weak" />
              {fmtSec(duration)}
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <div className="relative flex items-center">
              <Search
                size={12}
                className="pointer-events-none absolute left-2.5 text-weak"
                aria-hidden="true"
              />
              <input
                type="search"
                aria-label={tr(en, "hosts.searchRecordingOutput")}
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && matches.length) {
                    e.preventDefault();
                    jumpToMatch(e.shiftKey ? matchCursor - 1 : matchCursor);
                  }
                }}
                placeholder={tr(en, "hosts.searchOutput")}
                className="conch-input-glass h-7 w-48 rounded-lg pl-7 pr-2.5 text-xs text-neutral-100 placeholder:text-weak"
              />
            </div>
            {searchQuery.trim() && (
              <div className="conch-glass-bar inline-flex items-center gap-1 rounded-lg px-1.5 py-0.5">
                <span role="status" className="px-1 font-mono text-[11px] tabular-nums text-neutral-300">
                  {matches.length ? `${matchCursor + 1}/${matches.length}` : "0/0"}
                </span>
                <button
                  type="button"
                  aria-label={tr(en, "hosts.previousMatch")}
                  disabled={!matches.length}
                  onClick={() => jumpToMatch(matchCursor - 1)}
                  className="rounded p-1 text-weak transition-colors hover:bg-white/[0.08] hover:text-white disabled:opacity-35"
                >
                  <ChevronUp size={12} />
                </button>
                <button
                  type="button"
                  aria-label={tr(en, "hosts.nextMatch")}
                  disabled={!matches.length}
                  onClick={() => jumpToMatch(matchCursor + 1)}
                  className="rounded p-1 text-weak transition-colors hover:bg-white/[0.08] hover:text-white disabled:opacity-35"
                >
                  <ChevronDown size={12} />
                </button>
              </div>
            )}
            <button autoFocus type="button" className={glassBtn} onClick={onClose}>
              <X size={12} aria-hidden="true" />
              {tr(en, "hosts.close")}
            </button>
          </div>
        </div>

        <div className="flex min-h-0 flex-1 flex-col gap-2.5 p-4">
          {matches.length > 0 && (
            <div
              aria-label={tr(en, "hosts.matchingTimestamps")}
              className="conch-glass-bar flex max-h-20 flex-wrap gap-1.5 overflow-y-auto rounded-lg p-2"
            >
              {matches.slice(0, 24).map((m, idx) => (
                <button
                  key={`${m.eventIdx}-${idx}`}
                  type="button"
                  onClick={() => jumpToMatch(idx)}
                  className={`inline-flex max-w-64 items-center gap-1.5 rounded-md border px-2 py-0.5 text-left font-mono text-[10px] transition-colors ${
                    idx === matchCursor
                      ? "border-white/[0.24] bg-white/[0.12] text-white"
                      : "border-white/[0.08] bg-white/[0.03] text-weak hover:border-white/[0.16] hover:text-neutral-100"
                  }`}
                >
                  <span className="shrink-0 font-semibold tabular-nums">{fmtSec(m.time)}</span>
                  <span className="truncate">{m.snippet}</span>
                </button>
              ))}
            </div>
          )}
          <div className="min-h-0 flex-1 overflow-auto rounded-lg border border-white/[0.08] bg-bg p-2.5">
            <div ref={mount} className="w-max min-w-full" />
          </div>
          <div className="conch-glass-bar flex flex-wrap items-center gap-2.5 rounded-lg px-3 py-2">
            <button
              type="button"
              className={primaryCta}
              disabled={cast.events.length === 0}
              onClick={() => {
                if (!playing && index.current >= cast.events.length) {
                  void seekTo(0).then(() => setPlaying(true));
                } else {
                  setPlaying(!playing);
                }
              }}
            >
              {playing ? (
                <>
                  <Pause size={12} aria-hidden="true" />
                  {tr(en, "common.pause")}
                </>
              ) : (
                <>
                  <Play size={12} aria-hidden="true" />
                  {tr(en, "hosts.play")}
                </>
              )}
            </button>
            <button
              type="button"
              className={glassBtn}
              onClick={() => {
                setPlaying(false);
                void seekTo(0);
              }}
            >
              <RotateCcw size={12} aria-hidden="true" />
              {tr(en, "hosts.restart")}
            </button>
            <label className="inline-flex items-center gap-1.5 text-weak">
              <span>{tr(en, "hosts.speed")}</span>
              <Select
                aria-label={tr(en, "hosts.playbackSpeed")}
                className="!min-h-7 !py-0.5 font-mono text-[11px]"
                value={String(speed)}
                onValueChange={(value) => setSpeed(Number(value))}
                options={[1, 2, 4, 8].map((s) => ({ value: String(s), label: `${s}×` }))}
              />
            </label>
            <span role="status" className="shrink-0 font-mono text-[11px] tabular-nums text-neutral-200">
              {time.toFixed(1)} / {duration.toFixed(1)} {tr(en, "hosts.s")}
            </span>
            <input
              type="range"
              aria-label={tr(en, "hosts.playbackTimeline")}
              className="min-w-32 flex-1"
              min={0}
              max={duration > 0 ? duration : 0}
              step={0.1}
              disabled={duration <= 0}
              value={Math.min(time, duration)}
              onChange={(e) => {
                setPlaying(false);
                void seekTo(Number(e.currentTarget.value));
              }}
            />
          </div>
          {!cast.events.length && <p className="text-weak">{tr(en, "hosts.noTerminalOutputWasCaptured")}</p>}
        </div>
      </div>
    </div>
  );
}

function SettingSwitch({
  label,
  description,
  checked,
  disabled,
  onToggle,
}: {
  label: string;
  description?: string;
  checked: boolean;
  disabled?: boolean;
  onToggle: () => void;
}) {
  return (
    <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
      <div className="min-w-0">
        <div className="font-medium text-neutral-100">{label}</div>
        {description && <p className="mt-0.5 text-[11px] leading-4 text-weak">{description}</p>}
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-label={label}
        disabled={disabled}
        onClick={onToggle}
        className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors disabled:opacity-40 ${
          checked ? "border-ok/50 bg-ok/20" : "border-white/[0.14] bg-white/[0.06]"
        }`}
      >
        <span
          aria-hidden="true"
          className={`inline-block h-3.5 w-3.5 rounded-full transition-transform ${
            checked ? "translate-x-4 bg-ok" : "translate-x-0.5 bg-neutral-400"
          }`}
        />
      </button>
    </div>
  );
}

export function RecordingsPanel({
  sid,
  title,
  hostId,
  hostAutoRecord = false,
  connected,
  visible,
  termRef,
  onRecording,
  controlsTarget,
  onOpen,
}: {
  sid: string;
  title: string;
  hostId?: number;
  hostAutoRecord?: boolean;
  connected: boolean;
  visible: boolean;
  termRef: RefObject<Terminal | null>;
  onRecording: (value: boolean) => void;
  controlsTarget?: HTMLElement | null;
  onOpen?: () => void;
}) {
  const en = useI18nStore((s) => s.locale === "en");
  const [status, setStatus] = useState<RecordingStatus>({ id: null, message: "" });
  const [items, setItems] = useState<RecordingInfo[]>([]);
  const [consent, setConsent] = useState(false);
  const [redactEnabled, setRedactEnabled] = useState(false);
  const [autoProdEnabled, setAutoProdEnabled] = useState(false);
  const [settingsLoaded, setSettingsLoaded] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const lock = useRef(false);
  const revision = useRef(0);
  const autoStartedSidRef = useRef<string | null>(null);
  const [deleting, setDeleting] = useState<string | null>(null);
  const [gifProgress, setGifProgress] = useState<{ id: string; pct: number } | null>(null);
  const [player, setPlayer] = useState<{ cast: Cast; title: string } | null>(null);

  const isProdHost = hostId ? getHostEnv(hostId) === "prod" : false;
  const needsSettings = visible || (connected && (hostAutoRecord || isProdHost));

  useEffect(() => {
    if (!needsSettings) return;
    if (typeof ipc.settingsGet !== "function") {
      setSettingsLoaded(true);
      return;
    }
    let alive = true;
    void Promise.all([
      ipc.settingsGet("recording.redact").catch(() => null),
      ipc.settingsGet("recording.autoProd").catch(() => null),
    ]).then(([redactRaw, autoProdRaw]) => {
      if (!alive) return;
      setRedactEnabled(redactRaw === "true");
      setAutoProdEnabled(autoProdRaw === "true");
      setSettingsLoaded(true);
    });
    return () => {
      alive = false;
    };
  }, [needsSettings]);

  useEffect(() => {
    if (!connected || !settingsLoaded || status.id || autoStartedSidRef.current === sid) return;
    const shouldAutoRecord = hostAutoRecord || (autoProdEnabled && isProdHost);
    if (!shouldAutoRecord) return;
    const t = termRef.current;
    if (!t) return;
    autoStartedSidRef.current = sid;
    void ipc
      .recordingStart(sid, title, t.cols || 80, t.rows || 24, redactEnabled ? true : undefined)
      .then((s) => {
        setStatus(s);
        onRecording(!!s.id);
      })
      .catch(() => {
        autoStartedSidRef.current = null;
      });
  }, [
    connected,
    settingsLoaded,
    status.id,
    sid,
    title,
    isProdHost,
    hostAutoRecord,
    autoProdEnabled,
    redactEnabled,
    termRef,
    onRecording,
  ]);

  useEffect(() => {
    if (!visible && !status.id) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      const version = revision.current;
      try {
        const s = await ipc.recordingStatus(sid);
        if (!disposed && !lock.current && version === revision.current) {
          setStatus(s);
          onRecording(!!s.id);
        }
      } catch (e) {
        if (!disposed) setError(String(e));
      }
      if (!disposed) timer = setTimeout(poll, 1000);
    }
    void poll();
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [sid, visible, !!status.id, onRecording]);

  useEffect(() => {
    if (!visible) return;
    let alive = true;
    ipc
      .recordingList()
      .then((v) => {
        if (alive) setItems(v);
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, [visible, status.id]);

  async function run(job: () => Promise<void>) {
    if (lock.current) return;
    lock.current = true;
    revision.current++;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await job();
    } catch (e) {
      setError(String(e));
      if (!visible)
        useToastStore.getState().push("error", tr(en, "hosts.recordingFailed", { error: String(e) }));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }

  async function stop() {
    await run(async () => {
      const s = await ipc.recordingStop(sid);
      setStatus(s);
      onRecording(!!s.id);
      setConsent(false);
      setItems(await ipc.recordingList());
    });
  }

  async function toggleSetting(key: "recording.redact" | "recording.autoProd", nextValue: boolean) {
    if (key === "recording.redact") setRedactEnabled(nextValue);
    else setAutoProdEnabled(nextValue);
    try {
      await ipc.settingsSet(key, nextValue ? "true" : "false");
    } catch (e) {
      if (key === "recording.redact") setRedactEnabled(!nextValue);
      else setAutoProdEnabled(!nextValue);
      setError(String(e));
    }
  }

  return (
    <>
      {status.id &&
        controlsTarget &&
        createPortal(
          <div className="recording-indicator">
            <button
              type="button"
              title={tr(en, "hosts.viewCurrentRecording")}
              className="inline-flex items-center gap-1.5"
              onClick={onOpen}
            >
              <span
                aria-hidden="true"
                className="inline-block h-1.5 w-1.5 animate-pulse rounded-full bg-danger"
              />
              {tr(en, "hosts.rec")}
            </button>
            <button
              type="button"
              aria-label={tr(en, "hosts.stopRecording")}
              disabled={busy}
              onClick={() => void stop()}
            >
              {tr(en, "agent.stop")}
            </button>
          </div>,
          controlsTarget,
        )}

      {visible && (
        <section
          aria-label={tr(en, "hosts.terminalRecordings")}
          className="min-h-0 flex-1 space-y-3 overflow-auto p-3.5 text-xs"
        >
          <div className="flex items-start gap-2 rounded-lg border border-warn/25 bg-warn/[0.07] px-3 py-2 text-[11px] leading-5 text-warn">
            <AlertTriangle size={14} className="mt-0.5 shrink-0 text-warn" aria-hidden="true" />
            <p>{tr(en, "hosts.recordingsCaptureScreenOutputAnd")}</p>
          </div>

          <div className="conch-glass-card divide-y divide-white/[0.06] overflow-hidden rounded-lg">
            <SettingSwitch
              label={tr(en, "hosts.liveOutputRedaction")}
              description=""
              checked={redactEnabled}
              disabled={busy}
              onToggle={() => void toggleSetting("recording.redact", !redactEnabled)}
            />
            <SettingSwitch
              label={tr(en, "hosts.autoRecordProdHosts")}
              description=""
              checked={autoProdEnabled}
              disabled={busy}
              onToggle={() => void toggleSetting("recording.autoProd", !autoProdEnabled)}
            />
            <div className="space-y-2.5 bg-white/[0.015] px-3.5 py-3">
              {!status.id && (
                <label className="flex cursor-pointer items-center gap-2 text-neutral-300">
                  <input type="checkbox" checked={consent} onChange={(e) => setConsent(e.target.checked)} />
                  <span>{tr(en, "hosts.iUnderstandTheRisksAnd")}</span>
                </label>
              )}
              <div className="flex flex-wrap items-center gap-2.5">
                <button
                  type="button"
                  className={
                    status.id
                      ? "inline-flex items-center gap-1.5 rounded-lg border border-danger/40 bg-danger/15 px-3 py-1.5 text-xs font-medium text-danger transition-colors hover:bg-danger/25 disabled:opacity-40"
                      : primaryCta
                  }
                  disabled={busy || (!status.id && (!connected || !consent))}
                  onClick={() =>
                    void run(async () => {
                      const t = termRef.current;
                      if (!t) throw Error(tr(en, "hosts.terminalIsNotReadyYet"));
                      const s = status.id
                        ? await ipc.recordingStop(sid)
                        : await ipc.recordingStart(
                            sid,
                            title,
                            t.cols,
                            t.rows,
                            redactEnabled ? true : undefined,
                          );
                      setStatus(s);
                      onRecording(!!s.id);
                      setConsent(false);
                      setItems(await ipc.recordingList());
                    })
                  }
                >
                  {status.id ? (
                    <Square size={12} aria-hidden="true" />
                  ) : (
                    <Play size={12} aria-hidden="true" />
                  )}
                  {status.id ? tr(en, "hosts.stopSave") : tr(en, "hosts.startRecording")}
                </button>
                {redactEnabled && (
                  <span className="inline-flex items-center gap-1 rounded-full border border-ok/30 bg-ok/10 px-2 py-0.5 text-[10px] font-medium text-ok">
                    <ShieldCheck size={11} aria-hidden="true" />
                    {tr(en, "hosts.redacted")}
                  </span>
                )}
                {status.message && (
                  <span role="status" className="inline-flex items-center gap-1.5 text-neutral-300">
                    {status.id && (
                      <span aria-hidden="true" className="h-1.5 w-1.5 animate-pulse rounded-full bg-danger" />
                    )}
                    {status.message}
                  </span>
                )}
                {!status.message && <span role="status" className="sr-only" />}
              </div>
            </div>
          </div>

          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-2">
                <h3 className="font-semibold text-neutral-100">{tr(en, "hosts.localRecordingsMax20Mb")}</h3>
                <span
                  aria-hidden="true"
                  className="rounded-full border border-white/[0.08] bg-white/[0.04] px-2 py-0.5 font-mono text-[10px] tabular-nums text-weak"
                >
                  {items.length}
                </span>
              </div>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  className={glassBtn}
                  disabled={busy}
                  onClick={() =>
                    void run(async () => {
                      const imported = await shellParityIpc.recordingImport();
                      if (imported) {
                        setItems(await ipc.recordingList());
                        setNotice(imported.title);
                      }
                    })
                  }
                >
                  <Upload size={12} aria-hidden="true" />
                  {tr(en, "shellParity.recordingImport")}
                </button>
                <button
                  type="button"
                  className={glassBtn}
                  disabled={busy}
                  onClick={() => void run(async () => setItems(await ipc.recordingList()))}
                >
                  <RefreshCw size={12} aria-hidden="true" />
                  {tr(en, "hosts.refresh")}
                </button>
              </div>
            </div>

            {!items.length ? (
              <div className="conch-glass-card rounded-lg px-4 py-6 text-center text-weak">
                {tr(en, "hosts.noSavedRecordingsYetStop")}
              </div>
            ) : (
              <div className="conch-glass-card divide-y divide-white/[0.06] overflow-hidden rounded-lg">
                {items.map((item) => {
                  const isRedacted = Boolean(item.redacted || /redacted|脱敏/i.test(item.title));
                  return (
                    <div
                      key={item.id}
                      className="space-y-2 px-3.5 py-3 transition-colors hover:bg-white/[0.025]"
                    >
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <p className="truncate font-medium text-neutral-100">{item.title}</p>
                            {isRedacted && (
                              <span className="inline-flex items-center gap-1 rounded-full border border-ok/30 bg-ok/10 px-1.5 py-0.5 text-[10px] font-medium text-ok">
                                <ShieldCheck size={10} aria-hidden="true" />
                                {tr(en, "hosts.redacted2")}
                              </span>
                            )}
                          </div>
                          <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 font-mono text-[11px] tabular-nums text-weak">
                            <span>{new Date(item.timestamp * 1000).toLocaleString()}</span>
                            <span aria-hidden="true" className="text-white/20">
                              ·
                            </span>
                            <span className="inline-flex items-center gap-1 text-neutral-300">
                              <HardDrive size={10} className="text-weak" aria-hidden="true" />
                              {bytes(item.bytes)}
                            </span>
                            {typeof item.duration === "number" && Number.isFinite(item.duration) && (
                              <>
                                <span aria-hidden="true" className="text-white/20">
                                  ·
                                </span>
                                <span className="inline-flex items-center gap-1 text-neutral-300">
                                  <Clock size={10} className="text-weak" aria-hidden="true" />
                                  {fmtSec(item.duration)}
                                </span>
                              </>
                            )}
                          </div>
                        </div>
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5">
                        <button
                          type="button"
                          className="inline-flex items-center gap-1 rounded-md bg-neutral-100 px-2.5 py-1 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
                          disabled={busy}
                          onClick={() =>
                            void run(async () =>
                              setPlayer({ cast: await ipc.recordingRead(item.id), title: item.title }),
                            )
                          }
                        >
                          <Play size={11} aria-hidden="true" />
                          {tr(en, "hosts.play2")}
                        </button>
                        <button
                          type="button"
                          className={glassBtn}
                          disabled={busy}
                          onClick={() =>
                            void run(async () => {
                              const path = await ipc.recordingExport(item.id);
                              setNotice(
                                path ? tr(en, "common.exported", { path }) : tr(en, "common.exportCancelled"),
                              );
                            })
                          }
                        >
                          <Download size={11} aria-hidden="true" />
                          {tr(en, "hosts.exportCast")}
                        </button>
                        <button
                          type="button"
                          className={glassBtn}
                          disabled={busy}
                          onClick={() =>
                            void run(async () => {
                              const path = await ipc.recordingExportRedacted(item.id);
                              setNotice(
                                path
                                  ? tr(en, "hosts.redactedExportSaved", { path })
                                  : tr(en, "hosts.redactedExportCancelled"),
                              );
                            })
                          }
                        >
                          <ShieldCheck size={12} aria-hidden="true" />
                          {tr(en, "hosts.redactedExportCast")}
                        </button>
                        <button
                          type="button"
                          className={glassBtn}
                          disabled={busy}
                          onClick={() =>
                            void run(async () => {
                              const path = await shellParityIpc.recordingExportText(item.id);
                              setNotice(
                                path ? tr(en, "common.exported", { path }) : tr(en, "common.exportCancelled"),
                              );
                            })
                          }
                        >
                          <FileText size={11} aria-hidden="true" />
                          {tr(en, "shellParity.recordingExportTxt")}
                        </button>
                        <button
                          type="button"
                          className={glassBtn}
                          disabled={busy}
                          onClick={() =>
                            void run(async () => {
                              setGifProgress({ id: item.id, pct: 0 });
                              try {
                                const cast = await ipc.recordingRead(item.id);
                                const bytes = await renderCastToGif(cast, {
                                  onProgress: (pct) => setGifProgress({ id: item.id, pct }),
                                });
                                const path = await shellParityIpc.recordingExportGifBytes(
                                  item.id,
                                  Array.from(bytes),
                                );
                                setNotice(
                                  path
                                    ? tr(en, "common.exported", { path })
                                    : tr(en, "common.exportCancelled"),
                                );
                              } finally {
                                setGifProgress(null);
                              }
                            })
                          }
                        >
                          <Image size={11} aria-hidden="true" />
                          {gifProgress?.id === item.id
                            ? tr(en, "shellParity.recordingGifRendering", { pct: String(gifProgress.pct) })
                            : tr(en, "shellParity.recordingExportGif")}
                        </button>
                        {deleting === item.id ? (
                          <>
                            <button
                              type="button"
                              className="inline-flex items-center gap-1 rounded-lg border border-danger/40 bg-danger/15 px-2.5 py-1 text-xs text-danger transition-colors hover:bg-danger/25 disabled:opacity-40"
                              disabled={busy}
                              onClick={() =>
                                void run(async () => {
                                  await ipc.recordingDelete(item.id);
                                  setDeleting(null);
                                  setItems(await ipc.recordingList());
                                })
                              }
                            >
                              {tr(en, "hosts.confirmDelete")}
                            </button>
                            <button type="button" className={glassBtn} onClick={() => setDeleting(null)}>
                              {tr(en, "common.cancel")}
                            </button>
                          </>
                        ) : (
                          <button
                            type="button"
                            className={`${glassBtn} hover:border-danger/35 hover:text-danger`}
                            disabled={busy}
                            onClick={() => setDeleting(item.id)}
                          >
                            <Trash2 size={11} aria-hidden="true" />
                            {tr(en, "common.delete")}
                          </button>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          {error && (
            <p role="alert" className="rounded-lg border border-danger/25 bg-danger/10 px-3 py-2 text-danger">
              {error}
            </p>
          )}
          {notice && (
            <p role="status" className="conch-glass-card rounded-lg px-3 py-2 break-all text-neutral-200">
              {notice}
            </p>
          )}
          {player && <RecordingPlayer {...player} onClose={() => setPlayer(null)} />}
        </section>
      )}
    </>
  );
}
