import { ipc } from "./ipc";

export interface AiProfile {
  id: string;
  name: string;
  group: string;
  providerName?: string;
  modelOverride?: string;
  temperature: number;
  systemPrompt: string;
  builtin?: boolean;
}

export const AI_PROFILES_SETTING_KEY = "ai.profiles.v1";
export const AI_ACTIVE_PROFILE_SETTING_KEY = "ai.active_profile.v1";
export const AI_PROFILES_CHANGED_EVENT = "conch:ai-profiles-changed";

export const BUILTIN_AI_PROFILES: AiProfile[] = [
  {
    id: "builtin-readonly-triage",
    name: "Read-Only Triage",
    group: "SRE / Operations",
    temperature: 0.2,
    systemPrompt:
      "Prioritize read-only diagnostics (logs, events, metrics, describe). Never propose destructive commands without first presenting root-cause evidence and rollback steps.",
    builtin: true,
  },
  {
    id: "builtin-k8s-cost",
    name: "K8s Cost Optimizer",
    group: "Kubernetes",
    temperature: 0.2,
    systemPrompt:
      "Focus on CPU/memory request vs actual usage efficiency, HPA/KEDA scaling tuning, idle workloads, and Kubecost allocation anomalies. Quantify expected savings.",
    builtin: true,
  },
  {
    id: "builtin-security-hardening",
    name: "Security Hardening",
    group: "Security",
    temperature: 0.1,
    systemPrompt:
      "Focus on CVE remediation, minimal base images, Pod Security Standards (non-root, drop ALL capabilities, readOnlyRootFilesystem), and least-privilege RBAC patches.",
    builtin: true,
  },
  {
    id: "builtin-yaml-architect",
    name: "YAML & Admission Architect",
    group: "Kubernetes",
    temperature: 0.2,
    systemPrompt:
      "Author valid, production-ready Kubernetes YAML manifests and ValidatingAdmissionPolicy CEL expressions with explicit resource requests/limits and safe defaults.",
    builtin: true,
  },
];

export function mergeWithBuiltins(custom: AiProfile[]): AiProfile[] {
  const builtinIds = new Set(BUILTIN_AI_PROFILES.map((p) => p.id));
  const cleanCustom = custom.filter((p) => p && p.id && p.name && !builtinIds.has(p.id));
  return [...BUILTIN_AI_PROFILES, ...cleanCustom];
}

export async function loadAiProfiles(): Promise<{ profiles: AiProfile[]; activeId: string }> {
  try {
    const [rawList, rawActive] = await Promise.all([
      typeof ipc.settingsGet === "function" ? ipc.settingsGet(AI_PROFILES_SETTING_KEY) : null,
      typeof ipc.settingsGet === "function" ? ipc.settingsGet(AI_ACTIVE_PROFILE_SETTING_KEY) : null,
    ]);
    let parsed: AiProfile[] = [];
    if (rawList) {
      const json = JSON.parse(rawList);
      if (Array.isArray(json)) parsed = json as AiProfile[];
    }
    const profiles = mergeWithBuiltins(parsed);
    const activeId =
      rawActive && profiles.some((p) => p.id === rawActive) ? rawActive : BUILTIN_AI_PROFILES[0].id;
    return { profiles, activeId };
  } catch {
    return { profiles: [...BUILTIN_AI_PROFILES], activeId: BUILTIN_AI_PROFILES[0].id };
  }
}

export async function saveCustomAiProfiles(allProfiles: AiProfile[]): Promise<void> {
  const custom = allProfiles.filter((p) => !p.builtin);
  if (typeof ipc.settingsSet === "function") {
    await ipc.settingsSet(AI_PROFILES_SETTING_KEY, JSON.stringify(custom));
  }
  window.dispatchEvent(new CustomEvent(AI_PROFILES_CHANGED_EVENT));
}

export async function setActiveAiProfileId(id: string): Promise<void> {
  if (typeof ipc.settingsSet === "function") {
    await ipc.settingsSet(AI_ACTIVE_PROFILE_SETTING_KEY, id);
  }
  window.dispatchEvent(new CustomEvent(AI_PROFILES_CHANGED_EVENT, { detail: { activeId: id } }));
}

export function groupAiProfiles(profiles: AiProfile[]): [string, AiProfile[]][] {
  const map = new Map<string, AiProfile[]>();
  for (const profile of profiles) {
    const grp = profile.group.trim() || "General";
    const list = map.get(grp) ?? [];
    list.push(profile);
    map.set(grp, list);
  }
  return Array.from(map.entries());
}
