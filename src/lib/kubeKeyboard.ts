// Keyboard resource aliases and fuzzy matcher for KubernetesPanel.

export interface KubeAlias {
  resource: string;
  label: string;
  aliases: string[];
}

export const KUBE_ALIASES: KubeAlias[] = [
  { resource: "overview", label: "总览 Overview", aliases: ["ov", "overview", "home"] },
  { resource: "pods", label: "Pods", aliases: ["po", "pod", "pods"] },
  { resource: "deployments", label: "Deployments", aliases: ["dp", "deploy", "deployment", "deployments"] },
  { resource: "statefulSets", label: "StatefulSets", aliases: ["sts", "statefulset", "statefulsets"] },
  { resource: "daemonSets", label: "DaemonSets", aliases: ["ds", "daemonset", "daemonsets"] },
  { resource: "replicaSets", label: "ReplicaSets", aliases: ["rs", "replicaset", "replicasets"] },
  { resource: "jobs", label: "Jobs", aliases: ["job", "jobs"] },
  { resource: "cronJobs", label: "CronJobs", aliases: ["cj", "cronjob", "cronjobs"] },
  { resource: "services", label: "Services", aliases: ["svc", "service", "services"] },
  { resource: "ingresses", label: "Ingresses", aliases: ["ing", "ingress", "ingresses"] },
  {
    resource: "networkPolicies",
    label: "NetworkPolicies",
    aliases: ["netpol", "np", "networkpolicy", "networkpolicies"],
  },
  { resource: "configMaps", label: "ConfigMaps", aliases: ["cm", "configmap", "configmaps"] },
  { resource: "secrets", label: "Secrets", aliases: ["sec", "secret", "secrets"] },
  { resource: "pvcs", label: "PersistentVolumeClaims", aliases: ["pvc", "pvcs"] },
  { resource: "pvs", label: "PersistentVolumes", aliases: ["pv", "pvs"] },
  { resource: "storageClasses", label: "StorageClasses", aliases: ["sc", "storageclass", "storageclasses"] },
  { resource: "nodes", label: "Nodes", aliases: ["no", "node", "nodes"] },
  { resource: "namespaces", label: "Namespaces", aliases: ["ns", "namespace", "namespaces"] },
  { resource: "events", label: "Events", aliases: ["ev", "event", "events"] },
  { resource: "helmReleases", label: "Helm Releases", aliases: ["helm", "release", "releases"] },
];

export function matchKubeAliases(input: string): KubeAlias[] {
  const q = input.replace(/^:+/, "").trim().toLowerCase();
  if (!q) return KUBE_ALIASES.slice(0, 10);
  const exact = KUBE_ALIASES.filter((a) => a.aliases.includes(q) || a.resource.toLowerCase() === q);
  if (exact.length) return exact;
  return KUBE_ALIASES.filter(
    (a) =>
      a.resource.toLowerCase().includes(q) ||
      a.label.toLowerCase().includes(q) ||
      a.aliases.some((al) => al.startsWith(q)),
  ).slice(0, 10);
}

export function resolveKubeAlias(input: string): string | null {
  const matches = matchKubeAliases(input);
  return matches[0]?.resource ?? null;
}

export function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
}
