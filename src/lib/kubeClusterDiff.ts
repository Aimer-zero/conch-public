import type { KubeDeployment, KubeResourceRow } from "./kube";

export type DiffStatus = "same" | "changed" | "onlyLeft" | "onlyRight";

export interface ClusterDiffItem {
  kind: "Deployment" | "ConfigMap";
  name: string;
  status: DiffStatus;
  leftSummary: string;
  rightSummary: string;
  drifts: string[];
}

export function diffDeployments(left: KubeDeployment[], right: KubeDeployment[]): ClusterDiffItem[] {
  const leftMap = new Map(left.map((d) => [d.name, d]));
  const rightMap = new Map(right.map((d) => [d.name, d]));
  const names = [...new Set([...leftMap.keys(), ...rightMap.keys()])].sort();

  return names.map((name) => {
    const l = leftMap.get(name);
    const r = rightMap.get(name);
    if (l && !r) {
      return {
        kind: "Deployment",
        name,
        status: "onlyLeft",
        leftSummary: `${l.ready}/${l.desired} 副本 · ${l.status}`,
        rightSummary: "缺失",
        drifts: ["目标环境不存在此 Deployment"],
      };
    }
    if (!l && r) {
      return {
        kind: "Deployment",
        name,
        status: "onlyRight",
        leftSummary: "缺失",
        rightSummary: `${r.ready}/${r.desired} 副本 · ${r.status}`,
        drifts: ["源环境不存在此 Deployment"],
      };
    }
    const drifts: string[] = [];
    if (l!.desired !== r!.desired) drifts.push(`期望副本差异：${l!.desired} ≠ ${r!.desired}`);
    if (l!.status !== r!.status) drifts.push(`状态差异：${l!.status} ≠ ${r!.status}`);
    if (l!.ready !== r!.ready) drifts.push(`就绪副本差异：${l!.ready} ≠ ${r!.ready}`);
    return {
      kind: "Deployment",
      name,
      status: drifts.length ? "changed" : "same",
      leftSummary: `${l!.ready}/${l!.desired} 副本 · ${l!.status}`,
      rightSummary: `${r!.ready}/${r!.desired} 副本 · ${r!.status}`,
      drifts,
    };
  });
}

export function diffConfigMaps(left: KubeResourceRow[], right: KubeResourceRow[]): ClusterDiffItem[] {
  const leftMap = new Map(left.map((c) => [c.name, c]));
  const rightMap = new Map(right.map((c) => [c.name, c]));
  const names = [...new Set([...leftMap.keys(), ...rightMap.keys()])].sort();

  return names.map((name) => {
    const l = leftMap.get(name);
    const r = rightMap.get(name);
    if (l && !r) {
      return {
        kind: "ConfigMap",
        name,
        status: "onlyLeft",
        leftSummary: `键数 ${l.columns[0] || "0"}`,
        rightSummary: "缺失",
        drifts: ["目标环境缺失此 ConfigMap"],
      };
    }
    if (!l && r) {
      return {
        kind: "ConfigMap",
        name,
        status: "onlyRight",
        leftSummary: "缺失",
        rightSummary: `键数 ${r.columns[0] || "0"}`,
        drifts: ["源环境缺失此 ConfigMap"],
      };
    }
    const lKeys = l!.columns[0] || "0";
    const rKeys = r!.columns[0] || "0";
    const drifts: string[] = [];
    if (lKeys !== rKeys) drifts.push(`配置键数量差异：${lKeys} ≠ ${rKeys}`);
    return {
      kind: "ConfigMap",
      name,
      status: drifts.length ? "changed" : "same",
      leftSummary: `键数 ${lKeys}`,
      rightSummary: `键数 ${rKeys}`,
      drifts,
    };
  });
}
