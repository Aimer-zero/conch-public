import { useState } from "react";
import { createPortal } from "react-dom";
import { ipc } from "../../lib/ipc";
import type { KubeScope } from "../../lib/kube";
import { useDialog } from "../../lib/useDialog";
import { useKubernetesYamlGuard } from "../../lib/useKubernetesYamlGuard";
import { Select, type SelectOption } from "../Select";
import { KubeYamlCodeEditor } from "./KubeYamlCodeEditor";

const example = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: example\ndata:\n  key: value";

const YAML_TEMPLATES: { id: string; label: string; yaml: string }[] = [
  {
    id: "configmap",
    label: "ConfigMap",
    yaml: `apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: app-config\ndata:\n  LOG_LEVEL: info\n  APP_ENV: staging\n`,
  },
  {
    id: "deployment",
    label: "Deployment",
    yaml: `apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: web-app\nspec:\n  replicas: 2\n  selector:\n    matchLabels:\n      app: web-app\n  template:\n    metadata:\n      labels:\n        app: web-app\n    spec:\n      containers:\n        - name: web\n          image: nginx:1.27-alpine\n          ports:\n            - containerPort: 80\n          resources:\n            requests:\n              cpu: 50m\n              memory: 64Mi\n            limits:\n              cpu: 200m\n              memory: 128Mi\n`,
  },
  {
    id: "service",
    label: "Service (ClusterIP)",
    yaml: `apiVersion: v1\nkind: Service\nmetadata:\n  name: web-app\nspec:\n  selector:\n    app: web-app\n  ports:\n    - name: http\n      port: 80\n      targetPort: 80\n`,
  },
  {
    id: "multidoc",
    label: "Deployment + Service (--- 多文档)",
    yaml: `apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: demo-api\nspec:\n  replicas: 1\n  selector:\n    matchLabels:\n      app: demo-api\n  template:\n    metadata:\n      labels:\n        app: demo-api\n    spec:\n      containers:\n        - name: api\n          image: nginx:1.27-alpine\n          ports:\n            - containerPort: 80\n---\napiVersion: v1\nkind: Service\nmetadata:\n  name: demo-api\nspec:\n  selector:\n    app: demo-api\n  ports:\n    - port: 80\n      targetPort: 80\n`,
  },
  {
    id: "cronjob",
    label: "CronJob",
    yaml: `apiVersion: batch/v1\nkind: CronJob\nmetadata:\n  name: nightly-check\nspec:\n  schedule: "0 2 * * *"\n  jobTemplate:\n    spec:\n      template:\n        spec:\n          restartPolicy: OnFailure\n          containers:\n            - name: check\n              image: busybox:1.36\n              command: ["sh", "-c", "date; echo ok"]\n`,
  },
];

type Preview = Awaited<ReturnType<typeof ipc.kubeCreatePreview>> & {
  count?: number;
  items?: { kind: string; name: string; namespace: string }[];
};

export function KubernetesCreateResource({
  scope,
  namespaces,
  cluster,
  unavailable,
  initialDraft = "",
  notice,
  onClose,
  onCreated,
}: {
  scope: KubeScope;
  namespaces: SelectOption[];
  cluster: string;
  unavailable: boolean;
  initialDraft?: string;
  notice?: string;
  onClose: () => void;
  onCreated: () => void;
}) {
  const [namespace, setNamespace] = useState(scope.namespace);
  const [draft, setDraft] = useState(initialDraft);
  const [preview, setPreview] = useState<Preview>();
  const [created, setCreated] = useState<Preview>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [discard, setDiscard] = useState(false);
  const guard = useKubernetesYamlGuard(!created);
  const detail = created ?? preview;
  function close() {
    if (pending) return;
    if (created || !draft.trim()) onClose();
    else setDiscard(true);
  }
  const dialog = useDialog(close, pending);
  async function submit() {
    if (pending || unavailable || !guard.ready) return;
    setPending(true);
    setError("");
    try {
      if (preview) setCreated(await ipc.kubeCreateCommit(preview.id));
      else setPreview(await ipc.kubeCreatePreview({ ...scope, namespace }, draft));
    } catch (reason) {
      setError(String(reason));
      setPreview(undefined);
    } finally {
      setPending(false);
    }
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="从 YAML 创建资源"
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="border-b border-edge px-4 py-3">
          <h2 className="text-sm font-semibold">从 YAML 创建资源</h2>
          <p className="mt-1 truncate text-weak" title={cluster}>
            {cluster}
          </p>
        </header>
        <div className="min-h-0 space-y-3 overflow-auto p-4">
          {notice && !created && <p className="text-warn">{notice}</p>}
          {error && (
            <p role="alert" className="whitespace-pre-wrap break-words text-danger">
              {error}
            </p>
          )}
          {guard.error && (
            <p role="alert" className="text-danger">
              {guard.error}
            </p>
          )}
          {unavailable && (
            <p role="status" className="text-warn">
              集群连接已变化。可复制 YAML，重新连接后再创建。
            </p>
          )}
          {pending && (
            <p role="status" className="text-weak">
              正在{preview ? "创建" : "服务端校验"}…
            </p>
          )}
          {discard ? (
            <p className="text-warn">YAML 草稿尚未提交。</p>
          ) : detail && !unavailable ? (
            <>
              <h3 className="font-semibold">
                {created ? "资源已创建" : "服务端预览通过"}
                {detail.count && detail.count > 1 ? `（共 ${detail.count} 项）` : ""}
              </h3>
              {detail.items && detail.items.length > 1 ? (
                <ul role="status" className="space-y-1 font-mono text-[11px]">
                  {detail.items.map((item, idx) => (
                    <li key={`${item.kind}-${item.namespace}-${item.name}-${idx}`} className="break-all">
                      {item.kind} · {item.namespace || "集群范围"} / {item.name}
                    </li>
                  ))}
                </ul>
              ) : (
                <p role="status" className="break-all">
                  {detail.kind} · {detail.namespace || "集群范围"} / {detail.name}
                </p>
              )}
              {!created && (
                <pre
                  className="max-h-[38vh] overflow-auto rounded border border-edge bg-bg p-3 font-mono"
                  tabIndex={0}
                >
                  {draft}
                </pre>
              )}
            </>
          ) : (
            <>
              <div className="grid gap-2 sm:grid-cols-2">
                <div className="grid min-w-0 gap-1">
                  <span className="text-weak">目标作用域</span>
                  <Select
                    aria-label="创建目标作用域"
                    searchLabel="搜索命名空间"
                    value={namespace}
                    className="w-full"
                    options={[{ value: "", label: "集群范围" }, ...namespaces]}
                    disabled={pending || unavailable}
                    onValueChange={setNamespace}
                  />
                </div>
                <div className="grid min-w-0 gap-1">
                  <span className="text-weak">模板</span>
                  <Select
                    aria-label="YAML 模板"
                    value=""
                    valueLabel="插入常用 YAML 模板…"
                    className="w-full"
                    options={YAML_TEMPLATES.map((tpl) => ({ value: tpl.id, label: tpl.label }))}
                    disabled={pending || unavailable}
                    onValueChange={(id) => {
                      const tpl = YAML_TEMPLATES.find((item) => item.id === id);
                      if (tpl) setDraft(tpl.yaml);
                    }}
                  />
                </div>
              </div>
              <KubeYamlCodeEditor
                ariaLabel="新资源 YAML"
                kubeScope={scope}
                value={draft}
                placeholder={example}
                heightClass="h-[48vh]"
                readOnly={!guard.ready || pending || unavailable}
                onChange={setDraft}
              />
            </>
          )}
        </div>
        <footer className="flex justify-end gap-2 border-t border-edge bg-sidebar px-4 py-2">
          {created ? (
            <button className="toolbar-button" onClick={onCreated}>
              完成并刷新
            </button>
          ) : discard ? (
            <>
              <button className="toolbar-button" onClick={() => setDiscard(false)}>
                继续编辑
              </button>
              <button className="toolbar-button text-danger" onClick={onClose}>
                放弃草稿
              </button>
            </>
          ) : (
            <>
              <button className="toolbar-button" disabled={pending} onClick={close}>
                取消
              </button>
              {preview && (
                <button className="toolbar-button" disabled={pending} onClick={() => setPreview(undefined)}>
                  返回编辑
                </button>
              )}
              <button
                className="toolbar-button bg-accent/15 text-accent"
                disabled={pending || unavailable || !guard.ready || !draft.trim()}
                onClick={() => void submit()}
              >
                {preview ? "确认创建" : "预览创建"}
              </button>
            </>
          )}
        </footer>
      </div>
    </div>,
    document.body,
  );
}
