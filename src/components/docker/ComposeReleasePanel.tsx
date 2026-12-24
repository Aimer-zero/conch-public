import { useEffect, useRef, useState } from "react";
import type { ComposeObservation, ComposeRelease } from "../../lib/compose";
import { ipc } from "../../lib/ipc";
import { ConfirmDialog } from "../ConfirmDialog";

const field = "mt-1.5 w-full rounded border border-edge bg-raised px-3 py-2 text-xs";
const primary =
  "rounded border border-accent/50 bg-accent/10 px-3 py-2 text-xs text-accent hover:bg-accent/20 disabled:opacity-50";
const labels: Record<ComposeRelease["phase"], string> = {
  prepared: "待确认",
  applying: "发布中",
  verified: "发布已验证",
  failed: "发布失败",
  unknown: "结果未知",
  recovering: "恢复中",
  recovered: "恢复已验证",
  recoveryFailed: "恢复失败",
};
const healthLabels: Record<ComposeObservation["health"], string> = {
  passed: "通过",
  failed: "未通过",
  noResponse: "未收到响应",
  unknown: "未核实",
  unavailable: "当前容器未发布原检查端口",
};

interface Props {
  id: number;
  sid: string;
  targetLabel: string;
  service?: string;
  historyOnly?: boolean;
  busy: boolean;
  working: (busy: boolean) => void;
  onClose: () => void;
  onChanged: () => void;
}

export function ComposeReleasePanel({
  id,
  sid,
  targetLabel,
  service,
  historyOnly,
  busy,
  working,
  onClose,
  onChanged,
}: Props) {
  const heading = useRef<HTMLHeadingElement>(null);
  const previewHeading = useRef<HTMLHeadingElement>(null);
  const [image, setImage] = useState("");
  const [port, setPort] = useState("");
  const [path, setPath] = useState("/health");
  const [preview, setPreview] = useState<ComposeRelease>();
  const [history, setHistory] = useState<ComposeRelease[]>();
  const [historyError, setHistoryError] = useState("");
  const [reload, setReload] = useState(0);
  const [restore, setRestore] = useState<ComposeRelease>();
  const [error, setError] = useState("");
  const [progress, setProgress] = useState("");
  const [result, setResult] = useState<ComposeRelease>();
  const [observation, setObservation] = useState<{ id: number; result: ComposeObservation }>();
  const validPort = /^[0-9]{1,5}$/.test(port) && Number(port) >= 1 && Number(port) <= 65535;
  const records = service ? history?.filter((record) => record.service === service) : history;

  useEffect(() => {
    heading.current?.focus();
  }, []);
  useEffect(() => {
    if (preview) previewHeading.current?.focus();
  }, [preview]);
  useEffect(() => {
    let active = true;
    void ipc
      .composeReleaseHistory(id)
      .then((records) => {
        if (active) {
          setHistory(records);
          setHistoryError("");
        }
      })
      .catch((reason) => {
        if (active) setHistoryError(String(reason));
      });
    return () => {
      active = false;
    };
  }, [id, reload]);

  async function prepare() {
    if (!sid || !service || !validPort || !image.trim() || !path.startsWith("/")) return;
    setError("");
    setResult(undefined);
    setProgress("正在核对镜像、Compose 配置和当前服务健康…");
    working(true);
    try {
      setPreview(await ipc.composeReleasePrepare(sid, id, service, image.trim(), Number(port), path));
    } catch (reason) {
      setError(String(reason));
    } finally {
      setProgress("");
      working(false);
    }
  }

  async function run(record: ComposeRelease, confirmation: "确认发布" | "确认恢复") {
    if (!sid || busy) return;
    setError("");
    setResult(undefined);
    setRestore(undefined);
    setObservation(undefined);
    setProgress(confirmation === "确认发布" ? "正在复核、发布并验证服务…" : "正在复核、恢复并验证服务…");
    working(true);
    try {
      const updated = await ipc.composeReleaseRun(sid, id, record.id, confirmation);
      setPreview(undefined);
      setResult(updated);
    } catch (reason) {
      setError(String(reason));
    } finally {
      onChanged();
      setReload((value) => value + 1);
      setProgress("");
      working(false);
    }
  }

  async function observe(record: ComposeRelease) {
    if (!sid || busy) return;
    setError("");
    setObservation(undefined);
    setProgress("正在核对实际镜像和 HTTP 健康…");
    working(true);
    try {
      setObservation({ id: record.id, result: await ipc.composeReleaseObserve(sid, id, record.id) });
    } catch (reason) {
      setError(String(reason));
    } finally {
      setProgress("");
      working(false);
    }
  }

  return (
    <section className="mt-5 rounded border border-edge bg-panel p-4" aria-labelledby="compose-release-title">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h4 id="compose-release-title" ref={heading} tabIndex={-1} className="break-all text-sm font-medium">
          {service ? `${historyOnly ? "发布记录" : "发布服务"} · ${service}` : "发布记录"}
        </h4>
        <button type="button" className="toolbar-button" disabled={busy} onClick={onClose}>
          关闭发布面板
        </button>
      </header>
      {service && !historyOnly && !preview && !result && (
        <form
          className="mt-3 max-w-xl space-y-3"
          onSubmit={(event) => {
            event.preventDefault();
            if (!busy) void prepare();
          }}
        >
          <p className="text-xs text-weak">单实例服务；镜像需在远端已就绪，预检将校验配置与 HTTP 端口。</p>
          <label className="block text-xs text-weak">
            目标镜像
            <input
              className={field}
              required
              maxLength={255}
              disabled={busy}
              value={image}
              onChange={(event) => setImage(event.target.value)}
              placeholder="registry.example.com/app:2.1"
            />
          </label>
          <div className="grid gap-3 sm:grid-cols-[9rem_minmax(0,1fr)]">
            <label className="block text-xs text-weak">
              宿主机端口
              <input
                className={field}
                inputMode="numeric"
                required
                maxLength={5}
                disabled={busy}
                value={port}
                onChange={(event) => setPort(event.target.value)}
                placeholder="8080"
              />
            </label>
            <label className="block text-xs text-weak">
              HTTP 检查路径
              <input
                className={field}
                required
                maxLength={1024}
                disabled={busy}
                value={path}
                onChange={(event) => setPath(event.target.value)}
              />
            </label>
          </div>
          <button
            className={primary}
            disabled={busy || !sid || !validPort || !image.trim() || !path.startsWith("/")}
          >
            预览发布
          </button>
        </form>
      )}
      {preview && (
        <div className="mt-3 space-y-3 border-t border-edge pt-3 text-xs">
          <h5 ref={previewHeading} tabIndex={-1} className="font-medium">
            发布预览
          </h5>
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-2">
            <dt className="text-weak">目标环境</dt>
            <dd className="break-all">{targetLabel}</dd>
            <dt className="text-weak">当前镜像</dt>
            <dd className="break-all font-mono select-text">
              {preview.before.reference}
              <br />
              {preview.before.image}
            </dd>
            <dt className="text-weak">目标镜像</dt>
            <dd className="break-all font-mono select-text">
              {preview.candidate}
              <br />
              {preview.candidateId}
            </dd>
            <dt className="text-weak">业务验证</dt>
            <dd className="break-all font-mono select-text">
              http://127.0.0.1:{preview.port}
              {preview.path}
            </dd>
          </dl>
          <p className="leading-5 text-warn">
            重建容器期间可能短暂中断；仅变更运行镜像，不修改 Compose 源文件。
          </p>
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              className={primary}
              disabled={busy || !sid}
              onClick={() => void run(preview, "确认发布")}
            >
              确认发布
            </button>
            <button
              type="button"
              className="toolbar-button"
              disabled={busy}
              onClick={() => {
                setPreview(undefined);
                setError("");
              }}
            >
              修改方案
            </button>
          </div>
        </div>
      )}
      {progress && (
        <p role="status" className="mt-3 text-xs text-weak">
          {progress}
        </p>
      )}
      {error && (
        <p role="alert" className="mt-3 break-words text-xs text-danger">
          {error}
        </p>
      )}
      {result && (
        <p role="status" className="mt-3 text-xs leading-5">
          {labels[result.phase]} · {result.message}
        </p>
      )}
      <div className="mt-4 border-t border-edge pt-3 text-xs">
        {service && !historyOnly && <h5 className="mb-2 font-medium">最近发布记录</h5>}
        {historyError ? (
          <div className="space-y-2">
            <p role="alert" className="break-words text-danger">
              {historyError}
            </p>
            <button
              type="button"
              className="toolbar-button"
              disabled={busy}
              onClick={() => {
                setHistoryError("");
                setReload((value) => value + 1);
              }}
            >
              重新读取记录
            </button>
          </div>
        ) : records === undefined ? (
          <p role="status" className="text-weak">
            正在读取记录…
          </p>
        ) : records.length === 0 ? (
          <p className="text-weak">{service ? "此服务" : "此环境"}还没有发布记录。</p>
        ) : (
          <ul className="divide-y divide-edge">
            {records.map((record) => (
              <li key={record.id} className="flex flex-wrap items-start justify-between gap-2 py-2.5">
                <div className="min-w-0 flex-1">
                  <p className="break-all font-medium">
                    {record.service} · {labels[record.phase]}
                  </p>
                  <p className="mt-1 break-all font-mono text-weak">
                    {record.before.reference} → {record.candidate}
                  </p>
                  <p className="mt-1 break-words leading-5 text-weak">
                    {record.message || "正在等待执行结果。"} ·{" "}
                    {new Date(record.updatedAt * 1000).toLocaleString()}
                  </p>
                  {record.failure && record.phase !== "failed" && (
                    <p className="mt-1 text-warn">发布失败：{record.failure}</p>
                  )}
                  {observation?.id === record.id && (
                    <div role="status" className="mt-2 space-y-1 border-l border-edge pl-2">
                      <p>
                        现场快照 · {observation.result.running ? "运行中" : "未运行"} · HTTP{" "}
                        {observation.result.httpStatus && `${observation.result.httpStatus} · `}
                        {healthLabels[observation.result.health]}
                      </p>
                      <p className="break-all font-mono text-weak">
                        {observation.result.current.reference}
                        <br />
                        {observation.result.current.image}
                      </p>
                      <p className="text-weak">
                        {observation.result.current.image === record.before.image
                          ? "与发布前镜像一致"
                          : observation.result.current.image === record.candidateId
                            ? "与目标镜像一致"
                            : "与此记录的两个镜像均不同"}
                      </p>
                    </div>
                  )}
                </div>
                <div className="flex flex-wrap gap-1">
                  {["unknown", "failed", "recoveryFailed"].includes(record.phase) && (
                    <button
                      type="button"
                      className="toolbar-button"
                      disabled={busy || !sid}
                      title={sid ? undefined : "连接对应 SSH 主机后核实"}
                      onClick={() => void observe(record)}
                    >
                      核实现场
                    </button>
                  )}
                  {record.phase === "failed" && record.observed && (
                    <button
                      type="button"
                      className="toolbar-button"
                      disabled={busy || !sid}
                      title={sid ? undefined : "连接对应 SSH 主机后恢复"}
                      onClick={() => setRestore(record)}
                    >
                      恢复旧镜像
                    </button>
                  )}
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>
      {restore && (
        <ConfirmDialog
          title={`恢复 ${restore.service} 的旧镜像？`}
          confirmLabel="确认恢复"
          message={`${targetLabel}。恢复到 ${restore.before.image}，随后验证同一 HTTP 端点。服务可能短暂中断，恢复范围为容器版本。`}
          onCancel={() => setRestore(undefined)}
          onConfirm={() => void run(restore, "确认恢复")}
        />
      )}
    </section>
  );
}
