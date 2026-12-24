import { useCallback, useEffect, useRef, useState } from "react";
import { ArrowLeft, TerminalSquare } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { ContainerTerminal } from "./KubernetesToolDock";

export function KubernetesEksProfileSetup({
  onClose,
  onConfigured,
  onBusy,
}: {
  onClose: () => void;
  onConfigured: (profile: string) => void;
  onBusy: (busy: boolean) => void;
}) {
  const [name, setName] = useState("");
  const [target, setTarget] = useState("");
  const [phase, setPhase] = useState<"form" | "running" | "verifying" | "canceling" | "failed">("form");
  const [error, setError] = useState("");
  const mounted = useRef(false);
  const cancelRequested = useRef(false);
  const start = useCallback((sid: string) => ipc.kubeEksOpenSso(target, sid), [target]);
  const locked = phase === "running" || phase === "verifying" || phase === "canceling";
  const valid = /^[a-z0-9][a-z0-9_.-]{0,127}$/i.test(name.trim());
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => {
    onBusy(locked);
    return () => {
      onBusy(false);
    };
  }, [locked, onBusy]);

  async function finish() {
    if (cancelRequested.current) return;
    setPhase("verifying");
    try {
      await ipc.kubeEksConfirmSso(target);
      if (mounted.current) onConfigured(target);
    } catch (reason) {
      if (mounted.current) {
        setError(String(reason));
        setPhase("failed");
      }
    }
  }

  async function cancel() {
    cancelRequested.current = true;
    setPhase("canceling");
    try {
      await ipc.kubeCloudLoginCancel();
      if (mounted.current) onClose();
    } catch {
      if (mounted.current) {
        setError("未能关闭 AWS CLI 向导，请重试。");
        setPhase("running");
        cancelRequested.current = false;
      }
    }
  }

  return (
    <section
      aria-label="新建 AWS SSO Profile"
      className="mx-auto w-full max-w-3xl space-y-3 px-5 py-8 text-xs sm:px-8"
    >
      <button type="button" className="toolbar-button -ml-2 mb-1" disabled={locked} onClick={onClose}>
        <ArrowLeft size={14} aria-hidden="true" />
        返回 AWS EKS
      </button>
      <h3 className="flex items-center gap-2 text-lg font-semibold">
        <TerminalSquare size={19} className="text-accent" aria-hidden="true" />
        新建 AWS SSO Profile
      </h3>
      {phase === "form" ? (
        <form
          className="flex flex-wrap items-end gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (valid) {
              cancelRequested.current = false;
              setTarget(name.trim());
              setError("");
              setPhase("running");
            }
          }}
        >
          <div className="w-full max-w-xs">
            <label htmlFor="aws-sso-profile-name" className="mb-1.5 block text-weak">
              Profile 名称
            </label>
            <input
              id="aws-sso-profile-name"
              className="w-full rounded border border-edge bg-raised px-2 py-1.5"
              value={name}
              onChange={(event) => setName(event.target.value)}
              autoComplete="off"
              spellCheck={false}
              placeholder="例如 platform-readonly"
              aria-invalid={!!name && !valid}
              autoFocus
            />
          </div>
          <button type="submit" className="toolbar-button border border-edge bg-raised" disabled={!valid}>
            启动 AWS CLI 向导
          </button>
          {!!name && !valid && (
            <p className="basis-full text-warn">请以字母或数字开头，可使用字母、数字、点、下划线和连字符。</p>
          )}
        </form>
      ) : (
        <>
          <p className="text-weak">
            按终端提示填写 IAM Identity Center 门户和区域，在浏览器授权后选择 AWS 账号和角色。
          </p>
          <div className="flex h-[300px] min-h-0 flex-col overflow-hidden rounded border border-edge">
            <ContainerTerminal
              prefix="aws-sso"
              start={start}
              onExit={() => void finish()}
              onStartError={() => {
                if (!cancelRequested.current) setPhase("failed");
              }}
            />
          </div>
          <div className="flex items-center gap-2">
            {(phase === "running" || phase === "canceling") && (
              <button
                type="button"
                className="toolbar-button"
                disabled={phase === "canceling"}
                onClick={() => void cancel()}
              >
                {phase === "canceling" ? "正在取消…" : "取消配置"}
              </button>
            )}
            {phase === "verifying" && (
              <p role="status" className="text-weak">
                正在检查已保存的 Profile…
              </p>
            )}
            {phase === "failed" && (
              <button
                type="button"
                className="toolbar-button"
                onClick={() => {
                  setTarget("");
                  setError("");
                  setPhase("form");
                }}
              >
                返回配置表单
              </button>
            )}
          </div>
        </>
      )}
      {error && (
        <p role="alert" className="break-words text-danger">
          {error}
        </p>
      )}
    </section>
  );
}
