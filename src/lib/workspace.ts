import type { Host } from "./types";
import type { Tab } from "../stores/sessions";
import { explicitDirectory } from "./terminalContext";
import { normalizeTree, remapTreeTabIds, type SplitNode } from "./splitTree";
export const hostIdentity = (h: Host) => JSON.stringify([h.host, h.port, h.username, h.jump_host_id ?? null]);
export interface SavedWorkspace {
  version: 1;
  tabs: Tab[];
  activeId: string | null;
  layouts: Record<
    string,
    { activeId: string; direction: "columns" | "rows"; focused: boolean; tree?: SplitNode }
  >;
}
// Passwords, drafts, commands and live connection state never enter the snapshot.
export function workspaceSnapshot(
  tabs: Tab[],
  activeId: string | null,
  layouts: SavedWorkspace["layouts"],
): SavedWorkspace {
  const saved = tabs
    .filter((t) => !t.quick && (t.kind === "local" || !!t.hostId))
    .slice(0, 64)
    .map((t) => ({
      id: t.id,
      title: t.title,
      hostIdentity: t.hostIdentity,
      workspaceId: t.workspaceId,
      sessionId: t.sessionId,
      kind: t.kind,
      hostId: t.hostId,
      viaSid: t.viaSid,
      status: "closed" as const,
      view: t.view,
      resumeDirectory: t.resumeDirectory,
      persistent: t.persistent,
      filesOpen: t.filesOpen,
      monitorOpen: t.monitorOpen,
      sftpPath: t.sftpPath,
      agentSessionId: t.agentSessionId,
      agentTarget: t.agentTarget,
    }));
  return { version: 1, tabs: saved, activeId, layouts };
}
export function parseWorkspace(raw: string | null, hosts: Host[]): SavedWorkspace | null {
  if (!raw || raw.length > 512000) return null;
  try {
    const v = JSON.parse(raw);
    if (v.version !== 1 || !Array.isArray(v.tabs) || v.tabs.length > 64) return null;
    const ids = new Set<string>(),
      sids = new Set<string>();
    const tabs: Tab[] = [];
    for (const t of v.tabs) {
      if (
        !t ||
        typeof t.id !== "string" ||
        !/^t[\w-]{1,80}$/u.test(t.id) ||
        ids.has(t.id) ||
        typeof t.sessionId !== "string" ||
        !/^[\w-]{1,80}$/u.test(t.sessionId) ||
        sids.has(t.sessionId) ||
        typeof t.title !== "string" ||
        t.title.length > 256 ||
        !["ssh", "local"].includes(t.kind) ||
        t.quick
      )
        return null;
      const restoreIssue =
        t.kind === "ssh" && !hosts.some((h) => h.id === t.hostId && hostIdentity(h) === t.hostIdentity)
          ? "原主机已删除或连接身份已变化，请从主机列表重新连接。"
          : t.agentTarget != null &&
              (typeof t.agentTarget !== "string" || !/^(?:host|[a-f0-9]{64})$/.test(t.agentTarget))
            ? "保存的执行目标无效，请重新建立连接并选择目标。"
            : undefined;
      ids.add(t.id);
      sids.add(t.sessionId);
      tabs.push({
        id: t.id,
        restoreIssue,
        hostIdentity: t.hostIdentity,
        sessionId: t.sessionId,
        title: t.title,
        kind: t.kind,
        hostId: t.hostId,
        status: "closed",
        view: t.view === "agent" ? "agent" : "shell",
        workspaceId:
          typeof t.workspaceId === "string" && /^t[\w-]{1,80}$/u.test(t.workspaceId) ? t.workspaceId : t.id,
        viaSid: typeof t.viaSid === "string" ? t.viaSid : undefined,
        resumeDirectory: explicitDirectory(t.resumeDirectory?.path ?? ""),
        persistent:
          typeof t.persistent === "string" && /^conch-[\w-]{1,58}$/u.test(t.persistent)
            ? t.persistent
            : undefined,
        restoredPlaceholder: t.kind === "ssh" && !restoreIssue ? true : undefined,
        filesOpen: !!t.filesOpen,
        monitorOpen: !!t.monitorOpen,
        sftpPath: explicitDirectory(t.sftpPath ?? "")?.path,
        agentTarget: typeof t.agentTarget === "string" ? t.agentTarget : restoreIssue ? "invalid" : undefined,
        agentSessionId:
          Number.isSafeInteger(t.agentSessionId) && t.agentSessionId > 0 ? t.agentSessionId : undefined,
      });
    }
    // Missing jump sessions must not silently reconnect through a different route.
    for (const t of tabs) {
      const seen = new Set<string>([t.sessionId]);
      let parent = t.viaSid;
      while (parent) {
        const p = tabs.find((x) => x.sessionId === parent);
        if (!p || seen.has(parent) || p.restoreIssue) {
          t.restoreIssue = "原跳板连接不可用，请从主机列表重新建立连接。";
          break;
        }
        seen.add(parent);
        parent = p.viaSid;
      }
    }
    for (const t of tabs) {
      if (tabs.filter((x) => x.workspaceId === t.workspaceId).indexOf(t) >= 4) t.workspaceId = t.id;
    }
    const layouts: SavedWorkspace["layouts"] = {};
    for (const t of tabs) {
      const key = t.workspaceId ?? t.id;
      const l = v.layouts?.[key];
      const memberIds = tabs.filter((x) => (x.workspaceId ?? x.id) === key).map((x) => x.id);
      const direction = l?.direction === "rows" ? "rows" : "columns";
      const parsedTree = l?.tree
        ? (normalizeTree(l.tree, memberIds, direction === "rows" ? "vertical" : "horizontal") ?? undefined)
        : undefined;
      layouts[key] = {
        activeId: tabs.some((x) => x.id === l?.activeId && (x.workspaceId ?? x.id) === key)
          ? l.activeId
          : t.id,
        direction,
        focused: !!l?.focused,
        ...(parsedTree ? { tree: parsedTree } : {}),
      };
    }
    return {
      version: 1,
      tabs,
      activeId: tabs.some((t) => t.id === v.activeId) ? v.activeId : (tabs[0]?.id ?? null),
      layouts,
    };
  } catch {
    return null;
  }
}

export interface NamedWorkspace {
  id: string;
  name: string;
  updatedAt: string;
  snapshot: SavedWorkspace;
}
export function parseNamedWorkspaces(raw: string | null, hosts: Host[]): NamedWorkspace[] {
  if (!raw) return [];
  if (raw.length > 10_240_000) throw Error("工作区记录过大，原数据已保留。");
  const values = JSON.parse(raw);
  if (!Array.isArray(values) || values.length > 20) throw Error("工作区记录损坏，原数据已保留。");
  const ids = new Set<string>();
  return values.map((v) => {
    const snapshot = parseWorkspace(JSON.stringify(v?.snapshot), hosts);
    if (
      !v ||
      typeof v.id !== "string" ||
      !/^[\w-]{1,80}$/.test(v.id) ||
      ids.has(v.id) ||
      typeof v.name !== "string" ||
      !v.name.trim() ||
      v.name.length > 80 ||
      /[\x00-\x1f]/.test(v.name) ||
      !Number.isFinite(Date.parse(v.updatedAt)) ||
      !snapshot ||
      snapshot.tabs.length !== v.snapshot.tabs.length
    )
      throw Error("工作区记录损坏，原数据已保留。");
    ids.add(v.id);
    return { id: v.id, name: v.name, updatedAt: v.updatedAt, snapshot };
  });
}
export function freshWorkspace(saved: SavedWorkspace): SavedWorkspace {
  const ids = new Map(saved.tabs.map((t) => [t.id, `t${crypto.randomUUID()}`]));
  const sids = new Map(saved.tabs.map((t) => [t.sessionId, crypto.randomUUID()]));
  const groups = new Map(
    saved.tabs.map((t) => [t.workspaceId ?? t.id, ids.get(t.workspaceId ?? t.id) ?? ids.get(t.id)!]),
  );
  const tabs = saved.tabs.map((t) => ({
    ...t,
    id: ids.get(t.id)!,
    sessionId: sids.get(t.sessionId)!,
    workspaceId: groups.get(t.workspaceId ?? t.id),
    viaSid: t.viaSid ? (sids.get(t.viaSid) ?? t.viaSid) : undefined,
    status: "closed" as const,
  }));
  const layouts = Object.fromEntries(
    Object.entries(saved.layouts)
      .map(([key, l]) => {
        const remappedTree = l.tree ? (remapTreeTabIds(l.tree, (id) => ids.get(id)) ?? undefined) : undefined;
        return [
          groups.get(key)!,
          { ...l, activeId: ids.get(l.activeId)!, ...(remappedTree ? { tree: remappedTree } : {}) },
        ];
      })
      .filter(([key]) => !!key),
  );
  return { version: 1, tabs, activeId: ids.get(saved.activeId ?? "") ?? tabs[0]?.id ?? null, layouts };
}
