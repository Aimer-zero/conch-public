import { ipc } from "./ipc";

export type PlaybookCategory = "k8s" | "shell" | "docker" | "custom";

export interface OpsPlaybook {
  id: string;
  title: string;
  category: PlaybookCategory;
  description: string;
  prompt: string;
  builtin?: boolean;
}

export const BUILTIN_PLAYBOOKS: OpsPlaybook[] = [
  {
    id: "k8s-crashloop",
    title: "Pod CrashLoopBackOff 根因排障",
    category: "k8s",
    description: "并行拉取异常 Pod 事件、上次崩溃容器日志与资源配额，定位启动失败根因。",
    prompt:
      "请排查当前集群/命名空间中处于 CrashLoopBackOff 或高重启次数的 Pod：并行检查 Pod 状态、Warning 事件、previous 容器日志与内存/探针配置，定位根因并给出安全修复方案。",
    builtin: true,
  },
  {
    id: "k8s-502",
    title: "502 / 503 网关与 Ingress 链路排障",
    category: "k8s",
    description: "顺着 Ingress → Service → EndpointSlice → Pod 逐层核对路由、就绪端点与上游日志。",
    prompt:
      "请按 Ingress → Service → EndpointSlice → Pod 顺序排查 502/503 异常：核对后端 Service 端口匹配、就绪 Endpoint 数量、Pod 健康探针和最近错误日志，给出定位结论。",
    builtin: true,
  },
  {
    id: "linux-disk",
    title: "服务器磁盘满 / Inode 耗尽排查",
    category: "shell",
    description: "检查 df -h / df -i、定位大目录、大日志文件及已删除未释放句柄。",
    prompt:
      "请对当前服务器执行磁盘空间与 Inode 排查：检查 df -h、df -i，定位占用最大的目录和日志文件（以及 lsof +L1 已删除未释放文件），给出安全清理建议（不要直接删除业务文件）。",
    builtin: true,
  },
  {
    id: "linux-oom",
    title: "内存飙升 / OOMKilled 进程定位",
    category: "shell",
    description: "检查 free -m、dmesg OOM 记录与 Top 内存占用进程。",
    prompt:
      "请排查当前服务器内存占用过高或 OOMKilled 问题：查看 free -h、top 内存排行及 dmesg/journalctl 中的 OOM Killer 记录，定位异常进程并给出优化建议。",
    builtin: true,
  },
  {
    id: "tls-expiry",
    title: "TLS / HTTPS 证书临期检查",
    category: "k8s",
    description: "核查集群 TLS Secret 或 Nginx/Caddy 站点证书有效期，预警 30 天内过期证书。",
    prompt:
      "请检查当前环境的 TLS 证书有效期（Kubernetes TLS Secret 或本机 Nginx/Caddy 证书），列出 30 天内即将过期或已过期的证书并给出续期建议。",
    builtin: true,
  },
  {
    id: "docker-restart",
    title: "Docker 容器异常重启与日志排障",
    category: "docker",
    description: "检查异常退出/不断重启的容器、退出码、资源占用与末尾日志。",
    prompt:
      "请用 docker_query 检查当前 Docker 环境中异常退出或频繁重启的容器，查看退出码、OOM 状态、最近 80 行日志与挂载卷配置，定位根因并给出修复建议。",
    builtin: true,
  },
];

const CUSTOM_KEY = "conch.ops.playbooks.v1";

function normalizeCategory(raw: string): PlaybookCategory {
  return raw === "k8s" || raw === "shell" || raw === "docker" || raw === "custom" ? raw : "custom";
}

export function readCustomPlaybooks(): OpsPlaybook[] {
  try {
    const raw = localStorage.getItem(CUSTOM_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(
        (p): p is OpsPlaybook =>
          p && typeof p.id === "string" && typeof p.title === "string" && typeof p.prompt === "string",
      )
      .map((p) => ({ ...p, category: normalizeCategory(p.category), builtin: false }));
  } catch {
    return [];
  }
}

export function listPlaybooks(): OpsPlaybook[] {
  return [...BUILTIN_PLAYBOOKS, ...readCustomPlaybooks()];
}

export function saveCustomPlaybook(
  input: Omit<OpsPlaybook, "id" | "builtin"> & { id?: string },
): OpsPlaybook {
  const existing = readCustomPlaybooks();
  const item: OpsPlaybook = {
    id: input.id || `custom-${Date.now()}`,
    title: input.title.trim(),
    category: normalizeCategory(input.category),
    description: input.description.trim(),
    prompt: input.prompt.trim(),
    builtin: false,
  };
  const next = [...existing.filter((p) => p.id !== item.id), item];
  try {
    localStorage.setItem(CUSTOM_KEY, JSON.stringify(next));
  } catch {
    /* ignore */
  }
  return item;
}

export function deleteCustomPlaybook(id: string): void {
  const next = readCustomPlaybooks().filter((p) => p.id !== id);
  try {
    localStorage.setItem(CUSTOM_KEY, JSON.stringify(next));
  } catch {
    /* ignore */
  }
}

/** Loads built-in + SQLite-persisted custom playbooks (auto-migrating legacy localStorage entries once). */
export async function loadAllPlaybooks(): Promise<OpsPlaybook[]> {
  try {
    const rows = await ipc.opsPlaybooksList();
    if (!Array.isArray(rows)) return listPlaybooks();
    // One-time migration from legacy localStorage if DB has no entries yet
    const legacy = readCustomPlaybooks();
    if (legacy.length > 0 && rows.length === 0) {
      const migrated: OpsPlaybook[] = [];
      for (const item of legacy) {
        try {
          const saved = await ipc.opsPlaybookSave({
            id: item.id,
            title: item.title,
            category: item.category,
            description: item.description,
            prompt: item.prompt,
          });
          migrated.push({ ...saved, category: normalizeCategory(saved.category), builtin: false });
        } catch {
          /* skip malformed */
        }
      }
      try {
        localStorage.removeItem(CUSTOM_KEY);
      } catch {
        /* ignore */
      }
      return [...BUILTIN_PLAYBOOKS, ...migrated];
    }
    const custom: OpsPlaybook[] = rows.map((r) => ({
      id: r.id,
      title: r.title,
      category: normalizeCategory(r.category),
      description: r.description,
      prompt: r.prompt,
      builtin: false,
    }));
    return [...BUILTIN_PLAYBOOKS, ...custom];
  } catch {
    return listPlaybooks();
  }
}

export async function savePlaybookToDb(
  input: Omit<OpsPlaybook, "id" | "builtin"> & { id?: string },
): Promise<OpsPlaybook> {
  try {
    const saved = await ipc.opsPlaybookSave({
      id: input.id,
      title: input.title,
      category: normalizeCategory(input.category),
      description: input.description,
      prompt: input.prompt,
    });
    return { ...saved, category: normalizeCategory(saved.category), builtin: false };
  } catch {
    return saveCustomPlaybook(input);
  }
}

export async function deletePlaybookFromDb(id: string): Promise<void> {
  try {
    await ipc.opsPlaybookDelete(id);
  } catch {
    deleteCustomPlaybook(id);
  }
}

export function exportPlaybooksJson(items: OpsPlaybook[]): string {
  const custom = items
    .filter((p) => !p.builtin)
    .map(({ title, category, description, prompt }) => ({ title, category, description, prompt }));
  return JSON.stringify({ version: 1, playbooks: custom }, null, 2);
}

export function parseImportedPlaybooksJson(raw: string): Omit<OpsPlaybook, "id" | "builtin">[] {
  const parsed = JSON.parse(raw);
  const arr = Array.isArray(parsed) ? parsed : Array.isArray(parsed?.playbooks) ? parsed.playbooks : [];
  const valid: Omit<OpsPlaybook, "id" | "builtin">[] = [];
  for (const row of arr) {
    if (
      row &&
      typeof row.title === "string" &&
      row.title.trim() &&
      typeof row.prompt === "string" &&
      row.prompt.trim()
    ) {
      valid.push({
        title: row.title.trim(),
        category: normalizeCategory(typeof row.category === "string" ? row.category : "custom"),
        description: typeof row.description === "string" ? row.description.trim() : "",
        prompt: row.prompt.trim(),
      });
    }
  }
  return valid;
}
