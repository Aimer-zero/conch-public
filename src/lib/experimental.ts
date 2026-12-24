import { useEffect, useState } from "react";

export interface ExperimentalFlags {
  /** Argo CD / Flux GitOps overview & Gateway API routes */
  k8sGitOps: boolean;
  /** AKS / EKS / GKE cloud login and cloud discovery */
  k8sCloud: boolean;
  /** Multi-cluster view, Alert Center, Cross-cluster Diff, Scheduled Health Audit */
  k8sMultiCluster: boolean;
  /** Incident handoff, rollout reviews, team cluster directory, shared log links */
  k8sCollaboration: boolean;
  /** FTP / FTPS client and SFTP directory diff & sync */
  filesAdvanced: boolean;
  /** Terminal recording, Ops Playbooks, Batch controlled ops, Docker Compose YAML editor */
  terminalOps: boolean;
}

export const DEFAULT_EXPERIMENTAL_FLAGS: ExperimentalFlags = {
  k8sGitOps: true,
  k8sCloud: true,
  k8sMultiCluster: true,
  k8sCollaboration: true,
  filesAdvanced: true,
  terminalOps: true,
};

const STORAGE_KEY = "conch.experimental.v1";
export const EXPERIMENTAL_CHANGED_EVENT = "conch-experimental-changed";

export function readExperimentalFlags(): ExperimentalFlags {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return { ...DEFAULT_EXPERIMENTAL_FLAGS };
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return { ...DEFAULT_EXPERIMENTAL_FLAGS };
    const readFlag = (key: keyof ExperimentalFlags) =>
      typeof parsed[key] === "boolean" ? parsed[key] : DEFAULT_EXPERIMENTAL_FLAGS[key];
    return {
      k8sGitOps: readFlag("k8sGitOps"),
      k8sCloud: readFlag("k8sCloud"),
      k8sMultiCluster: readFlag("k8sMultiCluster"),
      k8sCollaboration: readFlag("k8sCollaboration"),
      filesAdvanced: readFlag("filesAdvanced"),
      terminalOps: readFlag("terminalOps"),
    };
  } catch {
    return { ...DEFAULT_EXPERIMENTAL_FLAGS };
  }
}

export function saveExperimentalFlags(patch: Partial<ExperimentalFlags>): ExperimentalFlags {
  const next = { ...readExperimentalFlags(), ...patch };
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    window.dispatchEvent(new Event(EXPERIMENTAL_CHANGED_EVENT));
  } catch {
    // Ignore storage errors in restricted environments
  }
  return next;
}

export function setAllExperimentalFlags(enabled: boolean): ExperimentalFlags {
  return saveExperimentalFlags({
    k8sGitOps: enabled,
    k8sCloud: enabled,
    k8sMultiCluster: enabled,
    k8sCollaboration: enabled,
    filesAdvanced: enabled,
    terminalOps: enabled,
  });
}

export function useExperimentalFeatures(): [ExperimentalFlags, (patch: Partial<ExperimentalFlags>) => void] {
  const [flags, setFlags] = useState<ExperimentalFlags>(() => readExperimentalFlags());
  useEffect(() => {
    const sync = () => setFlags(readExperimentalFlags());
    window.addEventListener(EXPERIMENTAL_CHANGED_EVENT, sync);
    window.addEventListener("storage", sync);
    return () => {
      window.removeEventListener(EXPERIMENTAL_CHANGED_EVENT, sync);
      window.removeEventListener("storage", sync);
    };
  }, []);
  const update = (patch: Partial<ExperimentalFlags>) => {
    setFlags(saveExperimentalFlags(patch));
  };
  return [flags, update];
}
