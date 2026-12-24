import { listen } from "@tauri-apps/api/event";
import { ipc } from "./ipc";
import type { LlmMsg, StreamEvent } from "./types";

function parseJsonArrayText(text: string): unknown {
  const cleaned = text
    .trim()
    .replace(/^```(?:json)?\s*/i, "")
    .replace(/\s*```$/, "");
  try {
    return JSON.parse(cleaned);
  } catch {
    const fenced = text.match(/```(?:json)?\s*(\[[\s\S]*?\])\s*```/i);
    if (fenced?.[1]) return JSON.parse(fenced[1]);
    const bracket = text.match(/\[[\s\S]*?\]/);
    if (bracket?.[0]) return JSON.parse(bracket[0]);
    throw new Error("模型返回了不支持的检查项，请重新生成或手动选择");
  }
}

export function parseChecks(text: string, allowed: string[]): string[] {
  const value = parseJsonArrayText(text);
  if (!Array.isArray(value) || !value.length || value.some((x) => typeof x !== "string")) {
    throw new Error("模型返回了不支持的检查项，请重新生成或手动选择");
  }
  const normalized = value.map((x) => x.trim());
  if (normalized.some((x) => !allowed.includes(x))) {
    throw new Error("模型返回了不支持的检查项，请重新生成或手动选择");
  }
  const unique = [...new Set(normalized)];
  if (!unique.length || unique.length > allowed.length) {
    throw new Error("模型返回了不支持的检查项，请重新生成或手动选择");
  }
  return unique;
}

// Stop schedules no further work; active SSH commands retain their 30s timeout.
export async function runQueue<T>(jobs: T[], stopped: () => boolean, run: (job: T) => Promise<void>) {
  let next = 0;
  await Promise.all(
    Array.from({ length: Math.min(3, jobs.length) }, async () => {
      while (!stopped() && next < jobs.length) {
        const job = jobs[next++];
        await run(job);
      }
    }),
  );
}

export async function batchChat(
  messages: LlmMsg[],
  signal: AbortSignal,
  providerBinding?: string | null,
): Promise<string> {
  const sid = `batch-${crypto.randomUUID()}`;
  const requestId = crypto.randomUUID();
  let text = "";
  let finish!: (error?: Error) => void;
  const result = new Promise<string>((resolve, reject) => {
    finish = (error) => (error ? reject(error) : resolve(text));
  });
  // Attach the rejection handler before async subscription or invoke can fail.
  void result.catch(() => {});
  const unlisten = await listen<StreamEvent & { requestId?: string }>(`llm://${sid}`, ({ payload: e }) => {
    if (e.requestId !== requestId) return;
    if (e.type === "delta") {
      text += e.text;
      if (text.length > 100_000) finish(new Error("模型回复过长"));
    }
    if (e.type === "tool_call") finish(new Error("模型返回了工具调用。请重试或切换模型。"));
    if (e.type === "error") finish(new Error(e.message));
    if (e.type === "done") finish();
  });
  const abort = () => finish(new Error("已停止 AI 请求"));
  const timer = setTimeout(() => finish(new Error("AI 请求超时")), 90_000);
  signal.addEventListener("abort", abort);
  let finished = false;
  const cancel = () => {
    void ipc.llmAbort(sid).catch(() => {});
  };
  try {
    if (signal.aborted) throw new Error("已停止 AI 请求");
    const start = ipc.llmChat(sid, messages, requestId, providerBinding, true);
    // A late start acknowledgement must not leave a cancelled stream running.
    void start.then(
      () => {
        if (finished) cancel();
      },
      () => {},
    );
    return await Promise.race([start.then(() => result), result]);
  } finally {
    finished = true;
    clearTimeout(timer);
    signal.removeEventListener("abort", abort);
    unlisten();
    cancel();
  }
}
