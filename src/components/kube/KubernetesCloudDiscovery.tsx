import { useEffect, useRef, useState } from "react";
import { Cloud, RefreshCw, X } from "lucide-react";
import { ipc } from "../../lib/ipc";
import {
  aksCloudNames,
  kubeDiscoveryKey,
  type AksProfile,
  type KubeCloudConnection,
  type KubeDiscovery,
} from "../../lib/kube";
import { AksIcon } from "./KubernetesIcons";
import { cloudNames } from "./KubernetesCloudConnect";

export function KubernetesCloudDiscovery({
  profiles,
  connections,
  filter,
  disabled,
  onBusy,
  onAks,
  onCloud,
}: {
  profiles: AksProfile[];
  connections: KubeCloudConnection[];
  filter: string;
  disabled: boolean;
  onBusy: (busy: boolean) => void;
  onAks: (profile: AksProfile) => void;
  onCloud: (connection: KubeCloudConnection) => void;
}) {
  const [rows, setRows] = useState<KubeDiscovery[]>([]);
  const [pending, setPending] = useState("");
  const [error, setError] = useState("");
  const revision = useRef(0);
  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function read() {
      let shouldRepoll = false;
      try {
        const current = revision.current;
        const next = (await ipc.kubeDiscoveryList()) ?? [];
        if (live && current === revision.current) setRows(next);
        shouldRepoll = next.some((row) => row.refreshing);
      } catch (reason) {
        if (live) setError(String(reason));
      } finally {
        if (live && shouldRepoll) timer = setTimeout(read, 1500);
      }
    }
    void read();
    return () => {
      live = false;
      if (timer) clearTimeout(timer);
    };
  }, [profiles.length, connections.length, pending]);

  async function run(key: string, runAction: () => Promise<void>, importing = false) {
    setPending(key);
    setError("");
    if (importing) onBusy(true);
    try {
      await runAction();
    } catch (reason) {
      setError(String(reason));
    } finally {
      if (importing) onBusy(false);
      setPending("");
    }
  }

  if (!rows.length && !error) return null;
  return (
    <section aria-label="云集群持续发现" className="mt-5 text-xs">
      <h4 className="mb-1 text-xs font-medium">云集群持续发现</h4>
      {error && (
        <p role="alert" className="mb-2 break-words text-danger">
          {error}
        </p>
      )}
      <div className="divide-y divide-edge rounded border border-edge">
        {rows.map(({ source, checkedAt, refreshing, error, clusters, failedRegions }) => {
          const key = kubeDiscoveryKey(source);
          const provider = source.provider === "aks" ? "Azure AKS" : cloudNames[source.provider];
          const scope =
            source.provider === "aks"
              ? [
                  source.cloud && aksCloudNames[source.cloud],
                  source.subscription,
                  source.tenant,
                  source.principal && `服务主体 ${source.principal.slice(0, 8)}`,
                ]
                  .filter(Boolean)
                  .join(" · ")
              : source.provider === "gke"
                ? `${source.project} · ${source.googleAccount ?? "gcloud 当前账号"}`
                : [source.account, source.region ?? "全部已启用区域", source.bootstrapRegion]
                    .filter(Boolean)
                    .join(" · ");
          const scopeLabel = `${provider} · ${scope}`;
          const matchesScope = scopeLabel.toLowerCase().includes(filter);
          const visible = clusters.filter(
            (cluster) => matchesScope || cluster.name.toLowerCase().includes(filter),
          );
          if (!matchesScope && !visible.length) return null;
          const active = refreshing || pending === key;
          return (
            <article key={key} aria-label={scopeLabel} className="px-3 py-2">
              <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                {source.provider === "aks" ? (
                  <AksIcon size={15} className="shrink-0 text-accent" />
                ) : (
                  <Cloud size={15} className="shrink-0 text-accent" aria-hidden="true" />
                )}
                <span className="min-w-0 flex-1 break-all font-medium">{scopeLabel}</span>
                <span className="shrink-0 text-weak">
                  {active
                    ? "正在发现"
                    : checkedAt || failedRegions?.length
                      ? `${clusters.length} 个集群`
                      : "等待发现"}
                </span>
                <button
                  type="button"
                  className="toolbar-button"
                  aria-label={`刷新 ${scopeLabel}`}
                  title="立即刷新云集群"
                  disabled={disabled || !!pending || refreshing}
                  onClick={() => void run(key, () => ipc.kubeDiscoveryRefresh(source))}
                >
                  <RefreshCw size={14} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  className="toolbar-button"
                  aria-label={`停止发现 ${scopeLabel}`}
                  title="停止发现并保留已接入集群"
                  disabled={disabled || !!pending}
                  onClick={() =>
                    void run(key, async () => {
                      await ipc.kubeDiscoveryTrack(source, false);
                      revision.current++;
                      setRows((previous) => previous.filter((row) => kubeDiscoveryKey(row.source) !== key));
                    })
                  }
                >
                  <X size={15} aria-hidden="true" />
                </button>
              </div>
              {error ? (
                <p role="status" title={error} className="py-1 break-words text-warn">
                  刷新失败 · {error}
                </p>
              ) : (
                checkedAt && (
                  <p className="py-1 text-weak">
                    上次成功 · {new Date(checkedAt * 1000).toLocaleTimeString()}
                  </p>
                )
              )}
              {!!failedRegions?.length && (
                <p role="status" className="py-1 break-words text-warn">
                  部分区域刷新失败，保留这些区域的上次结果 · {failedRegions.join("、")}
                </p>
              )}
              {!!visible.length && (
                <ul className="max-h-56 divide-y divide-edge overflow-auto">
                  {visible.map((cluster) => {
                    const aks = "subscription" in cluster;
                    const place = aks ? cluster.resourceGroup : cluster.location;
                    const profile = aks
                      ? profiles.find(
                          (row) =>
                            row.cluster.cloud === cluster.cloud &&
                            row.cluster.principal === cluster.principal &&
                            row.cluster.subscription.toLowerCase() === cluster.subscription.toLowerCase() &&
                            row.cluster.resourceGroup.toLowerCase() === cluster.resourceGroup.toLowerCase() &&
                            row.cluster.name.toLowerCase() === cluster.name.toLowerCase(),
                        )
                      : undefined;
                    const connection = !aks
                      ? connections.find(
                          (row) =>
                            row.cluster.provider === cluster.provider &&
                            row.cluster.account === cluster.account &&
                            row.cluster.googleAccount === cluster.googleAccount &&
                            row.cluster.location === cluster.location &&
                            row.cluster.name === cluster.name,
                        )
                      : undefined;
                    const existing = profile || connection;
                    return (
                      <li
                        key={`${place}/${cluster.name}`}
                        className="flex min-w-0 items-center justify-between gap-2 py-1"
                      >
                        <span className="min-w-0 break-words">
                          {cluster.name} <span className="text-weak">· {place}</span>
                        </span>
                        <button
                          type="button"
                          className="toolbar-button shrink-0"
                          aria-label={`${existing ? "打开" : "接入"} ${cluster.name} · ${place}`}
                          disabled={disabled || !!pending}
                          onClick={() => {
                            if (profile) {
                              onAks(profile);
                              return;
                            }
                            if (connection) {
                              onCloud(connection);
                              return;
                            }
                            void run(
                              key,
                              async () => {
                                if (aks) onAks(await ipc.aksImport(cluster));
                                else onCloud(await ipc.kubeCloudImport(cluster));
                              },
                              true,
                            );
                          }}
                        >
                          {existing ? "打开" : "接入"}
                        </button>
                      </li>
                    );
                  })}
                </ul>
              )}
            </article>
          );
        })}
      </div>
    </section>
  );
}
