import { useEffect, useState } from "react";
import { Radio, Send, Zap } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { shellParityIpc, type SerialModemStatus } from "../../lib/shellParityIpc";
import { useToastStore } from "../../stores/toast";

export interface SerialDisplayOptions {
  hexView: boolean;
  timestamp: boolean;
  localEcho: boolean;
}

function parseHexBytes(input: string): number[] | null {
  const cleaned = input.trim().replace(/^0x/i, "");
  if (!cleaned) return [];
  const tokens = cleaned.split(/[\s,;]+/).filter(Boolean);
  const bytes: number[] = [];
  for (const tok of tokens) {
    const clean = tok.replace(/^0x/i, "");
    if (!/^[0-9a-fA-F]{1,2}$/.test(clean)) return null;
    bytes.push(parseInt(clean, 16));
  }
  return bytes;
}

export function SerialToolbar({
  sessionId,
  connected,
  options,
  onChangeOptions,
}: {
  sessionId: string;
  connected: boolean;
  options: SerialDisplayOptions;
  onChangeOptions: (patch: Partial<SerialDisplayOptions>) => void;
}) {
  const { t } = useI18n();
  const [status, setStatus] = useState<SerialModemStatus | null>(null);
  const [hexDraft, setHexDraft] = useState("");

  useEffect(() => {
    if (!connected) return;
    let alive = true;
    const poll = async () => {
      try {
        const next = await shellParityIpc.serialGetStatus(sessionId);
        if (alive) setStatus(next);
      } catch {
        // serial port may not be open yet
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 1200);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [sessionId, connected]);

  const toggleDtr = async () => {
    const next = !(status?.dtr ?? true);
    try {
      await shellParityIpc.serialSetDtr(sessionId, next);
      setStatus((prev) => (prev ? { ...prev, dtr: next } : prev));
    } catch (e) {
      useToastStore.getState().push("error", String(e));
    }
  };

  const toggleRts = async () => {
    const next = !(status?.rts ?? true);
    try {
      await shellParityIpc.serialSetRts(sessionId, next);
      setStatus((prev) => (prev ? { ...prev, rts: next } : prev));
    } catch (e) {
      useToastStore.getState().push("error", String(e));
    }
  };

  const sendBreak = async () => {
    try {
      await shellParityIpc.serialSendBreak(sessionId);
      useToastStore.getState().push("success", t("shellParity.serialBreak"));
    } catch (e) {
      useToastStore.getState().push("error", String(e));
    }
  };

  const handleSendHex = async (e: React.FormEvent) => {
    e.preventDefault();
    const bytes = parseHexBytes(hexDraft);
    if (!bytes || bytes.length === 0) {
      useToastStore.getState().push("error", "HEX: e.g. 0D 0A or 41 54 0D");
      return;
    }
    try {
      await shellParityIpc.serialWriteBinary(sessionId, bytes);
      setHexDraft("");
    } catch (err) {
      useToastStore.getState().push("error", String(err));
    }
  };

  const led = (label: string, on: boolean) => (
    <span
      key={label}
      className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300"
    >
      <span className={`h-1.5 w-1.5 rounded-full ${on ? "bg-ok" : "bg-neutral-600"}`} />
      {label}
    </span>
  );

  return (
    <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge bg-sidebar px-3 py-1.5 text-[11px]">
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="inline-flex items-center gap-1 font-mono text-neutral-300">
          <Radio size={12} className="text-neutral-400" aria-hidden="true" />
          {status ? `${status.portName} @ ${status.baudRate}` : "SERIAL"}
        </span>
        <button
          type="button"
          disabled={!connected}
          aria-pressed={Boolean(status?.dtr)}
          onClick={() => void toggleDtr()}
          className={`rounded border px-1.5 py-0.5 font-mono text-[10px] transition-colors ${
            status?.dtr
              ? "border-ok/40 bg-ok/15 text-ok"
              : "border-edge bg-bg text-weak hover:text-neutral-200"
          }`}
        >
          DTR
        </button>
        <button
          type="button"
          disabled={!connected}
          aria-pressed={Boolean(status?.rts)}
          onClick={() => void toggleRts()}
          className={`rounded border px-1.5 py-0.5 font-mono text-[10px] transition-colors ${
            status?.rts
              ? "border-ok/40 bg-ok/15 text-ok"
              : "border-edge bg-bg text-weak hover:text-neutral-200"
          }`}
        >
          RTS
        </button>
        <button
          type="button"
          disabled={!connected}
          onClick={() => void sendBreak()}
          className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-1.5 py-0.5 text-[10px] text-neutral-300 hover:bg-raised"
        >
          <Zap size={10} aria-hidden="true" />
          {t("shellParity.serialBreak")}
        </button>
        <div className="hidden items-center gap-1 sm:flex">
          {led("CTS", Boolean(status?.cts))}
          {led("DSR", Boolean(status?.dsr))}
          {led("DCD", Boolean(status?.dcd))}
          {led("RI", Boolean(status?.ri))}
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        <button
          type="button"
          aria-pressed={options.hexView}
          onClick={() => onChangeOptions({ hexView: !options.hexView })}
          className={`rounded border px-2 py-0.5 text-[10px] ${
            options.hexView
              ? "border-neutral-400/50 bg-white/[0.08] text-neutral-100"
              : "border-edge bg-bg text-weak hover:text-neutral-200"
          }`}
        >
          {t("shellParity.serialHex")}
        </button>
        <button
          type="button"
          aria-pressed={options.timestamp}
          onClick={() => onChangeOptions({ timestamp: !options.timestamp })}
          className={`rounded border px-2 py-0.5 text-[10px] ${
            options.timestamp
              ? "border-neutral-400/50 bg-white/[0.08] text-neutral-100"
              : "border-edge bg-bg text-weak hover:text-neutral-200"
          }`}
        >
          {t("shellParity.serialTimestamp")}
        </button>
        <button
          type="button"
          aria-pressed={options.localEcho}
          onClick={() => onChangeOptions({ localEcho: !options.localEcho })}
          className={`rounded border px-2 py-0.5 text-[10px] ${
            options.localEcho
              ? "border-neutral-400/50 bg-white/[0.08] text-neutral-100"
              : "border-edge bg-bg text-weak hover:text-neutral-200"
          }`}
        >
          {t("shellParity.serialLocalEcho")}
        </button>
        <form onSubmit={(e) => void handleSendHex(e)} className="flex items-center gap-1">
          <input
            type="text"
            value={hexDraft}
            onChange={(e) => setHexDraft(e.target.value)}
            placeholder="HEX: 41 54 0D"
            aria-label="HEX bytes"
            className="w-28 rounded border border-edge bg-bg px-2 py-0.5 font-mono text-[10px] text-neutral-100 outline-none placeholder:text-weak focus:border-neutral-400"
          />
          <button
            type="submit"
            disabled={!connected || !hexDraft.trim()}
            aria-label="Send HEX"
            className="inline-flex items-center rounded border border-edge bg-bg px-1.5 py-0.5 text-neutral-300 hover:bg-raised disabled:opacity-40"
          >
            <Send size={10} />
          </button>
        </form>
      </div>
    </div>
  );
}
