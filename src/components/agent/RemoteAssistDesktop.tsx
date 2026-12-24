import { useEffect, useRef, useState } from "react";
import { Bot, Clipboard, RefreshCw, MousePointer2 } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import { errMsg } from "../../lib/error";
import { Select } from "../Select";

interface DesktopWindow {
  window_id: number;
  app: string;
  title: string;
  focused: boolean;
}
interface Frame {
  frame_id: string;
  window_id: number;
  width: number;
  height: number;
  image_base64: string;
  focused: boolean;
}
export function RemoteAssistDesktop({
  peerId,
  onAskAi,
}: {
  peerId: number;
  onAskAi: (prompt: string) => void;
}) {
  const { t } = useI18n();
  const [windows, setWindows] = useState<DesktopWindow[]>([]);
  const [selected, setSelected] = useState("");
  const [frame, setFrame] = useState<Frame | null>(null);
  const [text, setText] = useState("");
  const [clipboard, setClipboard] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const generation = useRef(0);
  const running = useRef(false);
  useEffect(() => {
    generation.current++;
    setWindows([]);
    setSelected("");
    setFrame(null);
    setClipboard("");
    return () => {
      generation.current++;
    };
  }, [peerId]);
  const run = async (
    work: (
      call: (tool: string, args: Record<string, unknown>) => Promise<Record<string, unknown>>,
      current: () => boolean,
    ) => Promise<void>,
  ) => {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setError(null);
    const currentGeneration = generation.current;
    const current = () => currentGeneration === generation.current;
    const call = async (tool: string, args: Record<string, unknown>) => {
      const response = await ipc.remoteAssistCallNode(peerId, tool, args, true);
      if (!response.ok || response.isError) throw new Error(response.content);
      return JSON.parse(response.content);
    };
    try {
      await work(call, current);
    } catch (e) {
      if (current()) setError(errMsg(e));
    } finally {
      running.current = false;
      setBusy(false);
    }
  };
  const refreshWindows = () =>
    run(async (call, current) => {
      const result = await call("probe_desktop_windows", {});
      if (!current()) return;
      const list = result.windows as DesktopWindow[];
      setWindows(list);
      setFrame(null);
      setSelected((previous) =>
        list.some((w) => String(w.window_id) === previous)
          ? previous
          : String(list.find((w) => w.focused)?.window_id ?? list[0]?.window_id ?? ""),
      );
    });
  const capture = () =>
    run(async (call, current) => {
      setFrame(null);
      const next = await call("probe_desktop_snapshot", { window_id: Number(selected) });
      if (current()) setFrame(next as unknown as Frame);
    });
  const act = (action: string, args: Record<string, unknown> = {}) => {
    if (!frame) return;
    const lease = frame;
    void run(async (call, current) => {
      setFrame(null);
      const result = await call("probe_desktop_action", { frame_id: lease.frame_id, action, ...args });
      if (!current()) return;
      if (action === "clipboard") setClipboard(String(result.text ?? ""));
      const next = await call("probe_desktop_snapshot", { window_id: lease.window_id });
      if (current()) setFrame(next as unknown as Frame);
    });
  };
  const button =
    "inline-flex items-center gap-1.5 rounded border border-edge bg-panel px-2.5 py-1.5 text-xs text-neutral-200 hover:bg-raised disabled:opacity-40";
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3 p-4" data-testid="assist-desktop">
      <p className="text-xs leading-5 text-weak">{t("assistDesktop.hint")}</p>
      <div className="flex flex-wrap items-center gap-2">
        <button className={button} disabled={busy} onClick={() => void refreshWindows()}>
          <RefreshCw size={13} />
          {t("assistDesktop.windows")}
        </button>
        <Select
          aria-label={t("assistDesktop.window")}
          value={selected}
          disabled={busy}
          onValueChange={(value) => {
            generation.current++;
            setSelected(value);
            setFrame(null);
          }}
          options={windows.map((w) => ({ value: String(w.window_id), label: `${w.app} · ${w.title}` }))}
        />
        <button className={button} disabled={busy || !selected} onClick={() => void capture()}>
          {t("assistDesktop.capture")}
        </button>
        <button className={button} disabled={busy || !frame} onClick={() => act("focus")}>
          <MousePointer2 size={13} />
          {t("assistDesktop.focus")}
        </button>
        <button
          className={`${button} ml-auto`}
          onClick={() => onAskAi(t("assistDesktop.prompt", { node: String(peerId), evidence: clipboard }))}
        >
          <Bot size={13} />
          {t("assistDesktop.askAi")}
        </button>
      </div>
      {error && (
        <p role="alert" className="text-xs text-danger">
          {error}
        </p>
      )}
      <div className="flex min-h-0 flex-1 items-center justify-center overflow-auto rounded border border-edge bg-bg">
        {frame ? (
          <button
            type="button"
            aria-label={t("assistDesktop.clickImage")}
            disabled={busy || !frame.focused}
            className="block max-h-full max-w-full cursor-crosshair disabled:cursor-default"
            onClick={(event) => {
              const bounds = event.currentTarget.getBoundingClientRect();
              act("click", {
                x: Math.min(
                  frame.width - 1,
                  Math.floor(((event.clientX - bounds.left) * frame.width) / bounds.width),
                ),
                y: Math.min(
                  frame.height - 1,
                  Math.floor(((event.clientY - bounds.top) * frame.height) / bounds.height),
                ),
              });
            }}
          >
            <img
              src={`data:image/jpeg;base64,${frame.image_base64}`}
              alt={t("assistDesktop.image")}
              className="block max-h-[48vh] max-w-full object-contain"
            />
          </button>
        ) : (
          <p className="px-6 py-12 text-sm text-weak">
            {busy ? t("assistDesktop.loading") : t("assistDesktop.empty")}
          </p>
        )}
      </div>
      <div className="flex flex-wrap gap-2">
        <input
          aria-label={t("assistDesktop.text")}
          placeholder={t("assistDesktop.text")}
          value={text}
          onChange={(e) => setText(e.target.value)}
          className="min-w-48 flex-1 rounded border border-edge bg-bg px-3 py-1.5 text-xs text-neutral-200"
        />
        <button
          className={button}
          disabled={busy || !frame?.focused || !text}
          onClick={() => act("text", { text })}
        >
          {t("assistDesktop.type")}
        </button>
        <button
          className={button}
          disabled={busy || !frame?.focused}
          onClick={() => act("key", { keys: ["Enter"] })}
        >
          {t("assistDesktop.enter")}
        </button>
        <button
          className={button}
          disabled={busy || !frame?.focused}
          onClick={() => act("key", { keys: ["Escape"] })}
        >
          Esc
        </button>
        <button className={button} disabled={busy || !frame?.focused} onClick={() => act("clipboard")}>
          <Clipboard size={13} />
          {t("assistDesktop.clipboard")}
        </button>
      </div>
      {clipboard && (
        <pre className="max-h-36 shrink-0 overflow-auto whitespace-pre-wrap rounded border border-edge bg-panel p-3 font-mono text-xs text-neutral-300">
          {clipboard}
        </pre>
      )}
    </div>
  );
}
