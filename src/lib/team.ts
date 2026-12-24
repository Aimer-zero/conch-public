export type TeamRole = "viewer" | "editor" | "admin";
export type TeamKind = "host" | "template" | "project" | "kubeView" | "aiTemplate" | "windowLayout";
export interface TeamSpace {
  id: string;
  name: string;
  description: string;
  created: number;
  resourceCount: number;
}
export interface TeamMember {
  id: string;
  name: string;
  role: TeamRole;
  revision: number;
  active: number;
}
export interface TeamResource {
  id: string;
  kind: TeamKind;
  name: string;
  data: Record<string, string | number>;
  revision: number;
  updated: number;
  spaceId?: string;
}
export interface TeamPage<T> {
  items: T[];
  next: number | null;
}
export interface TeamAudit {
  id: number;
  actor: string;
  action: string;
  target: string;
  created: number;
}
export const teamRoles = [
  { value: "viewer", label: "只读成员" },
  { value: "editor", label: "资料编辑者" },
  { value: "admin", label: "管理员" },
];
export const teamKinds = [
  { value: "host", label: "主机信息" },
  { value: "template", label: "命令模板" },
  { value: "project", label: "项目资料" },
  { value: "kubeView", label: "K8s 共享视图" },
  { value: "aiTemplate", label: "AI 巡检模板" },
  { value: "windowLayout", label: "窗口布局方案" },
];
export const teamFields: Record<TeamKind, [string, string][]> = {
  host: [
    ["host", "主机地址"],
    ["port", "端口"],
    ["username", "登录用户名"],
    ["group", "分组"],
  ],
  template: [
    ["command", "命令"],
    ["description", "用途与影响"],
  ],
  project: [
    ["directory", "项目绝对目录"],
    ["deployment", "部署方式"],
    ["service", "服务 / 容器名"],
    ["instructions", "操作说明"],
  ],
  kubeView: [
    ["kind", "资源类型（如 pods / deployments / events）"],
    ["namespace", "命名空间（留空表示全部）"],
    ["query", "筛选关键词 / 查询条件"],
    ["notes", "使用说明"],
  ],
  aiTemplate: [
    ["targetKind", "适用对象（如 pods / nodes / host）"],
    ["prompt", "AI 诊断 Prompt 模板"],
    ["description", "适用场景"],
    ["notes", "备注"],
  ],
  windowLayout: [
    ["tabs", "窗口标签清单（如 prod:overview,prod:events）"],
    ["description", "布局用途"],
    ["notes", "备注"],
  ],
};
export function teamData(kind: TeamKind, draft: Record<string, string>) {
  return Object.fromEntries(
    teamFields[kind].map(([key]) => [key, key === "port" ? Number(draft[key] ?? 22) : (draft[key] ?? "")]),
  );
}
