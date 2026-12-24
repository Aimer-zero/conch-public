import { useCallback, useEffect, useState } from "react";
import { CheckCircle2, Copy, Network, Play, RefreshCw, ShieldAlert, ShieldCheck, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { KubeScope } from "../../lib/kube";
import {
  clusterOperationsIpc,
  type NetPolSimPodItem,
  type NetPolSimResult,
} from "../../lib/clusterOperationsIpc";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

interface KubeNetPolSimulatorProps {
  scope: KubeScope;
  clusterLabel: string;
  onClose: () => void;
}

export function KubeNetPolSimulator({ scope, clusterLabel, onClose }: KubeNetPolSimulatorProps) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [pods, setPods] = useState<NetPolSimPodItem[]>([]);
  const [loadingPods, setLoadingPods] = useState(true);
  const [sourceKind, setSourceKind] = useState<"pod" | "cidr">("pod");
  const [sourcePodKey, setSourcePodKey] = useState("");
  const [sourceIp, setSourceIp] = useState("203.0.113.10");
  const [destPodKey, setDestPodKey] = useState("");
  const [port, setPort] = useState("5432");
  const [protocol, setProtocol] = useState<"TCP" | "UDP" | "SCTP">("TCP");
  const [simulating, setSimulating] = useState(false);
  const [result, setResult] = useState<NetPolSimResult | null>(null);
  const [error, setError] = useState("");

  const loadPods = useCallback(async () => {
    setLoadingPods(true);
    setError("");
    try {
      const list = await clusterOperationsIpc.netpolSimListPods(scope);
      const safe = Array.isArray(list) ? list : [];
      setPods(safe);
      if (safe.length >= 1) {
        setSourcePodKey((prev) => prev || `${safe[0].namespace}/${safe[0].name}`);
        const second = safe[1] ?? safe[0];
        setDestPodKey((prev) => prev || `${second.namespace}/${second.name}`);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setLoadingPods(false);
    }
  }, [scope]);

  useEffect(() => {
    void loadPods();
  }, [loadPods]);

  const podOptions = pods.map((p) => ({
    value: `${p.namespace}/${p.name}`,
    label: `${p.namespace}/${p.name}${p.ip ? ` (${p.ip})` : ""}`,
  }));

  const handleSimulate = async () => {
    const [destNs, destPod] = destPodKey.split("/");
    const portNum = Number(port);
    if (!destNs || !destPod || !Number.isInteger(portNum) || portNum < 1 || portNum > 65535) {
      return;
    }
    const [srcNs, srcPod] = sourcePodKey.split("/");
    setSimulating(true);
    setError("");
    try {
      const res = await clusterOperationsIpc.netpolSimulate(scope, {
        sourceKind,
        ...(sourceKind === "pod"
          ? { sourceNamespace: srcNs, sourcePod: srcPod }
          : { sourceIp: sourceIp.trim() }),
        destNamespace: destNs,
        destPod,
        port: portNum,
        protocol,
      });
      setResult(res);
    } catch (err) {
      setError(String(err));
    } finally {
      setSimulating(false);
    }
  };

  const verdictStyle = (verdict: string) => {
    if (verdict === "ALLOW") {
      return { label: t("netpolSim.verdictAllow"), cls: "border-ok/40 bg-ok/12 text-ok", Icon: ShieldCheck };
    }
    const label =
      verdict === "DENY_EGRESS"
        ? t("netpolSim.verdictDenyEgress")
        : verdict === "DENY_INGRESS"
          ? t("netpolSim.verdictDenyIngress")
          : t("netpolSim.verdictDenyBoth");
    return { label, cls: "border-danger/40 bg-danger/12 text-danger", Icon: ShieldAlert };
  };

  return (
    <section
      aria-label={t("netpolSim.title")}
      className="flex min-h-0 flex-1 flex-col gap-3 p-4 text-xs text-neutral-200"
    >
      <header className="flex items-center justify-between gap-2 border-b border-edge pb-3">
        <div className="flex min-w-0 items-center gap-2">
          <Network size={16} className="shrink-0 text-neutral-200" aria-hidden="true" />
          <h2 className="shrink-0 text-sm font-semibold text-neutral-100">{t("netpolSim.title")}</h2>
          <span className="truncate text-weak" title={clusterLabel}>
            {clusterLabel}
          </span>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            disabled={loadingPods}
            onClick={() => void loadPods()}
            className="ui-btn ui-btn-secondary"
          >
            <RefreshCw size={12} className={loadingPods ? "animate-spin" : ""} aria-hidden="true" />
            {t("common.refresh")}
          </button>
          <button type="button" aria-label={t("common.close")} onClick={onClose} className="ui-icon-btn">
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </header>

      {/* Simulation Controls */}
      <div className="kube-network-form grid gap-3 border-b border-edge pb-4">
        <div className="min-w-0">
          <span className="mb-1 block text-[10.5px] text-weak">{t("netpolSim.sourceType")}</span>
          <Select
            aria-label={t("netpolSim.sourceType")}
            value={sourceKind}
            onValueChange={(v) => setSourceKind(v as "pod" | "cidr")}
            options={[
              { value: "pod", label: t("netpolSim.sourcePod") },
              { value: "cidr", label: t("netpolSim.sourceCidr") },
            ]}
          />
        </div>

        <div className="min-w-0">
          <span className="mb-1 block text-[10.5px] text-weak">{t("netpolSim.sourceLabel")}</span>
          {sourceKind === "pod" ? (
            <Select
              aria-label={t("netpolSim.sourceLabel")}
              value={sourcePodKey}
              onValueChange={setSourcePodKey}
              options={podOptions.length ? podOptions : [{ value: "", label: "—" }]}
            />
          ) : (
            <input
              type="text"
              aria-label={t("netpolSim.sourceLabel")}
              value={sourceIp}
              onChange={(e) => setSourceIp(e.target.value)}
              placeholder={t("netpolSim.sourceIpPlaceholder")}
              className="w-full rounded border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100 outline-none focus:border-neutral-500"
            />
          )}
        </div>

        <div className="min-w-0">
          <span className="mb-1 block text-[10.5px] text-weak">{t("netpolSim.destLabel")}</span>
          <Select
            aria-label={t("netpolSim.destLabel")}
            value={destPodKey}
            onValueChange={setDestPodKey}
            options={podOptions.length ? podOptions : [{ value: "", label: "—" }]}
          />
        </div>

        <label className="min-w-0">
          <span className="mb-1 block text-[10.5px] text-weak">{t("netpolSim.portLabel")}</span>
          <input
            type="number"
            min={1}
            max={65535}
            value={port}
            onChange={(e) => setPort(e.target.value)}
            className="w-full rounded border border-edge bg-bg px-2.5 py-1.5 font-mono text-xs text-neutral-100 outline-none focus:border-neutral-500"
          />
        </label>

        <div className="min-w-0">
          <span className="mb-1 block text-[10.5px] text-weak">{t("netpolSim.protocolLabel")}</span>
          <Select
            aria-label={t("netpolSim.protocolLabel")}
            value={protocol}
            onValueChange={(v) => setProtocol(v as "TCP" | "UDP" | "SCTP")}
            options={[
              { value: "TCP", label: "TCP" },
              { value: "UDP", label: "UDP" },
              { value: "SCTP", label: "SCTP" },
            ]}
          />
        </div>

        <div className="flex items-end">
          <button
            type="button"
            disabled={simulating || !destPodKey}
            onClick={() => void handleSimulate()}
            className="inline-flex h-8 items-center gap-1.5 rounded-md border border-neutral-300/20 bg-neutral-100 px-3 text-xs font-semibold text-neutral-950 hover:bg-white disabled:opacity-40"
          >
            <Play size={12} aria-hidden="true" />
            {simulating ? t("netpolSim.running") : t("netpolSim.runBtn")}
          </button>
        </div>
      </div>

      {error && (
        <div role="alert" className="rounded-lg border border-danger/35 bg-danger/10 px-3 py-2 text-danger">
          {error}
        </div>
      )}

      {result &&
        (() => {
          const vs = verdictStyle(result.verdict);
          const VIcon = vs.Icon;
          return (
            <div className="min-h-0 flex-1 space-y-3 overflow-auto">
              {/* Verdict Banner */}
              <div
                className={`flex flex-wrap items-center justify-between gap-3 rounded-lg border px-4 py-3 ${vs.cls}`}
              >
                <div className="flex items-center gap-2.5">
                  <VIcon size={18} aria-hidden="true" />
                  <div>
                    <div className="font-mono text-sm font-bold">{vs.label}</div>
                    <div className="text-[11px] opacity-90">{result.summary}</div>
                  </div>
                </div>
                <div className="flex flex-wrap gap-2 font-mono text-[10.5px]">
                  <span className="rounded border border-current/30 bg-bg/60 px-2 py-0.5">
                    Egress: {result.egressIsolated ? t("netpolSim.isolated") : t("netpolSim.unisolated")}
                  </span>
                  <span className="rounded border border-current/30 bg-bg/60 px-2 py-0.5">
                    Ingress: {result.ingressIsolated ? t("netpolSim.isolated") : t("netpolSim.unisolated")}
                  </span>
                </div>
              </div>

              {/* Matched Policies */}
              <div className="rounded-lg border border-edge bg-panel p-3">
                <h3 className="mb-2 text-xs font-semibold text-neutral-100">
                  {t("netpolSim.matchedPolicies")} ({result.policies.length})
                </h3>
                {result.policies.length === 0 ? (
                  <p className="text-[11px] text-weak">{t("netpolSim.noPolicies")}</p>
                ) : (
                  <div className="divide-y divide-edge rounded border border-edge bg-bg">
                    {result.policies.map((p, idx) => (
                      <div
                        key={`${p.namespace}/${p.name}/${p.direction}/${idx}`}
                        className="flex flex-wrap items-center justify-between gap-2 px-3 py-2"
                      >
                        <div className="min-w-0">
                          <div className="flex items-center gap-2 font-mono text-xs">
                            <span
                              className={`rounded border px-1.5 py-0.5 text-[10px] uppercase ${
                                p.effect === "allow"
                                  ? "border-ok/40 bg-ok/10 text-ok"
                                  : "border-danger/40 bg-danger/10 text-danger"
                              }`}
                            >
                              {p.direction} · {p.effect}
                            </span>
                            <span className="font-medium text-neutral-100">
                              {p.namespace}/{p.name}
                            </span>
                          </div>
                          <p className="mt-0.5 text-[11px] text-weak">{p.reason}</p>
                        </div>
                        {p.effect === "allow" && (
                          <CheckCircle2 size={13} className="shrink-0 text-ok" aria-hidden="true" />
                        )}
                      </div>
                    ))}
                  </div>
                )}
              </div>

              {/* Auto-generated Allow YAML when blocked */}
              {result.suggestedAllowYaml && (
                <div className="rounded-lg border border-edge bg-panel p-3">
                  <div className="mb-2 flex items-center justify-between gap-2">
                    <h3 className="text-xs font-semibold text-neutral-100">{t("netpolSim.suggestedYaml")}</h3>
                    <button
                      type="button"
                      onClick={() => {
                        void navigator.clipboard?.writeText(result.suggestedAllowYaml ?? "");
                        pushToast("success", t("netpolSim.copyYaml"));
                      }}
                      className="toolbar-button border border-edge text-neutral-200 hover:bg-raised"
                    >
                      <Copy size={11} aria-hidden="true" />
                      {t("netpolSim.copyYaml")}
                    </button>
                  </div>
                  <pre className="overflow-x-auto rounded border border-edge bg-bg p-3 font-mono text-[11px] leading-5 text-neutral-200">
                    {result.suggestedAllowYaml}
                  </pre>
                </div>
              )}
            </div>
          );
        })()}
    </section>
  );
}
