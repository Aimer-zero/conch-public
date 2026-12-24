import { useEffect, useState } from "react";
import { AlertTriangle, CheckCircle2, GitCompare, Loader2, Play, Server, XCircle } from "lucide-react";
import { opsEngineIpc, type CompareReport, type SystemInventoryReport } from "../../lib/opsEngineIpc";
import { useI18nStore } from "../../lib/i18n";
import { useToastStore } from "../../stores/toast";
import { errMsg } from "../../lib/error";

interface Props {
  inventory: SystemInventoryReport | null;
  initialHostIds?: number[];
  initialGroup?: string;
}

export function AiOpsCompareTab({ inventory, initialHostIds, initialGroup }: Props) {
  const t = useI18nStore((s) => s.t);
  const [selectedIds, setSelectedIds] = useState<number[]>(initialHostIds ?? []);
  const [customCmd, setCustomCmd] = useState("");
  const [running, setRunning] = useState(false);
  const [report, setReport] = useState<CompareReport | null>(null);

  useEffect(() => {
    if (initialHostIds && initialHostIds.length >= 2) {
      setSelectedIds(initialHostIds);
    } else if (initialGroup && inventory) {
      const grp = inventory.groups.find((g) => g.name === initialGroup);
      if (grp && grp.hosts.length >= 2) {
        setSelectedIds(grp.hosts.slice(0, 6).map((h) => h.id));
      }
    }
  }, [initialHostIds, initialGroup, inventory]);

  const toggleHost = (id: number) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : prev.length < 10 ? [...prev, id] : prev,
    );
  };

  const selectGroup = (groupName: string) => {
    const grp = inventory?.groups.find((g) => g.name === groupName);
    if (!grp) return;
    setSelectedIds(grp.hosts.slice(0, 10).map((h) => h.id));
  };

  const handleRun = async () => {
    if (selectedIds.length < 2) {
      useToastStore.getState().push("error", t("aiops.compareSelectTwo"));
      return;
    }
    setRunning(true);
    try {
      const res = await opsEngineIpc.compare({
        hostIds: selectedIds,
        command: customCmd.trim() || undefined,
      });
      setReport(res);
    } catch (e) {
      useToastStore.getState().push("error", errMsg(e));
    } finally {
      setRunning(false);
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-4">
      <div className="rounded-xl border border-edge bg-panel p-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <h2 className="flex items-center gap-2 text-sm font-medium text-neutral-100">
            <GitCompare size={15} className="text-neutral-300" />
            {t("aiops.compareTitle")}
          </h2>
          <button
            type="button"
            disabled={running || selectedIds.length < 2}
            onClick={() => void handleRun()}
            className="inline-flex items-center gap-1.5 rounded-lg border border-white/15 bg-white/[0.08] px-3 py-1.5 text-xs font-medium text-neutral-100 transition-colors hover:bg-white/[0.14] disabled:opacity-45"
          >
            {running ? <Loader2 size={13} className="animate-spin" /> : <Play size={13} />}
            <span>{running ? t("aiops.compareRunning") : t("aiops.compareRun")}</span>
          </button>
        </div>

        <div className="mt-3 space-y-2.5">
          {inventory && inventory.groups.length > 0 ? (
            inventory.groups.map((grp) => (
              <div key={grp.name} className="rounded-lg border border-edge/80 bg-bg/70 p-2.5">
                <div className="mb-2 flex items-center justify-between gap-2">
                  <span className="text-[11px] font-medium text-neutral-300">
                    {grp.name} ({grp.hosts.length})
                  </span>
                  {grp.hosts.length >= 2 && (
                    <button
                      type="button"
                      onClick={() => selectGroup(grp.name)}
                      className="rounded border border-edge px-2 py-0.5 text-[10px] text-weak transition-colors hover:border-white/20 hover:text-neutral-200"
                    >
                      {t("aiops.selectGroup")}
                    </button>
                  )}
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {grp.hosts.map((h) => {
                    const active = selectedIds.includes(h.id);
                    return (
                      <button
                        key={h.id}
                        type="button"
                        onClick={() => toggleHost(h.id)}
                        className={`inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-xs transition-colors ${
                          active
                            ? "border-white/30 bg-white/[0.12] text-white"
                            : "border-edge bg-panel text-neutral-300 hover:border-white/15 hover:text-white"
                        }`}
                      >
                        <Server size={11} className={h.connected ? "text-ok" : "text-weak"} />
                        <span>{h.alias}</span>
                        <span className="font-mono text-[10px] text-weak">{h.host}</span>
                        {h.env === "prod" && <span className="font-mono text-[9px] text-danger">PROD</span>}
                      </button>
                    );
                  })}
                </div>
              </div>
            ))
          ) : (
            <p className="text-xs text-weak">{t("aiops.noCompareHosts")}</p>
          )}

          <div className="flex items-center gap-2">
            <input
              type="text"
              value={customCmd}
              onChange={(e) => setCustomCmd(e.target.value)}
              placeholder={t("aiops.compareCustomCmd")}
              className="flex-1 rounded-lg border border-edge bg-bg px-3 py-1.5 font-mono text-xs text-neutral-100 placeholder:text-weak focus:border-white/25 focus:outline-none"
            />
          </div>
        </div>
      </div>

      {report && (
        <div className="rounded-xl border border-edge bg-panel">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge px-4 py-2.5">
            <div className="flex items-center gap-3 text-xs">
              <span className="font-medium text-neutral-100">
                {report.hosts.map((h) => h.key || h.alias).join(" vs ")}
              </span>
              <span className="font-mono text-[11px] text-weak">{report.elapsedMs}ms</span>
            </div>
            <div className="flex items-center gap-2 text-[11px]">
              {report.criticalDiffs > 0 && (
                <span className="inline-flex items-center gap-1 rounded border border-danger/30 bg-danger/10 px-2 py-0.5 text-danger">
                  <XCircle size={11} />
                  {report.criticalDiffs} {t("aiops.compareCriticalDiffs")}
                </span>
              )}
              {report.warningDiffs > 0 && (
                <span className="inline-flex items-center gap-1 rounded border border-warn/30 bg-warn/10 px-2 py-0.5 text-warn">
                  <AlertTriangle size={11} />
                  {report.warningDiffs} {t("aiops.compareWarnDiffs")}
                </span>
              )}
            </div>
          </div>

          <div className="overflow-x-auto">
            <table className="w-full border-collapse text-left text-xs">
              <thead>
                <tr className="border-b border-edge bg-bg/60 text-[11px] text-weak">
                  <th className="px-4 py-2 font-medium">{t("aiops.compareMetric")}</th>
                  {report.hosts.map((h) => (
                    <th key={h.hostId} className="px-3 py-2 font-medium text-neutral-200">
                      <div className="flex items-center gap-1.5">
                        <span className={`h-1.5 w-1.5 rounded-full ${h.reachable ? "bg-ok" : "bg-danger"}`} />
                        <span>{h.alias}</span>
                      </div>
                      <div className="font-mono text-[10px] font-normal text-weak">{h.host}</div>
                    </th>
                  ))}
                  <th className="px-4 py-2 font-medium">{t("aiops.compareJudgment")}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-edge/60">
                {report.rows.map((row, idx) => (
                  <tr
                    key={`${row.metric}-${idx}`}
                    className={
                      row.status === "critical"
                        ? "bg-danger/[0.04]"
                        : row.status === "diff"
                          ? "bg-warn/[0.03]"
                          : ""
                    }
                  >
                    <td className="px-4 py-2 font-medium text-neutral-200">{row.metric}</td>
                    {report.hosts.map((h) => (
                      <td
                        key={h.hostId}
                        className="max-w-[240px] break-words px-3 py-2 font-mono text-[11px] text-neutral-300"
                      >
                        {row.values[h.key ?? h.alias] ?? row.values[h.alias] ?? "-"}
                      </td>
                    ))}
                    <td className="px-4 py-2">
                      <span
                        className={`inline-flex items-center gap-1 text-[11px] ${
                          row.status === "critical"
                            ? "text-danger"
                            : row.status === "diff"
                              ? "text-warn"
                              : "text-ok"
                        }`}
                      >
                        {row.status === "critical" ? (
                          <XCircle size={12} />
                        ) : row.status === "diff" ? (
                          <AlertTriangle size={12} />
                        ) : (
                          <CheckCircle2 size={12} />
                        )}
                        <span>{row.judgment}</span>
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </div>
  );
}
