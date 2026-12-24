import { useEffect, useState } from "react";
import { AlertTriangle, CheckCircle2, Code2, Play, ShieldAlert } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import type {
  KubeCelDryRunResult,
  KubeCelLintDiagnostic,
  KubeCelPolicyInspection,
  KubeScope,
} from "../../lib/kube";

const SAMPLE_DRY_RUN_YAML = `apiVersion: v1
kind: Pod
metadata:
  name: cel-dryrun-probe
spec:
  containers:
    - name: app
      image: nginx:1.27-alpine
      securityContext:
        runAsNonRoot: true`;

export function KubernetesCelInspector({
  scope,
  policyName,
  mutating = false,
}: {
  scope: KubeScope;
  policyName: string;
  mutating?: boolean;
}) {
  const { t } = useI18n();
  const [data, setData] = useState<KubeCelPolicyInspection | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [yamlDraft, setYamlDraft] = useState(SAMPLE_DRY_RUN_YAML);
  const [dryRunning, setDryRunning] = useState(false);
  const [dryRunResult, setDryRunResult] = useState<KubeCelDryRunResult | null>(null);
  const [dryRunError, setDryRunError] = useState("");

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    setData(null);
    if (typeof ipc.kubeCelInspectPolicy !== "function") {
      setLoading(false);
      return;
    }
    void ipc
      .kubeCelInspectPolicy(scope, policyName, mutating)
      .then((res) => {
        if (active) setData(res);
      })
      .catch((reason) => {
        if (active) setError(String(reason));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [scope, policyName, mutating]);

  const runDryRun = async () => {
    if (dryRunning || !yamlDraft.trim() || typeof ipc.kubeCelDryRunYaml !== "function") return;
    setDryRunning(true);
    setDryRunError("");
    setDryRunResult(null);
    try {
      const res = await ipc.kubeCelDryRunYaml(scope, yamlDraft, scope.namespace || "default");
      setDryRunResult(res);
    } catch (reason) {
      setDryRunError(String(reason));
    } finally {
      setDryRunning(false);
    }
  };

  const renderDiagnostics = (diags?: KubeCelLintDiagnostic[]) =>
    (diags?.length ?? 0) > 0 && (
      <div className="mt-1.5 space-y-1">
        {(diags ?? []).map((d, i) => (
          <div
            key={i}
            className={`flex items-start gap-1.5 rounded border px-2 py-1 text-[10px] ${
              d.severity === "error"
                ? "border-danger/35 bg-danger/10 text-danger"
                : "border-warn/35 bg-warn/10 text-warn"
            }`}
          >
            {d.severity === "error" ? (
              <ShieldAlert size={11} className="mt-0.5 shrink-0" aria-hidden="true" />
            ) : (
              <AlertTriangle size={11} className="mt-0.5 shrink-0" aria-hidden="true" />
            )}
            <span>{d.message}</span>
          </div>
        ))}
      </div>
    );

  return (
    <div className="space-y-3 border-t border-edge pt-3 text-xs">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 font-semibold text-neutral-100">
          <Code2 size={14} className="text-accent" aria-hidden="true" />
          <span>{t("kube.cel.title")}</span>
        </div>
        {data &&
          (data.errorCount === 0 && data.warningCount === 0 ? (
            <span className="inline-flex items-center gap-1 rounded border border-ok/35 bg-ok/10 px-1.5 py-0.5 text-[10px] font-medium text-ok">
              <CheckCircle2 size={10} aria-hidden="true" />
              {t("kube.cel.lintOk")}
            </span>
          ) : (
            <span className="rounded border border-warn/35 bg-warn/10 px-1.5 py-0.5 font-mono text-[10px] text-warn">
              {t("kube.cel.lintIssues", { errors: data.errorCount, warnings: data.warningCount })}
            </span>
          ))}
      </div>

      {loading && <p className="text-[11px] text-weak">{t("kube.cel.loading")}</p>}
      {error && (
        <p
          role="alert"
          className="rounded border border-danger/35 bg-danger/10 px-2.5 py-1.5 text-[11px] text-danger"
        >
          {error}
        </p>
      )}

      {data && (
        <div className="space-y-3">
          <div className="flex flex-wrap gap-2 text-[11px]">
            <span className="rounded border border-edge bg-bg px-2 py-0.5 text-neutral-300">
              {t("kube.cel.failurePolicy")}: <strong className="font-mono">{data.failurePolicy}</strong>
            </span>
            {data.paramKind && (
              <span className="rounded border border-edge bg-bg px-2 py-0.5 text-neutral-300">
                {t("kube.cel.paramKind")}: <strong className="font-mono">{data.paramKind}</strong>
              </span>
            )}
          </div>

          {(data.resourceRules ?? []).length > 0 && (
            <div className="space-y-1">
              <div className="text-[11px] font-medium text-weak">{t("kube.cel.rules")}</div>
              <div className="flex flex-wrap gap-1.5">
                {(data.resourceRules ?? []).map((rule) => (
                  <code
                    key={rule}
                    className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300"
                  >
                    {rule}
                  </code>
                ))}
              </div>
            </div>
          )}

          {(data.variables ?? []).length > 0 && (
            <div className="space-y-1.5">
              <div className="text-[11px] font-medium text-weak">{t("kube.cel.variables")}</div>
              {(data.variables ?? []).map((v) => (
                <div key={v.name} className="rounded-md border border-edge bg-bg p-2">
                  <div className="flex items-center justify-between gap-2">
                    <code className="font-mono text-[11px] font-semibold text-accent">
                      variables.{v.name}
                    </code>
                    <div className="flex flex-wrap gap-1">
                      {(v.referencedRoots ?? []).map((root) => (
                        <span
                          key={root}
                          className="rounded border border-edge bg-panel px-1 py-0.5 font-mono text-[9px] text-weak"
                        >
                          {root}
                        </span>
                      ))}
                    </div>
                  </div>
                  <pre className="mt-1 overflow-x-auto font-mono text-[11px] text-neutral-200">
                    {v.expression}
                  </pre>
                  {renderDiagnostics(v.diagnostics)}
                </div>
              ))}
            </div>
          )}

          {(data.matchConditions ?? []).length > 0 && (
            <div className="space-y-1.5">
              <div className="text-[11px] font-medium text-weak">{t("kube.cel.matchConditions")}</div>
              {(data.matchConditions ?? []).map((mc) => (
                <div key={mc.name} className="rounded-md border border-edge bg-bg p-2">
                  <code className="font-mono text-[11px] font-medium text-neutral-200">{mc.name}</code>
                  <pre className="mt-1 overflow-x-auto font-mono text-[11px] text-neutral-300">
                    {mc.expression}
                  </pre>
                  {renderDiagnostics(mc.diagnostics)}
                </div>
              ))}
            </div>
          )}

          {(data.validations ?? []).length > 0 && (
            <div className="space-y-1.5">
              <div className="text-[11px] font-medium text-weak">{t("kube.cel.validations")}</div>
              {(data.validations ?? []).map((val, idx) => (
                <div key={idx} className="rounded-md border border-edge bg-bg p-2.5">
                  <div className="flex flex-wrap items-center justify-between gap-1.5">
                    <span className="font-mono text-[10px] text-weak">
                      #{idx + 1} {val.reason || "Invalid"}
                    </span>
                    <div className="flex flex-wrap gap-1">
                      {(val.referencedRoots ?? []).map((root) => (
                        <span
                          key={root}
                          className="rounded border border-edge bg-panel px-1 py-0.5 font-mono text-[9px] text-weak"
                        >
                          {root}
                        </span>
                      ))}
                    </div>
                  </div>
                  <pre className="mt-1 overflow-x-auto font-mono text-[11px] leading-5 text-neutral-100">
                    {val.expression}
                  </pre>
                  {val.message && <p className="mt-1 text-[11px] text-weak">{val.message}</p>}
                  {renderDiagnostics(val.diagnostics)}
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Server-side Admission Dry-Run */}
      <div className="space-y-2 rounded-lg border border-edge bg-panel/70 p-2.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-semibold text-neutral-100">{t("kube.cel.dryRunTitle")}</span>
          <button
            type="button"
            disabled={dryRunning || !yamlDraft.trim()}
            onClick={() => void runDryRun()}
            className="ui-btn ui-btn-secondary"
          >
            <Play size={11} aria-hidden="true" />
            {dryRunning ? t("kube.cel.dryRunRunning") : t("kube.cel.dryRunRun")}
          </button>
        </div>
        <p className="text-[10px] text-weak">{t("kube.cel.dryRunHint")}</p>
        <textarea
          rows={6}
          value={yamlDraft}
          onChange={(e) => setYamlDraft(e.currentTarget.value)}
          aria-label={t("kube.cel.dryRunTitle")}
          className="conch-input-glass w-full rounded-md p-2 font-mono text-[11px] leading-4 text-neutral-200"
        />
        {dryRunError && (
          <p role="alert" className="text-[11px] text-danger">
            {dryRunError}
          </p>
        )}
        {dryRunResult && (
          <div
            role="status"
            className={`rounded-md border px-2.5 py-2 text-[11px] ${
              dryRunResult.admitted
                ? "border-ok/35 bg-ok/10 text-ok"
                : "border-danger/35 bg-danger/10 text-danger"
            }`}
          >
            <div className="font-semibold">
              {dryRunResult.admitted ? t("kube.cel.admitted") : t("kube.cel.rejected")} · {dryRunResult.kind}/
              {dryRunResult.name}
            </div>
            <p className="mt-1 whitespace-pre-wrap break-words font-mono text-[10px] opacity-90">
              {dryRunResult.message}
            </p>
          </div>
        )}
      </div>
    </div>
  );
}
