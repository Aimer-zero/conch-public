import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Shield } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { aksCloudNames, type AksCloud, type AksPrincipalIdentity } from "../../lib/kube";
import { useDialog } from "../../lib/useDialog";
import { ContainerTerminal } from "./KubernetesToolDock";

export const tenantGuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function KubernetesAksPrincipalSetup({
  cloud,
  initial,
  onClose,
  onAuthenticated,
  onBusy,
}: {
  cloud: AksCloud;
  initial?: AksPrincipalIdentity;
  onClose: () => void;
  onAuthenticated: (identity: AksPrincipalIdentity, scope: string) => void;
  onBusy: (busy: boolean) => void;
}) {
  const id = useId();
  const [tenant, setTenant] = useState(initial?.tenantId ?? "");
  const [client, setClient] = useState(initial?.clientId ?? "");
  const [phase, setPhase] = useState<"form" | "terminal" | "checking" | "canceling">("form");
  const [error, setError] = useState("");
  const mounted = useRef(false);
  const canceled = useRef(false);
  const tenantId = tenant.trim().toLowerCase();
  const clientId = client.trim().toLowerCase();
  const valid = tenantGuid.test(tenantId) && tenantGuid.test(clientId);
  const start = useCallback(
    (sid: string) => ipc.aksOpenPrincipal(cloud, { tenantId, clientId }, sid),
    [cloud, tenantId, clientId],
  );
  const locked = phase === "checking" || phase === "canceling";
  const ref = useDialog(() => void close(), locked);

  useEffect(() => {
    mounted.current = true;
    onBusy(true);
    return () => {
      mounted.current = false;
      onBusy(false);
    };
  }, [onBusy]);

  async function confirm() {
    if (!valid || canceled.current) return;
    const identity = { tenantId, clientId };
    setPhase("checking");
    setError("");
    try {
      const scope = await ipc.aksConfirmPrincipal(cloud, identity);
      if (mounted.current) onAuthenticated(identity, scope);
    } catch (reason) {
      if (mounted.current) {
        setError(String(reason));
        setPhase("form");
      }
    }
  }

  async function close() {
    if (phase === "form") {
      onClose();
      return;
    }
    if (phase !== "terminal") return;
    canceled.current = true;
    setPhase("canceling");
    try {
      await ipc.kubeCloudLoginCancel();
      if (mounted.current) onClose();
    } catch {
      if (mounted.current) {
        canceled.current = false;
        setPhase("form");
        setError("未能结束 Azure CLI 会话，请重试。");
      }
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 px-4 backdrop-blur-sm">
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-labelledby={id}
        tabIndex={-1}
        className="w-full max-w-2xl space-y-3 rounded-xl border border-edge bg-panel p-5 text-sm shadow-2xl"
      >
        <h2 id={id} className="flex items-center gap-2 text-base font-semibold">
          <Shield className="text-accent" size={16} aria-hidden="true" />
          Azure 服务主体登录
        </h2>
        <p className="text-xs text-weak">{aksCloudNames[cloud]} · 使用客户端密钥</p>
        {phase === "form" && (
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="space-y-1.5 text-xs text-weak">
              租户 ID
              <input
                className="block w-full rounded border border-edge bg-raised px-2 py-1.5 text-neutral-100"
                value={tenant}
                autoCapitalize="none"
                spellCheck={false}
                aria-invalid={!!tenantId && !tenantGuid.test(tenantId)}
                onChange={(event) => setTenant(event.target.value)}
              />
            </label>
            <label className="space-y-1.5 text-xs text-weak">
              应用程序 ID
              <input
                className="block w-full rounded border border-edge bg-raised px-2 py-1.5 text-neutral-100"
                value={client}
                autoCapitalize="none"
                spellCheck={false}
                aria-invalid={!!clientId && !tenantGuid.test(clientId)}
                onChange={(event) => setClient(event.target.value)}
              />
            </label>
          </div>
        )}
        {(phase === "terminal" || phase === "canceling") && (
          <>
            <p className="text-xs text-weak">等 Azure CLI 显示密码提示后，输入客户端密钥并按回车。</p>
            <div className="flex h-[min(200px,40vh)] min-h-0 flex-col overflow-hidden rounded border border-edge">
              <ContainerTerminal
                prefix="azure-sp"
                start={start}
                onExit={(code) => {
                  if (canceled.current) return;
                  if (code === 0) void confirm();
                  else {
                    setPhase("form");
                    setError("Azure CLI 登录未成功结束。请核对客户端密钥、租户和应用程序 ID。");
                  }
                }}
                onStartError={(reason) => {
                  if (!canceled.current) {
                    setPhase("form");
                    setError(reason);
                  }
                }}
              />
            </div>
          </>
        )}
        {phase === "checking" && (
          <p role="status" className="text-xs text-weak">
            正在核对服务主体及其订阅权限…
          </p>
        )}
        {error && (
          <p role="alert" className="break-words text-xs text-danger">
            {error}
          </p>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <button type="button" className="toolbar-button" disabled={locked} onClick={() => void close()}>
            {phase === "canceling" ? "正在取消…" : "取消"}
          </button>
          {phase === "form" && (
            <>
              <button
                type="button"
                className="toolbar-button border border-edge bg-raised"
                disabled={!valid}
                onClick={() => void confirm()}
              >
                使用已登录会话
              </button>
              <button
                type="button"
                className="toolbar-button border border-accent/50 bg-accent/10 text-accent"
                disabled={!valid}
                onClick={() => {
                  canceled.current = false;
                  setError("");
                  setPhase("terminal");
                }}
              >
                输入客户端密钥
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
