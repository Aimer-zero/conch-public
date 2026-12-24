import { useEffect, useRef, useState } from "react";
import { LogIn } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { AksCloud, KubeCloudProvider } from "../../lib/kube";

const labels = { aks: "登录 Azure", eks: "登录 AWS SSO", gke: "登录 Google Cloud" };

export function KubernetesCloudLogin({
  provider,
  profile,
  tenant,
  cloud,
  disabled,
  onBusy,
  onAuthenticated,
}: {
  provider: KubeCloudProvider | "aks";
  profile?: string;
  tenant?: string;
  cloud?: AksCloud;
  disabled: boolean;
  onBusy: (busy: boolean) => void;
  onAuthenticated: (tenantId?: string) => void;
}) {
  const mounted = useRef(false);
  const active = useRef<(() => void) | undefined>(undefined);
  const [pending, setPending] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [error, setError] = useState("");
  const [cancelled, setCancelled] = useState(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (active.current) {
        void ipc.kubeCloudLoginCancel().catch(console.error);
        active.current();
        active.current = undefined;
      }
    };
  }, []);
  useEffect(() => {
    setError("");
    setCancelled(false);
  }, [profile, tenant, cloud]);

  async function start() {
    if (active.current || disabled) return;
    active.current = () => onBusy(false);
    onBusy(true);
    setPending(true);
    setError("");
    setCancelled(false);
    try {
      const result = await ipc.kubeCloudLogin(provider, profile, tenant, cloud);
      if (!mounted.current) return;
      if (result.authenticated) onAuthenticated(result.tenantId);
      else setCancelled(true);
    } catch (reason) {
      if (mounted.current) setError(String(reason));
    } finally {
      active.current?.();
      active.current = undefined;
      if (mounted.current) {
        setPending(false);
        setCancelling(false);
      }
    }
  }

  async function cancel() {
    setCancelling(true);
    try {
      if (!(await ipc.kubeCloudLoginCancel()) && mounted.current) setCancelling(false);
    } catch {
      if (mounted.current) {
        setCancelling(false);
        setError("未能取消登录，请重试。");
      }
    }
  }

  return (
    <div className="flex flex-wrap items-center gap-2 text-xs">
      <button
        type="button"
        className="toolbar-button border border-edge bg-raised"
        disabled={disabled || pending || (provider === "eks" && !profile)}
        onClick={() => void start()}
      >
        <LogIn size={14} aria-hidden="true" />
        {labels[provider]}
      </button>
      {pending && (
        <button type="button" className="toolbar-button" disabled={cancelling} onClick={() => void cancel()}>
          取消登录
        </button>
      )}
      {pending && (
        <p role="status" className="basis-full text-weak">
          {cancelling ? "正在取消登录…" : "请在云厂商的授权窗口完成登录。"}
        </p>
      )}
      {cancelled && (
        <p role="status" className="basis-full text-weak">
          已取消登录。
        </p>
      )}
      {error && (
        <p role="alert" className="basis-full break-words text-danger">
          {error}
        </p>
      )}
    </div>
  );
}
