import { useEffect, useMemo, useState } from "react";
import { RefreshCw } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubePodRef, KubeResourceLink, KubeScope, KubeVolumeAttachments } from "../../lib/kube";
import { useKubernetesWatch } from "./useKubernetesWatch";

export function KubernetesVolumeAttachments({
  scope,
  kind,
  target,
  boundVolume,
  live,
  onNode,
}: {
  scope: KubeScope;
  kind: "claim" | "volume";
  target: KubePodRef;
  boundVolume?: string;
  live: boolean;
  onNode: (link: KubeResourceLink) => void;
}) {
  const [open, setOpen] = useState(false);
  const [request, setRequest] = useState<{ cursor?: string; expectedVolume?: KubePodRef }>({});
  const [data, setData] = useState<KubeVolumeAttachments>();
  const [watchVersion, setWatchVersion] = useState<string>();
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const { context, profile, connectionId, namespace } = scope;
  const { name, uid } = target;

  useEffect(() => {
    if (!open) return;
    let active = true;
    setPending(true);
    setError("");
    const next = request.expectedVolume && { cursor: request.cursor, expectedVolume: request.expectedVolume };
    void ipc
      .kubeVolumeAttachments({ context, profile, connectionId, namespace }, { name, uid }, kind, next)
      .then(
        (page) => {
          if (!active) return;
          setData((previous) =>
            request.cursor && previous ? { ...page, items: [...previous.items, ...page.items] } : page,
          );
          setWatchVersion((previous) => (page.limited ? undefined : (previous ?? page.resourceVersion)));
        },
        (reason) => {
          if (active) {
            setData(undefined);
            setWatchVersion(undefined);
            setError(String(reason));
          }
        },
      )
      .finally(() => {
        if (active) setPending(false);
      });
    return () => {
      active = false;
    };
  }, [open, request, context, profile, connectionId, namespace, name, uid, kind]);

  const volumeName = data?.volume?.name;
  const volumeUid = data?.volume?.uid;
  const resource = useMemo(
    () => (volumeName && volumeUid ? { volumeAttachment: { name: volumeName, uid: volumeUid } } : undefined),
    [volumeName, volumeUid],
  );
  const following = open && live && !!resource && !!watchVersion;
  const watch = useKubernetesWatch(
    scope,
    resource,
    watchVersion ? { "": watchVersion } : undefined,
    following,
    JSON.stringify([context, profile, connectionId, namespace, uid, volumeUid]),
    () => setDirty(true),
    async (_namespace, isCurrent) => {
      if (!resource || pending) throw Error("正在读取卷附加状态。");
      try {
        const page = await ipc.kubeVolumeAttachments(scope, { name, uid }, kind, {
          expectedVolume: resource.volumeAttachment,
        });
        if (!page.resourceVersion) throw Error("附加记录缺少资源版本，可刷新后重试。");
        if (isCurrent()) {
          setData(page);
          if (page.limited) setWatchVersion(undefined);
        }
        return page.resourceVersion;
      } catch (reason) {
        if (isCurrent()) {
          setData(undefined);
          setWatchVersion(undefined);
          setError(String(reason));
        }
        throw reason;
      }
    },
  );
  useEffect(() => {
    if (!following || !dirty || pending || !resource) return;
    setDirty(false);
    setRequest({ expectedVolume: resource.volumeAttachment });
  }, [following, dirty, pending, resource]);

  const continuation =
    data?.cursor && data.volume ? { cursor: data.cursor, expectedVolume: data.volume } : undefined;
  function reset() {
    setData(undefined);
    setWatchVersion(undefined);
    setDirty(false);
    setError("");
    setRequest({});
  }
  useEffect(() => {
    reset();
  }, [boundVolume]);

  return (
    <details
      aria-label="卷附加状态"
      className="mt-5 border-t border-edge pt-3"
      open={open}
      onToggle={(event) => {
        const open = event.currentTarget.open;
        setOpen(open);
        if (!open) {
          reset();
          setPending(false);
        }
      }}
    >
      <summary className="cursor-pointer text-sm font-semibold">
        卷附加状态{data?.volume ? ` · ${data.items.length}` : ""}
      </summary>
      {open && (
        <div className="mt-2 space-y-2">
          {pending && (
            <p role="status" className="text-weak">
              正在读取 VolumeAttachment…
            </p>
          )}
          {error && (
            <p role="alert" className="break-words whitespace-pre-wrap text-warn">
              {error}
            </p>
          )}
          {data && !data.volume && <p className="text-weak">此 PVC 尚未指定 PV。</p>}
          {data?.volume && <p className="break-all text-weak">PV {data.volume.name}</p>}
          {data?.volume && !data.limited && !data.items.length && (
            <p className="text-weak">这个 PV 暂无 VolumeAttachment 记录。</p>
          )}
          {(data || error) && (
            <button type="button" className="toolbar-button" disabled={pending} onClick={reset}>
              <RefreshCw size={14} aria-hidden="true" />
              刷新附加状态
            </button>
          )}
          {following && (
            <p
              role="status"
              className={watch.issues.length ? "text-warn" : "text-weak"}
              title={watch.issues[0]?.[1].error}
            >
              {watch.issues.length
                ? "实时更新暂不可用，可刷新状态。"
                : watch.connected
                  ? "附加状态实时更新中"
                  : "附加状态等待事件"}
            </p>
          )}
          {data?.items.length ? (
            <ul className="divide-y divide-edge border-y border-edge">
              {data.items.map((item) => (
                <li key={item.uid} className="space-y-1 py-2">
                  <div className="flex flex-wrap items-baseline justify-between gap-2">
                    <button
                      type="button"
                      className="kube-resource-link break-all text-left"
                      disabled={!item.node}
                      onClick={() => onNode({ kind: "Node", name: item.node, uid: "", namespace: "" })}
                    >
                      {item.node || "节点未知"}
                    </button>
                    <span
                      className={
                        item.predatesVolume || item.detaching || item.attachError || item.detachError
                          ? "text-warn"
                          : item.attached
                            ? "text-ok"
                            : "text-weak"
                      }
                    >
                      {item.predatesVolume
                        ? "早于当前 PV"
                        : item.detaching
                          ? "正在分离"
                          : item.attached
                            ? "已附加"
                            : item.attachError
                              ? "附加失败"
                              : "等待附加"}
                    </span>
                  </div>
                  <p className="break-all text-weak">
                    <code>{item.driver}</code> · {item.name}
                  </p>
                  {(
                    [
                      ["附加错误", item.attachError],
                      ["分离错误", item.detachError],
                    ] as const
                  ).map(
                    ([label, error]) =>
                      error && (
                        <div key={label} className="break-words text-warn">
                          <h5 className="font-medium">
                            {label}
                            {Number.isFinite(Date.parse(error.time)) && (
                              <>
                                {" "}
                                · <time dateTime={error.time}>{new Date(error.time).toLocaleString()}</time>
                              </>
                            )}
                          </h5>
                          {error.message && (
                            <p className="select-text whitespace-pre-wrap">{error.message}</p>
                          )}
                        </div>
                      ),
                  )}
                </li>
              ))}
            </ul>
          ) : null}
          {continuation && (
            <button
              type="button"
              className="toolbar-button"
              disabled={pending}
              onClick={() => setRequest(continuation)}
            >
              继续查找附加记录
            </button>
          )}
        </div>
      )}
    </details>
  );
}
