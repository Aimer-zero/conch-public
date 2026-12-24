export const INFRA_OPEN_TARGET_EVENT = "conch-open-infra-target";

export interface InfraOpenTarget {
  destination: "database" | "infra";
  tab?: "http" | "mq" | "obs" | "registry";
  url?: string;
  channel?: "direct" | "ssh" | "kube";
  sshHostId?: number | null;
  kubeContext?: string;
  kubeNamespace?: string;
  kubeService?: string;
  kubePort?: number;
}

export interface DetectedEndpointHint {
  label: string;
  kind: "db" | "http";
  url?: string;
  port: number;
}

const DB_PORTS = new Set([3306, 5432, 6379, 8123, 9000, 27017]);
const HTTP_PORTS = new Set([80, 443, 3000, 5000, 8000, 8080, 8081, 8443, 8848, 9090, 9200, 15672]);

export function openInfraTarget(target: InfraOpenTarget): void {
  window.dispatchEvent(new CustomEvent<InfraOpenTarget>(INFRA_OPEN_TARGET_EVENT, { detail: target }));
}

/**
 * Safely extract non-secret endpoint hints from Docker port mappings and environment variables.
 * Never returns passwords or credential query strings.
 */
export function detectDockerEndpoints(ports: string[], env: [string, string][]): DetectedEndpointHint[] {
  const hints: DetectedEndpointHint[] = [];
  const seen = new Set<string>();

  for (const raw of ports) {
    // e.g. "0.0.0.0:8080->80/tcp" or "127.0.0.1:5432->5432/tcp"
    const m = raw.match(/(?:[\d.]+:)?(\d+)->(\d+)/);
    if (!m) continue;
    const hostPort = Number(m[1]);
    const containerPort = Number(m[2]);
    if (!hostPort || hostPort > 65535) continue;
    if (DB_PORTS.has(containerPort) || DB_PORTS.has(hostPort)) {
      const key = `db:${hostPort}`;
      if (!seen.has(key)) {
        seen.add(key);
        hints.push({ label: `DB :${hostPort}`, kind: "db", port: hostPort });
      }
    } else if (HTTP_PORTS.has(containerPort) || HTTP_PORTS.has(hostPort)) {
      const scheme = containerPort === 443 || hostPort === 443 || hostPort === 8443 ? "https" : "http";
      const url = `${scheme}://127.0.0.1:${hostPort}/`;
      const key = `http:${url}`;
      if (!seen.has(key)) {
        seen.add(key);
        hints.push({ label: `HTTP :${hostPort}`, kind: "http", url, port: hostPort });
      }
    }
  }

  for (const [k, v] of env) {
    if (!/(?:^|_)(?:URL|ENDPOINT|HOST)$/i.test(k)) continue;
    if (/PASS|SECRET|TOKEN|KEY|AUTH|CRED/i.test(k)) continue;
    const trimmed = v.trim();
    if (/^https?:\/\//i.test(trimmed)) {
      try {
        const parsed = new URL(trimmed);
        // Strip any embedded userinfo or query tokens
        const safeUrl = `${parsed.protocol}//${parsed.host}${parsed.pathname}`;
        const key = `http:${safeUrl}`;
        if (!seen.has(key)) {
          seen.add(key);
          hints.push({
            label: `${k} (${parsed.host})`,
            kind: "http",
            url: safeUrl,
            port: Number(parsed.port) || (parsed.protocol === "https:" ? 443 : 80),
          });
        }
      } catch {
        // ignore unparseable URL
      }
    }
  }

  return hints.slice(0, 6);
}
