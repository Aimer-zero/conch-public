import { useEffect, useMemo, useRef, useState } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Bot, Copy, Eraser, Maximize2, Minimize2, Pause, Play, ScrollText, Search, X } from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { parseAnsiSegments, stripAnsi } from "../../lib/ansiText";
import { ipc } from "../../lib/ipc";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

const MAX_LOG_LINES = 5000;

const TAIL_OPTIONS = [
  { value: "50", label: "最近 50 行" },
  { value: "200", label: "最近 200 行" },
  { value: "500", label: "最近 500 行" },
  { value: "1000", label: "最近 1000 行" },
  { value: "all", label: "全部日志" },
];

interface DockerLogEventPayload {
  line?: string;
  chunk?: string;
  data?: string;
  text?: string;
  ended?: boolean;
  done?: boolean;
  error?: string | null;
}

function extractEventChunk(payload: unknown): { text?: string; ended?: boolean; error?: string } {
  if (typeof payload === "string") {
    return { text: payload };
  }
  if (payload && typeof payload === "object") {
    const p = payload as DockerLogEventPayload;
    const text = p.line ?? p.chunk ?? p.data ?? p.text;
    const ended = Boolean(p.ended || p.done);
    const error = p.error ? String(p.error) : undefined;
    return { text: typeof text === "string" ? text : undefined, ended, error };
  }
  return {};
}

export function DockerLiveLogsModal({
  context,
  containerId,
  containerName,
  isSshContext,
  sshSid,
  onClose,
}: {
  context: string;
  containerId: string;
  containerName: string;
  isSshContext: boolean;
  sshSid?: string;
  onClose: () => void;
}) {
  const [tail, setTail] = useState("200");
  const [timestamps, setTimestamps] = useState(true);
  const [following, setFollowing] = useState(true);
  const [autoScroll, setAutoScroll] = useState(true);
  const [expanded, setExpanded] = useState(false);
  const [search, setSearch] = useState("");
  const [lines, setLines] = useState<string[]>([]);
  const [status, setStatus] = useState("正在连接实时日志流…");
  const [error, setError] = useState("");
  const [restartTick, setRestartTick] = useState(0);

  const outputRef = useRef<HTMLDivElement>(null);
  const carryRef = useRef("");
  const pushToast = useToastStore((s) => s.push);

  useEffect(() => {
    if (!following) {
      setStatus("实时流已暂停");
      return;
    }
    let active = true;
    const streamId = `docker-log-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    const listeners: UnlistenFn[] = [];
    let started = false;
    carryRef.current = "";
    setLines([]);
    setError("");
    setStatus("正在连接实时日志流…");

    const appendText = (raw: string) => {
      if (!active || !raw) return;
      const combined = carryRef.current + raw;
      const parts = combined.split(/\r?\n/);
      // If raw ended with newline, last element is "" (keep carry empty); otherwise hold partial line unless it looks like a single line event
      const endsWithNl = raw.endsWith("\n") || raw.endsWith("\r");
      if (endsWithNl) {
        carryRef.current = "";
        parts.pop();
      } else if (parts.length > 1) {
        carryRef.current = parts.pop() ?? "";
      } else {
        // Single-line emitted event without trailing \n
        carryRef.current = "";
      }
      if (!parts.length) return;
      setStatus("实时接收中");
      setLines((prev) => {
        const next =
          prev.length + parts.length > MAX_LOG_LINES
            ? [...prev.slice(prev.length + parts.length - MAX_LOG_LINES), ...parts]
            : [...prev, ...parts];
        return next;
      });
    };

    const handleEvent = (payload: unknown) => {
      if (!active) return;
      const { text, ended, error: evError } = extractEventChunk(payload);
      if (text) appendText(text);
      if (evError) {
        setError(evError);
        setStatus("日志流异常中断");
      } else if (ended) {
        if (carryRef.current) {
          const leftover = carryRef.current;
          carryRef.current = "";
          setLines((prev) => [...prev, leftover].slice(-MAX_LOG_LINES));
        }
        setStatus("日志流已结束");
      }
    };

    void (async () => {
      try {
        const un1 = await listen(`docker-log://${streamId}`, (e) => handleEvent(e.payload));
        if (!active) {
          un1();
          return;
        }
        listeners.push(un1);
        const un2 = await listen(`docker-log-end://${streamId}`, (e) => {
          if (!active) return;
          const payload = (e.payload && typeof e.payload === "object" ? e.payload : {}) as {
            error?: string | null;
          };
          handleEvent({ ended: true, error: payload.error ?? null });
        });
        if (!active) {
          un2();
          return;
        }
        listeners.push(un2);
        const un3 = await listen(`docker-logs://${streamId}`, (e) => handleEvent(e.payload));
        if (!active) {
          un3();
          return;
        }
        listeners.push(un3);

        started = true;
        const tailNum = tail === "all" ? null : Number(tail);
        await ipc.dockerLogsFollow(context, containerId, tailNum, timestamps, streamId);
        if (active) {
          setStatus((prev) => (prev === "正在连接实时日志流…" ? "已连接，等待日志…" : prev));
        }
      } catch (reason) {
        if (active) {
          setError(String(reason));
          setStatus("日志流启动失败");
        }
      }
    })();

    return () => {
      active = false;
      for (const un of listeners) un();
      if (started) {
        void ipc.dockerLogsStop(streamId).catch(() => {});
      }
    };
  }, [context, containerId, tail, timestamps, following, restartTick]);

  const filteredLines = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return lines;
    return lines.filter((line) => stripAnsi(line).toLowerCase().includes(q));
  }, [lines, search]);

  useEffect(() => {
    if (autoScroll && outputRef.current) {
      outputRef.current.scrollTop = outputRef.current.scrollHeight;
    }
  }, [filteredLines, autoScroll]);

  function handleAskAi() {
    const picked = window.getSelection?.()?.toString().trim() ?? "";
    const excerpt = picked || filteredLines.slice(-80).map(stripAnsi).join("\n");
    askAi({
      sessionId: sshSid,
      prompt: `分析 Docker 容器 ${containerName}（${isSshContext ? "远端 SSH Docker" : `context=${context}`}）的实时日志，定位报错根因并给出修复建议。`,
      selection: excerpt.slice(0, 7500) || undefined,
    });
  }

  function handleCopy() {
    const text = filteredLines.map(stripAnsi).join("\n");
    void navigator.clipboard.writeText(text).then(
      () => pushToast("success", "已复制当前日志内容"),
      (err) => pushToast("error", String(err)),
    );
  }

  const containerCls = expanded
    ? "fixed inset-4 z-50 flex flex-col overflow-hidden rounded-xl border border-edge bg-panel shadow-2xl"
    : "flex h-[min(42vh,24rem)] shrink-0 flex-col border-t border-edge bg-panel";

  return (
    <section aria-label={`Docker 实时日志 ${containerName}`} className={containerCls}>
      <header className="flex flex-wrap items-center gap-2 border-b border-edge bg-sidebar px-3 py-1.5 text-xs">
        <div className="flex min-w-0 items-center gap-1.5">
          <ScrollText size={14} className="shrink-0 text-accent" aria-hidden="true" />
          <span className="truncate font-mono font-medium text-neutral-100">{containerName}</span>
          <span className="rounded bg-panel px-1.5 py-0.5 text-[10px] text-weak">{status}</span>
        </div>

        <div className="ml-auto flex flex-wrap items-center gap-1.5">
          <div className="w-32">
            <Select
              aria-label="日志行数"
              className="!min-h-7 !py-0.5 text-[11px]"
              value={tail}
              options={TAIL_OPTIONS}
              onValueChange={setTail}
            />
          </div>
          <label className="inline-flex cursor-pointer items-center gap-1 rounded border border-edge bg-bg px-2 py-1 text-[11px] text-weak hover:text-neutral-200">
            <input
              type="checkbox"
              aria-label="显示时间戳"
              checked={timestamps}
              onChange={(e) => setTimestamps(e.currentTarget.checked)}
            />
            时间戳
          </label>
          <label className="inline-flex cursor-pointer items-center gap-1 rounded border border-edge bg-bg px-2 py-1 text-[11px] text-weak hover:text-neutral-200">
            <input
              type="checkbox"
              aria-label="自动滚动日志"
              checked={autoScroll}
              onChange={(e) => setAutoScroll(e.currentTarget.checked)}
            />
            跟随末尾
          </label>
          <button
            type="button"
            className="toolbar-button"
            aria-label={following ? "暂停日志流" : "继续日志流"}
            onClick={() => setFollowing((v) => !v)}
          >
            {following ? <Pause size={13} aria-hidden="true" /> : <Play size={13} aria-hidden="true" />}
            {following ? "暂停" : "继续"}
          </button>
          <button type="button" className="toolbar-button" onClick={() => setLines([])}>
            <Eraser size={13} aria-hidden="true" />
            清空
          </button>
          <button type="button" className="toolbar-button" onClick={handleCopy}>
            <Copy size={13} aria-hidden="true" />
            复制
          </button>
          <button type="button" className="toolbar-button text-accent" onClick={handleAskAi}>
            <Bot size={13} aria-hidden="true" />
            日志问 AI
          </button>
          <button
            type="button"
            className="toolbar-button"
            aria-label={expanded ? "还原日志窗口" : "放大日志窗口"}
            onClick={() => setExpanded((v) => !v)}
          >
            {expanded ? (
              <Minimize2 size={13} aria-hidden="true" />
            ) : (
              <Maximize2 size={13} aria-hidden="true" />
            )}
          </button>
          <button
            type="button"
            className="toolbar-button"
            aria-label="关闭 Docker 实时日志"
            onClick={onClose}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </header>

      <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-bg/70 px-3 py-1.5 text-xs">
        <div className="relative flex-1 max-w-xs">
          <Search
            size={12}
            className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-weak"
            aria-hidden="true"
          />
          <input
            type="search"
            aria-label="搜索 Docker 日志"
            placeholder="实时过滤日志关键词…"
            value={search}
            onChange={(e) => setSearch(e.currentTarget.value)}
            className="h-7 w-full rounded border border-edge bg-raised pl-6 pr-2 font-mono text-xs outline-none focus:border-accent"
          />
        </div>
        <span className="font-mono text-[11px] tabular-nums text-weak">
          {filteredLines.length} / {lines.length} 行
        </span>
        {error && (
          <button
            type="button"
            className="toolbar-button text-accent"
            onClick={() => {
              setFollowing(true);
              setRestartTick((t) => t + 1);
            }}
          >
            重试连接
          </button>
        )}
      </div>

      {error && (
        <p
          role="alert"
          className="shrink-0 break-words border-b border-danger/30 bg-danger/10 px-3 py-1.5 text-xs text-danger"
        >
          {error}
        </p>
      )}

      <div
        ref={outputRef}
        role="log"
        aria-label="Docker 实时日志输出"
        tabIndex={0}
        onScroll={(e) => {
          const el = e.currentTarget;
          if (!el.clientHeight) return;
          const nearEnd = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
          if (nearEnd !== autoScroll) setAutoScroll(nearEnd);
        }}
        className="min-h-0 flex-1 overflow-auto bg-bg px-3 py-2 font-mono text-[11.5px] leading-5 select-text"
      >
        {filteredLines.length === 0 ? (
          <p className="text-weak">{lines.length === 0 ? "暂无日志输出。" : "没有匹配的日志行。"}</p>
        ) : (
          filteredLines.map((line, idx) => (
            <div key={idx} className="whitespace-pre-wrap break-all hover:bg-white/[0.03]">
              {parseAnsiSegments(line).map((seg, sIdx) => (
                <span key={sIdx} className={seg.className || undefined}>
                  {seg.text}
                </span>
              ))}
            </div>
          ))
        )}
      </div>
    </section>
  );
}
