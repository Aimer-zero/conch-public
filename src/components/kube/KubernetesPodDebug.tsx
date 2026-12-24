import { useI18n } from "../../lib/i18n";
import { useCallback, useRef, useState } from "react";
import { Bug, Download, Upload } from "lucide-react";
import { ipc } from "../../lib/ipc";
import type { KubePod, KubeScope } from "../../lib/kube";
import { readClusterPrefs, saveClusterPrefs } from "../../lib/kubeClusterPrefs";
import { Select } from "../Select";
import { ContainerTerminal } from "./KubernetesToolDock";

const debugImagePresets = ["busybox:1.36", "alpine:3.20", "nicolaka/netshoot:latest"];

const debugProfiles = [
  { value: "general", label: "general（通用排障）" },
  { value: "baseline", label: "baseline（基线安全）" },
  { value: "netadmin", label: "netadmin（网络抓包排障）" },
  { value: "restricted", label: "restricted（受限安全）" },
  { value: "sysadmin", label: "sysadmin（系统特权）" },
];

export function KubernetesPodDebug({ scope, pod }: { scope: KubeScope; pod: KubePod }) {
  const appContainers = pod.containers.filter((item) => item.kind !== "ephemeral");
  const savedPrefs = readClusterPrefs(scope);
  const { t } = useI18n();
  const [image, setImage] = useState(savedPrefs.debugImage || debugImagePresets[0]);
  const [targetContainer, setTargetContainer] = useState(appContainers[0]?.name ?? "");
  const [profile, setProfile] = useState(savedPrefs.debugProfile || "general");
  const [active, setActive] = useState(false);
  const [error, setError] = useState("");
  const [remotePath, setRemotePath] = useState("");
  const [copyBusy, setCopyBusy] = useState(false);
  const [copyNotice, setCopyNotice] = useState("");
  const [copyError, setCopyError] = useState("");
  const scopeContext = scope.context;
  const scopeNamespace = scope.namespace;
  const scopeProfile = scope.profile ?? "";
  const scopeConnectionId = scope.connectionId ?? "";
  const scopeRef = useRef<KubeScope>(scope);
  scopeRef.current = scope;
  const copySeqRef = useRef(0);
  const target = { name: pod.name, uid: pod.uid };

  async function downloadFile() {
    if (!targetContainer || !remotePath.trim()) return;
    const seq = ++copySeqRef.current;
    setCopyBusy(true);
    setCopyError("");
    setCopyNotice("");
    try {
      const res = await ipc.kubeCopyFromPod(scopeRef.current, target, targetContainer, remotePath.trim());
      if (seq === copySeqRef.current && res) setCopyNotice(`已下载 ${res.bytes} 字节到 ${res.savedPath}`);
    } catch (reason) {
      if (seq === copySeqRef.current) setCopyError(String(reason));
    } finally {
      if (seq === copySeqRef.current) setCopyBusy(false);
    }
  }

  async function uploadFile() {
    if (!targetContainer || !remotePath.trim()) return;
    const seq = ++copySeqRef.current;
    setCopyBusy(true);
    setCopyError("");
    setCopyNotice("");
    try {
      const res = await ipc.kubeCopyToPod(scopeRef.current, target, targetContainer, remotePath.trim());
      if (seq === copySeqRef.current && res) setCopyNotice(`已上传 ${res.bytes} 字节到容器 ${res.savedPath}`);
    } catch (reason) {
      if (seq === copySeqRef.current) setCopyError(String(reason));
    } finally {
      if (seq === copySeqRef.current) setCopyBusy(false);
    }
  }

  const start = useCallback(
    (sid: string) => {
      setError("");
      return ipc.kubeDebugPod(
        scopeRef.current,
        { name: pod.name, uid: pod.uid },
        image.trim(),
        sid,
        targetContainer || undefined,
        profile || undefined,
      );
    },
    [
      scopeContext,
      scopeNamespace,
      scopeProfile,
      scopeConnectionId,
      pod.name,
      pod.uid,
      image,
      targetContainer,
      profile,
    ],
  );

  return (
    <section aria-label="临时调试容器" className="space-y-3 text-xs">
      {error && (
        <p role="alert" className="break-words text-danger">
          {error}
        </p>
      )}
      {!active ? (
        <div className="space-y-3">
          <div className="space-y-1.5">
            <label className="grid gap-1">
              <span>调试镜像</span>
              <input
                aria-label="调试镜像"
                className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5 font-mono"
                value={image}
                onChange={(e) => setImage(e.target.value)}
                placeholder="例如 busybox:1.36"
              />
            </label>
            <div className="flex flex-wrap gap-1.5">
              {debugImagePresets.map((preset) => (
                <button
                  key={preset}
                  type="button"
                  className="toolbar-button px-2 py-0.5 font-mono text-[11px]"
                  onClick={() => setImage(preset)}
                >
                  {preset}
                </button>
              ))}
            </div>
          </div>
          <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,184px),1fr))] gap-3">
            <label className="grid gap-1">
              <span>{t("kube.debug.processTarget")}</span>
              <Select
                aria-label="目标容器"
                value={targetContainer}
                options={[
                  { value: "", label: "不共享进程命名空间" },
                  ...appContainers.map((c) => ({ value: c.name, label: c.name })),
                ]}
                onValueChange={setTargetContainer}
              />
            </label>
            <label className="grid gap-1">
              <span>{t("kube.debug.profile")}</span>
              <Select
                aria-label="调试安全策略"
                value={profile}
                options={debugProfiles}
                onValueChange={setProfile}
              />
            </label>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              className="toolbar-button text-accent"
              disabled={!image.trim() || pod.phase !== "Running"}
              onClick={() => {
                saveClusterPrefs(scope, { debugImage: image.trim(), debugProfile: profile });
                setError("");
                setActive(true);
              }}
            >
              <Bug size={14} aria-hidden="true" />
              启动临时调试容器
            </button>
          </div>
        </div>
      ) : (
        <div className="flex h-80 min-h-60 flex-col overflow-hidden rounded border border-edge bg-panel">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge px-3 py-1.5">
            <span className="font-mono text-weak">
              debug · {image.trim()}
              {targetContainer ? ` → ${targetContainer}` : ""} ({profile})
            </span>
            <button
              type="button"
              className="toolbar-button px-2 py-0.5 text-[11px]"
              onClick={() => setActive(false)}
            >
              断开并重新配置
            </button>
          </div>
          <ContainerTerminal
            prefix="kube"
            start={start}
            label="Pod 临时调试终端"
            onStartError={(reason) => setError(reason)}
          />
        </div>
      )}
      <div className="space-y-2 border-t border-edge pt-3">
        <h4 className="font-medium">{t("kube.debug.transfer")}</h4>
        <div className="flex flex-wrap items-end gap-2">
          <label className="grid min-w-0 flex-1 basis-56 gap-1">
            <span>容器内绝对路径</span>
            <input
              aria-label="容器内文件路径"
              className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5 font-mono"
              value={remotePath}
              onChange={(e) => setRemotePath(e.target.value)}
              placeholder="/var/log/app.log"
            />
          </label>
          <button
            type="button"
            className="toolbar-button"
            disabled={copyBusy || !targetContainer || !remotePath.trim() || pod.phase !== "Running"}
            onClick={() => void downloadFile()}
          >
            <Download size={14} aria-hidden="true" />
            {copyBusy ? "传输中…" : "下载容器文件"}
          </button>
          <button
            type="button"
            className="toolbar-button"
            disabled={copyBusy || !targetContainer || !remotePath.trim() || pod.phase !== "Running"}
            onClick={() => void uploadFile()}
          >
            <Upload size={14} aria-hidden="true" />
            {copyBusy ? "传输中…" : "上传到容器"}
          </button>
        </div>
        {copyNotice && (
          <p role="status" className="break-all text-ok">
            {copyNotice}
          </p>
        )}
        {copyError && (
          <p role="alert" className="break-words text-danger">
            {copyError}
          </p>
        )}
      </div>
    </section>
  );
}
