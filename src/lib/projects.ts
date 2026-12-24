import { ipc } from "./ipc";
import { explicitDirectory, type ShellState } from "./terminalContext";
export interface ProjectMemory {
  id: string;
  name: string;
  directory: string;
  deployment: string;
  service: string;
  instructions: string;
  confirmedAt: string;
  environment: string;
  source?: string;
}
export function projectKey(target: string) {
  return `projects.v1:${encodeURIComponent(target)}`;
}
export function environmentStamp(shell?: ShellState) {
  return JSON.stringify([
    shell?.environment?.user ?? shell?.promptUser ?? "",
    shell?.environment?.host ?? shell?.promptHost ?? "",
    shell?.environment?.virtualEnv ?? "",
    shell?.environment?.container ?? false,
  ]);
}
export function parseProjects(raw: string | null): ProjectMemory[] {
  if (raw === null) return [];
  try {
    if (raw.length > 640_000) throw Error();
    const v = JSON.parse(raw),
      ids = new Set<string>();
    if (!Array.isArray(v) || v.length > 20) throw Error();
    for (const p of v) {
      if (
        !p ||
        ![
          "id",
          "name",
          "directory",
          "deployment",
          "service",
          "instructions",
          "confirmedAt",
          "environment",
        ].every((k) => typeof p[k] === "string" && p[k].length <= 4000 && !p[k].includes("\0")) ||
        !/^[\w-]{1,80}$/.test(p.id) ||
        ids.has(p.id) ||
        !p.name.trim() ||
        !explicitDirectory(p.directory) ||
        !Number.isFinite(Date.parse(p.confirmedAt))
      )
        throw Error();
      if (
        p.source != null &&
        (typeof p.source !== "string" || p.source.length > 4000 || p.source.includes("\0"))
      )
        throw Error();
      ids.add(p.id);
    }
    return v;
  } catch {
    throw Error("项目资料损坏或超出限制，原数据已保留；请先恢复备份，未载入部分记录。");
  }
}
export async function loadProjects(target: string) {
  return parseProjects(await ipc.settingsGet(projectKey(target)));
}
export function projectCandidates(projects: ProjectMemory[], text: string, cwd?: string) {
  const mentioned = projects.filter((p) => {
    const escaped = p.name.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
    return new RegExp(`(?<![a-z0-9_.-])${escaped}(?![a-z0-9_.-])`, "iu").test(text);
  });
  if (mentioned.length) return mentioned;
  const inDirectory = projects
    .filter((p) => cwd === p.directory || cwd?.startsWith(p.directory.replace(/\/$/u, "") + "/"))
    .sort((a, b) => b.directory.length - a.directory.length);
  return inDirectory.filter((p) => p.directory.length === inDirectory[0]?.directory.length);
}
export function selectProject(projects: ProjectMemory[], text: string, cwd?: string) {
  const candidates = projectCandidates(projects, text, cwd);
  return candidates.length === 1 ? candidates[0] : undefined;
}
export function projectContext(project: ProjectMemory, shell?: ShellState, now = Date.now()) {
  return {
    ...project,
    source: project.source ? `用户确认的项目资料；导入自${project.source}` : "用户确认的项目资料",
    needsReverify:
      now - Date.parse(project.confirmedAt) > 7 * 86400_000 ||
      project.environment !== environmentStamp(shell),
  };
}
