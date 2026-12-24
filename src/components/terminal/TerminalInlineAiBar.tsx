import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  CornerDownLeft,
  Loader2,
  Play,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Square,
  X,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { LlmMsg, StreamEvent, Verdict } from "../../lib/types";

export type InlineCommandRisk = "readonly" | "cautious" | "dangerous";

export interface InlineRiskAssessment {
  risk: InlineCommandRisk;
  reason: string;
}

const DANGEROUS_PATTERNS: [RegExp, string][] = [
  [
    /\brm\s+-[a-zA-Z]*r[a-zA-Z]*f|\brm\s+-[a-zA-Z]*f[a-zA-Z]*r|\brm\s+--no-preserve-root/i,
    "强制递归删除文件",
  ],
  [/\b(?:mkfs|fdisk|parted|wipefs|shred)\b/i, "磁盘分区或格式化操作"],
  [/\bdd\s+.*\bof=\/dev\//i, "直接写入块设备"],
  [/\b(?:shutdown|reboot|poweroff|halt|init\s+[06])\b/i, "关机或重启系统"],
  [/\b(?:curl|wget)\b[^|]*\|\s*(?:sudo\s+)?(?:sh|bash|zsh)\b/i, "远程脚本管道直接执行"],
  [/:\(\)\s*\{[^}]*:\s*\|\s*:/, "Fork 炸弹模式"],
  [/\bchmod\s+-R\s+777\s+\//i, "递归放开根目录权限"],
  [/\b(?:DROP\s+(?:DATABASE|TABLE)|TRUNCATE\s+TABLE)\b/i, "破坏性数据库删除语句"],
  [/\bkubectl\s+delete\s+(?:ns|namespace)\b/i, "删除整个 Kubernetes 命名空间"],
];

const CAUTIOUS_PATTERNS: [RegExp, string][] = [
  [/\b(?:rm|mv|cp|chmod|chown|chgrp|ln|truncate)\b/i, "修改或删除文件系统状态"],
  [/\b(?:kill|killall|pkill)\b/i, "终止进程"],
  [/\b(?:sudo|su)\b/i, "提权执行"],
  [/\b(?:systemctl|service)\s+(?:start|stop|restart|reload|enable|disable)\b/i, "变更系统服务状态"],
  [/\b(?:docker|podman)\s+(?:rm|rmi|stop|kill|restart|prune|run|exec)\b/i, "变更容器状态"],
  [
    /\bkubectl\s+(?:apply|delete|patch|edit|scale|rollout\s+restart|drain|cordon)\b/i,
    "变更 Kubernetes 集群资源",
  ],
  [
    /\b(?:apt|apt-get|yum|dnf|brew|pip|npm|pnpm|cargo)\s+(?:install|remove|uninstall|upgrade|purge)\b/i,
    "安装或卸载软件包",
  ],
  [/\bsed\s+-i\b|>{1,2}\s*[^&]/, "原地修改或重定向写入文件"],
  [/\bgit\s+(?:reset|checkout\s+--|clean|push|rebase|merge)\b/i, "变更 Git 仓库状态"],
];

const READONLY_PREFIX =
  /^\s*(?:ls|ll|la|pwd|echo|printf|cat|head|tail|less|more|grep|egrep|fgrep|rg|ag|find|fd|wc|sort|uniq|awk|cut|tr|stat|file|which|whereis|type|env|printenv|id|whoami|uname|hostname|uptime|date|cal|df|du|free|vmstat|iostat|top|htop|ps|pgrep|lsof|ss|netstat|ip|ifconfig|dig|nslookup|host|ping|traceroute|curl\s+-I|journalctl|dmesg|lsblk|lscpu|lsusb|lspci|kubectl\s+(?:get|describe|logs|top|explain)|docker\s+(?:ps|images|logs|inspect|stats|info|version)|systemctl\s+(?:status|is-active|list-units)|git\s+(?:status|log|diff|branch|show|tag))\b/i;

export function classifyInlineCommandRisk(command: string): InlineRiskAssessment {
  const trimmed = command.trim();
  if (!trimmed) return { risk: "cautious", reason: "空命令" };
  for (const [pattern, reason] of DANGEROUS_PATTERNS) {
    if (pattern.test(trimmed)) return { risk: "dangerous", reason };
  }
  for (const [pattern, reason] of CAUTIOUS_PATTERNS) {
    if (pattern.test(trimmed)) return { risk: "cautious", reason };
  }
  if (READONLY_PREFIX.test(trimmed) && !/[;`]|\$\(/.test(trimmed)) {
    return { risk: "readonly", reason: "只读检查命令" };
  }
  return { risk: "cautious", reason: "请核实命令参数与副作用" };
}

export function extractInlineCommand(raw: string): { command: string; note: string } {
  const trimmed = raw.trim();
  if (!trimmed) return { command: "", note: "" };
  const fenceMatch = trimmed.match(/```(?:sh|bash|zsh|shell|powershell|cmd)?\s*\n([\s\S]*?)```/i);
  if (fenceMatch) {
    const inside = fenceMatch[1]
      .split("\n")
      .map((l) => l.trim())
      .filter((l) => l && !l.startsWith("#"));
    const outside = trimmed.replace(fenceMatch[0], "").trim().split("\n")[0] ?? "";
    return { command: inside.join(" && ").replace(/^\$\s+/, ""), note: outside };
  }
  const lines = trimmed
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
  const noteLines: string[] = [];
  const cmdLines: string[] = [];
  for (const line of lines) {
    if (line.startsWith("#")) {
      noteLines.push(line.replace(/^#+\s*/, ""));
    } else if (cmdLines.length === 0) {
      cmdLines.push(line.replace(/^`|`$/g, "").replace(/^\$\s+/, ""));
    } else {
      noteLines.push(line);
    }
  }
  return { command: cmdLines[0] ?? "", note: noteLines[0] ?? "" };
}

function mergeRisk(
  local: InlineRiskAssessment,
  backend?: { level: "safe" | "cautious" | "dangerous"; reason: string } | null,
): InlineRiskAssessment {
  if (!backend) return local;
  const rank: Record<InlineCommandRisk, number> = { readonly: 0, cautious: 1, dangerous: 2 };
  const mapped: InlineCommandRisk = backend.level === "safe" ? "readonly" : backend.level;
  if (rank[mapped] > rank[local.risk]) {
    return { risk: mapped, reason: backend.reason || local.reason };
  }
  return local;
}

interface Props {
  sessionId: string;
  cwd?: string | null;
  osHint?: string;
  connected: boolean;
  onInsert: (command: string, execute: boolean) => void;
  onClose: () => void;
}

export function TerminalInlineAiBar({
  sessionId,
  cwd,
  osHint = "Unix/POSIX",
  connected,
  onInsert,
  onClose,
}: Props) {
  const [prompt, setPrompt] = useState("");
  const [command, setCommand] = useState("");
  const [note, setNote] = useState("");
  const [streaming, setStreaming] = useState(false);
  const [error, setError] = useState("");
  const [runBlockedMsg, setRunBlockedMsg] = useState("");
  const [backendVerdict, setBackendVerdict] = useState<{ cmd: string; verdict: Verdict } | null>(null);
  const promptRef = useRef<HTMLInputElement>(null);
  const commandRef = useRef<HTMLInputElement>(null);
  const abortRef = useRef<(() => void) | null>(null);
  const rawBufferRef = useRef("");
  const mountedRef = useRef(true);

  const localAssessment = useMemo(
    () => (command.trim() ? classifyInlineCommandRisk(command) : null),
    [command],
  );
  const assessment = useMemo(() => {
    if (!localAssessment) return null;
    const matched = backendVerdict && backendVerdict.cmd === command ? backendVerdict.verdict : null;
    return mergeRisk(localAssessment, matched);
  }, [localAssessment, backendVerdict, command]);

  useEffect(() => {
    mountedRef.current = true;
    promptRef.current?.focus();
    return () => {
      mountedRef.current = false;
      abortRef.current?.();
      abortRef.current = null;
    };
  }, []);

  useEffect(() => {
    setRunBlockedMsg("");
    if (!command.trim() || typeof ipc.rulesTest !== "function") {
      setBackendVerdict(null);
      return;
    }
    let stale = false;
    const targetCmd = command;
    void ipc
      .rulesTest(targetCmd)
      .then((verdict) => {
        if (!stale && mountedRef.current && verdict) {
          setBackendVerdict({ cmd: targetCmd, verdict });
        }
      })
      .catch(() => {});
    return () => {
      stale = true;
    };
  }, [command]);

  function stopStream() {
    abortRef.current?.();
    abortRef.current = null;
    setStreaming(false);
  }

  async function generate() {
    const query = prompt.trim();
    if (!query || streaming) return;
    stopStream();
    setError("");
    setRunBlockedMsg("");
    setCommand("");
    setNote("");
    rawBufferRef.current = "";
    setStreaming(true);

    const streamSid = `inline-ai-${sessionId}-${Date.now()}`;
    const sysPrompt = [
      "You are an expert shell command generator inside a terminal inline AI bar.",
      `Target environment: ${osHint}${cwd ? `, current working directory: ${cwd}` : ""}.`,
      "Reply with ONLY a single concise runnable shell command on the first line (no markdown prose, no extra paragraphs). Optionally add one short `# explanation` line below.",
    ].join(" ");
    const messages: LlmMsg[] = [
      { role: "system", content: sysPrompt },
      { role: "user", content: query },
    ];

    try {
      const stop = await ipc.llmStream(
        streamSid,
        messages,
        (ev: StreamEvent) => {
          if (!mountedRef.current) return;
          if (ev.type === "delta") {
            rawBufferRef.current += ev.text;
            const parsed = extractInlineCommand(rawBufferRef.current);
            setCommand(parsed.command);
            if (parsed.note) setNote(parsed.note);
          } else if (ev.type === "tool_call" && ev.command) {
            setCommand(ev.command.trim());
            if (ev.explanation) setNote(ev.explanation);
          } else if (ev.type === "error") {
            setError(ev.message || "生成命令失败");
            stopStream();
          } else if (ev.type === "done") {
            const parsed = extractInlineCommand(rawBufferRef.current);
            if (parsed.command) {
              setCommand(parsed.command);
              if (parsed.note) setNote(parsed.note);
            }
            stopStream();
            requestAnimationFrame(() => commandRef.current?.focus());
          }
        },
        { requestId: crypto.randomUUID(), readOnly: true },
      );
      if (!mountedRef.current) {
        stop();
      } else {
        abortRef.current = stop;
      }
    } catch (e) {
      if (mountedRef.current) {
        setError(e instanceof Error ? e.message : String(e));
        setStreaming(false);
      }
    }
  }

  function handleApply(execute: boolean) {
    const cmd = command.trim();
    if (!cmd) return;
    if (execute) {
      if (!connected) {
        setRunBlockedMsg("会话尚未连接，无法直接执行。");
        return;
      }
      if (assessment?.risk === "dangerous") {
        setRunBlockedMsg("高危命令禁止直接执行，请按 Enter 填入终端提示符手动核实。");
        return;
      }
    }
    stopStream();
    onInsert(cmd, execute);
  }

  const riskBadge = assessment
    ? assessment.risk === "readonly"
      ? { label: "只读安全", cls: "border-ok/35 bg-ok/15 text-ok", Icon: ShieldCheck }
      : assessment.risk === "dangerous"
        ? { label: "高危命令", cls: "border-danger/40 bg-danger/15 text-danger", Icon: ShieldAlert }
        : { label: "需确认", cls: "border-warn/35 bg-warn/15 text-warn", Icon: AlertTriangle }
    : null;

  return (
    <div
      role="region"
      aria-label="行内 Shell AI 命令栏"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          stopStream();
          onClose();
        }
      }}
      className="absolute inset-x-4 bottom-3 z-30 mx-auto max-w-2xl rounded-xl border border-edge bg-panel/95 p-2.5 text-xs shadow-2xl backdrop-blur-md"
    >
      <form
        className="flex items-center gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          void generate();
        }}
      >
        <Sparkles size={14} className="shrink-0 text-accent" aria-hidden="true" />
        <input
          ref={promptRef}
          aria-label="描述想要执行的命令"
          value={prompt}
          onChange={(e) => setPrompt(e.target.value)}
          placeholder="描述想执行的命令，如：查找占用 8080 端口的进程…"
          className="min-w-0 flex-1 rounded-md border border-edge bg-bg px-2.5 py-1.5 text-xs text-neutral-100 placeholder:text-weak"
        />
        {streaming ? (
          <button
            type="button"
            onClick={stopStream}
            className="inline-flex shrink-0 items-center gap-1 rounded-md border border-danger/40 bg-danger/10 px-2.5 py-1.5 text-xs text-danger hover:bg-danger/20"
          >
            <Square size={11} aria-hidden="true" />
            停止
          </button>
        ) : (
          <button
            type="submit"
            disabled={!prompt.trim()}
            className="inline-flex shrink-0 items-center gap-1 rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg hover:bg-white disabled:opacity-40"
          >
            生成
          </button>
        )}
        <button
          type="button"
          aria-label="关闭行内 AI 命令栏"
          onClick={() => {
            stopStream();
            onClose();
          }}
          className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100"
        >
          <X size={13} />
        </button>
      </form>

      {(streaming || command) && (
        <div className="mt-2 space-y-1.5 border-t border-edge/80 pt-2">
          <div className="flex items-center gap-2">
            <span className="shrink-0 font-mono text-weak">$</span>
            <input
              ref={commandRef}
              aria-label="生成的命令"
              value={command}
              onChange={(e) => setCommand(e.target.value)}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  handleApply(true);
                } else if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  handleApply(false);
                }
              }}
              placeholder={streaming ? "正在生成命令…" : ""}
              className="min-w-0 flex-1 rounded border border-edge bg-bg px-2 py-1 font-mono text-xs text-neutral-100"
            />
            {streaming && (
              <Loader2 size={13} className="shrink-0 animate-spin text-weak" aria-hidden="true" />
            )}
            {riskBadge && (
              <span
                data-risk-level={assessment!.risk}
                title={assessment!.reason}
                className={`inline-flex shrink-0 items-center gap-1 rounded border px-1.5 py-0.5 text-[10px] font-medium ${riskBadge.cls}`}
              >
                <riskBadge.Icon size={10} aria-hidden="true" />
                {riskBadge.label}
              </span>
            )}
          </div>
          {note && <p className="truncate text-[11px] text-weak">{note}</p>}
          {runBlockedMsg && (
            <p role="alert" className="text-[11px] text-danger">
              {runBlockedMsg}
            </p>
          )}
          <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
            <span className="text-[10px] text-weak">
              {assessment?.reason ? `${assessment.reason} · ` : ""}Enter 填入提示符 · ⌘↵ 直接执行 · Esc 关闭
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                disabled={!command.trim()}
                onClick={() => handleApply(false)}
                className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-2 py-1 text-[11px] text-neutral-200 hover:bg-raised disabled:opacity-40"
              >
                <CornerDownLeft size={11} aria-hidden="true" />
                填入提示符
              </button>
              <button
                type="button"
                disabled={!command.trim() || !connected || assessment?.risk === "dangerous"}
                title={
                  assessment?.risk === "dangerous"
                    ? "高危命令禁止直接执行，请先填入提示符核实"
                    : "在终端中直接执行"
                }
                onClick={() => handleApply(true)}
                className="inline-flex items-center gap-1 rounded bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg hover:bg-white disabled:opacity-40"
              >
                <Play size={11} aria-hidden="true" />
                直接执行
              </button>
            </div>
          </div>
        </div>
      )}

      {error && (
        <p
          role="alert"
          className="mt-2 rounded border border-danger/40 bg-danger/10 px-2.5 py-1.5 text-[11px] text-danger"
        >
          {error}
        </p>
      )}
    </div>
  );
}
