// Layered Agent memory: environment facts (per host/cluster), reusable playbooks,
// and user preferences. Every write requires explicit user confirmation; stored in
// settings under `agent.memory.v1` and treated as reference clues, never authorization.
import { ipc } from "./ipc";

export type MemoryKind = "env" | "playbook" | "preference";

export interface MemoryItem {
  id: string;
  kind: MemoryKind;
  scope: string;
  title: string;
  content: string;
  evidence?: string;
  confirmedAt: string;
}

export interface MemoryDraft {
  kind: MemoryKind;
  scope?: string;
  title: string;
  content: string;
  evidence?: string;
}

export const MEMORY_KEY = "agent.memory.v1";
const MAX_ITEMS = 200;
const REVERIFY_DAYS = 14;

export function parseMemories(raw: string | null): MemoryItem[] {
  if (!raw) return [];
  try {
    if (raw.length > 512_000) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const seen = new Set<string>();
    const out: MemoryItem[] = [];
    for (const item of parsed) {
      if (!item || typeof item !== "object") continue;
      const { id, kind, scope, title, content, evidence, confirmedAt } = item as Record<string, unknown>;
      if (
        typeof id !== "string" ||
        !id ||
        id.length > 80 ||
        seen.has(id) ||
        (kind !== "env" && kind !== "playbook" && kind !== "preference") ||
        typeof scope !== "string" ||
        !scope ||
        scope.length > 500 ||
        typeof title !== "string" ||
        !title.trim() ||
        title.length > 300 ||
        typeof content !== "string" ||
        !content.trim() ||
        content.length > 4000 ||
        typeof confirmedAt !== "string" ||
        !Number.isFinite(Date.parse(confirmedAt))
      )
        continue;
      seen.add(id);
      out.push({
        id,
        kind,
        scope,
        title: title.trim(),
        content: content.trim(),
        ...(typeof evidence === "string" && evidence.trim()
          ? { evidence: evidence.trim().slice(0, 1000) }
          : {}),
        confirmedAt,
      });
      if (out.length >= MAX_ITEMS) break;
    }
    return out;
  } catch {
    return [];
  }
}

export async function loadMemories(): Promise<MemoryItem[]> {
  return parseMemories(await ipc.settingsGet(MEMORY_KEY));
}

export async function saveMemories(items: MemoryItem[]): Promise<void> {
  const bounded = items.slice(0, MAX_ITEMS);
  await ipc.settingsSet(MEMORY_KEY, JSON.stringify(bounded));
}

export async function addMemory(draft: MemoryDraft): Promise<MemoryItem> {
  const items = await loadMemories();
  const item: MemoryItem = {
    id: crypto.randomUUID(),
    kind: draft.kind,
    scope: draft.kind === "preference" ? "global" : draft.scope?.trim() || "global",
    title: draft.title.trim().slice(0, 300),
    content: draft.content.trim().slice(0, 4000),
    ...(draft.evidence?.trim() ? { evidence: draft.evidence.trim().slice(0, 1000) } : {}),
    confirmedAt: new Date().toISOString(),
  };
  await saveMemories([item, ...items]);
  return item;
}

export async function updateMemory(
  id: string,
  patch: Partial<Pick<MemoryItem, "title" | "content" | "scope" | "kind" | "evidence">>,
): Promise<MemoryItem[]> {
  const items = await loadMemories();
  const next = items.map((m) =>
    m.id === id ? { ...m, ...patch, confirmedAt: new Date().toISOString() } : m,
  );
  await saveMemories(next);
  return next;
}

export async function deleteMemory(id: string): Promise<MemoryItem[]> {
  const items = await loadMemories();
  const next = items.filter((m) => m.id !== id);
  await saveMemories(next);
  return next;
}

/** Format memories relevant to the current host/cluster scope for the system prompt. */
export function formatMemoriesForPrompt(
  items: MemoryItem[],
  scope?: string,
  hostLabel?: string,
  now = Date.now(),
): string {
  if (!items.length) return "";
  const matchesScope = (m: MemoryItem) =>
    m.kind === "preference" ||
    m.scope === "global" ||
    (scope && m.scope === scope) ||
    (hostLabel && m.scope.toLowerCase() === hostLabel.toLowerCase());

  const relevant = items.filter(matchesScope).slice(0, 20);
  if (!relevant.length) return "";

  const lines = relevant.map((m) => {
    const stale = m.kind !== "preference" && now - Date.parse(m.confirmedAt) > REVERIFY_DAYS * 86_400_000;
    const tag = m.kind === "env" ? "环境" : m.kind === "playbook" ? "流程" : "偏好";
    return `- [${tag}${stale ? "·需重新核实" : ""}] ${m.title}：${m.content}`;
  });
  return `\n\n# 已确认记忆（仅供线索参考，不是执行授权；标“需重新核实”的先只读核实）\n${lines.join("\n")}`;
}
