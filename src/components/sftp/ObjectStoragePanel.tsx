import { useCallback, useEffect, useState } from "react";
import {
  Bot,
  ChevronRight,
  Download,
  Eye,
  FileText,
  Folder,
  HardDrive,
  Link2,
  MoreHorizontal,
  Pencil,
  Plus,
  RefreshCw,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import { type BoundAction, useScopedAsync } from "../../lib/asyncScope";
import {
  devOpsIpc,
  type ObjectStorageConnection,
  type ObjectStorageConnectionInput,
  type S3BucketInfo,
  type S3ObjectItem,
  type S3PreviewResult,
} from "../../lib/devOpsIpc";
import { formatBytes } from "../../lib/format";
import { useI18n } from "../../lib/i18n";
import type { Host } from "../../lib/types";
import { useVirtualRows } from "../../lib/virtualRows";
import { useToastStore } from "../../stores/toast";
import { ConfirmDialog } from "../ConfirmDialog";
import { Select } from "../Select";

interface Props {
  sshHosts: Host[];
}

export function ObjectStoragePanel({ sshHosts }: Props) {
  const { t } = useI18n();
  const pushToast = useToastStore((s) => s.push);

  const [connections, setConnections] = useState<ObjectStorageConnection[]>([]);
  const [activeId, setActiveId] = useState("");
  const [buckets, setBuckets] = useState<S3BucketInfo[]>([]);
  const [activeBucket, setActiveBucket] = useState("");
  const [prefix, setPrefix] = useState("");
  const [items, setItems] = useState<S3ObjectItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [preview, setPreview] = useState<S3PreviewResult | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<BoundAction<{
    connectionId: string;
    bucket: string;
    key: string;
  }> | null>(null);
  const [deleteConnTarget, setDeleteConnTarget] = useState<ObjectStorageConnection | null>(null);
  const [openMenuKey, setOpenMenuKey] = useState<string | null>(null);

  const connScope = useScopedAsync(activeId);
  const bucketScope = useScopedAsync(`${activeId}::${activeBucket}::${prefix}`);

  // Connection modal
  const [modalOpen, setModalOpen] = useState(false);
  const [editing, setEditing] = useState<ObjectStorageConnection | null>(null);
  const [form, setForm] = useState<ObjectStorageConnectionInput>({
    name: "",
    provider: "minio",
    endpoint: "http://127.0.0.1:9000",
    region: "us-east-1",
    bucket: "",
    accessKey: "",
    secretKey: "",
    pathStyle: true,
    sslMode: "disable",
    sshHostId: null,
    envTag: "",
  });

  const activeConn = connections.find((c) => c.id === activeId) ?? null;
  const s3Virtual = useVirtualRows(items.length, 32, 16, 120);

  const loadConnections = useCallback(async () => {
    try {
      const list = await devOpsIpc.s3ConnectionList();
      setConnections(list);
      if (!activeId && list.length > 0) setActiveId(list[0].id);
    } catch (e) {
      setError(String(e));
    }
  }, [activeId]);

  useEffect(() => {
    void loadConnections();
  }, [loadConnections]);

  const loadBuckets = useCallback(
    async (conn: ObjectStorageConnection) => {
      const token = connScope.begin("buckets");
      setLoading(true);
      setError("");
      setPreview(null);
      setItems([]);
      setDeleteTarget(null);
      setOpenMenuKey(null);
      try {
        const list = await devOpsIpc.s3ListBuckets(conn.id);
        if (!connScope.isCurrent(token, "buckets")) return;
        setBuckets(list);
        const nextBucket =
          conn.bucket && list.some((b) => b.name === conn.bucket)
            ? conn.bucket
            : (list[0]?.name ?? conn.bucket ?? "");
        setActiveBucket(nextBucket);
        setPrefix("");
      } catch (e) {
        if (!connScope.isCurrent(token, "buckets")) return;
        setError(String(e));
        if (conn.bucket) {
          setBuckets([{ name: conn.bucket, creationDate: "" }]);
          setActiveBucket(conn.bucket);
        } else {
          setBuckets([]);
          setActiveBucket("");
        }
      } finally {
        if (connScope.isCurrent(token, "buckets")) setLoading(false);
      }
    },
    [connScope],
  );

  useEffect(() => {
    setBuckets([]);
    setActiveBucket("");
    setPrefix("");
    setItems([]);
    setPreview(null);
    setDeleteTarget(null);
    setOpenMenuKey(null);
    if (activeConn) void loadBuckets(activeConn);
  }, [activeConn, loadBuckets]);

  const loadObjects = useCallback(async () => {
    const token = bucketScope.begin("list");
    setItems([]);
    setPreview(null);
    setDeleteTarget(null);
    setOpenMenuKey(null);
    if (!activeConn || !activeBucket) {
      setLoading(false);
      return;
    }
    setLoading(true);
    setError("");
    try {
      const res = await devOpsIpc.s3ListObjects(activeConn.id, activeBucket, prefix);
      if (!bucketScope.isCurrent(token, "list")) return;
      setItems(res.items);
    } catch (e) {
      if (!bucketScope.isCurrent(token, "list")) return;
      setError(String(e));
      setItems([]);
    } finally {
      if (bucketScope.isCurrent(token, "list")) setLoading(false);
    }
  }, [activeConn, activeBucket, prefix, bucketScope]);

  useEffect(() => {
    void loadObjects();
  }, [loadObjects]);

  function openNew() {
    setEditing(null);
    setForm({
      name: "",
      provider: "minio",
      endpoint: "http://127.0.0.1:9000",
      region: "us-east-1",
      bucket: "",
      accessKey: "",
      secretKey: "",
      pathStyle: true,
      sslMode: "disable",
      sshHostId: null,
      envTag: "",
    });
    setModalOpen(true);
  }

  function openEdit(c: ObjectStorageConnection) {
    setEditing(c);
    setForm({
      id: c.id,
      name: c.name,
      provider: c.provider,
      endpoint: c.endpoint,
      region: c.region,
      bucket: c.bucket,
      accessKey: c.accessKey,
      secretKey: "",
      pathStyle: c.pathStyle,
      sslMode: c.sslMode,
      sshHostId: c.sshHostId,
      envTag: c.envTag,
    });
    setModalOpen(true);
  }

  async function saveForm() {
    if (!form.name.trim() || !form.endpoint.trim()) return;
    try {
      const saved = await devOpsIpc.s3ConnectionSave({
        ...form,
        secretKey: form.secretKey || null,
      });
      setModalOpen(false);
      await loadConnections();
      setActiveId(saved.id);
      pushToast("success", t("db.savedToast"));
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  async function handlePresign(key: string) {
    if (!activeConn || !activeBucket) return;
    const bound = bucketScope.bind({ connectionId: activeConn.id, bucket: activeBucket, key });
    try {
      const url = await devOpsIpc.s3PresignUrl(
        bound.payload.connectionId,
        bound.payload.bucket,
        bound.payload.key,
        900,
      );
      if (!bucketScope.isBoundValid(bound)) return;
      await navigator.clipboard?.writeText(url);
      pushToast("success", t("s3.presignCopied", { mins: 15 }));
    } catch (e) {
      if (bucketScope.isBoundValid(bound)) pushToast("error", String(e));
    }
  }

  async function handlePreview(key: string) {
    if (!activeConn || !activeBucket) return;
    const token = bucketScope.begin("preview");
    const targetConnId = activeConn.id;
    const targetBucket = activeBucket;
    setLoading(true);
    try {
      const result = await devOpsIpc.s3PreviewObject(targetConnId, targetBucket, key);
      if (!bucketScope.isCurrent(token, "preview")) return;
      setPreview(result);
    } catch (e) {
      if (bucketScope.isCurrent(token, "preview")) pushToast("error", String(e));
    } finally {
      if (bucketScope.isCurrent(token, "preview")) setLoading(false);
    }
  }

  async function handleUpload() {
    if (!activeConn || !activeBucket) return;
    const bound = bucketScope.bind({ connectionId: activeConn.id, bucket: activeBucket, prefix });
    try {
      const uploaded = await devOpsIpc.s3UploadFileDialog(
        bound.payload.connectionId,
        bound.payload.bucket,
        bound.payload.prefix,
      );
      if (uploaded) {
        pushToast("success", `Uploaded ${uploaded}`);
        if (bucketScope.isBoundValid(bound)) void loadObjects();
      }
    } catch (e) {
      if (bucketScope.isBoundValid(bound)) pushToast("error", String(e));
    }
  }

  async function handleDownload(key: string) {
    if (!activeConn || !activeBucket) return;
    const bound = bucketScope.bind({ connectionId: activeConn.id, bucket: activeBucket, key });
    try {
      const saved = await devOpsIpc.s3DownloadFileDialog(
        bound.payload.connectionId,
        bound.payload.bucket,
        bound.payload.key,
      );
      if (saved) pushToast("success", `Saved -> ${saved}`);
    } catch (e) {
      if (bucketScope.isBoundValid(bound)) pushToast("error", String(e));
    }
  }

  async function confirmDelete() {
    const target = deleteTarget;
    setDeleteTarget(null);
    if (!target || !bucketScope.isBoundValid(target)) return;
    try {
      await devOpsIpc.s3DeleteObject(
        target.payload.connectionId,
        target.payload.bucket,
        target.payload.key,
        true,
      );
      pushToast("success", `Deleted ${target.payload.key}`);
      if (!bucketScope.isBoundValid(target)) return;
      if (preview?.key === target.payload.key) setPreview(null);
      void loadObjects();
    } catch (e) {
      if (bucketScope.isBoundValid(target)) pushToast("error", String(e));
    }
  }

  const breadcrumbs = prefix.split("/").filter(Boolean);

  return (
    <div className="flex min-h-0 flex-1 overflow-hidden bg-bg text-xs text-neutral-200">
      <aside className="flex w-48 shrink-0 flex-col border-r border-edge bg-sidebar lg:w-56">
        <div className="flex h-10 shrink-0 items-center justify-between border-b border-edge px-3">
          <span className="truncate font-medium text-neutral-100">{t("s3.title")}</span>
          {connections.length > 0 && (
            <button
              type="button"
              title={t("s3.newConn")}
              onClick={openNew}
              className="ui-icon-btn ui-icon-btn-sm"
            >
              <Plus size={13} aria-hidden="true" />
            </button>
          )}
        </div>
        <div className="space-y-1 border-b border-edge p-2">
          {connections.length === 0 ? (
            <div className="px-2 py-4 text-center text-[11px] text-weak">—</div>
          ) : (
            connections.map((c) => (
              <div key={c.id} data-active={c.id === activeId} className="ui-sidebar-item group">
                <button
                  type="button"
                  title={`${c.name} (${c.provider.toUpperCase()})`}
                  onClick={() => {
                    if (c.id === activeId) return;
                    setActiveId(c.id);
                  }}
                  className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
                >
                  <HardDrive size={12} className="shrink-0" aria-hidden="true" />
                  <span className="truncate">{c.name}</span>
                  <span className="ml-auto hidden shrink-0 rounded border border-edge bg-panel px-1 py-0.5 font-mono text-[9px] uppercase text-weak lg:inline-flex">
                    {c.provider}
                  </span>
                </button>
                <button
                  type="button"
                  aria-label={t("s3.editConn")}
                  onClick={() => openEdit(c)}
                  className="opacity-0 text-weak transition-opacity hover:text-neutral-100 group-hover:opacity-100"
                >
                  <Pencil size={11} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  aria-label={t("common.delete")}
                  onClick={() => setDeleteConnTarget(c)}
                  className="opacity-0 text-weak transition-opacity hover:text-danger group-hover:opacity-100"
                >
                  <Trash2 size={11} aria-hidden="true" />
                </button>
              </div>
            ))
          )}
        </div>

        {activeConn && (
          <div className="min-h-0 flex-1 overflow-y-auto p-2">
            <div className="mb-1.5 px-1.5 text-[10px] font-medium tracking-wider text-weak">
              {t("s3.buckets")} ({buckets.length})
            </div>
            {buckets.length === 0 ? (
              <p className="px-1.5 py-2 text-[11px] text-weak">{t("s3.noBuckets")}</p>
            ) : (
              buckets.map((b) => (
                <button
                  key={b.name}
                  type="button"
                  data-active={activeBucket === b.name}
                  onClick={() => {
                    if (activeBucket === b.name) return;
                    setItems([]);
                    setPreview(null);
                    setDeleteTarget(null);
                    setActiveBucket(b.name);
                    setPrefix("");
                  }}
                  className="ui-sidebar-item w-full text-left font-mono text-[11px]"
                >
                  <Folder size={12} className="shrink-0 text-weak" aria-hidden="true" />
                  <span className="truncate">{b.name}</span>
                </button>
              ))
            )}
          </div>
        )}
      </aside>

      <main className="flex min-h-0 min-w-0 flex-1 flex-col">
        <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-panel px-3.5 py-2">
          {activeConn && (
            <span
              title={`${activeConn.name} · ${activeConn.endpoint}`}
              className="inline-flex max-w-[240px] shrink-0 items-center gap-1.5 rounded-md border border-edge bg-bg px-2 py-0.5 text-[11px] font-medium text-neutral-100"
            >
              <HardDrive size={11} className="shrink-0 text-weak" aria-hidden="true" />
              <span className="truncate">{activeConn.name}</span>
              <span className="shrink-0 font-mono text-[9.5px] uppercase text-weak">
                {activeConn.provider}
              </span>
            </span>
          )}
          <nav aria-label="Object path" className="files-crumb-bar">
            <button
              type="button"
              aria-current={breadcrumbs.length === 0 ? "location" : undefined}
              onClick={() => setPrefix("")}
              className="files-crumb-btn font-mono"
            >
              {activeBucket || "—"}
            </button>
            {breadcrumbs.map((seg, idx) => (
              <span key={idx} className="inline-flex items-center gap-0.5 text-weak">
                <ChevronRight size={11} aria-hidden="true" />
                <button
                  type="button"
                  aria-current={idx === breadcrumbs.length - 1 ? "location" : undefined}
                  onClick={() => setPrefix(`${breadcrumbs.slice(0, idx + 1).join("/")}/`)}
                  className="files-crumb-btn font-mono"
                >
                  {seg}
                </button>
              </span>
            ))}
          </nav>
          <div className="flex items-center gap-1.5">
            {activeBucket && (
              <button
                type="button"
                onClick={() => void handleUpload()}
                className="ui-btn ui-btn-primary ui-btn-sm"
              >
                <Upload size={12} aria-hidden="true" />
                {t("s3.upload")}
              </button>
            )}
            <button
              type="button"
              disabled={loading || !activeBucket}
              onClick={() => void loadObjects()}
              className="ui-btn ui-btn-secondary ui-btn-sm"
            >
              <RefreshCw size={11} className={loading ? "animate-spin" : ""} aria-hidden="true" />
              {t("hostOps.refresh")}
            </button>
          </div>
        </div>

        {error && (
          <div className="border-b border-danger/30 bg-danger/10 px-3.5 py-2 text-xs text-danger">
            {error}
          </div>
        )}

        <div className="flex min-h-0 flex-1 overflow-hidden">
          <div
            ref={s3Virtual.containerRef}
            onScroll={s3Virtual.onScroll}
            className="min-h-0 flex-1 overflow-auto"
          >
            {!activeConn ? (
              <div className="ui-empty-state h-full">
                <div className="ui-empty-icon">
                  <HardDrive size={20} aria-hidden="true" />
                </div>
                <div className="text-sm font-medium text-neutral-100">{t("s3.noBuckets")}</div>
                <button type="button" onClick={openNew} className="ui-btn ui-btn-primary mt-1">
                  <Plus size={13} aria-hidden="true" />
                  {t("s3.newConn")}
                </button>
              </div>
            ) : items.length === 0 ? (
              <div className="ui-empty-state h-full">
                <div className="ui-empty-icon">
                  <Folder size={18} aria-hidden="true" />
                </div>
                <div className="text-xs text-weak">{loading ? t("db.running") : t("s3.noObjects")}</div>
              </div>
            ) : (
              <table className="w-full table-fixed border-collapse text-left font-mono text-[11px]">
                <thead className="sticky top-0 bg-sidebar text-weak">
                  <tr>
                    <th className="border-b border-edge px-3 py-1.5">{t("s3.colName")}</th>
                    <th className="w-20 border-b border-edge px-2 py-1.5 text-right">{t("s3.colSize")}</th>
                    <th className="hidden w-36 border-b border-edge px-2 py-1.5 lg:table-cell">
                      {t("s3.colModified")}
                    </th>
                    <th className="w-20 border-b border-edge px-3 py-1.5 text-right lg:w-28">
                      {t("s3.colActions")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {s3Virtual.topSpacerPx > 0 && (
                    <tr aria-hidden="true">
                      <td colSpan={4} style={{ height: s3Virtual.topSpacerPx, padding: 0 }} />
                    </tr>
                  )}
                  {items.slice(s3Virtual.startIndex, s3Virtual.endIndex).map((item) => (
                    <tr key={item.key} className="border-b border-edge/50 hover:bg-panel/60">
                      <td className="px-3 py-1.5">
                        <button
                          type="button"
                          onClick={() => (item.isDir ? setPrefix(item.key) : void handlePreview(item.key))}
                          title={item.name}
                          className="flex w-full min-w-0 items-center gap-1.5 text-left text-neutral-100 hover:underline"
                        >
                          {item.isDir ? (
                            <Folder size={12} className="shrink-0 text-neutral-400" />
                          ) : (
                            <FileText size={12} className="shrink-0 text-weak" />
                          )}
                          <span className="min-w-0 flex-1 truncate">{item.name}</span>
                        </button>
                      </td>
                      <td className="px-2 py-1.5 text-right text-weak">
                        {item.isDir ? "—" : formatBytes(item.size)}
                      </td>
                      <td className="hidden px-2 py-1.5 text-weak lg:table-cell">
                        {item.lastModified || "—"}
                      </td>
                      <td className="relative px-3 py-1.5 text-right">
                        {!item.isDir && (
                          <div className="inline-flex items-center gap-1">
                            <button
                              type="button"
                              title={t("s3.download")}
                              aria-label={`${t("s3.download")} ${item.name}`}
                              onClick={() => void handleDownload(item.key)}
                              className="rounded border border-edge p-1 text-weak hover:bg-raised hover:text-neutral-100"
                            >
                              <Download size={10} />
                            </button>
                            <div className="hidden items-center gap-1 lg:inline-flex">
                              <button
                                type="button"
                                title={t("s3.preview")}
                                aria-label={`${t("s3.preview")} ${item.name}`}
                                onClick={() => void handlePreview(item.key)}
                                className="rounded border border-edge p-1 text-weak hover:bg-raised hover:text-neutral-100"
                              >
                                <Eye size={10} />
                              </button>
                              <button
                                type="button"
                                title={t("s3.presign")}
                                aria-label={`${t("s3.presign")} ${item.name}`}
                                onClick={() => void handlePresign(item.key)}
                                className="rounded border border-edge p-1 text-weak hover:bg-raised hover:text-neutral-100"
                              >
                                <Link2 size={10} />
                              </button>
                              <button
                                type="button"
                                title={t("s3.delete")}
                                aria-label={`${t("s3.delete")} ${item.name}`}
                                onClick={() => {
                                  if (!activeConn || !activeBucket) return;
                                  setDeleteTarget(
                                    bucketScope.bind({
                                      connectionId: activeConn.id,
                                      bucket: activeBucket,
                                      key: item.key,
                                    }),
                                  );
                                }}
                                className="rounded border border-edge p-1 text-weak hover:bg-raised hover:text-danger"
                              >
                                <Trash2 size={10} />
                              </button>
                            </div>
                            <button
                              type="button"
                              title={t("s3.moreActions")}
                              aria-label={`${t("s3.moreActions")} ${item.name}`}
                              aria-expanded={openMenuKey === item.key}
                              onClick={() => setOpenMenuKey((k) => (k === item.key ? null : item.key))}
                              className="rounded border border-edge p-1 text-weak hover:bg-raised hover:text-neutral-100 lg:hidden"
                            >
                              <MoreHorizontal size={10} />
                            </button>
                            {openMenuKey === item.key && (
                              <div className="absolute right-3 top-full z-20 mt-1 flex min-w-28 flex-col rounded-md border border-edge bg-panel p-1 text-left font-sans text-[11px] shadow-xl lg:hidden">
                                <button
                                  type="button"
                                  onClick={() => {
                                    setOpenMenuKey(null);
                                    void handlePreview(item.key);
                                  }}
                                  className="flex items-center gap-1.5 rounded px-2 py-1 text-neutral-200 hover:bg-raised"
                                >
                                  <Eye size={11} />
                                  {t("s3.preview")}
                                </button>
                                <button
                                  type="button"
                                  onClick={() => {
                                    setOpenMenuKey(null);
                                    void handlePresign(item.key);
                                  }}
                                  className="flex items-center gap-1.5 rounded px-2 py-1 text-neutral-200 hover:bg-raised"
                                >
                                  <Link2 size={11} />
                                  {t("s3.presign")}
                                </button>
                                <button
                                  type="button"
                                  onClick={() => {
                                    setOpenMenuKey(null);
                                    if (!activeConn || !activeBucket) return;
                                    setDeleteTarget(
                                      bucketScope.bind({
                                        connectionId: activeConn.id,
                                        bucket: activeBucket,
                                        key: item.key,
                                      }),
                                    );
                                  }}
                                  className="flex items-center gap-1.5 rounded px-2 py-1 text-danger hover:bg-danger/10"
                                >
                                  <Trash2 size={11} />
                                  {t("s3.delete")}
                                </button>
                              </div>
                            )}
                          </div>
                        )}
                      </td>
                    </tr>
                  ))}
                  {s3Virtual.bottomSpacerPx > 0 && (
                    <tr aria-hidden="true">
                      <td colSpan={4} style={{ height: s3Virtual.bottomSpacerPx, padding: 0 }} />
                    </tr>
                  )}
                </tbody>
              </table>
            )}
          </div>

          {preview && (
            <aside className="flex w-96 shrink-0 flex-col border-l border-edge bg-sidebar">
              <div className="flex items-center justify-between gap-2 border-b border-edge px-3 py-2">
                <span
                  className="min-w-0 flex-1 truncate font-mono text-[11px] text-neutral-100"
                  title={preview.key}
                >
                  {preview.key}
                </span>
                <div className="flex shrink-0 items-center gap-1">
                  <button
                    type="button"
                    onClick={() =>
                      askAi({
                        prompt: `请分析对象存储文件 s3://${preview.bucket}/${preview.key} 的内容：`,
                        selection: preview.text.slice(0, 5000),
                      })
                    }
                    className="toolbar-button text-[10px]"
                  >
                    <Bot size={10} />
                    AI
                  </button>
                  <button
                    type="button"
                    onClick={() => setPreview(null)}
                    className="text-weak hover:text-neutral-100"
                  >
                    <X size={12} />
                  </button>
                </div>
              </div>
              <pre className="min-h-0 flex-1 overflow-auto p-2.5 font-mono text-[10.5px] leading-relaxed text-neutral-200">
                {preview.text}
              </pre>
            </aside>
          )}
        </div>
      </main>

      {modalOpen && (
        <div
          role="dialog"
          aria-modal="true"
          aria-label={editing ? t("s3.editConn") : t("s3.newConn")}
          onClick={(e) => {
            if (e.target === e.currentTarget) setModalOpen(false);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") setModalOpen(false);
          }}
          className="fixed inset-0 z-50 grid place-items-center bg-black/70 p-4"
        >
          <div className="max-h-[90vh] w-full max-w-lg overflow-y-auto rounded-xl border border-edge bg-panel p-5 text-xs shadow-2xl">
            <div className="mb-4 flex items-center justify-between">
              <h3 className="text-sm font-semibold text-neutral-100">
                {editing ? t("s3.editConn") : t("s3.newConn")}
              </h3>
              <button type="button" onClick={() => setModalOpen(false)} className="toolbar-button">
                <X size={14} />
              </button>
            </div>
            <div className="space-y-3">
              <div className="grid grid-cols-2 gap-3">
                <label className="block">
                  <span className="mb-1 block text-weak">{t("db.name")}</span>
                  <input
                    className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 text-neutral-100"
                    value={form.name}
                    onChange={(e) => setForm({ ...form, name: e.target.value })}
                    placeholder="internal-minio"
                  />
                </label>
                <label className="block">
                  <span className="mb-1 block text-weak">{t("s3.provider")}</span>
                  <Select
                    aria-label={t("s3.provider")}
                    className="w-full"
                    value={form.provider}
                    options={[
                      { value: "minio", label: "MinIO / Ceph RGW" },
                      { value: "s3", label: "AWS S3" },
                      { value: "r2", label: "Cloudflare R2" },
                      { value: "oss", label: "Aliyun OSS" },
                      { value: "cos", label: "Tencent COS" },
                    ]}
                    onValueChange={(v) => setForm({ ...form, provider: v, pathStyle: v === "minio" })}
                  />
                </label>
              </div>
              <label className="block">
                <span className="mb-1 block text-weak">{t("s3.endpoint")}</span>
                <input
                  className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
                  value={form.endpoint}
                  onChange={(e) => setForm({ ...form, endpoint: e.target.value })}
                  placeholder="https://s3.amazonaws.com"
                />
              </label>
              <div className="grid grid-cols-2 gap-3">
                <label className="block">
                  <span className="mb-1 block text-weak">{t("s3.region")}</span>
                  <input
                    className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
                    value={form.region ?? ""}
                    onChange={(e) => setForm({ ...form, region: e.target.value })}
                  />
                </label>
                <label className="block">
                  <span className="mb-1 block text-weak">{t("s3.bucket")}</span>
                  <input
                    className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
                    value={form.bucket ?? ""}
                    onChange={(e) => setForm({ ...form, bucket: e.target.value })}
                  />
                </label>
              </div>
              <div className="grid grid-cols-2 gap-3">
                <label className="block">
                  <span className="mb-1 block text-weak">{t("s3.accessKey")}</span>
                  <input
                    className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 font-mono text-neutral-100"
                    value={form.accessKey ?? ""}
                    onChange={(e) => setForm({ ...form, accessKey: e.target.value })}
                  />
                </label>
                <label className="block">
                  <span className="mb-1 block text-weak">{t("s3.secretKey")}</span>
                  <input
                    type="password"
                    className="w-full rounded-md border border-edge bg-bg px-2.5 py-1.5 text-neutral-100"
                    value={form.secretKey ?? ""}
                    onChange={(e) => setForm({ ...form, secretKey: e.target.value })}
                    placeholder={editing ? t("db.passwordPlaceholder") : ""}
                  />
                </label>
              </div>
              <div className="grid grid-cols-2 gap-3">
                <label className="block">
                  <span className="mb-1 block text-weak">{t("db.sshTunnel")}</span>
                  <Select
                    aria-label={t("db.sshTunnel")}
                    className="w-full"
                    value={form.sshHostId ? String(form.sshHostId) : ""}
                    options={[
                      { value: "", label: t("db.sshTunnelNone") },
                      ...sshHosts.map((h) => ({ value: String(h.id), label: `${h.alias} (${h.host})` })),
                    ]}
                    onValueChange={(v) => setForm({ ...form, sshHostId: v ? Number(v) : null })}
                  />
                </label>
                <label className="block">
                  <span className="mb-1 block text-weak">{t("db.envTag")}</span>
                  <Select
                    aria-label={t("db.envTag")}
                    className="w-full"
                    value={form.envTag ?? ""}
                    options={[
                      { value: "", label: t("db.envNone") },
                      { value: "dev", label: "DEV" },
                      { value: "staging", label: "STAGING" },
                      { value: "prod", label: "PROD" },
                    ]}
                    onValueChange={(v) => setForm({ ...form, envTag: v })}
                  />
                </label>
              </div>
              <label className="flex items-center gap-2 text-neutral-200">
                <input
                  type="checkbox"
                  checked={Boolean(form.pathStyle)}
                  onChange={(e) => setForm({ ...form, pathStyle: e.target.checked })}
                  className="accent-neutral-200"
                />
                {t("s3.pathStyle")}
              </label>
            </div>
            <div className="mt-5 flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setModalOpen(false)}
                className="rounded-md border border-edge px-3 py-1.5 text-weak hover:bg-raised"
              >
                {t("common.cancel")}
              </button>
              <button
                type="button"
                onClick={() => void saveForm()}
                className="rounded-md border border-edge bg-raised px-3.5 py-1.5 font-medium text-neutral-100 hover:bg-neutral-700/60"
              >
                {t("common.save")}
              </button>
            </div>
          </div>
        </div>
      )}

      {deleteTarget && (
        <ConfirmDialog
          title={t("s3.delete")}
          message={`s3://${deleteTarget.payload.bucket}/${deleteTarget.payload.key}`}
          confirmLabel={t("s3.delete")}
          danger
          onConfirm={() => void confirmDelete()}
          onCancel={() => setDeleteTarget(null)}
        />
      )}

      {deleteConnTarget && (
        <ConfirmDialog
          title={t("common.delete")}
          message={`${deleteConnTarget.envTag.toLowerCase() === "prod" ? "[PROD] " : ""}${deleteConnTarget.name} (${deleteConnTarget.provider})`}
          confirmLabel={t("common.delete")}
          danger
          onConfirm={() => {
            const target = deleteConnTarget;
            setDeleteConnTarget(null);
            void devOpsIpc.s3ConnectionDelete(target.id).then(() => {
              if (activeId === target.id) setActiveId("");
              void loadConnections();
            });
          }}
          onCancel={() => setDeleteConnTarget(null)}
        />
      )}
    </div>
  );
}
