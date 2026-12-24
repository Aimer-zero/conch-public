import { useEffect, useState } from "react";
import { ipc } from "./ipc";
import { kubeWindowToolId } from "./kubeWorkspace";

export const kubeYamlEditorPrefix = "kube-yaml-";

export function useKubernetesYamlGuard(editing: boolean) {
  const [id] = useState(() => kubeWindowToolId(kubeYamlEditorPrefix));
  const [ready, setReady] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!editing) return;
    let active = true;
    void ipc
      .editorSetDirty(id, true)
      .then(() => {
        if (active) setReady(true);
      })
      .catch((reason) => {
        if (active) setError(`无法启用退出保护，YAML 保持只读：${String(reason)}`);
      });
    return () => {
      active = false;
      void ipc.editorSetDirty(id, false).catch(console.error);
    };
  }, [editing, id]);
  return { ready, error };
}
