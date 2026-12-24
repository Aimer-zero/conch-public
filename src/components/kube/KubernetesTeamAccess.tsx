import { useState } from "react";
import { ipc } from "../../lib/ipc";
import type { TeamMember } from "../../lib/team";
import { Select } from "../Select";

type Grant = { id: string; member: string; expires: number; name?: string };
type Access = { configured: boolean; own: Grant | null; items: Grant[] };
type ReviewPod = { name: string; uid: string; phase: string; containers: string[] };

export function KubernetesTeamAccess({
  resource,
  admin,
  locked,
  onBusy,
}: {
  resource: string;
  admin: boolean;
  locked: boolean;
  onBusy: (busy: boolean) => void;
}) {
  const [access, setAccess] = useState<Access>();
  const [members, setMembers] = useState<TeamMember[]>([]);
  const [member, setMember] = useState("");
  const [minutes, setMinutes] = useState("15");
  const [pods, setPods] = useState<{ items: ReviewPod[]; limited: boolean }>();
  const [pod, setPod] = useState("");
  const [container, setContainer] = useState("");
  const [logs, setLogs] = useState<{ text: string; limited: boolean }>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const selected = pods?.items.find((item) => item.uid === pod);
  const route = `/v1/cluster-access/${resource}`;

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError("");
    onBusy(true);
    try {
      await action();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
      onBusy(false);
    }
  }

  async function refresh() {
    setAccess(undefined);
    setPods(undefined);
    setLogs(undefined);
    setPod("");
    setContainer("");
    const next = await ipc.teamRequest<Access>("GET", route);
    setAccess(next);
    if (admin && next.configured) {
      const result = await ipc.teamRequest<{ items: TeamMember[] }>("GET", "/v1/members");
      setMembers(result.items.filter((item) => item.active));
    }
  }

  const disabled = locked || busy;
  return (
    <section aria-label="临时只读访问" className="space-y-2 border-t border-edge pt-3">
      <div className="flex flex-wrap items-center gap-2">
        <h4 className="font-medium">临时只读访问</h4>
        <button
          type="button"
          className="toolbar-button"
          disabled={disabled}
          onClick={() => void run(refresh)}
        >
          {access ? "刷新访问状态" : "检查访问权限"}
        </button>
      </div>
      {access && !access.configured && <p className="text-weak">团队服务尚未配置此集群的临时访问。</p>}
      {access?.configured && (
        <p className="text-weak">
          {access.own
            ? `可读取此命名空间的 Pods 和日志，有效至 ${new Date(access.own.expires * 1000).toLocaleString()}。`
            : "此账号没有有效的访问授权。可请团队管理员授权。"}
        </p>
      )}
      {access?.configured && admin && (
        <>
          <form
            className="flex flex-wrap items-center gap-2"
            onSubmit={(event) => {
              event.preventDefault();
              if (member)
                void run(async () => {
                  await ipc.teamRequest("POST", route, { member, minutes: Number(minutes) });
                  await refresh();
                });
            }}
          >
            <Select
              aria-label="授权成员"
              searchLabel="搜索授权成员"
              className="max-w-full"
              value={member}
              onValueChange={setMember}
              options={members.map((item) => ({ value: item.id, label: item.name }))}
              disabled={disabled}
            />
            <Select
              aria-label="授权时长"
              value={minutes}
              onValueChange={setMinutes}
              disabled={disabled}
              options={[5, 15, 30, 60].map((value) => ({ value: String(value), label: `${value} 分钟` }))}
            />
            <button
              type="submit"
              className="toolbar-button bg-accent/15 text-accent"
              disabled={disabled || !member}
            >
              授予临时访问
            </button>
          </form>
          {access.items.map((grant) => (
            <div key={grant.id} className="flex flex-wrap items-center gap-2 border-t border-edge pt-2">
              <span className="min-w-0 flex-1 break-words">
                {grant.name} · {new Date(grant.expires * 1000).toLocaleTimeString()} 到期
              </span>
              <button
                type="button"
                className="toolbar-button text-danger"
                disabled={disabled}
                onClick={() =>
                  void run(async () => {
                    await ipc.teamRequest("DELETE", `${route}/${grant.id}`, {});
                    await refresh();
                  })
                }
              >
                撤销 {grant.name} 的访问
              </button>
            </div>
          ))}
        </>
      )}
      {access?.own && access.configured && (
        <>
          <button
            type="button"
            className="toolbar-button"
            disabled={disabled}
            onClick={() =>
              void run(async () => {
                setPods(undefined);
                setLogs(undefined);
                setPod("");
                setContainer("");
                setPods(
                  await ipc.teamRequest<{ items: ReviewPod[]; limited: boolean }>("POST", `${route}/review`, {
                    kind: "pods",
                  }),
                );
              })
            }
          >
            读取临时 Pods
          </button>
          {pods && (
            <div className="flex flex-wrap items-center gap-2">
              <Select
                aria-label="临时访问 Pod"
                searchLabel="搜索临时访问 Pod"
                className="max-w-full"
                value={pod}
                options={pods.items.map((item) => ({
                  value: item.uid,
                  label: `${item.name} · ${item.phase}`,
                }))}
                onValueChange={(uid) => {
                  setPod(uid);
                  setContainer(pods.items.find((item) => item.uid === uid)?.containers[0] ?? "");
                  setLogs(undefined);
                }}
                disabled={disabled}
              />
              <Select
                aria-label="临时访问容器"
                value={container}
                options={(selected?.containers ?? []).map((value) => ({ value, label: value }))}
                onValueChange={(value) => {
                  setContainer(value);
                  setLogs(undefined);
                }}
                disabled={disabled}
              />
              <button
                type="button"
                className="toolbar-button"
                disabled={disabled || !selected || !container}
                onClick={() =>
                  selected &&
                  void run(async () => {
                    setLogs(undefined);
                    setLogs(
                      await ipc.teamRequest<{ text: string; limited: boolean }>("POST", `${route}/review`, {
                        kind: "logs",
                        pod: selected.name,
                        uid: selected.uid,
                        container,
                      }),
                    );
                  })
                }
              >
                读取临时日志
              </button>
            </div>
          )}
          {pods?.limited && <p className="text-weak">仅显示首批 Pods。</p>}
          {logs && (
            <pre
              aria-label="临时访问日志内容"
              tabIndex={0}
              className="max-h-52 overflow-auto rounded border border-edge bg-bg p-2 font-mono"
            >
              {logs.text || "没有可用日志。"}
              {logs.limited && "\n[日志达到读取上限]"}
            </pre>
          )}
        </>
      )}
      {busy && (
        <p role="status" className="text-weak">
          正在查询临时访问…
        </p>
      )}
      {error && (
        <p role="alert" className="break-words text-danger">
          {error}
        </p>
      )}
    </section>
  );
}
