import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Shield } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useDialog } from "../../lib/useDialog";
import { ContainerTerminal } from "./KubernetesToolDock";

export function useEksRoleProfile(profile?: string) {
  const [role, setRole] = useState<string>();
  useEffect(() => {
    if (!profile) return;
    let active = true;
    void Promise.resolve()
      .then(() => ipc.kubeEksIsRole(profile))
      .then((result) => {
        if (active) setRole(result ? profile : undefined);
      })
      .catch(() => {
        if (active) setRole(undefined);
      });
    return () => {
      active = false;
    };
  }, [profile]);
  return !!profile && role === profile;
}

export function KubernetesEksRoleSession({
  profile,
  onClose,
  onAuthenticated,
  onBusy,
}: {
  profile: string;
  onClose: () => void;
  onAuthenticated: () => void;
  onBusy: (busy: boolean) => void;
}) {
  const title = useId();
  const [attempt, retry] = useState(0);
  const [phase, setPhase] = useState<"running" | "verifying" | "failed" | "canceling">("running");
  const [error, setError] = useState("");
  const mounted = useRef(false);
  const canceled = useRef(false);
  const start = useCallback((sid: string) => ipc.kubeEksOpenRole(profile, sid), [profile]);
  const ref = useDialog(() => void close(), phase === "verifying" || phase === "canceling");
  useEffect(() => {
    mounted.current = true;
    onBusy(true);
    return () => {
      mounted.current = false;
      onBusy(false);
    };
  }, [onBusy]);

  async function finish() {
    if (canceled.current) return;
    setPhase("verifying");
    try {
      await ipc.kubeEksConfirmRole(profile);
      if (mounted.current) onAuthenticated();
    } catch (reason) {
      if (mounted.current) {
        setError(String(reason));
        setPhase("failed");
      }
    }
  }

  async function close() {
    if (phase === "failed") {
      onClose();
      return;
    }
    if (phase !== "running") return;
    canceled.current = true;
    setPhase("canceling");
    try {
      await ipc.kubeCloudLoginCancel();
      if (mounted.current) onClose();
    } catch {
      if (mounted.current) {
        canceled.current = false;
        setError("未能结束 AWS CLI 会话，请重试。");
        setPhase("running");
      }
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 px-4 backdrop-blur-sm">
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-labelledby={title}
        tabIndex={-1}
        className="w-full max-w-2xl space-y-3 rounded-xl border border-edge bg-panel p-5 text-sm shadow-2xl"
      >
        <h2 id={title} className="flex items-center gap-2 text-base font-semibold">
          <Shield className="text-accent" size={16} aria-hidden="true" />
          验证 IAM 角色会话
        </h2>
        <p className="break-all text-xs text-weak">
          {profile} · AWS CLI 提示时，在终端输入设备动态码，然后按回车。
        </p>
        <div className="flex h-[min(280px,50vh)] min-h-0 flex-col overflow-hidden rounded border border-edge">
          <ContainerTerminal
            key={attempt}
            prefix="aws-role"
            start={start}
            onExit={() => void finish()}
            onStartError={() => {
              if (!canceled.current) setPhase("failed");
            }}
          />
        </div>
        {phase === "verifying" && (
          <p role="status" className="text-xs text-weak">
            正在核对 AWS 返回的角色身份…
          </p>
        )}
        {error && (
          <p role="alert" className="break-words text-xs text-danger">
            {error}
          </p>
        )}
        <div className="flex justify-end gap-2">
          <button
            type="button"
            className="toolbar-button"
            disabled={phase === "verifying" || phase === "canceling"}
            onClick={() => void close()}
          >
            {phase === "failed" ? "关闭" : phase === "canceling" ? "正在取消…" : "取消验证"}
          </button>
          {phase === "failed" && (
            <button
              type="button"
              className="toolbar-button border border-edge bg-raised"
              onClick={() => {
                canceled.current = false;
                setError("");
                setPhase("running");
                retry((value) => value + 1);
              }}
            >
              重试验证
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
