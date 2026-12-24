import { ShieldAlert, ShieldCheck } from "lucide-react";
import type { KubePdbImpact } from "../../lib/kube";
import "../../styles/kube-m6.css";

export function isPdbImpactBlocked(impact: KubePdbImpact): boolean {
  return impact.blocked || impact.disruptionsAllowed <= 0 || impact.matchedPods > impact.disruptionsAllowed;
}

export function KubePdbImpactPanel({
  impacts,
  compact = false,
}: {
  impacts: readonly KubePdbImpact[];
  compact?: boolean;
}) {
  if (!impacts.length) return null;
  const blockedCount = impacts.filter(isPdbImpactBlocked).length;
  const constrainedCount = impacts.length - blockedCount;

  return (
    <section
      aria-label="PDB 影响评估"
      className={`${compact ? "mt-2 space-y-1.5" : "mb-3 space-y-2"} rounded-lg border border-edge bg-bg/60 p-2.5 text-xs`}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 font-semibold text-neutral-100">
          <ShieldAlert
            size={14}
            className={blockedCount > 0 ? "text-danger" : "text-warn"}
            aria-hidden="true"
          />
          <span>PodDisruptionBudget 影响预览</span>
        </div>
        <div className="flex flex-wrap items-center gap-1.5 text-[11px] tabular-nums">
          {blockedCount > 0 && (
            <span className="rounded bg-danger/15 px-1.5 py-0.5 font-medium text-danger">
              {blockedCount} 项受阻
            </span>
          )}
          {constrainedCount > 0 && (
            <span className="rounded bg-warn/15 px-1.5 py-0.5 font-medium text-warn">
              {constrainedCount} 项受 PDB 约束
            </span>
          )}
        </div>
      </div>

      <ul className="space-y-1.5">
        {impacts.map((impact) => {
          const blocked = isPdbImpactBlocked(impact);
          return (
            <li
              key={`${impact.namespace}/${impact.name}`}
              data-pdb-status={blocked ? "blocked" : "constrained"}
              className={`rounded border px-2.5 py-2 ${blocked ? "kube-pdb-card-blocked" : "kube-pdb-card-constrained"}`}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-mono font-medium text-neutral-100">
                  {impact.namespace ? `${impact.namespace}/${impact.name}` : impact.name}
                </span>
                <span
                  className={`inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-semibold ${
                    blocked ? "bg-danger/20 text-danger" : "bg-warn/20 text-warn"
                  }`}
                >
                  {blocked ? (
                    <ShieldAlert size={11} aria-hidden="true" />
                  ) : (
                    <ShieldCheck size={11} aria-hidden="true" />
                  )}
                  {blocked ? "受阻" : "受 PDB 约束"}
                </span>
              </div>

              <dl className="mt-1.5 grid grid-cols-2 gap-x-4 gap-y-1 text-[11px] tabular-nums sm:grid-cols-4">
                <div>
                  <dt className="text-weak">允许中断</dt>
                  <dd
                    className={
                      impact.disruptionsAllowed <= 0
                        ? "font-semibold text-danger"
                        : "font-medium text-neutral-100"
                    }
                  >
                    {impact.disruptionsAllowed}
                  </dd>
                </div>
                <div>
                  <dt className="text-weak">健康 / 期望</dt>
                  <dd className="font-medium text-neutral-100">
                    {impact.currentHealthy} / {impact.desiredHealthy}
                  </dd>
                </div>
                <div>
                  <dt className="text-weak">预期总 Pod</dt>
                  <dd className="font-medium text-neutral-100">{impact.expectedPods}</dd>
                </div>
                <div>
                  <dt className="text-weak">本次涉及 Pod</dt>
                  <dd
                    className={
                      impact.matchedPods > impact.disruptionsAllowed
                        ? "font-semibold text-danger"
                        : "font-medium text-neutral-100"
                    }
                  >
                    {impact.matchedPods}
                  </dd>
                </div>
              </dl>

              {impact.reason && (
                <p className={`mt-1.5 break-words text-[11px] ${blocked ? "text-danger" : "text-warn"}`}>
                  {impact.reason}
                </p>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
