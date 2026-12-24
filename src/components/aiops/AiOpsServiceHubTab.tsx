import { ActionMenu } from "../ui/ActionMenu";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  Boxes,
  CheckCircle2,
  Coins,
  Database,
  GitCompare,
  Layers,
  Network,
  Server,
  ShieldAlert,
  ShieldCheck,
  Timer,
  XCircle,
} from "lucide-react";
import type {
  ChangePlan,
  InvestigationRecord,
  SystemInventoryReport,
  SystemTriageReport,
  TopologyQueryReport,
} from "../../lib/opsEngineIpc";
import { useI18nStore } from "../../lib/i18n";

interface ServiceAssetItem {
  kind: "host" | "kube" | "database" | "infra" | "group";
  id: string;
  label: string;
  meta?: string;
  env?: string;
  status?: "healthy" | "warning" | "critical";
  hostId?: number;
}

interface UnifiedServiceEntry {
  id: string;
  name: string;
  env: string;
  envs: string[];
  source: "topology" | "group";
  description: string;
  entryUrl: string;
  groupName?: string;
  assets: ServiceAssetItem[];
  hostIds: number[];
}

interface Props {
  inventory: SystemInventoryReport | null;
  topology: TopologyQueryReport | null;
  triageReport: SystemTriageReport | null;
  plans: ChangePlan[];
  investigations: InvestigationRecord[];
  envFilter?: string;
  metadataLoading?: boolean;
  metadataErrors?: { inventory?: string; topology?: string };
  onRetryMetadata?: () => void;
  activeServiceName?: string;
  onSelectService: (serviceName: string, source: "topology" | "group") => void;
  onRunTriage: (opts: {
    service?: string;
    group?: string;
    env?: string;
    hostIds?: number[];
    kubeContexts?: string[];
    dbIds?: string[];
  }) => void;
  onOpenTrace: (serviceName: string, source: "topology" | "group", env?: string) => void;
  onOpenCompare: (hostIds: number[], group?: string) => void;
  onOpenCost: (serviceName: string, source: "topology" | "group", env?: string) => void;
  onOpenTopology: (createNew?: boolean) => void;
  onOpenOfflineDemo?: () => void;
  onCreateChangeDraft: (opts: {
    title: string;
    group?: string;
    hostIds?: number[];
    reason: string;
    verifyTarget?: string;
  }) => void;
  onResumeInvestigation: (id: string) => void;
}

function formatEdgeRelation(relation: string | undefined, t: (k: string) => string): string {
  switch ((relation ?? "").toLowerCase()) {
    case "runs_on":
      return t("aiops.relRunsOn");
    case "depends_on":
      return t("aiops.relDependsOn");
    case "observed_by":
      return t("aiops.relObservedBy");
    case "backup_of":
      return t("aiops.relBackupOf");
    case "routes_to":
      return t("aiops.relRoutesTo");
    default:
      return relation ? relation.replace(/_/g, " ") : t("aiops.relLinkedTo");
  }
}

function formatTargetKindLabel(kind: string | undefined): string {
  switch ((kind ?? "").toLowerCase()) {
    case "redis":
      return "Redis";
    case "mq":
      return "MQ";
    case "observability":
      return "Observability";
    case "object_storage":
      return "Object Storage";
    case "registry":
      return "Registry";
    case "http":
      return "HTTP";
    default:
      return (kind ?? "").replace(/_/g, " ");
  }
}

export function AiOpsServiceHubTab({
  inventory,
  topology,
  triageReport,
  plans,
  investigations,
  envFilter = "all",
  metadataLoading = false,
  metadataErrors,
  onRetryMetadata,
  activeServiceName,
  onSelectService,
  onRunTriage,
  onOpenTrace,
  onOpenCompare,
  onOpenCost,
  onOpenTopology,
  onOpenOfflineDemo,
  onCreateChangeDraft,
  onResumeInvestigation,
}: Props) {
  const t = useI18nStore((s) => s.t);

  const services = useMemo<UnifiedServiceEntry[]>(() => {
    const out: UnifiedServiceEntry[] = [];
    const coveredGroups = new Set<string>();
    const allHosts = inventory?.groups.flatMap((g) => g.hosts) ?? [];

    for (const svc of topology?.services ?? []) {
      const assets: ServiceAssetItem[] = [];
      const hostIdSet = new Set<number>();
      let boundGroup: string | undefined;

      for (const edge of svc.edges) {
        if (edge.targetKind === "host_group") {
          boundGroup = edge.targetId;
          coveredGroups.add(edge.targetId.toLowerCase());
          const g = inventory?.groups.find((x) => x.name === edge.targetId);
          for (const h of g?.hosts ?? []) {
            hostIdSet.add(h.id);
            assets.push({
              kind: "host",
              id: String(h.id),
              label: h.alias,
              meta: `${h.host} · ${h.env.toUpperCase()}`,
              hostId: h.id,
            });
          }
        } else if (edge.targetKind === "host") {
          const hid = Number(edge.targetId);
          const h = Number.isFinite(hid) ? allHosts.find((x) => x.id === hid) : undefined;
          if (h) hostIdSet.add(h.id);
          assets.push({
            kind: "host",
            id: edge.targetId,
            label: h?.alias ?? edge.targetLabel,
            meta: h ? `${h.host} · ${h.env.toUpperCase()}` : formatEdgeRelation(edge.relation, t),
            hostId: h?.id,
          });
        } else if (edge.targetKind === "kube_cluster" || edge.targetKind === "kubernetes") {
          assets.push({
            kind: "kube",
            id: edge.targetId,
            label: edge.targetLabel || edge.targetId,
            meta: formatEdgeRelation(edge.relation, t),
          });
        } else if (edge.targetKind === "database") {
          const d = inventory?.databases.find((x) => x.id === edge.targetId);
          assets.push({
            kind: "database",
            id: edge.targetId,
            label: d?.name ?? edge.targetLabel,
            meta: d
              ? `${d.dbType.toUpperCase()} · ${d.env.toUpperCase()}`
              : formatEdgeRelation(edge.relation, t),
          });
        } else {
          assets.push({
            kind: "infra",
            id: edge.targetId,
            label: edge.targetLabel || edge.targetId,
            meta: formatTargetKindLabel(edge.targetKind),
          });
        }
      }

      out.push({
        id: svc.id,
        name: svc.name,
        env: svc.env || "untagged",
        envs: svc.env ? [svc.env] : [],
        source: "topology",
        description: svc.description,
        entryUrl: svc.entryUrl,
        groupName: boundGroup,
        assets,
        hostIds: Array.from(hostIdSet),
      });
    }

    // Synthesize host groups not already represented as a service topology
    for (const g of inventory?.groups ?? []) {
      if (coveredGroups.has(g.name.toLowerCase())) continue;
      const distinctEnvs = Array.from(
        new Set(g.envs.map((e) => e.trim().toLowerCase()).filter((e) => e && e !== "untagged")),
      );
      const env =
        distinctEnvs.length > 1 ? "mixed" : distinctEnvs.length === 1 ? distinctEnvs[0] : "untagged";
      out.push({
        id: `group:${g.name}`,
        name: g.name,
        env,
        envs: distinctEnvs,
        source: "group",
        description: "",
        entryUrl: "",
        groupName: g.name,
        assets: g.hosts.map((h) => ({
          kind: "host",
          id: String(h.id),
          label: h.alias,
          meta: `${h.host} · ${h.env.toUpperCase()}`,
          env: h.env.toLowerCase(),
          hostId: h.id,
        })),
        hostIds: g.hosts.map((h) => h.id),
      });
    }

    return out;
  }, [inventory, topology]);

  const [selectedId, setSelectedId] = useState<string>("");
  const lastActivePropRef = useRef<string | undefined>(undefined);

  useEffect(() => {
    if (activeServiceName !== lastActivePropRef.current) {
      if (activeServiceName) {
        const lower = activeServiceName.trim().toLowerCase();
        const matched = services.find((s) => s.name.toLowerCase() === lower);
        if (matched) {
          lastActivePropRef.current = activeServiceName;
          setSelectedId(matched.id);
          return;
        }
      } else {
        lastActivePropRef.current = undefined;
      }
    }
    if (!selectedId && services[0]) {
      setSelectedId(services[0].id);
    }
  }, [activeServiceName, services, selectedId]);

  const active = useMemo(
    () => services.find((s) => s.id === selectedId) ?? services[0] ?? null,
    [services, selectedId],
  );

  const matchingHostStatuses = useMemo(() => {
    const map = new Map<number, "healthy" | "warning" | "critical">();
    for (const n of triageReport?.hosts?.nodes ?? []) {
      map.set(n.hostId, n.status === "healthy" ? "healthy" : n.status === "warning" ? "warning" : "critical");
    }
    return map;
  }, [triageReport]);

  type ServiceHealthState = "unchecked" | "incomplete" | "healthy" | "warning" | "critical";

  const evaluateServiceHealth = useMemo(() => {
    return (
      svc: UnifiedServiceEntry,
    ): {
      state: ServiceHealthState;
      anomalies: SystemTriageReport["rootCauseCandidates"];
      deniedCount: number;
      gapCount: number;
      checkedAssets: number;
      expectedAssets: number;
      uncheckedAssets: number;
    } => {
      const expectedAssets = svc.assets.length;
      if (!triageReport) {
        return {
          state: "unchecked",
          anomalies: [],
          deniedCount: 0,
          gapCount: 0,
          checkedAssets: 0,
          expectedAssets,
          uncheckedAssets: expectedAssets,
        };
      }

      const serviceLower = svc.name.toLowerCase();
      const groupLower = svc.groupName?.toLowerCase();
      const hostSet = new Set(svc.hostIds);
      const assetIds = new Set(svc.assets.map((a) => a.id.toLowerCase()));
      const assetLabels = new Set(svc.assets.map((a) => a.label.toLowerCase()));

      const reqScope = triageReport.requestScope;
      const hostGroupsInReport = Array.from(
        new Set((triageReport.hosts?.nodes ?? []).map((n) => n.groupName).filter(Boolean)),
      );
      const singleHostGroup = hostGroupsInReport.length === 1 ? hostGroupsInReport[0] : undefined;
      const scopeExplicitlyTargetsSvc =
        (reqScope?.service && reqScope.service.toLowerCase() === serviceLower) ||
        (reqScope?.group &&
          (reqScope.group.toLowerCase() === serviceLower || reqScope.group.toLowerCase() === groupLower)) ||
        triageReport.topologyUsed?.serviceName?.toLowerCase() === serviceLower ||
        (singleHostGroup &&
          (singleHostGroup.toLowerCase() === serviceLower || singleHostGroup.toLowerCase() === groupLower)) ||
        triageReport.scopeLabel.toLowerCase().includes(serviceLower);

      const isGlobalReport =
        !reqScope?.service &&
        !reqScope?.group &&
        !(
          reqScope?.hostIds?.length ||
          reqScope?.kubeContexts?.length ||
          reqScope?.dbIds?.length ||
          reqScope?.mqIds?.length ||
          reqScope?.obsIds?.length ||
          reqScope?.httpUrls?.length
        ) &&
        !triageReport.topologyUsed;

      const matchedHosts = (triageReport.hosts?.nodes ?? []).filter((n) => hostSet.has(n.hostId));
      const matchedHostIds = new Set(matchedHosts.map((n) => n.hostId));
      const matchedKube = (triageReport.kube?.clusters ?? []).filter((c) =>
        assetIds.has(c.context.toLowerCase()),
      );
      const matchedKubeSet = new Set(matchedKube.map((c) => c.context.toLowerCase()));
      const matchedDbs = triageReport.databases.filter(
        (d) => assetIds.has(d.id.toLowerCase()) || assetLabels.has(d.name.toLowerCase()),
      );
      const matchedDbKeys = new Set(matchedDbs.flatMap((d) => [d.id.toLowerCase(), d.name.toLowerCase()]));
      const matchedInfra = triageReport.infra.filter(
        (i) => assetIds.has(i.id.toLowerCase()) || assetLabels.has(i.name.toLowerCase()),
      );
      const matchedInfraKeys = new Set(
        matchedInfra.flatMap((i) => [i.id.toLowerCase(), i.name.toLowerCase()]),
      );

      let checkedAssets = 0;
      for (const asset of svc.assets) {
        if (asset.kind === "host") {
          const hid = asset.hostId ?? Number(asset.id);
          if (Number.isFinite(hid) && matchedHostIds.has(hid)) checkedAssets++;
        } else if (asset.kind === "kube") {
          if (matchedKubeSet.has(asset.id.toLowerCase())) checkedAssets++;
        } else if (asset.kind === "database") {
          if (matchedDbKeys.has(asset.id.toLowerCase()) || matchedDbKeys.has(asset.label.toLowerCase())) {
            checkedAssets++;
          }
        } else if (asset.kind === "infra") {
          if (
            matchedInfraKeys.has(asset.id.toLowerCase()) ||
            matchedInfraKeys.has(asset.label.toLowerCase())
          ) {
            checkedAssets++;
          }
        }
      }
      const uncheckedAssets = Math.max(0, expectedAssets - checkedAssets);

      const matchedDenied = triageReport.denied.filter(
        (d) =>
          scopeExplicitlyTargetsSvc ||
          isGlobalReport ||
          assetIds.has(d.id.toLowerCase()) ||
          assetLabels.has(d.label.toLowerCase()) ||
          (d.assetType === "host" && hostSet.has(Number(d.id))),
      );

      const anomalies = triageReport.rootCauseCandidates.filter((c) => {
        if (c.title.toLowerCase().includes(serviceLower)) return true;
        return c.affectedAssets.some(
          (a) => assetLabels.has(a.toLowerCase()) || assetIds.has(a.toLowerCase()),
        );
      });

      const checkedCount = matchedHosts.length + matchedKube.length + matchedDbs.length + matchedInfra.length;
      const reportCoveredSvc =
        scopeExplicitlyTargetsSvc ||
        isGlobalReport ||
        checkedCount > 0 ||
        matchedDenied.length > 0 ||
        anomalies.length > 0;

      if (!reportCoveredSvc) {
        return {
          state: "unchecked",
          anomalies: [],
          deniedCount: 0,
          gapCount: 0,
          checkedAssets: 0,
          expectedAssets,
          uncheckedAssets: expectedAssets,
        };
      }

      const hasCriticalAsset =
        matchedHosts.some((n) => n.status === "critical" || n.status === "unreachable") ||
        matchedKube.some((c) => c.status === "critical" || c.status === "unreachable") ||
        matchedDbs.some((d) => d.status === "critical" || d.status === "error") ||
        matchedInfra.some((i) => i.status === "critical" || i.status === "error") ||
        anomalies.some((c) => c.confidence === "high");

      const hasWarningAsset =
        matchedHosts.some((n) => n.status === "warning") ||
        matchedKube.some((c) => c.status === "warning") ||
        matchedDbs.some((d) => d.status === "warning") ||
        matchedInfra.some((i) => i.status === "warning") ||
        anomalies.length > 0;

      const relevantGaps = scopeExplicitlyTargetsSvc || isGlobalReport ? triageReport.gaps.length : 0;

      if (hasCriticalAsset) {
        return {
          state: "critical",
          anomalies,
          deniedCount: matchedDenied.length,
          gapCount: relevantGaps,
          checkedAssets,
          expectedAssets,
          uncheckedAssets,
        };
      }
      if (hasWarningAsset) {
        return {
          state: "warning",
          anomalies,
          deniedCount: matchedDenied.length,
          gapCount: relevantGaps,
          checkedAssets,
          expectedAssets,
          uncheckedAssets,
        };
      }

      const reportTotalChecked =
        (triageReport.overview?.hosts?.total ?? 0) +
        (triageReport.overview?.kubernetes?.total ?? 0) +
        (triageReport.overview?.databases?.total ?? 0) +
        (triageReport.overview?.infra?.total ?? 0);

      const isPartiallyCovered = expectedAssets > 0 && checkedAssets < expectedAssets;
      const isIncomplete =
        triageReport.severity === "incomplete" ||
        checkedCount === 0 ||
        reportTotalChecked === 0 ||
        matchedDenied.length > 0 ||
        relevantGaps > 0 ||
        isPartiallyCovered;

      if (isIncomplete) {
        return {
          state: "incomplete",
          anomalies: [],
          deniedCount: matchedDenied.length,
          gapCount: relevantGaps,
          checkedAssets,
          expectedAssets,
          uncheckedAssets,
        };
      }

      return {
        state: "healthy",
        anomalies: [],
        deniedCount: 0,
        gapCount: 0,
        checkedAssets,
        expectedAssets,
        uncheckedAssets: 0,
      };
    };
  }, [triageReport]);

  const activeHealth = useMemo(
    () =>
      active
        ? evaluateServiceHealth(active)
        : {
            state: "unchecked" as ServiceHealthState,
            anomalies: [],
            deniedCount: 0,
            gapCount: 0,
            checkedAssets: 0,
            expectedAssets: 0,
            uncheckedAssets: 0,
          },
    [active, evaluateServiceHealth],
  );
  const activeAnomalies = activeHealth.anomalies;

  const latestChange = useMemo(() => {
    if (!active) return null;
    const hostSet = new Set(active.hostIds);
    const nameLower = active.name.toLowerCase();
    return (
      plans.find(
        (p) => p.title.toLowerCase().includes(nameLower) || p.targets.some((tgt) => hostSet.has(tgt.hostId)),
      ) ?? null
    );
  }, [active, plans]);

  const linkedInvestigations = useMemo(() => {
    if (!active) return [];
    const nameLower = active.name.toLowerCase();
    return investigations.filter(
      (inv) =>
        inv.serviceName.toLowerCase() === nameLower ||
        inv.groupName?.toLowerCase() === nameLower ||
        inv.title.toLowerCase().includes(nameLower),
    );
  }, [active, investigations]);

  const assetIcon = (kind: ServiceAssetItem["kind"]) => {
    if (kind === "kube") return Boxes;
    if (kind === "database") return Database;
    if (kind === "infra") return Layers;
    return Server;
  };

  const [envNotice, setEnvNotice] = useState("");
  useEffect(() => {
    setEnvNotice("");
  }, [selectedId, envFilter]);

  const failedSources = useMemo(() => {
    const list: { key: string; label: string; detail: string }[] = [];
    if (metadataErrors?.inventory) {
      list.push({
        key: "inventory",
        label: t("aiops.serviceSourceInventory"),
        detail: metadataErrors.inventory,
      });
    }
    if (metadataErrors?.topology) {
      list.push({
        key: "topology",
        label: t("aiops.serviceSourceTopology"),
        detail: metadataErrors.topology,
      });
    }
    return list;
  }, [metadataErrors, t]);

  const confirmedServices = useMemo(() => services.filter((s) => s.source === "topology"), [services]);
  const inferredServices = useMemo(() => services.filter((s) => s.source === "group"), [services]);

  const activeMatchingHostsCount = useMemo(() => {
    if (!active || envFilter === "all") return active?.hostIds.length ?? 0;
    const hostAssets = active.assets.filter((a) => a.kind === "host");
    if (hostAssets.length === 0) return active.env === envFilter || active.env === "untagged" ? 1 : 0;
    return hostAssets.filter((a) => !a.env || a.env === envFilter).length;
  }, [active, envFilter]);

  if (services.length === 0) {
    if (metadataLoading) {
      return (
        <div
          data-testid="aiops-service-hub"
          className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 p-8 text-center text-xs text-weak"
        >
          <Activity size={18} className="animate-pulse text-neutral-400" />
          <p>{t("aiops.serviceLoading")}</p>
        </div>
      );
    }
    if (failedSources.length > 0) {
      return (
        <div
          data-testid="aiops-service-hub"
          role="alert"
          className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 p-8 text-center text-xs"
        >
          <ShieldAlert size={22} className="text-danger" />
          <p className="max-w-md font-medium text-neutral-100">{t("aiops.serviceLoadFailed")}</p>
          <div className="w-full max-w-md rounded-lg border border-danger/30 bg-danger/10 px-3 py-2 text-left font-mono text-[11px] text-danger">
            {failedSources.map((src) => `${src.label}: ${src.detail}`).join(" · ")}
          </div>
          {onRetryMetadata && (
            <button type="button" onClick={onRetryMetadata} className="ui-btn ui-btn-secondary">
              {t("aiops.serviceRetryLoad")}
            </button>
          )}
        </div>
      );
    }
    return (
      <div
        data-testid="aiops-service-hub"
        className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 p-8 text-center text-xs text-weak"
      >
        <Network size={20} className="text-neutral-400" />
        <p className="max-w-md">{t("aiops.serviceEmpty")}</p>
        <div className="flex flex-wrap items-center justify-center gap-2">
          <button
            type="button"
            onClick={() => onOpenTopology(true)}
            className="rounded-lg border border-white/15 bg-white/[0.08] px-3 py-1.5 text-xs font-medium text-white hover:bg-white/[0.14]"
          >
            {t("aiops.topoNew")}
          </button>
          {onOpenOfflineDemo && (
            <button
              type="button"
              onClick={onOpenOfflineDemo}
              className="rounded-lg border border-edge bg-panel px-3 py-1.5 text-xs font-medium text-neutral-200 hover:border-white/20 hover:text-white"
            >
              {t("aiops.serviceTryOfflineDemo")}
            </button>
          )}
        </div>
      </div>
    );
  }

  const renderSidebarItem = (svc: UnifiedServiceEntry) => {
    const selected = active?.id === svc.id;
    const svcHealth = evaluateServiceHealth(svc);
    const dotCls =
      svcHealth.state === "critical"
        ? "bg-danger"
        : svcHealth.state === "warning" || svcHealth.state === "incomplete"
          ? "bg-warn"
          : svcHealth.state === "healthy"
            ? "bg-ok"
            : "bg-neutral-500";
    return (
      <button
        key={svc.id}
        aria-pressed={selected}
        type="button"
        data-testid={`service-hub-item-${svc.name}`}
        onClick={() => {
          setSelectedId(svc.id);
          onSelectService(svc.name, svc.source);
        }}
        className={`flex w-full flex-col gap-1 border-l-2 px-3 py-2 text-left transition-colors ${
          selected ? "border-accent bg-accent/10" : "border-transparent hover:bg-white/[0.04]"
        }`}
      >
        <div className="flex items-center justify-between gap-2">
          <span className="flex min-w-0 items-center gap-1.5">
            <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${dotCls}`} />
            <span className="truncate text-xs font-medium text-neutral-100">{svc.name}</span>
          </span>
          <span
            className={`shrink-0 rounded px-1 py-0.5 font-mono text-[10px] uppercase ${
              svc.env === "prod"
                ? "border border-danger/35 bg-danger/10 text-danger"
                : svc.env === "mixed"
                  ? "border border-warn/35 bg-warn/10 text-warn"
                  : "border border-edge bg-bg text-weak"
            }`}
          >
            {svc.env === "mixed" ? t("aiops.serviceMixedEnv") : svc.env}
          </span>
        </div>
        <div className="flex items-center justify-between font-mono text-[11px] text-weak">
          <span>
            {svc.assets.length} {t("aiops.serviceBoundAssets")}
          </span>
        </div>
      </button>
    );
  };

  return (
    <div data-testid="aiops-service-hub" className="flex min-h-0 flex-1 overflow-hidden">
      {/* Left Service Selector: separate confirmed topologies vs inferred host groups */}
      <aside className="flex w-44 shrink-0 flex-col border-r border-edge bg-sidebar lg:w-56">
        <div className="min-h-0 flex-1 overflow-y-auto">
          {confirmedServices.length > 0 && (
            <div>
              <div className="flex items-center justify-between border-b border-edge/70 px-3 py-2">
                <span className="text-[11px] font-medium text-neutral-200">
                  {t("aiops.serviceConfirmedGroup")}
                </span>
                <span className="font-mono text-[10px] text-weak">{confirmedServices.length}</span>
              </div>
              {confirmedServices.map(renderSidebarItem)}
            </div>
          )}
          {inferredServices.length > 0 && (
            <div className={confirmedServices.length > 0 ? "border-t border-edge" : ""}>
              <div className="flex items-center justify-between border-b border-edge/70 px-3 py-2">
                <span className="text-[11px] font-medium text-weak">{t("aiops.serviceInferredGroup")}</span>
                <span className="font-mono text-[10px] text-weak">{inferredServices.length}</span>
              </div>
              {inferredServices.map(renderSidebarItem)}
            </div>
          )}
        </div>
      </aside>

      {/* Right Service Cockpit */}
      {active && (
        <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto">
          {/* Header & Primary Actions */}
          <div className="flex flex-wrap items-center justify-between gap-3 px-4 pt-3 pb-2">
            <div className="flex min-w-0 items-center gap-2.5">
              <h2 className="truncate text-sm font-semibold text-neutral-100">{active.name}</h2>
              <span
                className={`shrink-0 rounded border px-1.5 py-0.5 font-mono text-[10px] font-medium uppercase ${
                  active.env === "prod"
                    ? "border-danger/40 bg-danger/10 text-danger"
                    : active.env === "mixed"
                      ? "border-warn/40 bg-warn/10 text-warn"
                      : "border-edge bg-bg text-neutral-300"
                }`}
              >
                {active.env === "mixed" ? t("aiops.serviceMixedEnv") : active.env}
              </span>
              {envFilter !== "all" && active.hostIds.length > 0 && (
                <span className="shrink-0 font-mono text-[10.5px] text-weak">
                  {t("aiops.serviceEnvMatchPreview", {
                    matched: activeMatchingHostsCount,
                    total: active.hostIds.length,
                  })}
                </span>
              )}
              <span
                data-testid="service-hub-health-badge"
                data-health-state={activeHealth.state}
                className={`inline-flex shrink-0 items-center gap-1 rounded border px-1.5 py-0.5 text-[10.5px] ${
                  activeHealth.state === "critical"
                    ? "border-danger/40 bg-danger/10 text-danger"
                    : activeHealth.state === "warning" || activeHealth.state === "incomplete"
                      ? "border-warn/35 bg-warn/10 text-warn"
                      : activeHealth.state === "healthy"
                        ? "border-ok/35 bg-ok/10 text-ok"
                        : "border-edge bg-bg text-weak"
                }`}
              >
                {activeHealth.state === "critical" ? (
                  <XCircle size={10} />
                ) : activeHealth.state === "incomplete" ? (
                  <ShieldAlert size={10} />
                ) : activeHealth.state === "warning" ? (
                  <AlertTriangle size={10} />
                ) : activeHealth.state === "healthy" ? (
                  <CheckCircle2 size={10} />
                ) : (
                  <Activity size={10} />
                )}
                <span>
                  {activeHealth.state === "critical"
                    ? t("aiops.serviceCritical")
                    : activeHealth.state === "incomplete"
                      ? activeHealth.checkedAssets > 0 && activeHealth.uncheckedAssets > 0
                        ? t("aiops.servicePartialCoverage", {
                            checked: activeHealth.checkedAssets,
                            total: activeHealth.expectedAssets,
                          })
                        : t("aiops.serviceIncomplete")
                      : activeHealth.state === "warning"
                        ? t("aiops.serviceAttention")
                        : activeHealth.state === "healthy"
                          ? t("aiops.serviceHealthy")
                          : t("aiops.serviceUnchecked")}
                </span>
              </span>
            </div>

            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={() => {
                  if (envFilter !== "all" && active.hostIds.length > 0 && activeMatchingHostsCount === 0) {
                    setEnvNotice(t("aiops.serviceNoEnvMatch", { env: envFilter.toUpperCase() }));
                    return;
                  }
                  setEnvNotice("");
                  const activeEnv =
                    envFilter !== "all"
                      ? envFilter
                      : active.env !== "untagged" && active.env !== "mixed"
                        ? active.env
                        : undefined;
                  onRunTriage(
                    active.source === "topology"
                      ? { service: active.name, env: activeEnv }
                      : { group: active.groupName ?? active.name, env: activeEnv },
                  );
                }}
                className="ui-btn ui-btn-primary ui-btn-sm"
              >
                <Activity size={12} />
                <span>{t("aiops.serviceOpenTriage")}</span>
              </button>
              <button
                type="button"
                onClick={() =>
                  onOpenTrace(
                    active.name,
                    active.source,
                    envFilter !== "all"
                      ? envFilter
                      : active.env !== "untagged" && active.env !== "mixed"
                        ? active.env
                        : undefined,
                  )
                }
                className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2.5 py-1 text-xs text-neutral-200 hover:border-white/20"
              >
                <Timer size={12} />
                <span>{t("aiops.serviceOpenTrace")}</span>
              </button>
              <ActionMenu label={t("common.more")}>
                {active.hostIds.length >= 2 && (
                  <button
                    type="button"
                    onClick={() => onOpenCompare(active.hostIds, active.groupName)}
                    className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2.5 py-1 text-xs text-neutral-200 hover:border-white/20"
                  >
                    <GitCompare size={12} />
                    <span>{t("aiops.tabCompare")}</span>
                  </button>
                )}
                <button
                  type="button"
                  onClick={() =>
                    onOpenCost(active.name, active.source, active.env !== "untagged" ? active.env : undefined)
                  }
                  className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2.5 py-1 text-xs text-neutral-200 hover:border-white/20"
                >
                  <Coins size={12} />
                  <span>{t("aiops.serviceOpenCost")}</span>
                </button>
                <button
                  type="button"
                  onClick={() =>
                    onCreateChangeDraft({
                      title: activeAnomalies[0]
                        ? `${active.name}: ${activeAnomalies[0].title}`.slice(0, 96)
                        : `${active.name}`,
                      group: active.groupName,
                      hostIds: active.hostIds.length > 0 ? active.hostIds : undefined,
                      reason: activeAnomalies[0]?.title || active.name,
                      verifyTarget: active.entryUrl || undefined,
                    })
                  }
                  className="inline-flex items-center gap-1 rounded-md border border-edge bg-panel px-2.5 py-1 text-xs text-neutral-200 hover:border-white/20"
                >
                  <ShieldCheck size={12} />
                  <span>{t("aiops.actionCreatePlan")}</span>
                </button>
              </ActionMenu>
            </div>
          </div>

          <dl className="flex flex-wrap items-center gap-x-5 gap-y-1 border-b border-edge px-4 pb-3 text-xs text-weak">
            <div className="flex gap-2">
              <dt>{t("aiops.serviceBoundAssets")}</dt>
              <dd className="font-mono text-neutral-200">{active.assets.length}</dd>
            </div>
            <div className="flex gap-2">
              <dt>{t("aiops.layerHosts")}</dt>
              <dd className="font-mono text-neutral-200">{active.hostIds.length}</dd>
            </div>
            <div className="flex min-w-0 gap-2">
              <dt className="shrink-0">{t("aiops.serviceLatestChange")}</dt>
              <dd className="truncate text-neutral-300" title={latestChange?.title}>
                {latestChange ? `${latestChange.title} (${latestChange.state})` : t("aiops.serviceNoChange")}
              </dd>
            </div>
          </dl>
          {/* Linked Assets + Anomalies / Investigations */}
          <div className="grid grid-cols-1 lg:grid-cols-[minmax(0,1.4fr)_minmax(275px,1fr)]">
            <section className="min-w-0 px-4 py-3">
              <div className="mb-1 flex items-center justify-between">
                <h3 className="text-xs font-medium text-neutral-100">
                  {t("aiops.serviceLinkedAssetsTitle")}
                </h3>
                <button
                  type="button"
                  onClick={() => onOpenTopology(false)}
                  className="text-xs text-blue-400 hover:underline"
                >
                  {t("aiops.serviceOpenTopology")}
                </button>
              </div>
              <div className="divide-y divide-edge">
                {active.assets.map((asset) => {
                  const Icon = assetIcon(asset.kind);
                  const liveStatus = asset.hostId ? matchingHostStatuses.get(asset.hostId) : undefined;
                  return (
                    <div
                      key={`${asset.kind}:${asset.id}`}
                      className="flex items-center justify-between gap-2 py-2.5 text-xs hover:bg-panel"
                    >
                      <div className="flex min-w-0 items-center gap-2">
                        <Icon size={13} className="shrink-0 text-neutral-400" />
                        <div className="min-w-0">
                          <div className="flex items-center gap-1.5">
                            <span className="truncate font-medium text-neutral-100">{asset.label}</span>
                            {liveStatus && (
                              <span
                                className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                                  liveStatus === "healthy"
                                    ? "bg-ok"
                                    : liveStatus === "warning"
                                      ? "bg-warn"
                                      : "bg-danger"
                                }`}
                              />
                            )}
                          </div>
                          {asset.meta && (
                            <div className="truncate font-mono text-[11px] text-weak">{asset.meta}</div>
                          )}
                        </div>
                      </div>
                      <button
                        type="button"
                        onClick={() => {
                          const activeEnv = active.env !== "untagged" ? active.env : undefined;
                          if (asset.kind === "host" && asset.hostId) {
                            onRunTriage({ hostIds: [asset.hostId], env: activeEnv });
                          } else if (asset.kind === "kube") {
                            onRunTriage({ kubeContexts: [asset.id], env: activeEnv });
                          } else if (asset.kind === "database") {
                            onRunTriage({ dbIds: [asset.id], env: activeEnv });
                          } else {
                            onRunTriage(
                              active.source === "topology"
                                ? { service: active.name, env: activeEnv }
                                : { group: active.groupName ?? active.name, env: activeEnv },
                            );
                          }
                        }}
                        className="shrink-0 rounded px-2 py-1 text-xs text-blue-400 hover:bg-accent/10"
                      >
                        {t("aiops.serviceDiagnoseAsset")}
                      </button>
                    </div>
                  );
                })}
              </div>
            </section>

            <div className="flex min-w-0 flex-col divide-y divide-edge border-t border-edge lg:border-t-0 lg:border-l">
              {failedSources.length > 0 && (
                <div
                  role="alert"
                  className="flex items-center justify-between gap-2 bg-warn/10 px-4 py-2 text-[11px] text-warn"
                >
                  <span>
                    {t("aiops.servicePartialLoadFailed", {
                      sources: failedSources.map((s) => s.label).join(" / "),
                    })}
                  </span>
                  {onRetryMetadata && (
                    <button
                      type="button"
                      onClick={onRetryMetadata}
                      className="shrink-0 rounded border border-warn/40 px-2 py-0.5 text-[10.5px] hover:bg-warn/15"
                    >
                      {t("aiops.serviceRetryLoad")}
                    </button>
                  )}
                </div>
              )}
              {envNotice && (
                <div role="alert" className="bg-warn/10 px-4 py-2 text-xs text-warn">
                  {envNotice}
                </div>
              )}
              {activeHealth.state === "unchecked" &&
              activeAnomalies.length === 0 &&
              linkedInvestigations.length === 0 ? (
                <section className="min-w-0 px-4 py-4">
                  <h3 className="mb-1.5 text-xs font-medium text-neutral-100">
                    {t("aiops.serviceAnomalies")} · {t("aiops.serviceRecentInvestigations")}
                  </h3>
                  <p className="text-xs text-weak">{t("aiops.serviceUncheckedHint")}</p>
                </section>
              ) : (
                <>
                  {/* Active Anomalies */}
                  <section className="min-w-0 px-4 py-3">
                    <h3 className="mb-2 text-xs font-medium text-neutral-100">
                      {t("aiops.serviceAnomalies")}
                    </h3>
                    {activeHealth.state === "unchecked" ? (
                      <p className="text-xs text-weak">{t("aiops.serviceUncheckedHint")}</p>
                    ) : activeHealth.state === "incomplete" ? (
                      <div
                        data-testid="service-hub-incomplete-panel"
                        className="space-y-1.5 rounded-lg border border-warn/35 bg-warn/[0.06] px-3 py-2 text-xs text-warn"
                      >
                        <div className="flex items-center gap-2 font-medium">
                          <ShieldAlert size={13} className="shrink-0" />
                          <span>
                            {activeHealth.checkedAssets > 0 && activeHealth.uncheckedAssets > 0
                              ? t("aiops.servicePartialCoverageHint", {
                                  checked: activeHealth.checkedAssets,
                                  total: activeHealth.expectedAssets,
                                  unchecked: activeHealth.uncheckedAssets,
                                })
                              : t("aiops.serviceIncompleteHint")}
                          </span>
                        </div>
                        {activeHealth.deniedCount > 0 && (
                          <div className="font-mono text-[10.5px] text-neutral-300">
                            {t("aiops.deniedTitle")}: {activeHealth.deniedCount}
                          </div>
                        )}
                        {triageReport?.gaps.slice(0, 3).map((g, i) => (
                          <div key={i} className="text-[11px] text-neutral-300">
                            · {g}
                          </div>
                        ))}
                      </div>
                    ) : activeAnomalies.length === 0 ? (
                      <div className="flex items-center gap-2 rounded-lg border border-ok/25 bg-ok/[0.06] px-3 py-2 text-xs text-ok">
                        <CheckCircle2 size={13} />
                        <span>{t("aiops.noAnomalies")}</span>
                      </div>
                    ) : (
                      <div className="space-y-2">
                        {activeAnomalies.map((cand) => (
                          <div key={cand.rank} className="border-l-2 border-warn pl-2 text-xs">
                            <div className="font-medium text-neutral-100">{cand.title}</div>
                            {cand.evidence[0] && (
                              <div className="mt-1 font-mono text-[10.5px] text-weak">
                                [{cand.evidence[0].asset}] {cand.evidence[0].detail}
                              </div>
                            )}
                          </div>
                        ))}
                      </div>
                    )}
                  </section>

                  {/* Linked Saved Investigations */}
                  <section className="min-w-0 px-4 py-3">
                    <h3 className="mb-2 text-xs font-medium text-neutral-100">
                      {t("aiops.serviceRecentInvestigations")}
                    </h3>
                    {linkedInvestigations.length === 0 ? (
                      <p className="text-xs text-weak">{t("aiops.serviceNoInvestigations")}</p>
                    ) : (
                      <div className="divide-y divide-edge">
                        {linkedInvestigations.slice(0, 6).map((inv) => (
                          <div key={inv.id} className="flex items-center justify-between gap-2 py-2 text-xs">
                            <div className="min-w-0">
                              <div className="truncate font-medium text-neutral-100">{inv.title}</div>
                              <div className="font-mono text-[11px] text-weak">
                                {inv.timeWindow} · {inv.status}
                              </div>
                            </div>
                            <button
                              type="button"
                              onClick={() => onResumeInvestigation(inv.id)}
                              className="shrink-0 rounded border border-edge bg-panel px-2 py-0.5 text-[10.5px] text-neutral-200 hover:border-white/20"
                            >
                              {t("aiops.invResume")}
                            </button>
                          </div>
                        ))}
                      </div>
                    )}
                  </section>
                </>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
