import { useI18n } from "../../lib/i18n";
import { useState } from "react";
import { CheckCircle2, Shield, X, XCircle } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubeScope } from "../../lib/kube";
import { KubeRbacInspector } from "./KubeRbacInspector";
import { Select } from "../Select";

const verbs = ["get", "list", "watch", "create", "update", "patch", "delete", "*"];
const resourcePresets: { label: string; resource: string; group: string }[] = [
  { label: "pods", resource: "pods", group: "" },
  { label: "pods/exec", resource: "pods/exec", group: "" },
  { label: "pods/log", resource: "pods/log", group: "" },
  { label: "secrets", resource: "secrets", group: "" },
  { label: "deployments (apps)", resource: "deployments", group: "apps" },
  { label: "nodes", resource: "nodes", group: "" },
  { label: "services", resource: "services", group: "" },
  { label: "persistentvolumeclaims", resource: "persistentvolumeclaims", group: "" },
];

export function KubernetesAccessCheck({
  scope,
  label,
  namespaces,
  onClose,
}: {
  scope: KubeScope;
  label: string;
  namespaces: string[];
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [tab, setTab] = useState<"can-i" | "matrix">("can-i");
  const [verb, setVerb] = useState("get");
  const [resource, setResource] = useState("pods");
  const [group, setGroup] = useState("");
  const [namespace, setNamespace] = useState(scope.namespace || "");
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [result, setResult] = useState<{
    allowed: boolean;
    denied: boolean;
    reason: string;
    evaluationError: string;
  }>();

  async function runCheck() {
    if (!resource.trim()) return;
    setBusy(true);
    setError("");
    try {
      const res = await ipc.kubeAccessReview(
        { ...scope, namespace },
        verb,
        resource.trim(),
        group.trim() || undefined,
        undefined,
        name.trim() || undefined,
      );
      setResult(res);
    } catch (reason) {
      setError(String(reason));
      setResult(undefined);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section aria-label="RBAC 权限自检" className="@container min-w-0 p-4 text-xs">
      <div className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-2 border-b border-edge pb-2 @min-[438px]:grid-cols-[minmax(0,1fr)_auto_auto]">
        <div className="flex min-w-0 items-center gap-2 font-medium">
          <Shield size={14} aria-hidden="true" />
          <h3 className="max-w-full truncate text-sm" title={label}>
            RBAC <span className="ml-2 font-normal text-weak">{label}</span>
          </h3>
        </div>
        <div
          className="ui-segmented col-span-full row-start-2 justify-self-start @min-[438px]:col-span-1 @min-[438px]:row-auto"
          role="tablist"
          aria-label="RBAC 工具切换"
        >
          <button
            type="button"
            role="tab"
            aria-selected={tab === "can-i"}
            onClick={() => setTab("can-i")}
            className="ui-segmented-item"
          >
            权限自检 (can-i)
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "matrix"}
            onClick={() => setTab("matrix")}
            className="ui-segmented-item"
          >
            有效权限矩阵
          </button>
        </div>
        <button type="button" className="ui-icon-btn" aria-label="关闭权限自检" onClick={onClose}>
          <X size={14} aria-hidden="true" />
        </button>
      </div>
      {tab === "matrix" ? (
        <div className="mt-3">
          <KubeRbacInspector scope={scope} label={label} namespaces={namespaces} embedded />
        </div>
      ) : (
        <>
          <div className="mt-2.5 flex flex-wrap gap-1.5">
            {resourcePresets.map((preset) => (
              <button
                key={preset.label}
                type="button"
                className="toolbar-button px-2 py-0.5 font-mono text-[11px]"
                onClick={() => {
                  setResource(preset.resource);
                  setGroup(preset.group);
                }}
              >
                {preset.label}
              </button>
            ))}
          </div>
          <div className="mt-3 grid gap-3 @min-[360px]:grid-cols-2 @min-[700px]:grid-cols-4">
            <label className="grid gap-1">
              <span>{t("kube.access.verb")}</span>
              <Select
                aria-label="权限动作"
                value={verb}
                options={verbs.map((v) => ({ value: v, label: v }))}
                onValueChange={setVerb}
              />
            </label>
            <label className="grid gap-1">
              <span>{t("kube.access.resource")}</span>
              <input
                aria-label="权限资源"
                className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5 font-mono"
                value={resource}
                onChange={(e) => setResource(e.target.value)}
                placeholder="pods 或 pods/exec"
              />
            </label>
            <label className="grid gap-1">
              <span>API Group</span>
              <input
                aria-label="API Group"
                className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5 font-mono"
                value={group}
                onChange={(e) => setGroup(e.target.value)}
                placeholder="留空表示核心组"
              />
            </label>
            <label className="grid gap-1">
              <span>命名空间</span>
              <Select
                aria-label="权限命名空间"
                value={namespace}
                options={[
                  { value: "", label: "集群级 / 全部" },
                  ...namespaces.map((ns) => ({ value: ns, label: ns })),
                ]}
                onValueChange={setNamespace}
              />
            </label>
          </div>
          <div className="mt-3 flex flex-wrap items-end gap-2">
            <label className="grid min-w-0 flex-1 basis-48 gap-1">
              <span>指定对象名（可选）</span>
              <input
                aria-label="对象名称"
                className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5 font-mono"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="留空检查整类资源"
              />
            </label>
            <button
              type="button"
              className="toolbar-button text-accent"
              disabled={busy || !resource.trim()}
              onClick={() => void runCheck()}
            >
              {busy ? "检查中…" : "检查权限"}
            </button>
          </div>
          {error && (
            <p role="alert" className="mt-2.5 break-words text-danger">
              {error}
            </p>
          )}
          {result && (
            <div
              role="status"
              className={`mt-3 flex items-start gap-2 rounded border p-2.5 ${result.allowed ? "border-ok/40 bg-ok/5 text-ok" : "border-danger/40 bg-danger/5 text-danger"}`}
            >
              {result.allowed ? (
                <CheckCircle2 size={15} className="mt-0.5 shrink-0" aria-hidden="true" />
              ) : (
                <XCircle size={15} className="mt-0.5 shrink-0" aria-hidden="true" />
              )}
              <div className="min-w-0 space-y-0.5">
                <p className="font-medium">{result.allowed ? "允许（Allowed）" : "拒绝（Denied）"}</p>
                {result.reason && <p className="break-words text-weak">{result.reason}</p>}
                {result.evaluationError && <p className="break-words text-warn">{result.evaluationError}</p>}
              </div>
            </div>
          )}
        </>
      )}
    </section>
  );
}
