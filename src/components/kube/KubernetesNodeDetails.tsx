import type { KubeNodeDetails } from "../../lib/kube";
import { KubeProperty, KubeSection } from "./KubernetesDrawer";

const healthLabels = { healthy: "正常", warning: "异常", unknown: "未知", reported: "" };
const healthColors = {
  healthy: "text-ok",
  warning: "text-warn",
  unknown: "text-warn",
  reported: "text-weak",
};
const resourceNames: Record<string, string> = {
  cpu: "CPU",
  memory: "内存",
  pods: "Pods",
  "ephemeral-storage": "临时存储",
};

export function KubernetesNodeConditions({ node }: { node?: KubeNodeDetails }) {
  if (!node) return null;
  return (
    <KubeSection title="节点健康">
      {!node.conditions.some((condition) => condition.type === "Ready") && (
        <p role="status" className="mb-2 text-warn">
          尚未报告 Ready 条件，无法确认节点就绪。
        </p>
      )}
      <ul className="divide-y divide-edge" aria-label="节点条件">
        {node.conditions.map((condition, index) => (
          <li key={`${condition.type}/${index}`} className="py-2.5">
            <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
              <span className="break-all font-medium">{condition.type || "未命名条件"}</span>
              <span className={healthColors[condition.health]}>
                {[healthLabels[condition.health], condition.status].filter(Boolean).join(" · ")}
              </span>
            </div>
            {condition.reason && <p className="mt-1 break-all">{condition.reason}</p>}
            {condition.message && (
              <p className="mt-1 whitespace-pre-wrap break-words text-weak">{condition.message}</p>
            )}
            <div className="mt-1 flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-weak">
              <span>
                状态变更：
                <time dateTime={condition.lastTransitionTime}>{condition.lastTransitionTime || "—"}</time>
              </span>
              <span>
                最后心跳：
                <time dateTime={condition.lastHeartbeatTime}>{condition.lastHeartbeatTime || "—"}</time>
              </span>
            </div>
          </li>
        ))}
      </ul>
    </KubeSection>
  );
}

export function KubernetesNodeDetails({ node }: { node?: KubeNodeDetails }) {
  if (!node) return null;
  return (
    <>
      <KubeSection title="地址">
        {node.addresses.length ? (
          <dl>
            {node.addresses.map(([type, address], index) => (
              <KubeProperty key={`${type}/${index}`} label={type}>
                {address || "—"}
              </KubeProperty>
            ))}
          </dl>
        ) : (
          <p className="text-weak">尚未报告地址。</p>
        )}
      </KubeSection>
      <KubeSection title="污点">
        {node.taints.length ? (
          <ul className="divide-y divide-edge" aria-label="节点污点">
            {node.taints.map(([key, value, effect, time], index) => (
              <li key={`${key}/${effect}/${index}`} className="py-2">
                <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
                  <code className="break-all">
                    {key}
                    {value && `=${value}`}
                  </code>
                  <span className="text-weak">{effect || "—"}</span>
                </div>
                {time && (
                  <p className="mt-1 text-[11px] text-weak">
                    添加时间：<time dateTime={time}>{time}</time>
                  </p>
                )}
              </li>
            ))}
          </ul>
        ) : (
          <p className="text-weak">没有污点。</p>
        )}
      </KubeSection>
      <KubeSection title="容量与可分配资源">
        <p className="mb-2 text-[11px] text-weak">可分配量是允许 Pod 使用的总额度，不代表当前空闲量。</p>
        {node.capacity.length ? (
          <table className="w-full table-fixed text-left tabular-nums" aria-label="节点容量">
            <thead>
              <tr className="border-b border-edge text-weak">
                <th className="w-2/5 py-2 font-medium">资源</th>
                <th className="px-2 py-2 font-medium">容量</th>
                <th className="py-2 font-medium">可分配</th>
              </tr>
            </thead>
            <tbody>
              {node.capacity.map(([name, capacity, allocatable, capacityText, allocatableText]) => (
                <tr key={name} className="border-b border-edge">
                  <th scope="row" className="break-all py-2 pr-2 font-medium" title={name}>
                    {resourceNames[name] || name}
                  </th>
                  <td className="break-words px-2 py-2" title={capacity}>
                    {capacityText || "—"}
                  </td>
                  <td className="break-words py-2" title={allocatable}>
                    {allocatableText || "—"}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <p className="text-weak">尚未报告容量。</p>
        )}
      </KubeSection>
    </>
  );
}
