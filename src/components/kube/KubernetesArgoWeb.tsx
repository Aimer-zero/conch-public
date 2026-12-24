import { useEffect, useRef, useState } from "react";
import { Cable, ExternalLink } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ipc } from "../../lib/ipc";
import type { KubeArgoWebService, KubePodRef, KubeScope } from "../../lib/kube";
import { Select } from "../Select";

export function KubernetesArgoWeb({
  scope,
  application,
  disabled,
}: {
  scope: KubeScope;
  application?: KubePodRef;
  disabled?: boolean;
}) {
  const [choice, setChoice] = useState<{ services: KubeArgoWebService[]; viaForward: boolean }>();
  const [selected, setSelected] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const active = useRef(true);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);

  async function open(viaForward: boolean) {
    if (pending || disabled) return;
    setPending(true);
    setError("");
    try {
      const target = application && { name: application.name, uid: application.uid };
      const result = await ipc.kubeArgoWebUi(scope, target, selected || undefined, viaForward);
      if (!active.current) return;
      if (result.state === "choose") setChoice({ services: result.services, viaForward });
      else {
        await openUrl(result.url);
        setChoice(undefined);
        setSelected("");
      }
    } catch (reason) {
      if (active.current) {
        setError(String(reason));
        setChoice(undefined);
        setSelected("");
      }
    } finally {
      if (active.current) setPending(false);
    }
  }

  return (
    <>
      {choice && (
        <Select
          aria-label="Argo CD Web 服务"
          value={selected}
          onValueChange={setSelected}
          disabled={disabled || pending}
          options={[
            { value: "", label: "选择 Argo CD 服务" },
            ...choice.services.map((service) => ({
              value: service.uid,
              label: `${service.namespace}/${service.name}:${service.port}`,
            })),
          ]}
        />
      )}
      <button
        type="button"
        className="toolbar-button"
        disabled={disabled || pending || (!!choice && !selected)}
        aria-busy={pending}
        onClick={() => void open(choice?.viaForward ?? false)}
      >
        <ExternalLink size={14} aria-hidden="true" />
        {pending
          ? "正在连接 Argo CD…"
          : choice?.viaForward
            ? "通过端口转发打开"
            : application
              ? "在 Argo CD 中打开"
              : "打开 Argo CD Web"}
      </button>
      <button
        type="button"
        className="toolbar-button"
        disabled={disabled || pending || (!!choice && !selected)}
        title="通过本机端口转发打开 Argo CD"
        aria-label="通过本机端口转发打开 Argo CD"
        onClick={() => void open(true)}
      >
        <Cable size={14} aria-hidden="true" />
      </button>
      {error && (
        <p role="alert" className="basis-full break-words text-danger">
          {error}
        </p>
      )}
    </>
  );
}
