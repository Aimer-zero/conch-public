import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Box,
  Download,
  RefreshCw,
  ScanSearch,
  Search,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  X,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { useI18n } from "../../lib/i18n";
import { clusterToolsIpc } from "../../lib/clusterToolsIpc";
import type {
  KubeAffectedWorkload,
  KubeComplianceFinding,
  KubeCveFinding,
  KubeScope,
  KubeSecurityCenterReport,
} from "../../lib/kube";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";

type SecurityTab = "cves" | "images" | "sbom" | "compliance" | "roles";

function severityBadgeCls(severity: string): string {
  switch (severity) {
    case "critical":
      return "border-danger/40 bg-danger/12 text-danger";
    case "high":
      return "border-warn/40 bg-warn/12 text-warn";
    case "medium":
      return "border-neutral-500/40 bg-raised text-neutral-200";
    default:
      return "border-edge bg-bg text-weak";
  }
}

export function formatSecurityReportMarkdown(report: KubeSecurityCenterReport, clusterLabel: string): string {
  const lines: string[] = [
    `# Kubernetes Security Center Report — ${clusterLabel}`,
    "",
    `- **Namespace**: \`${report.namespace || "All Namespaces"}\``,
    `- **Security Score**: **${report.score}/100**`,
    `- **Trivy Operator**: ${report.trivyOperatorDetected ? "Detected" : "Not detected"}`,
    `- **CVE Summary**: Critical ${report.cveCounts.critical} · High ${report.cveCounts.high} · Medium ${report.cveCounts.medium} · Low ${report.cveCounts.low}`,
    `- **Compliance Findings**: Critical ${report.auditCounts.critical} · High ${report.auditCounts.high} · Medium ${report.auditCounts.medium} · Low ${report.auditCounts.low}`,
    "",
  ];
  if (report.cves.length > 0) {
    lines.push(
      "## Top CVEs",
      "",
      "| Severity | CVE | Package | Installed | Fixed | Image |",
      "| --- | --- | --- | --- | --- | --- |",
    );
    for (const cve of report.cves.slice(0, 50)) {
      lines.push(
        `| ${cve.severity.toUpperCase()} | ${cve.cveId} | ${cve.packageName} | ${cve.installedVersion} | ${cve.fixedVersion || "-"} | \`${cve.image}\` |`,
      );
    }
    lines.push("");
  }
  if (report.compliance.length > 0) {
    lines.push("## Compliance & RBAC Findings", "");
    for (const item of report.compliance.slice(0, 50)) {
      lines.push(
        `- **[${item.severity.toUpperCase()} · ${item.ruleCode}]** \`${item.namespace ? `${item.namespace}/` : ""}${item.name}\` — ${item.summary} (${item.remediation})`,
      );
    }
    lines.push("");
  }
  if (report.combinedRoles && report.combinedRoles.length > 0) {
    lines.push(
      "## Combined Roles (RBAC Risk Matrix)",
      "",
      "| Risk | Kind | Name | Namespace | Subjects | Flags |",
      "| --- | --- | --- | --- | --- | --- |",
    );
    for (const r of report.combinedRoles.slice(0, 50)) {
      lines.push(
        `| ${r.riskLevel.toUpperCase()} | ${r.kind} | \`${r.name}\` | ${r.namespace || "-"} | ${r.subjectCount} | ${r.riskFlags.join(", ") || "-"} |`,
      );
    }
  }
  return lines.join("\n");
}

function downloadBlob(filename: string, content: string, mime: string) {
  try {
    const blob = new Blob([content], { type: mime });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = filename;
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  } catch {
    void navigator.clipboard?.writeText(content);
  }
}

export function KubernetesSecurityCenter({
  scope,
  label,
  onClose,
  onOpenResource,
}: {
  scope: KubeScope;
  label: string;
  onClose: () => void;
  onOpenResource: (target: { resourceKind: string; namespace: string; uid: string; name: string }) => void;
}) {
  const { t } = useI18n();
  const [report, setReport] = useState<KubeSecurityCenterReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [tab, setTab] = useState<SecurityTab>("cves");
  const [search, setSearch] = useState("");
  const [severityFilter, setSeverityFilter] = useState("all");
  const [categoryFilter, setCategoryFilter] = useState("all");
  const [scanningImage, setScanningImage] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const data = await ipc.kubeSecurityCenterReport(scope);
      setReport(data);
      if (!data.trivyOperatorDetected && data.cves.length === 0 && data.compliance.length > 0) {
        setTab("compliance");
      }
    } catch (reason) {
      setError(String(reason));
    } finally {
      setLoading(false);
    }
  }, [scope]);

  useEffect(() => {
    void load();
  }, [load]);

  const handleScanLocalImage = async (image: string) => {
    if (scanningImage) return;
    setScanningImage(image);
    try {
      const res = await ipc.kubeSecurityScanImage(image);
      setReport((prev) => {
        if (!prev) return prev;
        const images = prev.images.map((item) => {
          if (item.image !== image) return item;
          const findings = res.findings.map((f) => ({
            ...f,
            namespace: item.namespace,
            affectedWorkloads: item.affectedWorkloads,
          }));
          return {
            ...item,
            source: `local-${res.scanner}`,
            counts: res.counts,
            findings,
          };
        });
        const mergedCves = [
          ...prev.cves.filter((c) => c.image !== image),
          ...(images.find((i) => i.image === image)?.findings ?? []),
        ];
        const cveCounts = images.reduce(
          (acc, img) => ({
            critical: acc.critical + img.counts.critical,
            high: acc.high + img.counts.high,
            medium: acc.medium + img.counts.medium,
            low: acc.low + img.counts.low,
            unknown: acc.unknown + img.counts.unknown,
          }),
          { critical: 0, high: 0, medium: 0, low: 0, unknown: 0 },
        );
        return { ...prev, images, cves: mergedCves, cveCounts };
      });
    } catch (reason) {
      useToastStore.getState().push("error", String(reason));
    } finally {
      setScanningImage(null);
    }
  };

  const handleAskAi = (prompt: string) => {
    void navigator.clipboard?.writeText(prompt);
    useToastStore.getState().push("info", t("kube.security.aiPromptCopied"));
  };

  const handleExport = async (format: "md" | "json" | "sarif" | "sbom") => {
    if (!report) return;
    const slug = label.replace(/[^a-zA-Z0-9_-]+/g, "-") || "cluster";
    try {
      if (format === "md") {
        downloadBlob(
          `conch-security-${slug}.md`,
          formatSecurityReportMarkdown(report, label),
          "text/markdown;charset=utf-8",
        );
      } else if (format === "json") {
        downloadBlob(
          `conch-security-${slug}.json`,
          JSON.stringify(report, null, 2),
          "application/json;charset=utf-8",
        );
      } else if (format === "sarif") {
        const sarif = await clusterToolsIpc.securityExportSarif(report);
        downloadBlob(`conch-security-${slug}.sarif.json`, sarif, "application/sarif+json;charset=utf-8");
      } else if (format === "sbom") {
        const sbom = await clusterToolsIpc.securityExportSbom(report);
        downloadBlob(`conch-sbom-${slug}.cdx.json`, sbom, "application/vnd.cyclonedx+json;charset=utf-8");
      }
      useToastStore.getState().push("success", t("kube.security.exported"));
    } catch (reason) {
      useToastStore.getState().push("error", String(reason));
    }
  };

  const needle = search.trim().toLowerCase();

  const filteredCves = useMemo(() => {
    if (!report) return [];
    return report.cves.filter((item) => {
      if (severityFilter !== "all" && item.severity !== severityFilter) return false;
      if (!needle) return true;
      return (
        item.cveId.toLowerCase().includes(needle) ||
        item.packageName.toLowerCase().includes(needle) ||
        item.image.toLowerCase().includes(needle) ||
        item.title.toLowerCase().includes(needle) ||
        item.affectedWorkloads.some((w) => w.name.toLowerCase().includes(needle))
      );
    });
  }, [report, severityFilter, needle]);

  const filteredImages = useMemo(() => {
    if (!report) return [];
    return report.images.filter((item) => {
      if (severityFilter === "critical" && item.counts.critical === 0) return false;
      if (severityFilter === "high" && item.counts.high === 0) return false;
      if (severityFilter === "medium" && item.counts.medium === 0) return false;
      if (severityFilter === "low" && item.counts.low === 0) return false;
      if (!needle) return true;
      return (
        item.image.toLowerCase().includes(needle) ||
        item.affectedWorkloads.some((w) => w.name.toLowerCase().includes(needle))
      );
    });
  }, [report, severityFilter, needle]);

  const filteredCompliance = useMemo(() => {
    if (!report) return [];
    return report.compliance.filter((item) => {
      if (severityFilter !== "all" && item.severity !== severityFilter) return false;
      if (categoryFilter !== "all" && item.category !== categoryFilter) return false;
      if (!needle) return true;
      return (
        item.ruleCode.toLowerCase().includes(needle) ||
        item.name.toLowerCase().includes(needle) ||
        item.namespace.toLowerCase().includes(needle) ||
        item.summary.toLowerCase().includes(needle)
      );
    });
  }, [report, severityFilter, categoryFilter, needle]);

  const severityOptions = useMemo(
    () => [
      { value: "all", label: t("kube.security.severityAll") },
      { value: "critical", label: t("kube.security.severityCritical") },
      { value: "high", label: t("kube.security.severityHigh") },
      { value: "medium", label: t("kube.security.severityMedium") },
      { value: "low", label: t("kube.security.severityLow") },
    ],
    [t],
  );

  const categoryOptions = useMemo(
    () => [
      { value: "all", label: t("kube.security.categoryAll") },
      { value: "pod-security", label: t("kube.security.categoryPod") },
      { value: "resources", label: t("kube.security.categoryResources") },
      { value: "rbac", label: t("kube.security.categoryRbac") },
    ],
    [t],
  );

  const scoreTone =
    !report || report.score >= 80 ? "text-neutral-200" : report.score >= 55 ? "text-warn" : "text-danger";

  const renderWorkloadChips = (workloads: KubeAffectedWorkload[]) => (
    <div className="mt-1.5 flex flex-wrap gap-1.5">
      {workloads.slice(0, 6).map((w) => (
        <button
          key={`${w.resourceKind}/${w.namespace}/${w.name}`}
          type="button"
          onClick={() =>
            onOpenResource({
              resourceKind: w.resourceKind,
              namespace: w.namespace,
              uid: w.uid,
              name: w.name,
            })
          }
          className="inline-flex items-center gap-1 rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300 transition-colors hover:border-accent/40 hover:text-accent"
        >
          <Box size={10} aria-hidden="true" />
          {w.kind}/{w.namespace ? `${w.namespace}/` : ""}
          {w.name}
        </button>
      ))}
    </div>
  );

  return (
    <section
      aria-label={t("kube.security.title")}
      className="@container flex min-h-0 flex-1 flex-col gap-3 p-4 text-xs text-neutral-200"
    >
      {/* Header */}
      <header className="grid grid-cols-[minmax(0,1fr)_auto_auto] items-center gap-2 border-b border-edge pb-3 @min-[726px]:grid-cols-[minmax(0,1fr)_auto_auto_auto]">
        <div className="flex min-w-0 items-center gap-2">
          <ShieldAlert size={16} className="shrink-0 text-accent" aria-hidden="true" />
          <h2 className="shrink-0 text-sm font-semibold text-neutral-100">{t("kube.security.title")}</h2>
          <span className="min-w-0 truncate text-weak" title={label}>
            {label}
          </span>
          <span className="min-w-0 max-w-48 truncate font-mono text-[11px] text-weak" title={scope.namespace}>
            {scope.namespace || t("kube.security.allNamespaces")}
          </span>
        </div>
        <button
          type="button"
          disabled={loading}
          onClick={() => void load()}
          className="ui-btn ui-btn-secondary"
        >
          <RefreshCw size={12} className={loading ? "animate-spin" : ""} aria-hidden="true" />
          {t("kube.security.refresh")}
        </button>
        <div
          role="group"
          aria-label={t("kube.security.exportMenu")}
          className="col-span-full row-start-2 flex flex-wrap items-center gap-1 @min-[726px]:col-span-1 @min-[726px]:row-auto @min-[726px]:border-l @min-[726px]:border-edge @min-[726px]:pl-2"
        >
          <Download size={13} aria-hidden="true" className="text-weak" />
          {(
            [
              ["sarif", "SARIF", t("secExport.sarifBtn")],
              ["sbom", "SBOM", t("secExport.sbomBtn")],
              ["md", "Markdown", t("kube.security.exportMd")],
              ["json", "JSON", t("kube.security.exportJson")],
            ] as const
          ).map(([format, name, label]) => (
            <button
              key={format}
              type="button"
              disabled={!report}
              aria-label={label}
              title={label}
              onClick={() => void handleExport(format)}
              className="toolbar-button"
            >
              {name}
            </button>
          ))}
        </div>
        <button type="button" aria-label={t("kube.security.close")} onClick={onClose} className="ui-icon-btn">
          <X size={14} aria-hidden="true" />
        </button>
      </header>

      {error && (
        <div role="alert" className="rounded-lg border border-danger/35 bg-danger/10 px-3 py-2 text-danger">
          {error}
        </div>
      )}

      {loading && !report ? (
        <div className="grid min-h-56 place-content-center gap-2 text-center text-weak">
          <RefreshCw size={20} className="mx-auto animate-spin text-accent" aria-hidden="true" />
          <p>{t("kube.security.loading")}</p>
        </div>
      ) : (
        report && (
          <>
            {/* Summary Metrics Strip */}
            <div className="kube-summary-strip kube-security-summary">
              <div className={scoreTone}>
                <div className="text-[11px] text-weak">{t("kube.security.score")}</div>
                <div className="mt-1 font-mono text-base font-medium tabular-nums">{report.score}</div>
              </div>
              <div>
                <div className="text-[11px] text-weak">Critical CVE</div>
                <div
                  className={`mt-1 font-mono text-base font-medium tabular-nums ${report.cveCounts.critical > 0 ? "text-danger" : "text-neutral-200"}`}
                >
                  {report.cveCounts.critical}
                </div>
              </div>
              <div>
                <div className="text-[11px] text-weak">High CVE</div>
                <div
                  className={`mt-1 font-mono text-base font-medium tabular-nums ${report.cveCounts.high > 0 ? "text-warn" : "text-neutral-200"}`}
                >
                  {report.cveCounts.high}
                </div>
              </div>
              <div>
                <div className="text-[11px] text-weak">Medium / Low</div>
                <div className="mt-1 font-mono text-base font-medium tabular-nums text-neutral-200">
                  {report.cveCounts.medium + report.cveCounts.low}
                </div>
              </div>
              <div>
                <div className="text-[11px] text-weak">{t("kube.security.auditCountLabel")}</div>
                <div
                  className={`mt-1 font-mono text-base font-medium tabular-nums ${report.compliance.length > 0 ? "text-warn" : "text-ok"}`}
                >
                  {report.compliance.length}
                </div>
              </div>
              <div className="kube-scanner-status flex flex-col justify-center">
                <div className="flex items-center gap-1.5 text-[11px] font-medium whitespace-nowrap">
                  {report.trivyOperatorDetected ? (
                    <>
                      <ShieldCheck size={13} className="shrink-0 text-ok" aria-hidden="true" />
                      <span className="truncate text-ok">{t("kube.security.trivyActive")}</span>
                    </>
                  ) : (
                    <>
                      <AlertTriangle size={13} className="shrink-0 text-warn" aria-hidden="true" />
                      <span className="truncate text-warn">{t("kube.security.trivyMissing")}</span>
                    </>
                  )}
                </div>
                <div className="mt-1 truncate text-[11px] text-weak">
                  {report.localScanners.length > 0
                    ? t("kube.security.localScannerReady", { scanners: report.localScanners.join(" / ") })
                    : t("kube.security.localScannerMissing")}
                </div>
              </div>
            </div>

            {!report.trivyOperatorDetected && report.localScanners.length > 0 && (
              <div className="text-[11px] text-weak">{t("kube.security.trivyFallbackHint")}</div>
            )}

            {/* Tabs & Filters */}
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div
                role="tablist"
                aria-label={t("kube.security.title")}
                className="ui-segmented kube-filter-tabs"
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "cves"}
                  className="ui-segmented-item"
                  onClick={() => setTab("cves")}
                >
                  {t("kube.security.tabCves", { count: report.cves.length })}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "images"}
                  className="ui-segmented-item"
                  onClick={() => setTab("images")}
                >
                  {t("kube.security.tabImages", { count: report.images.length })}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "sbom"}
                  className="ui-segmented-item"
                  onClick={() => setTab("sbom")}
                >
                  {t("secExport.tabSbom", { count: report.images.length })}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "compliance"}
                  className="ui-segmented-item"
                  onClick={() => setTab("compliance")}
                >
                  {t("kube.security.tabCompliance", { count: report.compliance.length })}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "roles"}
                  className="ui-segmented-item"
                  onClick={() => setTab("roles")}
                >
                  {t("kube.security.tabRoles", { count: (report.combinedRoles ?? []).length })}
                </button>
              </div>

              <div className="flex flex-wrap items-center gap-2">
                <div className="relative">
                  <Search
                    size={12}
                    aria-hidden="true"
                    className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-weak"
                  />
                  <input
                    type="search"
                    value={search}
                    onChange={(e) => setSearch(e.currentTarget.value)}
                    placeholder={t("kube.security.searchPlaceholder")}
                    aria-label={t("kube.security.searchPlaceholder")}
                    className="conch-input-glass w-56 rounded-md py-1.5 pr-2.5 pl-7 text-xs text-neutral-100"
                  />
                </div>
                <Select
                  aria-label={t("kube.security.severityAll")}
                  value={severityFilter}
                  options={severityOptions}
                  onValueChange={setSeverityFilter}
                />
                {tab === "compliance" && (
                  <Select
                    aria-label={t("kube.security.categoryAll")}
                    value={categoryFilter}
                    options={categoryOptions}
                    onValueChange={setCategoryFilter}
                  />
                )}
              </div>
            </div>

            {/* Tab Panels */}
            <div className="min-h-0 flex-1 space-y-2 overflow-auto">
              {tab === "cves" &&
                (filteredCves.length === 0 ? (
                  <div className="grid min-h-40 place-content-center gap-2 rounded-lg border border-edge bg-panel/50 p-6 text-center text-weak">
                    <p>
                      {t(
                        !report.trivyOperatorDetected && !report.cves.length
                          ? "kube.security.noScan"
                          : "kube.security.noCves",
                      )}
                    </p>
                  </div>
                ) : (
                  filteredCves.map((cve: KubeCveFinding) => (
                    <div
                      key={`${cve.cveId}/${cve.image}/${cve.packageName}/${cve.installedVersion}`}
                      className="rounded-lg border border-edge bg-panel p-3 transition-colors hover:border-white/[0.14]"
                    >
                      <div className="flex flex-wrap items-start justify-between gap-2">
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span
                              className={`rounded border px-1.5 py-0.5 font-mono text-[10px] font-semibold uppercase ${severityBadgeCls(cve.severity)}`}
                            >
                              {cve.severity}
                              {typeof cve.score === "number" ? ` · ${cve.score.toFixed(1)}` : ""}
                            </span>
                            <code className="font-mono text-xs font-semibold text-neutral-100">
                              {cve.cveId}
                            </code>
                            <span className="font-mono text-[11px] text-neutral-300">
                              {cve.packageName}@{cve.installedVersion}
                            </span>
                            <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                              {cve.fixedVersion
                                ? t("kube.security.fixedIn", { version: cve.fixedVersion })
                                : t("kube.security.noFix")}
                            </span>
                          </div>
                          {cve.title && <p className="mt-1 text-[11px] text-neutral-300">{cve.title}</p>}
                          <p className="mt-1 truncate font-mono text-[10px] text-weak" title={cve.image}>
                            {cve.image}
                          </p>
                          {cve.affectedWorkloads.length > 0 && renderWorkloadChips(cve.affectedWorkloads)}
                        </div>
                        <button
                          type="button"
                          onClick={() =>
                            handleAskAi(
                              `Fix ${cve.cveId} (${cve.severity.toUpperCase()}) in image ${cve.image}: package ${cve.packageName} ${cve.installedVersion} -> ${cve.fixedVersion || "latest patched"}. Affected workloads: ${cve.affectedWorkloads.map((w) => `${w.kind}/${w.namespace}/${w.name}`).join(", ") || "unknown"}. Provide Dockerfile / base-image upgrade steps and K8s rollout verification.`,
                            )
                          }
                          className="ui-btn ui-btn-secondary shrink-0"
                        >
                          <Sparkles size={12} aria-hidden="true" />
                          {t("kube.security.askAi")}
                        </button>
                      </div>
                    </div>
                  ))
                ))}

              {tab === "images" &&
                (filteredImages.length === 0 ? (
                  <div className="grid min-h-40 place-content-center rounded-lg border border-edge bg-panel/50 p-6 text-center text-weak">
                    {t("kube.security.noImages")}
                  </div>
                ) : (
                  filteredImages.map((img) => {
                    const isScanning = scanningImage === img.image;
                    return (
                      <div
                        key={img.image}
                        className="rounded-lg border border-edge bg-panel p-3 transition-colors hover:border-white/[0.14]"
                      >
                        <div className="flex flex-wrap items-start justify-between gap-2">
                          <div className="min-w-0 flex-1">
                            <div className="flex flex-wrap items-center gap-2">
                              <code className="truncate font-mono text-xs font-semibold text-neutral-100">
                                {img.image}
                              </code>
                              <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                                {img.source === "unscanned" ? t("kube.security.unscanned") : img.source}
                              </span>
                            </div>
                            <div className="mt-1.5 flex flex-wrap items-center gap-2 font-mono text-[10px]">
                              <span className={img.counts.critical > 0 ? "text-danger" : "text-weak"}>
                                C:{img.counts.critical}
                              </span>
                              <span className={img.counts.high > 0 ? "text-warn" : "text-weak"}>
                                H:{img.counts.high}
                              </span>
                              <span className="text-neutral-300">M:{img.counts.medium}</span>
                              <span className="text-weak">L:{img.counts.low}</span>
                            </div>
                            {img.affectedWorkloads.length > 0 && renderWorkloadChips(img.affectedWorkloads)}
                          </div>
                          <button
                            type="button"
                            disabled={isScanning || scanningImage !== null}
                            onClick={() => void handleScanLocalImage(img.image)}
                            className="ui-btn ui-btn-secondary shrink-0"
                          >
                            <ScanSearch size={12} aria-hidden="true" />
                            {isScanning ? t("kube.security.scanning") : t("kube.security.scanLocal")}
                          </button>
                        </div>
                      </div>
                    );
                  })
                ))}

              {tab === "sbom" &&
                (filteredImages.length === 0 ? (
                  <div className="grid min-h-40 place-content-center rounded-lg border border-edge bg-panel/50 p-6 text-center text-weak">
                    {t("secExport.sbomEmpty")}
                  </div>
                ) : (
                  <div className="overflow-hidden rounded-lg border border-edge bg-panel">
                    <table className="w-full border-collapse text-left text-xs">
                      <thead className="border-b border-edge bg-bg/70 text-[11px] text-weak">
                        <tr>
                          <th className="px-3 py-2 font-medium">{t("secExport.colImage")}</th>
                          <th className="px-3 py-2 font-medium">{t("secExport.colPackages")}</th>
                          <th className="px-3 py-2 font-medium">{t("secExport.colWorkloads")}</th>
                          <th className="px-3 py-2 text-right font-medium">{t("secExport.colCves")}</th>
                        </tr>
                      </thead>
                      <tbody className="divide-y divide-edge">
                        {filteredImages.map((img) => {
                          const pkgSet = new Set<string>();
                          for (const cve of report.cves) {
                            if (cve.image === img.image && cve.packageName) {
                              pkgSet.add(`${cve.packageName}@${cve.installedVersion || "*"}`);
                            }
                          }
                          for (const f of img.findings) {
                            if (f.packageName) {
                              pkgSet.add(`${f.packageName}@${f.installedVersion || "*"}`);
                            }
                          }
                          const packages = Array.from(pkgSet);
                          return (
                            <tr key={`sbom-${img.image}`} className="align-top hover:bg-bg/40">
                              <td className="px-3 py-2.5">
                                <code className="block break-all font-mono text-[11px] font-medium text-neutral-100">
                                  {img.image}
                                </code>
                                <span className="mt-0.5 inline-block font-mono text-[10px] text-weak">
                                  {img.source}
                                </span>
                              </td>
                              <td className="px-3 py-2.5">
                                {packages.length === 0 ? (
                                  <span className="text-weak">—</span>
                                ) : (
                                  <div className="flex flex-wrap gap-1">
                                    {packages.slice(0, 8).map((pkg) => (
                                      <span
                                        key={pkg}
                                        className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300"
                                      >
                                        {pkg}
                                      </span>
                                    ))}
                                    {packages.length > 8 && (
                                      <span className="font-mono text-[10px] text-weak">
                                        +{packages.length - 8}
                                      </span>
                                    )}
                                  </div>
                                )}
                              </td>
                              <td className="px-3 py-2.5">
                                {img.affectedWorkloads.length > 0 ? (
                                  renderWorkloadChips(img.affectedWorkloads)
                                ) : (
                                  <span className="text-weak">—</span>
                                )}
                              </td>
                              <td className="px-3 py-2.5 text-right font-mono text-[10.5px] whitespace-nowrap">
                                <span className={img.counts.critical > 0 ? "text-danger" : "text-weak"}>
                                  C:{img.counts.critical}
                                </span>{" "}
                                <span className={img.counts.high > 0 ? "text-warn" : "text-weak"}>
                                  H:{img.counts.high}
                                </span>{" "}
                                <span className="text-neutral-300">M:{img.counts.medium}</span>{" "}
                                <span className="text-weak">L:{img.counts.low}</span>
                              </td>
                            </tr>
                          );
                        })}
                      </tbody>
                    </table>
                  </div>
                ))}

              {tab === "compliance" &&
                (filteredCompliance.length === 0 ? (
                  <div className="grid min-h-40 place-content-center gap-2 rounded-lg border border-edge bg-panel/50 p-6 text-center text-weak">
                    <p>{t("kube.security.noCompliance")}</p>
                  </div>
                ) : (
                  filteredCompliance.map((item: KubeComplianceFinding) => (
                    <div
                      key={item.id}
                      className="rounded-lg border border-edge bg-panel p-3 transition-colors hover:border-white/[0.14]"
                    >
                      <div className="flex flex-wrap items-start justify-between gap-2">
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span
                              className={`rounded border px-1.5 py-0.5 font-mono text-[10px] font-semibold uppercase ${severityBadgeCls(item.severity)}`}
                            >
                              {item.severity}
                            </span>
                            <code className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-neutral-300">
                              {item.ruleCode}
                            </code>
                            <button
                              type="button"
                              onClick={() =>
                                onOpenResource({
                                  resourceKind: item.resourceKind,
                                  namespace: item.namespace,
                                  uid: item.uid,
                                  name: item.name,
                                })
                              }
                              className="font-mono text-xs font-medium text-accent hover:underline"
                            >
                              {item.namespace ? `${item.namespace}/` : ""}
                              {item.name}
                            </button>
                          </div>
                          <p className="mt-1 text-xs text-neutral-200">{item.summary}</p>
                          <p className="mt-0.5 text-[11px] text-weak">{item.remediation}</p>
                        </div>
                        <button
                          type="button"
                          onClick={() =>
                            handleAskAi(
                              `Harden Kubernetes ${item.resourceKind} ${item.namespace ? `${item.namespace}/` : ""}${item.name} for rule ${item.ruleCode}: ${item.summary}. Remediation guideline: ${item.remediation}. Generate a minimal strategic-merge YAML patch.`,
                            )
                          }
                          className="ui-btn ui-btn-secondary shrink-0"
                        >
                          <Sparkles size={12} aria-hidden="true" />
                          {t("kube.security.askAi")}
                        </button>
                      </div>
                    </div>
                  ))
                ))}

              {tab === "roles" &&
                (() => {
                  const roles = (report.combinedRoles ?? []).filter((r) => {
                    if (severityFilter !== "all" && r.riskLevel !== severityFilter) return false;
                    if (!needle) return true;
                    return (
                      r.name.toLowerCase().includes(needle) ||
                      r.namespace.toLowerCase().includes(needle) ||
                      r.riskFlags.some((f) => f.toLowerCase().includes(needle)) ||
                      r.subjects.some((s) => s.toLowerCase().includes(needle))
                    );
                  });
                  if (roles.length === 0) {
                    return (
                      <div className="rounded-lg border border-edge bg-panel px-4 py-8 text-center text-weak">
                        {t("kube.security.noRoles")}
                      </div>
                    );
                  }
                  return (
                    <div className="overflow-hidden rounded-lg border border-edge bg-panel">
                      <table className="w-full border-collapse text-left text-xs">
                        <thead className="border-b border-edge bg-bg/70 text-[11px] text-weak">
                          <tr>
                            <th className="px-3 py-2 font-medium">{t("kube.security.colRisk")}</th>
                            <th className="px-3 py-2 font-medium">{t("kube.security.colRole")}</th>
                            <th className="px-3 py-2 font-medium">{t("kube.security.colNamespace")}</th>
                            <th className="px-3 py-2 font-medium">{t("kube.security.colFlags")}</th>
                            <th className="px-3 py-2 font-medium">{t("kube.security.colSubjects")}</th>
                            <th className="px-3 py-2 text-right font-medium">AI</th>
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-edge">
                          {roles.map((r) => (
                            <tr key={r.id} className="hover:bg-bg/40">
                              <td className="px-3 py-2">
                                <span
                                  className={`rounded border px-1.5 py-0.5 font-mono text-[10px] uppercase ${severityBadgeCls(r.riskLevel)}`}
                                >
                                  {r.riskLevel}
                                </span>
                              </td>
                              <td className="px-3 py-2">
                                <button
                                  type="button"
                                  onClick={() =>
                                    onOpenResource({
                                      resourceKind: r.resourceKind,
                                      namespace: r.namespace,
                                      uid: r.uid,
                                      name: r.name,
                                    })
                                  }
                                  className="block text-left font-mono font-medium text-accent hover:underline"
                                >
                                  {r.kind}/{r.name}
                                </button>
                                <div className="text-[10px] text-weak">{r.ruleCount} rules</div>
                              </td>
                              <td className="px-3 py-2 font-mono text-neutral-300">{r.namespace || "-"}</td>
                              <td className="px-3 py-2">
                                <div className="flex flex-wrap gap-1">
                                  {r.riskFlags.length === 0 ? (
                                    <span className="text-weak">-</span>
                                  ) : (
                                    r.riskFlags.map((f) => (
                                      <span
                                        key={f}
                                        className="rounded border border-warn/35 bg-warn/10 px-1.5 py-0.5 font-mono text-[10px] text-warn"
                                      >
                                        {f}
                                      </span>
                                    ))
                                  )}
                                </div>
                              </td>
                              <td
                                className="max-w-[220px] truncate px-3 py-2 font-mono text-[11px] text-neutral-300"
                                title={r.subjects.join(", ")}
                              >
                                {r.subjectCount > 0
                                  ? `${r.subjectCount} (${r.subjects.slice(0, 2).join(", ")})`
                                  : "0"}
                              </td>
                              <td className="px-3 py-2 text-right">
                                <button
                                  type="button"
                                  onClick={() =>
                                    handleAskAi(
                                      `Audit Kubernetes ${r.kind} ${r.namespace ? `${r.namespace}/` : ""}${r.name} (risk=${r.riskLevel}, flags=${r.riskFlags.join(",")}, subjects=${r.subjects.join(",")}) and suggest a least-privilege RBAC replacement YAML.`,
                                    )
                                  }
                                  className="ui-btn ui-btn-secondary"
                                >
                                  <Sparkles size={11} aria-hidden="true" />
                                  {t("kube.security.askAi")}
                                </button>
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  );
                })()}
            </div>
          </>
        )
      )}
    </section>
  );
}
