import type { Host } from "./types";

export interface JumpChainResult {
  chain: Host[];
  pathLabel: string;
}

/**
 * Resolves a multi-hop SSH jump chain (`jump_host_id` pointers) from outer bastion to target host.
 * Rejects cycles or depths > 8 hops cleanly.
 */
export function resolveJumpChain(target: Host, allHosts: Host[]): JumpChainResult {
  const hops: Host[] = [];
  const seen = new Set<number>([target.id]);
  let next = target.jump_host_id;
  while (next) {
    if (seen.has(next) || seen.size >= 8) {
      throw new Error("跳板配置存在循环或超过 8 层");
    }
    seen.add(next);
    const parent = allHosts.find((h) => h.id === next);
    if (!parent) {
      throw new Error("跳板主机不存在，请编辑连接配置");
    }
    hops.unshift(parent);
    next = parent.jump_host_id;
  }
  const full = [...hops, target];
  return {
    chain: hops,
    pathLabel: full.map((h) => h.alias || h.host).join(" → "),
  };
}
