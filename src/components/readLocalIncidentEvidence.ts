import { ipc } from "../lib/ipc";
import type { KubeScope } from "../lib/kube";
import { incidentLokiSource } from "./kube/aggregateLogs/aggregateLogModel";
import { incidentMetricSources } from "./kube/KubernetesMetricHistory";
import type { Incident, LocalIncidentHistory, LocalIncidentTarget } from "./kube/KubernetesIncidentHandoff";

export function readLocalIncidentEvidence(
  record: Incident,
  selected: LocalIncidentTarget[],
  resolve: (key: string, connectionId: string, namespace: string) => KubeScope,
): Promise<LocalIncidentHistory[]> {
  const { since, before, logQuery } = record.data;
  if (!logQuery) throw new Error("此交接没有记录日志查询条件。");
  const { mode, previous } = logQuery;
  const logKind = mode === "loki" ? "archive" : "logs";
  const keyword = logQuery.keyword?.trim() ?? "";
  const window = { since, before };
  const identities = new Map<string, Promise<string>>();
  const metricSources = new Map<string, ReturnType<typeof incidentMetricSources>>();
  const lokiSources = new Map<string, ReturnType<typeof incidentLokiSource>>();
  const metrics = new Map<string, ReturnType<typeof ipc.kubeMetricHistory>>();
  function cached<T>(map: Map<string, Promise<T>>, key: string, read: () => Promise<T>) {
    const pending = map.get(key);
    if (pending) return pending;
    const next = read();
    map.set(key, next);
    return next;
  }
  return Promise.all(
    selected.map(async ({ target, cluster, connectionId, kind }): Promise<LocalIncidentHistory> => {
      const { namespace, pod: name, uid, container, clusterUid } = target;
      const pod = { name, uid };
      const connection = JSON.stringify([cluster, connectionId]);
      const scoped = JSON.stringify([connection, namespace]);
      try {
        const scope = resolve(cluster, connectionId, namespace);
        if (
          !clusterUid ||
          (await cached(identities, connection, () => ipc.kubeClusterUid({ ...scope, namespace: "" }))) !==
            clusterUid
        ) {
          return { error: "所选本机连接与交接中的集群不一致。" };
        }
        if (kind && kind !== "metrics" && kind !== logKind) return { error: "请选择交接中记录的日志来源。" };
        async function logs() {
          if (logKind === "archive") {
            const selected = await cached(lokiSources, scoped, () => incidentLokiSource(scope));
            const page = await ipc.kubeLokiLogs(scope, {
              ...selected,
              target: pod,
              deployment: false,
              pod: "",
              container,
              window,
              keyword,
              archiveClusterUid: clusterUid,
            });
            const lines: string[] = [];
            let size = 0;
            for (const row of page.items.slice(-200).reverse()) {
              const text = `${row.time} ${row.message}`;
              if (size + text.length > 64 * 1024) break;
              lines.push(text);
              size += text.length + 1;
            }
            return {
              text: lines.reverse().join("\n"),
              limited: page.limited || page.blocked || page.items.length > lines.length || !!page.olderThan,
            };
          }
          const result = await ipc.kubeLogHistory(scope, pod, container, previous, window, clusterUid);
          const match = keyword.toLowerCase();
          return match
            ? {
                ...result,
                text: result.text
                  .split("\n")
                  .filter((line) =>
                    line
                      .slice(line.indexOf(" ") + 1)
                      .toLowerCase()
                      .includes(match),
                  )
                  .join("\n"),
              }
            : result;
        }
        const samples = () =>
          cached(metrics, JSON.stringify([scoped, name, uid]), async () => {
            const [first, ...alternates] = await cached(metricSources, scoped, () =>
              incidentMetricSources(scope),
            );
            const { tenant, ...source } = first;
            return ipc.kubeMetricHistory(
              scope,
              "pod",
              pod,
              "1h",
              source,
              false,
              tenant,
              window,
              clusterUid,
              alternates,
            );
          });
        const [query, history] = await Promise.allSettled([
          !kind || kind === logKind ? logs() : undefined,
          !kind || kind === "metrics" ? samples() : undefined,
        ]);
        resolve(cluster, connectionId, namespace);
        return {
          data: {
            ...(query.status === "fulfilled" && query.value && { [logKind]: query.value }),
            ...(history.status === "fulfilled" && history.value && { metrics: history.value }),
            errors: {
              ...(query.status === "rejected" && { [logKind]: String(query.reason) }),
              ...(history.status === "rejected" && { metrics: String(history.reason) }),
            },
          },
        };
      } catch (reason) {
        return { error: String(reason) };
      }
    }),
  );
}
