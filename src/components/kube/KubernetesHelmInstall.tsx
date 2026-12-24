import { useEffect, useMemo, useState } from "react";
import ReactMarkdown from "react-markdown";
import { BookOpen, FileCode, Loader2, PackagePlus, SlidersHorizontal } from "lucide-react";
import type { KubeResourceRow, KubeScope } from "../../lib/kube";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import { clusterToolsIpc, type HelmChartDetail } from "../../lib/clusterToolsIpc";
import { applyHelmFormField, extractHelmFormFields } from "../../lib/helmValuesForm";
import { Combobox } from "../Combobox";
import { Select } from "../Select";
import { HelmValuesEditor } from "./HelmValuesEditor";

const field = "min-w-0 rounded border border-edge bg-raised px-2.5 py-2 text-xs";

type HelmInstallTab = "yaml" | "form" | "readme";

export function KubernetesHelmInstall({
  scope,
  chart,
  namespaces,
  onInstalled,
}: {
  scope: KubeScope;
  chart: KubeResourceRow;
  namespaces: string[];
  onInstalled: (namespace: string) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const options = [...new Set([scope.namespace, ...namespaces].filter(Boolean))];
  const [namespace, setNamespace] = useState(scope.namespace);
  const [chartRef, setChartRef] = useState(chart.name);
  const [version, setVersion] = useState(chart.columns[0] || "");
  const [release, setRelease] = useState("");
  const [values, setValues] = useState("");
  const [defaultValues, setDefaultValues] = useState<string | null>(null);
  const [loadingDefaults, setLoadingDefaults] = useState(false);
  const [detail, setDetail] = useState<HelmChartDetail | null>(null);
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [activeTab, setActiveTab] = useState<HelmInstallTab>("yaml");
  const [preview, setPreview] = useState<{ id: number; summary: string }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [installed, setInstalled] = useState(false);

  useEffect(() => {
    if (!open) return;
    const target = chartRef.trim();
    if (!target) return;
    let alive = true;
    setLoadingDetail(true);
    void Promise.resolve(clusterToolsIpc.helmChartDetail(target, version.trim() || undefined))
      .then((res) => {
        if (!alive || !res) return;
        setDetail(res);
        if (res.defaultValues && defaultValues === null) {
          setDefaultValues(res.defaultValues);
        }
      })
      .catch(() => {
        // Offline / mocked environment: leave basic editor functional
      })
      .finally(() => {
        if (alive) setLoadingDetail(false);
      });
    return () => {
      alive = false;
    };
  }, [open, chartRef, version]);

  const versionOptions = useMemo(
    () =>
      (detail?.versions ?? []).map((v) => ({
        value: v.chartVersion,
        label: v.chartVersion,
        hint: v.appVersion ? `app ${v.appVersion}` : undefined,
      })),
    [detail],
  );

  const formSourceYaml = values.trim() ? values : (defaultValues ?? detail?.defaultValues ?? "");
  const formFields = useMemo(() => extractHelmFormFields(formSourceYaml), [formSourceYaml]);

  async function loadDefaultValues() {
    const targetChart = chartRef.trim();
    if (!targetChart) return;
    setLoadingDefaults(true);
    setError("");
    try {
      const yaml = await ipc.helmChartValues(targetChart, version.trim() || null);
      setDefaultValues(yaml);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setLoadingDefaults(false);
    }
  }

  async function run(commit: boolean) {
    setBusy(true);
    setError("");
    try {
      if (commit && preview) {
        await ipc.kubeHelmCommit(preview.id);
        setPreview(undefined);
        setInstalled(true);
      } else {
        setPreview(
          await ipc.kubeHelmPrepare({ ...scope, namespace }, release.trim(), 0, {
            kind: "install",
            chart: chartRef.trim(),
            version: version.trim(),
            values: values || "{}\n",
          }),
        );
      }
    } catch (err) {
      setError(String(err));
      if (commit) setPreview(undefined);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section aria-label="安装 Helm Chart" className="mt-4 space-y-2">
      <button
        type="button"
        className="toolbar-button"
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
      >
        <PackagePlus size={15} />
        安装 Chart
      </button>
      {open &&
        (installed ? (
          <div className="flex items-center gap-2">
            <p role="status" className="text-ok">
              发布已安装。
            </p>
            <button type="button" className="toolbar-button" onClick={() => onInstalled(namespace)}>
              查看 Releases
            </button>
          </div>
        ) : (
          <form
            className="grid gap-2.5 border-t border-edge pt-3"
            onSubmit={(event) => {
              event.preventDefault();
              void run(!!preview);
            }}
          >
            {detail && (detail.appVersion || detail.description) && (
              <div className="flex flex-wrap items-center gap-2 rounded-md border border-edge bg-panel px-2.5 py-1.5 text-[11px]">
                {detail.appVersion && (
                  <span className="rounded bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
                    {t("helmStore.appVersion")}: {detail.appVersion}
                  </span>
                )}
                {detail.description && (
                  <span className="min-w-0 flex-1 truncate text-weak">{detail.description}</span>
                )}
              </div>
            )}

            <div className="grid gap-2 grid-cols-[repeat(auto-fit,minmax(min(100%,224px),1fr))]">
              <label className="grid gap-1">
                <span>Chart 引用（支持 OCI）</span>
                <input
                  aria-label="Chart 引用"
                  className={`${field} font-mono`}
                  value={chartRef}
                  onChange={(event) => setChartRef(event.target.value)}
                  placeholder="repo/chart 或 oci://registry/chart"
                  required
                  disabled={busy || !!preview}
                />
              </label>
              <div className="grid gap-1">
                <span>Chart 版本（可选）</span>
                <Combobox
                  aria-label="Chart 版本"
                  value={version}
                  options={versionOptions}
                  placeholder="留空安装最新版本"
                  disabled={busy || !!preview}
                  inputClassName="py-2 text-xs"
                  onChange={setVersion}
                />
              </div>
            </div>
            <div className="grid gap-2 grid-cols-[repeat(auto-fit,minmax(min(100%,224px),1fr))]">
              <label className="grid gap-1">
                <span>发布名称</span>
                <input
                  aria-label="发布名称"
                  className={field}
                  value={release}
                  onChange={(event) => setRelease(event.target.value)}
                  required
                  maxLength={53}
                  disabled={busy || !!preview}
                />
              </label>
              <label className="grid gap-1">
                <span>命名空间</span>
                <Select
                  aria-label="发布命名空间"
                  value={namespace}
                  disabled={busy || !!preview}
                  options={[
                    { value: "", label: "选择命名空间", disabled: true },
                    ...options.map((value) => ({ value, label: value })),
                  ]}
                  onValueChange={setNamespace}
                />
              </label>
            </div>

            {/* 3-Tab Chart Store Workbench: YAML | Visual Values Form | README */}
            <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge pb-1.5">
              <div
                role="tablist"
                aria-label={t("helmStore.tabYaml")}
                className="flex items-center gap-1 text-xs"
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={activeTab === "yaml"}
                  onClick={() => setActiveTab("yaml")}
                  className={`inline-flex items-center gap-1 rounded px-2 py-1 transition-colors ${
                    activeTab === "yaml"
                      ? "bg-panel font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  <FileCode size={12} aria-hidden="true" />
                  {t("helmStore.tabYaml")}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={activeTab === "form"}
                  onClick={() => setActiveTab("form")}
                  className={`inline-flex items-center gap-1 rounded px-2 py-1 transition-colors ${
                    activeTab === "form"
                      ? "bg-panel font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  <SlidersHorizontal size={12} aria-hidden="true" />
                  {t("helmStore.tabForm")}
                  {formFields.length > 0 && (
                    <span className="rounded bg-bg px-1 font-mono text-[10px] text-weak">
                      {formFields.length}
                    </span>
                  )}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={activeTab === "readme"}
                  onClick={() => setActiveTab("readme")}
                  className={`inline-flex items-center gap-1 rounded px-2 py-1 transition-colors ${
                    activeTab === "readme"
                      ? "bg-panel font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  <BookOpen size={12} aria-hidden="true" />
                  {t("helmStore.tabReadme")}
                </button>
              </div>
              {loadingDetail && (
                <span className="inline-flex items-center gap-1 text-[11px] text-weak">
                  <Loader2 size={11} className="animate-spin" aria-hidden="true" />
                  {t("helmStore.loadingDetail")}
                </span>
              )}
            </div>

            {activeTab === "readme" && (
              <div className="max-h-72 overflow-y-auto rounded-lg border border-edge bg-panel p-3 text-xs leading-relaxed text-neutral-200 prose prose-invert prose-xs max-w-none">
                {detail?.readme?.trim() ? (
                  <ReactMarkdown>{detail.readme}</ReactMarkdown>
                ) : (
                  <p className="text-weak">{t("helmStore.noReadme")}</p>
                )}
              </div>
            )}

            {activeTab === "form" && (
              <div className="space-y-2 rounded-lg border border-edge bg-panel p-3">
                {formFields.length === 0 ? (
                  <p className="text-xs text-weak">{t("helmStore.formEmpty")}</p>
                ) : (
                  <div className="grid max-h-64 gap-2 overflow-y-auto pr-1 grid-cols-[repeat(auto-fit,minmax(min(100%,224px),1fr))]">
                    {formFields.map((f) => (
                      <div
                        key={f.path}
                        className="flex flex-col gap-1 rounded border border-edge/80 bg-bg px-2.5 py-2 text-xs"
                      >
                        <span className="truncate font-mono text-[11px] text-neutral-300" title={f.path}>
                          {f.path}
                        </span>
                        {f.kind === "boolean" ? (
                          <label className="inline-flex cursor-pointer items-center gap-2 text-[11px] text-neutral-200">
                            <input
                              type="checkbox"
                              aria-label={f.path}
                              disabled={busy || !!preview}
                              checked={f.value === "true"}
                              onChange={(e) => {
                                const base = values.trim() ? values : formSourceYaml;
                                setValues(applyHelmFormField(base, f, e.target.checked ? "true" : "false"));
                              }}
                              className="accent-neutral-200"
                            />
                            <span className="font-mono">{f.value}</span>
                          </label>
                        ) : (
                          <input
                            type={f.kind === "number" ? "number" : "text"}
                            aria-label={f.path}
                            disabled={busy || !!preview}
                            value={f.value}
                            onChange={(e) => {
                              const base = values.trim() ? values : formSourceYaml;
                              setValues(applyHelmFormField(base, f, e.target.value));
                            }}
                            className="rounded border border-edge bg-panel px-2 py-1 font-mono text-[11px] text-neutral-100 focus:border-neutral-400 focus:outline-none"
                          />
                        )}
                      </div>
                    ))}
                  </div>
                )}
              </div>
            )}

            {activeTab === "yaml" && (
              <>
                <div className="space-y-1.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-xs">Values YAML</span>
                    <button
                      type="button"
                      className="toolbar-button text-accent"
                      disabled={busy || loadingDefaults || !chartRef.trim()}
                      onClick={() => void loadDefaultValues()}
                    >
                      <FileCode size={13} aria-hidden="true" />
                      {loadingDefaults ? "读取默认 values…" : "查看默认 values.yaml"}
                    </button>
                  </div>
                  <HelmValuesEditor
                    ariaLabel="Values YAML"
                    value={values}
                    onChange={setValues}
                    disabled={busy || !!preview}
                    placeholder="# 覆盖 Chart 默认配置"
                  />
                </div>
                {defaultValues !== null && (
                  <section
                    aria-label="Chart 默认 values.yaml"
                    className="space-y-1.5 rounded border border-edge bg-panel p-2.5"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="text-[11px] font-medium text-neutral-100">
                        默认 values.yaml（只读）
                      </span>
                      <div className="flex items-center gap-1.5">
                        <button
                          type="button"
                          className="toolbar-button text-accent"
                          disabled={busy || !!preview}
                          onClick={() => {
                            setValues(defaultValues);
                            setDefaultValues(null);
                          }}
                        >
                          填入编辑器
                        </button>
                        <button
                          type="button"
                          className="toolbar-button"
                          onClick={() => setDefaultValues(null)}
                        >
                          收起
                        </button>
                      </div>
                    </div>
                    <HelmValuesEditor
                      ariaLabel="默认 values.yaml 预览"
                      value={defaultValues}
                      onChange={() => {}}
                      readOnly
                    />
                  </section>
                )}
              </>
            )}

            {preview && <p className="border border-edge bg-raised p-2">{preview.summary}</p>}
            {error && (
              <p role="alert" className="break-words text-danger">
                {error}
              </p>
            )}
            <div className="flex flex-wrap gap-2">
              {preview && (
                <button
                  type="button"
                  className="toolbar-button"
                  disabled={busy}
                  onClick={() => setPreview(undefined)}
                >
                  返回编辑
                </button>
              )}
              <button
                className="toolbar-button text-accent"
                disabled={busy || !namespace || !release.trim() || !chartRef.trim()}
              >
                {busy ? "正在处理…" : preview ? "确认安装" : "预览安装"}
              </button>
            </div>
          </form>
        ))}
    </section>
  );
}
