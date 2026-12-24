import type { KubeResourceRow } from "./kube";

export type CrdEcosystemId =
  | "cert-manager"
  | "prometheus"
  | "gateway-api"
  | "traefik"
  | "cloudnative-pg"
  | "velero"
  | "karpenter"
  | "istio"
  | "cilium"
  | "external-secrets"
  | "keda"
  | "argoproj"
  | "crossplane"
  | "policy-engine"
  | "opentelemetry"
  | "victoriametrics"
  | "strimzi"
  | "ai-gpu"
  | "cloud-storage"
  | "other";

export interface CrdEcosystemMeta {
  id: CrdEcosystemId;
  label: string;
  shortLabel: string;
  groups: readonly string[];
}

export const CRD_ECOSYSTEMS: readonly CrdEcosystemMeta[] = [
  {
    id: "cert-manager",
    label: "Cert-Manager",
    shortLabel: "Cert-Manager",
    groups: ["cert-manager.io", "acme.cert-manager.io"],
  },
  {
    id: "prometheus",
    label: "Prometheus Operator",
    shortLabel: "Prometheus",
    groups: ["monitoring.coreos.com"],
  },
  {
    id: "gateway-api",
    label: "Gateway API",
    shortLabel: "Gateway API",
    groups: ["gateway.networking.k8s.io"],
  },
  {
    id: "traefik",
    label: "Traefik",
    shortLabel: "Traefik",
    groups: ["traefik.io", "traefik.containo.us"],
  },
  {
    id: "cloudnative-pg",
    label: "CloudNativePG",
    shortLabel: "CloudNativePG",
    groups: ["postgresql.cnpg.io"],
  },
  {
    id: "velero",
    label: "Velero",
    shortLabel: "Velero",
    groups: ["velero.io"],
  },
  {
    id: "karpenter",
    label: "Karpenter",
    shortLabel: "Karpenter",
    groups: ["karpenter.sh", "karpenter.k8s.aws"],
  },
  {
    id: "istio",
    label: "Istio",
    shortLabel: "Istio",
    groups: ["networking.istio.io", "security.istio.io", "telemetry.istio.io", "extensions.istio.io"],
  },
  {
    id: "cilium",
    label: "Cilium",
    shortLabel: "Cilium",
    groups: ["cilium.io"],
  },
  {
    id: "external-secrets",
    label: "External Secrets",
    shortLabel: "External Secrets",
    groups: ["external-secrets.io", "generators.external-secrets.io"],
  },
  {
    id: "keda",
    label: "KEDA",
    shortLabel: "KEDA",
    groups: ["keda.sh"],
  },
  {
    id: "argoproj",
    label: "Argo (CD / Rollouts / Workflows)",
    shortLabel: "Argo",
    groups: ["argoproj.io"],
  },
  {
    id: "crossplane",
    label: "Crossplane / Upbound",
    shortLabel: "Crossplane",
    groups: ["crossplane.io", "upbound.io"],
  },
  {
    id: "policy-engine",
    label: "Kyverno / Gatekeeper",
    shortLabel: "Policy",
    groups: ["kyverno.io", "wgpolicyk8s.io", "constraints.gatekeeper.sh", "templates.gatekeeper.sh"],
  },
  {
    id: "opentelemetry",
    label: "OpenTelemetry",
    shortLabel: "OTel",
    groups: ["opentelemetry.io"],
  },
  {
    id: "victoriametrics",
    label: "VictoriaMetrics",
    shortLabel: "VictoriaMetrics",
    groups: ["operator.victoriametrics.com"],
  },
  {
    id: "strimzi",
    label: "Strimzi Kafka",
    shortLabel: "Kafka",
    groups: ["kafka.strimzi.io", "core.strimzi.io"],
  },
  {
    id: "ai-gpu",
    label: "AI / GPU (Ray · Kueue · NVIDIA)",
    shortLabel: "AI / GPU",
    groups: [
      "ray.io",
      "kueue.x-k8s.io",
      "nvidia.com",
      "serving.kserve.io",
      "batch.volcano.sh",
      "scheduling.volcano.sh",
    ],
  },
  {
    id: "cloud-storage",
    label: "Storage (Rook-Ceph · Longhorn)",
    shortLabel: "Storage",
    groups: ["ceph.rook.io", "longhorn.io"],
  },
  {
    id: "other",
    label: "其他 CRD",
    shortLabel: "其他",
    groups: [],
  },
];

export const FEATURED_CRD_ECOSYSTEMS = CRD_ECOSYSTEMS.filter(
  (entry): entry is CrdEcosystemMeta & { id: Exclude<CrdEcosystemId, "other"> } => entry.id !== "other",
);

export function classifyCrdGroup(group: string): CrdEcosystemId {
  const normalized = group.trim().toLowerCase();
  if (!normalized) return "other";
  for (const eco of FEATURED_CRD_ECOSYSTEMS) {
    if (eco.groups.some((pattern) => normalized === pattern || normalized.endsWith(`.${pattern}`))) {
      return eco.id;
    }
  }
  return "other";
}

export function extractCrdGroup(row: Pick<KubeResourceRow, "name" | "columns">): string {
  const col = row.columns[0]?.trim();
  if (col) return col;
  const dot = row.name.indexOf(".");
  return dot > 0 ? row.name.slice(dot + 1) : "";
}

export function classifyCrdRow(row: Pick<KubeResourceRow, "name" | "columns">): CrdEcosystemId {
  return classifyCrdGroup(extractCrdGroup(row));
}

export interface CrdEcosystemSummary {
  total: number;
  counts: Record<CrdEcosystemId, number>;
  groups: { id: CrdEcosystemId; label: string; shortLabel: string; count: number }[];
}

export function summarizeCrdEcosystems(
  items: readonly Pick<KubeResourceRow, "name" | "columns">[],
): CrdEcosystemSummary {
  const counts: Record<CrdEcosystemId, number> = {
    "cert-manager": 0,
    prometheus: 0,
    "gateway-api": 0,
    traefik: 0,
    "cloudnative-pg": 0,
    velero: 0,
    karpenter: 0,
    istio: 0,
    cilium: 0,
    "external-secrets": 0,
    keda: 0,
    argoproj: 0,
    crossplane: 0,
    "policy-engine": 0,
    opentelemetry: 0,
    victoriametrics: 0,
    strimzi: 0,
    "ai-gpu": 0,
    "cloud-storage": 0,
    other: 0,
  };
  for (const item of items) {
    counts[classifyCrdRow(item)]++;
  }
  return {
    total: items.length,
    counts,
    groups: CRD_ECOSYSTEMS.map((meta) => ({
      id: meta.id,
      label: meta.label,
      shortLabel: meta.shortLabel,
      count: counts[meta.id],
    })),
  };
}

export function filterCrdsByEcosystem<T extends Pick<KubeResourceRow, "name" | "columns">>(
  items: readonly T[],
  ecosystem: CrdEcosystemId | "all",
): T[] {
  if (ecosystem === "all") return [...items];
  return items.filter((item) => classifyCrdRow(item) === ecosystem);
}
