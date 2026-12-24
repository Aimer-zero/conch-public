import { useEffect, useRef, useState } from "react";
import { runQueue } from "../../lib/batch";
import { ipc } from "../../lib/ipc";
import type {
  KubeFluxOwner,
  KubeFluxOwnerInventory,
  KubeFluxState,
  KubePodLink,
  KubeResourceLink,
  KubeScope,
} from "../../lib/kube";

export type FluxOwnerWorkload = "Deployment" | "StatefulSet" | "DaemonSet";
type Workload = KubePodLink & { fluxOwners?: KubeFluxOwner[] };
type InventoryResult = { data: KubeFluxOwnerInventory | null } | { error: string };
const kindOf = (owner: KubeFluxOwner) =>
  owner.kind === "HelmRelease" ? "fluxHelmReleases" : "fluxKustomizations";
const ownerKey = ({ kind, namespace, name }: KubeFluxOwner) => JSON.stringify([kind, namespace, name]);
const emptyInventory: Record<string, InventoryResult> = {};
const labels: Record<KubeFluxState, string> = {
  Ready: "就绪",
  Failed: "失败",
  Drifted: "有漂移",
  Suspended: "已暂停",
  Reconciling: "调和中",
  Pending: "等待状态",
};

export function useKubernetesFluxOwners(
  scope: KubeScope,
  rows: Workload[] | undefined,
  live: boolean,
  refresh: number,
) {
  const owners = [
    ...new Map(
      rows?.flatMap((row) => (row.fluxOwners ?? []).map((owner) => [ownerKey(owner), owner] as const)),
    ).entries(),
  ];
  const keys = JSON.stringify(
    owners.sort(([left], [right]) => left.localeCompare(right)).map(([, owner]) => owner),
  );
  const { context, profile, connectionId } = scope;
  const identity = JSON.stringify([context, profile, connectionId, keys, refresh]);
  const [snapshot, setSnapshot] = useState<{ identity: string; results: Record<string, InventoryResult> }>();

  useEffect(() => {
    const owners: KubeFluxOwner[] = JSON.parse(keys);
    if (!context || !owners.length) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      await runQueue(
        owners,
        () => !active,
        async (owner) => {
          const { namespace, name } = owner;
          let result: InventoryResult;
          try {
            result = {
              data: await ipc.kubeFluxOwnerInventory(
                { context, profile, connectionId, namespace },
                kindOf(owner),
                name,
              ),
            };
          } catch (error) {
            result = { error: String(error) };
          }
          if (active)
            setSnapshot((previous) => ({
              identity,
              results: {
                ...(previous?.identity === identity ? previous.results : {}),
                [ownerKey(owner)]: result,
              },
            }));
        },
      );
      if (active && live) timer = setTimeout(read, 15000);
    }
    void read();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [identity, context, profile, connectionId, keys, live]);

  return snapshot?.identity === identity ? snapshot.results : emptyInventory;
}

export function KubernetesFluxOwner({
  row,
  workload,
  inventories,
  scope,
  disabled,
  onOpen,
}: {
  row: Workload;
  workload: FluxOwnerWorkload;
  inventories: Record<string, InventoryResult>;
  scope: KubeScope;
  disabled?: boolean;
  onOpen: (link: KubeResourceLink) => void;
}) {
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const openTarget = useRef({ onOpen, disabled });
  openTarget.current = { onOpen, disabled };
  const active = useRef(false);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  const owners = row.fluxOwners ?? [];
  const matches = owners.flatMap((owner) => {
    const result = inventories[ownerKey(owner)];
    if (
      !result ||
      "error" in result ||
      !result.data?.resources.some(
        (resource) =>
          resource.kind === workload && resource.name === row.name && resource.namespace === row.namespace,
      )
    )
      return [];
    return [{ owner, data: result.data }];
  });
  const failed = owners
    .map((owner) => inventories[ownerKey(owner)])
    .find((result) => result && "error" in result);
  async function open(owner: KubeFluxOwner, uid: string) {
    setError("");
    setPending(true);
    try {
      await ipc.kubeFluxVerifyOwner(
        { ...scope, namespace: row.namespace },
        { name: row.name, uid: row.uid },
        workload,
        { name: owner.name, uid },
        owner.namespace,
        kindOf(owner),
      );
      if (active.current && !openTarget.current.disabled) openTarget.current.onOpen({ ...owner, uid });
    } catch (reason) {
      if (active.current) setError(String(reason));
    } finally {
      if (active.current) setPending(false);
    }
  }
  if (!matches.length) {
    if (failed && "error" in failed)
      return (
        <span className="text-warn" title={failed.error}>
          归属读取失败
        </span>
      );
    if (owners.some((owner) => !inventories[ownerKey(owner)]))
      return <span className="text-weak">核对中…</span>;
    return <span className="text-weak">—</span>;
  }
  return (
    <div className="grid min-w-0 gap-1">
      {matches.map(({ owner, data }) => (
        <button
          type="button"
          key={data.uid}
          className="kube-resource-link min-w-0 truncate text-left"
          aria-label={`打开 Flux ${owner.kind} ${owner.namespace}/${owner.name}`}
          title={`${owner.kind} · ${owner.namespace}/${owner.name} · ${labels[data.state]}`}
          disabled={disabled || pending}
          onClick={() => void open(owner, data.uid)}
        >
          <span
            className={
              data.state === "Ready"
                ? "text-ok"
                : data.state === "Failed" || data.state === "Drifted"
                  ? "text-warn"
                  : "text-weak"
            }
          >
            {labels[data.state]}
          </span>
          <span className="ml-1">{owner.name}</span>
        </button>
      ))}
      {error && (
        <span className="text-warn" role="status" title={error}>
          归属已变更或无法读取
        </span>
      )}
    </div>
  );
}
