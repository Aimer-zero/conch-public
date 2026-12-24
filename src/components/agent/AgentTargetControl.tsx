import { useState } from "react";
import { ipc } from "../../lib/ipc";
import type { AgentTarget } from "../../lib/agentPolicy";
import { useAgentStore } from "../../stores/agent";
import { Select } from "../Select";

export function AgentTargetControl({
  tabId,
  sid,
  target,
  disabled,
}: {
  tabId: string;
  sid: string;
  target?: AgentTarget;
  disabled: boolean;
}) {
  const [containers, setContainers] = useState<{ id: string; name: string }[]>([]),
    [loading, setLoading] = useState(false),
    [error, setError] = useState("");
  async function load() {
    setLoading(true);
    setError("");
    try {
      setContainers(await ipc.agentContainers(sid));
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }
  async function select(id: string) {
    setLoading(true);
    setError("");
    try {
      await useAgentStore.getState().selectTarget(tabId, id);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }
  const id = target?.id ?? "host";
  return (
    <details className="relative text-[11px] text-weak">
      <summary className="inline-flex w-fit cursor-pointer list-none items-center gap-1.5 rounded-full border border-edge bg-bg/80 px-2.5 py-1 text-[11px] text-neutral-300 transition-colors hover:border-accent/40 hover:text-neutral-100 [&::-webkit-details-marker]:hidden">
        <span className="h-1.5 w-1.5 rounded-full bg-ok" aria-hidden="true" />
        <span>{id === "host" ? "执行目标" : target?.label}</span>
      </summary>
      <div className="mt-2 space-y-2 rounded-xl border border-edge bg-bg/95 p-3 max-w-lg shadow-lg">
        <Select
          aria-label="Agent 执行目标"
          value={id}
          disabled={disabled || loading}
          onValueChange={(id) => void select(id)}
          options={[
            { value: "host", label: "宿主机 · 当前连接的登录账户" },
            ...(id !== "host" && !containers.some((c) => c.id === id)
              ? [{ value: id, label: target!.label }]
              : []),
            ...containers.map((c) => ({ value: c.id, label: `Docker · ${c.name} · ${c.id.slice(0, 12)}` })),
          ]}
        />
        <button
          type="button"
          className="toolbar-button"
          disabled={disabled || loading}
          onClick={() => void load()}
        >
          {loading ? "正在核实…" : "查找 Docker 容器"}
        </button>
        <p>Shell 中的 su、虚拟环境和容器不自动继承。SFTP 始终使用 SSH 登录账户。</p>
        {error && (
          <p role="alert" className="text-danger">
            {error}
          </p>
        )}
      </div>
    </details>
  );
}
