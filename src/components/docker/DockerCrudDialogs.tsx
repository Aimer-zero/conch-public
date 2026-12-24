import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { Box, Copy, Database, Layers, Network, Play, X } from "lucide-react";
import { ipc, type DockerImageLayer } from "../../lib/ipc";
import { tokenizeConfigLine } from "../../lib/syntaxHighlight";
import { useDialog } from "../../lib/useDialog";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

const inputCls =
  "w-full min-w-0 rounded border border-edge bg-raised px-2.5 py-1.5 font-mono text-xs text-neutral-100 outline-none focus:border-accent disabled:opacity-50";

function parseLines(raw: string): string[] {
  return raw
    .split(/\r?\n/)
    .map((s) => s.trim())
    .filter(Boolean);
}

export function DockerRunContainerDialog({
  context,
  onClose,
  onCreated,
}: {
  context: string;
  onClose: () => void;
  onCreated: () => void;
}) {
  const [image, setImage] = useState("");
  const [name, setName] = useState("");
  const [portsText, setPortsText] = useState("");
  const [envText, setEnvText] = useState("");
  const [volumesText, setVolumesText] = useState("");
  const [restartPolicy, setRestartPolicy] = useState("unless-stopped");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const dialogRef = useDialog(onClose, busy);
  const pushToast = useToastStore((s) => s.push);

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    const trimmedImage = image.trim();
    if (!trimmedImage || busy) return;
    setBusy(true);
    setError("");
    try {
      const containerId = await ipc.dockerRunContainer({
        context,
        image: trimmedImage,
        name: name.trim() || null,
        ports: parseLines(portsText),
        env: parseLines(envText),
        volumes: parseLines(volumesText),
        restartPolicy: restartPolicy || null,
      });
      pushToast("success", `容器已启动：${name.trim() || containerId.slice(0, 12)}`);
      onCreated();
      onClose();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label="运行 Docker 容器"
        tabIndex={-1}
        className="flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="flex items-center justify-between gap-2 border-b border-edge px-4 py-3">
          <div className="flex items-center gap-2">
            <Box size={15} className="text-accent" aria-hidden="true" />
            <h2 className="text-sm font-semibold text-neutral-100">运行新容器</h2>
            <span className="font-mono text-[11px] text-weak">{context}</span>
          </div>
          <button
            type="button"
            className="toolbar-button"
            aria-label="关闭运行容器对话框"
            disabled={busy}
            onClick={onClose}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </header>
        <form onSubmit={(e) => void handleSubmit(e)} className="min-h-0 space-y-3 overflow-auto p-4">
          {error && (
            <p role="alert" className="whitespace-pre-wrap break-words text-danger">
              {error}
            </p>
          )}
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="grid gap-1">
              <span>镜像名称（必填）</span>
              <input
                aria-label="容器镜像"
                className={inputCls}
                value={image}
                onChange={(e) => setImage(e.currentTarget.value)}
                placeholder="例如 nginx:alpine 或 redis:7"
                required
                disabled={busy}
              />
            </label>
            <label className="grid gap-1">
              <span>容器名称（可选）</span>
              <input
                aria-label="容器名称"
                className={inputCls}
                value={name}
                onChange={(e) => setName(e.currentTarget.value)}
                placeholder="留空由引擎自动生成"
                disabled={busy}
              />
            </label>
          </div>
          <label className="grid gap-1">
            <span>重启策略</span>
            <Select
              aria-label="重启策略"
              value={restartPolicy}
              disabled={busy}
              onValueChange={setRestartPolicy}
              options={[
                { value: "no", label: "no（不自动重启）" },
                { value: "unless-stopped", label: "unless-stopped（除非手动停止）" },
                { value: "always", label: "always（始终重启）" },
                { value: "on-failure", label: "on-failure（仅失败时重启）" },
              ]}
            />
          </label>
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="grid gap-1">
              <span>端口映射（每行一条）</span>
              <textarea
                aria-label="端口映射"
                className={`${inputCls} min-h-20 resize-y`}
                value={portsText}
                onChange={(e) => setPortsText(e.currentTarget.value)}
                placeholder={"8080:80\n127.0.0.1:6379:6379"}
                disabled={busy}
                spellCheck={false}
              />
            </label>
            <label className="grid gap-1">
              <span>卷挂载（每行一条）</span>
              <textarea
                aria-label="卷挂载"
                className={`${inputCls} min-h-20 resize-y`}
                value={volumesText}
                onChange={(e) => setVolumesText(e.currentTarget.value)}
                placeholder={"/data/conf:/etc/nginx/conf.d:ro\npgdata:/var/lib/postgresql/data"}
                disabled={busy}
                spellCheck={false}
              />
            </label>
          </div>
          <label className="grid gap-1">
            <span>环境变量（每行 KEY=VALUE）</span>
            <textarea
              aria-label="环境变量"
              className={`${inputCls} min-h-20 resize-y`}
              value={envText}
              onChange={(e) => setEnvText(e.currentTarget.value)}
              placeholder={"NODE_ENV=production\nTZ=Asia/Shanghai"}
              disabled={busy}
              spellCheck={false}
            />
          </label>
          <footer className="flex items-center justify-end gap-2 border-t border-edge pt-3">
            <button type="button" className="toolbar-button" disabled={busy} onClick={onClose}>
              取消
            </button>
            <button
              type="submit"
              className="toolbar-button bg-accent/15 text-accent"
              disabled={busy || !image.trim()}
            >
              <Play size={13} aria-hidden="true" />
              {busy ? "启动中…" : "启动容器"}
            </button>
          </footer>
        </form>
      </div>
    </div>,
    document.body,
  );
}

export function DockerCreateVolumeDialog({
  context,
  onClose,
  onCreated,
}: {
  context: string;
  onClose: () => void;
  onCreated: () => void;
}) {
  const [name, setName] = useState("");
  const [driver, setDriver] = useState("local");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const dialogRef = useDialog(onClose, busy);
  const pushToast = useToastStore((s) => s.push);

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    const trimmed = name.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    setError("");
    try {
      await ipc.dockerVolumeCreate(context, trimmed, driver || null);
      pushToast("success", `已创建卷：${trimmed}`);
      onCreated();
      onClose();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label="新建 Docker 卷"
        tabIndex={-1}
        className="w-full max-w-md overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="flex items-center justify-between gap-2 border-b border-edge px-4 py-3">
          <div className="flex items-center gap-2">
            <Database size={15} className="text-accent" aria-hidden="true" />
            <h2 className="text-sm font-semibold text-neutral-100">新建数据卷</h2>
          </div>
          <button
            type="button"
            className="toolbar-button"
            aria-label="关闭新建卷对话框"
            disabled={busy}
            onClick={onClose}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </header>
        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-3 p-4">
          {error && (
            <p role="alert" className="break-words text-danger">
              {error}
            </p>
          )}
          <label className="grid gap-1">
            <span>卷名称</span>
            <input
              aria-label="卷名称"
              className={inputCls}
              value={name}
              onChange={(e) => setName(e.currentTarget.value)}
              placeholder="例如 app-data"
              required
              disabled={busy}
            />
          </label>
          <label className="grid gap-1">
            <span>存储驱动</span>
            <Select
              aria-label="卷驱动"
              value={driver}
              disabled={busy}
              onValueChange={setDriver}
              options={[
                { value: "local", label: "local（默认）" },
                { value: "nfs", label: "nfs" },
                { value: "tmpfs", label: "tmpfs" },
              ]}
            />
          </label>
          <footer className="flex items-center justify-end gap-2 border-t border-edge pt-3">
            <button type="button" className="toolbar-button" disabled={busy} onClick={onClose}>
              取消
            </button>
            <button
              type="submit"
              className="toolbar-button bg-accent/15 text-accent"
              disabled={busy || !name.trim()}
            >
              {busy ? "创建中…" : "确认创建"}
            </button>
          </footer>
        </form>
      </div>
    </div>,
    document.body,
  );
}

export function DockerCreateNetworkDialog({
  context,
  onClose,
  onCreated,
}: {
  context: string;
  onClose: () => void;
  onCreated: () => void;
}) {
  const [name, setName] = useState("");
  const [driver, setDriver] = useState("bridge");
  const [subnet, setSubnet] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const dialogRef = useDialog(onClose, busy);
  const pushToast = useToastStore((s) => s.push);

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    const trimmed = name.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    setError("");
    try {
      await ipc.dockerNetworkCreate(context, trimmed, driver || null, subnet.trim() || null);
      pushToast("success", `已创建网络：${trimmed}`);
      onCreated();
      onClose();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label="新建 Docker 网络"
        tabIndex={-1}
        className="w-full max-w-md overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="flex items-center justify-between gap-2 border-b border-edge px-4 py-3">
          <div className="flex items-center gap-2">
            <Network size={15} className="text-accent" aria-hidden="true" />
            <h2 className="text-sm font-semibold text-neutral-100">新建网络</h2>
          </div>
          <button
            type="button"
            className="toolbar-button"
            aria-label="关闭新建网络对话框"
            disabled={busy}
            onClick={onClose}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </header>
        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-3 p-4">
          {error && (
            <p role="alert" className="break-words text-danger">
              {error}
            </p>
          )}
          <label className="grid gap-1">
            <span>网络名称</span>
            <input
              aria-label="网络名称"
              className={inputCls}
              value={name}
              onChange={(e) => setName(e.currentTarget.value)}
              placeholder="例如 app-net"
              required
              disabled={busy}
            />
          </label>
          <label className="grid gap-1">
            <span>网络驱动</span>
            <Select
              aria-label="网络驱动"
              value={driver}
              disabled={busy}
              onValueChange={setDriver}
              options={[
                { value: "bridge", label: "bridge（默认）" },
                { value: "overlay", label: "overlay" },
                { value: "macvlan", label: "macvlan" },
                { value: "host", label: "host" },
                { value: "none", label: "none" },
              ]}
            />
          </label>
          <label className="grid gap-1">
            <span>子网 CIDR（可选）</span>
            <input
              aria-label="网络子网"
              className={inputCls}
              value={subnet}
              onChange={(e) => setSubnet(e.currentTarget.value)}
              placeholder="例如 172.28.0.0/16"
              disabled={busy}
            />
          </label>
          <footer className="flex items-center justify-end gap-2 border-t border-edge pt-3">
            <button type="button" className="toolbar-button" disabled={busy} onClick={onClose}>
              取消
            </button>
            <button
              type="submit"
              className="toolbar-button bg-accent/15 text-accent"
              disabled={busy || !name.trim()}
            >
              {busy ? "创建中…" : "确认创建"}
            </button>
          </footer>
        </form>
      </div>
    </div>,
    document.body,
  );
}

export function DockerNetworkInspectModal({
  context,
  name,
  onClose,
}: {
  context: string;
  name: string;
  onClose: () => void;
}) {
  const [content, setContent] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const dialogRef = useDialog(onClose, false);
  const pushToast = useToastStore((s) => s.push);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    void ipc
      .dockerNetworkInspect(context, name)
      .then(
        (raw) => {
          if (!active) return;
          try {
            setContent(JSON.stringify(JSON.parse(raw), null, 2));
          } catch {
            setContent(raw);
          }
        },
        (reason) => {
          if (active) setError(String(reason));
        },
      )
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [context, name]);

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={`网络详情 ${name}`}
        tabIndex={-1}
        className="flex max-h-[85vh] w-full max-w-3xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="flex items-center justify-between gap-2 border-b border-edge px-4 py-3">
          <div className="flex items-center gap-2">
            <Network size={15} className="text-accent" aria-hidden="true" />
            <h2 className="text-sm font-semibold text-neutral-100">网络详情 · {name}</h2>
          </div>
          <div className="flex items-center gap-1.5">
            {content && (
              <button
                type="button"
                className="toolbar-button"
                onClick={() =>
                  void navigator.clipboard.writeText(content).then(
                    () => pushToast("success", "网络配置 JSON 已复制"),
                    (err) => pushToast("error", String(err)),
                  )
                }
              >
                <Copy size={13} aria-hidden="true" />
                复制 JSON
              </button>
            )}
            <button type="button" className="toolbar-button" aria-label="关闭网络详情" onClick={onClose}>
              <X size={14} aria-hidden="true" />
            </button>
          </div>
        </header>
        <div className="min-h-0 flex-1 overflow-auto p-4">
          {loading ? (
            <p role="status" className="text-weak">
              正在读取网络详情…
            </p>
          ) : error ? (
            <p role="alert" className="break-words text-danger">
              {error}
            </p>
          ) : (
            <pre className="overflow-auto rounded border border-edge bg-bg p-3 font-mono text-[11px] leading-5 select-text">
              {content.split("\n").map((line, idx) => (
                <div key={idx} className="whitespace-pre">
                  {tokenizeConfigLine(line, "json").map((tok, tIdx) => (
                    <span key={tIdx} className={tok.cls || undefined}>
                      {tok.text}
                    </span>
                  ))}
                </div>
              ))}
            </pre>
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}

export function DockerImageHistoryModal({
  context,
  image,
  onClose,
}: {
  context: string;
  image: string;
  onClose: () => void;
}) {
  const [layers, setLayers] = useState<DockerImageLayer[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const dialogRef = useDialog(onClose, false);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    void ipc
      .dockerImageHistory(context, image)
      .then(
        (rows) => {
          if (active) setLayers(Array.isArray(rows) ? rows : []);
        },
        (reason) => {
          if (active) setError(String(reason));
        },
      )
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [context, image]);

  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={`镜像层历史 ${image}`}
        tabIndex={-1}
        className="flex max-h-[85vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-xl"
      >
        <header className="flex items-center justify-between gap-2 border-b border-edge px-4 py-3">
          <div className="flex min-w-0 items-center gap-2">
            <Layers size={15} className="shrink-0 text-accent" aria-hidden="true" />
            <h2 className="truncate text-sm font-semibold text-neutral-100">镜像层历史 · {image}</h2>
            {!loading && (
              <span className="shrink-0 rounded bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                {layers.length} 层
              </span>
            )}
          </div>
          <button type="button" className="toolbar-button" aria-label="关闭镜像层历史" onClick={onClose}>
            <X size={14} aria-hidden="true" />
          </button>
        </header>
        <div className="min-h-0 flex-1 overflow-auto p-4">
          {loading ? (
            <p role="status" className="text-weak">
              正在读取镜像层历史…
            </p>
          ) : error ? (
            <p role="alert" className="break-words text-danger">
              {error}
            </p>
          ) : layers.length === 0 ? (
            <p className="text-weak">未查询到镜像构建层记录。</p>
          ) : (
            <table
              className="w-full border-collapse text-left font-mono text-[11px]"
              aria-label="镜像构建层列表"
            >
              <thead className="sticky top-0 border-b border-edge bg-sidebar text-weak">
                <tr>
                  <th className="px-2.5 py-2 font-normal">Layer ID</th>
                  <th className="px-2 py-2 font-normal">创建时间</th>
                  <th className="px-2 py-2 text-right font-normal">大小</th>
                  <th className="px-2.5 py-2 font-normal">构建指令 (CREATED BY)</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-edge/60">
                {layers.map((layer, idx) => {
                  const createdSince = layer.createdSince ?? layer.created_since ?? "";
                  const createdBy = layer.createdBy ?? layer.created_by ?? "";
                  return (
                    <tr key={`${layer.id}-${idx}`} className="hover:bg-raised/40">
                      <td className="whitespace-nowrap px-2.5 py-2 text-weak">{layer.id || "<missing>"}</td>
                      <td className="whitespace-nowrap px-2 py-2 text-weak">{createdSince || "—"}</td>
                      <td className="whitespace-nowrap px-2 py-2 text-right tabular-nums text-neutral-200">
                        {layer.size || "0B"}
                      </td>
                      <td className="break-all px-2.5 py-2 text-neutral-100 select-text">{createdBy}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}
