/**
 * Kubernetes OpenAPI & CRD YAML intelligence for CodeMirror 6:
 * - Indent-path context resolver (supports multi-document `---` & sequence `- ` items)
 * - Context-aware key & enum value autocomplete (core workloads, HPA, VPA, KEDA, Karpenter, DRA, Gateway API, GitOps)
 * - Hover documentation tooltips for Kubernetes manifest fields
 * - Fast zero-worker YAML syntax & Kubernetes semantic linter (tabs, duplicate sibling keys, invalid enum policies)
 */
import type { Completion, CompletionContext, CompletionResult } from "@codemirror/autocomplete";
import type { Diagnostic } from "@codemirror/lint";
import type { Text } from "@codemirror/state";
import { hoverTooltip, type EditorView, type Tooltip } from "@codemirror/view";
import type { KubeCrdSchemaField, KubeCrdSchemaResponse } from "../../lib/parityV2Ipc";

export interface KubeFieldDoc {
  key: string;
  type: string;
  doc: string;
  snippet?: string;
}

const BUILTIN_K8S_GROUPS = new Set([
  "",
  "apps",
  "batch",
  "policy",
  "autoscaling",
  "networking.k8s.io",
  "rbac.authorization.k8s.io",
  "storage.k8s.io",
  "admissionregistration.k8s.io",
  "coordination.k8s.io",
  "discovery.k8s.io",
  "node.k8s.io",
  "scheduling.k8s.io",
  "certificates.k8s.io",
]);

const DYNAMIC_CRD_SCHEMAS = new Map<string, KubeCrdSchemaResponse>();
const MAX_DYNAMIC_SCHEMAS = 32;

export function registerDynamicCrdSchema(schema: KubeCrdSchemaResponse): void {
  if (!schema || !schema.kind || schema.fieldCount === 0) return;
  const fullKey = `${schema.apiVersion.toLowerCase()}|${schema.kind.toLowerCase()}`;
  if (DYNAMIC_CRD_SCHEMAS.size >= MAX_DYNAMIC_SCHEMAS && !DYNAMIC_CRD_SCHEMAS.has(fullKey)) {
    const oldest = DYNAMIC_CRD_SCHEMAS.keys().next().value;
    if (oldest) DYNAMIC_CRD_SCHEMAS.delete(oldest);
  }
  DYNAMIC_CRD_SCHEMAS.set(fullKey, schema);
}

export function clearDynamicCrdSchemas(): void {
  DYNAMIC_CRD_SCHEMAS.clear();
}

export function extractYamlDocHeader(text: string): { apiVersion?: string; kind?: string } {
  let apiVersion: string | undefined;
  let kind: string | undefined;
  const lines = text.split("\n");
  for (let i = 0; i < Math.min(lines.length, 60); i++) {
    const trimmed = lines[i].trim();
    if (trimmed === "---" && (apiVersion || kind)) break;
    if (!apiVersion) {
      const m = /^apiVersion:\s*['"]?([A-Za-z0-9_./-]+)['"]?/.exec(trimmed);
      if (m) apiVersion = m[1];
    }
    if (!kind) {
      const m = /^kind:\s*['"]?([A-Za-z0-9_.-]+)['"]?/.exec(trimmed);
      if (m) kind = m[1];
    }
    if (apiVersion && kind) break;
  }
  return { apiVersion, kind };
}

export function isPotentialCrdHeader(apiVersion?: string, kind?: string): boolean {
  if (!apiVersion || !kind || !apiVersion.includes("/")) return false;
  const group = apiVersion.split("/")[0]?.trim().toLowerCase() ?? "";
  return group.length > 0 && !BUILTIN_K8S_GROUPS.has(group);
}

function resolveDocHeaderAtPos(doc: Text, pos: number): { apiVersion?: string; kind?: string } {
  const curLineNo = doc.lineAt(pos).number;
  let docStart = 1;
  for (let ln = curLineNo; ln >= 1; ln--) {
    if (doc.line(ln).text.trim() === "---") {
      docStart = ln + 1;
      break;
    }
  }
  let apiVersion: string | undefined;
  let kind: string | undefined;
  const endLine = Math.min(doc.lines, docStart + 40);
  for (let ln = docStart; ln <= endLine; ln++) {
    const trimmed = doc.line(ln).text.trim();
    if (trimmed === "---" && ln > docStart) break;
    if (!apiVersion) {
      const m = /^apiVersion:\s*['"]?([A-Za-z0-9_./-]+)['"]?/.exec(trimmed);
      if (m) apiVersion = m[1];
    }
    if (!kind) {
      const m = /^kind:\s*['"]?([A-Za-z0-9_.-]+)['"]?/.exec(trimmed);
      if (m) kind = m[1];
    }
    if (apiVersion && kind) break;
  }
  return { apiVersion, kind };
}

function lookupDynamicCrdSchema(doc: Text, pos: number): KubeCrdSchemaResponse | undefined {
  if (DYNAMIC_CRD_SCHEMAS.size === 0) return undefined;
  const { apiVersion, kind } = resolveDocHeaderAtPos(doc, pos);
  if (!kind) return undefined;
  if (apiVersion) {
    const exact = DYNAMIC_CRD_SCHEMAS.get(`${apiVersion.toLowerCase()}|${kind.toLowerCase()}`);
    if (exact) return exact;
  }
  const kindLower = kind.toLowerCase();
  for (const schema of DYNAMIC_CRD_SCHEMAS.values()) {
    if (schema.kind.toLowerCase() === kindLower) return schema;
  }
  return undefined;
}

function dynamicFieldToCompletion(field: KubeCrdSchemaField): Completion {
  const isObj = field.fieldType === "object";
  const isArr = field.fieldType.endsWith("[]");
  const apply = isObj ? `${field.key}:\n  ` : isArr ? `${field.key}:\n  - ` : `${field.key}: `;
  return {
    label: field.key,
    type: "property",
    detail: field.required ? `${field.fieldType} *` : field.fieldType,
    info: field.description || undefined,
    boost: field.required ? 20 : 10,
    apply,
  };
}

const ROOT_FIELDS: KubeFieldDoc[] = [
  {
    key: "apiVersion",
    type: "string",
    doc: "Kubernetes API group and version (e.g. apps/v1, v1, autoscaling/v2, keda.sh/v1alpha1).",
    snippet: "apiVersion: ",
  },
  {
    key: "kind",
    type: "string",
    doc: "REST resource type this manifest represents (e.g. Deployment, Service, ScaledObject, ResourceClaim).",
    snippet: "kind: ",
  },
  {
    key: "metadata",
    type: "ObjectMeta",
    doc: "Standard object metadata: name, namespace, labels, annotations, and finalizers.",
    snippet: "metadata:\n  name: ",
  },
  {
    key: "spec",
    type: "object",
    doc: "Desired state specification of the Kubernetes resource.",
    snippet: "spec:\n  ",
  },
  {
    key: "data",
    type: "map<string,string>",
    doc: "Key-value configuration payload for ConfigMap or base64-encoded Secret data.",
    snippet: "data:\n  ",
  },
  {
    key: "stringData",
    type: "map<string,string>",
    doc: "Plaintext Secret key-value pairs automatically base64-encoded by the API server.",
    snippet: "stringData:\n  ",
  },
  {
    key: "type",
    type: "string",
    doc: "Secret type (Opaque, kubernetes.io/tls, kubernetes.io/dockerconfigjson).",
    snippet: "type: Opaque",
  },
  {
    key: "rules",
    type: "PolicyRule[]",
    doc: "RBAC PolicyRule entries defining apiGroups, resources, and verbs.",
    snippet: 'rules:\n  - apiGroups: [""]\n    resources: ["pods"]\n    verbs: ["get", "list", "watch"]',
  },
  {
    key: "subjects",
    type: "Subject[]",
    doc: "Users, Groups, or ServiceAccounts bound by a RoleBinding or ClusterRoleBinding.",
    snippet: "subjects:\n  - kind: ServiceAccount\n    name: ",
  },
  {
    key: "roleRef",
    type: "RoleRef",
    doc: "Reference to the Role or ClusterRole being granted.",
    snippet: "roleRef:\n  apiGroup: rbac.authorization.k8s.io\n  kind: ClusterRole\n  name: ",
  },
];

const METADATA_FIELDS: KubeFieldDoc[] = [
  {
    key: "name",
    type: "string",
    doc: "DNS-1123 name uniquely identifying the resource within its namespace.",
    snippet: "name: ",
  },
  {
    key: "namespace",
    type: "string",
    doc: "Target Kubernetes namespace for namespaced resources.",
    snippet: "namespace: ",
  },
  {
    key: "labels",
    type: "map<string,string>",
    doc: "Key-value labels used by selectors, services, and network policies.",
    snippet: "labels:\n    app: ",
  },
  {
    key: "annotations",
    type: "map<string,string>",
    doc: "Unstructured metadata for controllers, Ingress, Prometheus, or Argo CD.",
    snippet: "annotations:\n    ",
  },
  {
    key: "finalizers",
    type: "string[]",
    doc: "List of finalizer identifiers that must complete before object deletion.",
    snippet: "finalizers:\n    - ",
  },
];

const SPEC_WORKLOAD_FIELDS: KubeFieldDoc[] = [
  {
    key: "replicas",
    type: "integer",
    doc: "Desired number of Pod replicas maintained by this controller.",
    snippet: "replicas: 2",
  },
  {
    key: "selector",
    type: "LabelSelector",
    doc: "Label selector matching Pods managed by this controller or Service.",
    snippet: "selector:\n    matchLabels:\n      app: ",
  },
  {
    key: "strategy",
    type: "DeploymentStrategy",
    doc: "Rollout strategy (RollingUpdate with maxSurge/maxUnavailable, or Recreate).",
    snippet:
      "strategy:\n    type: RollingUpdate\n    rollingUpdate:\n      maxUnavailable: 0\n      maxSurge: 1",
  },
  {
    key: "template",
    type: "PodTemplateSpec",
    doc: "Pod template defining metadata and spec for Pods created by the workload.",
    snippet:
      "template:\n    metadata:\n      labels:\n        app: \n    spec:\n      containers:\n        - name: app\n          image: ",
  },
  {
    key: "serviceName",
    type: "string",
    doc: "Headless Service name governing StatefulSet network identity.",
    snippet: "serviceName: ",
  },
  {
    key: "schedule",
    type: "string",
    doc: "Cron schedule expression in standard 5-field format (e.g. '*/5 * * * *').",
    snippet: 'schedule: "0 * * * *"',
  },
  {
    key: "ports",
    type: "ServicePort[]",
    doc: "List of ports exposed by a Service.",
    snippet: "ports:\n    - name: http\n      port: 80\n      targetPort: 8080",
  },
  {
    key: "type",
    type: "string",
    doc: "Service exposure type: ClusterIP, NodePort, LoadBalancer, or ExternalName.",
    snippet: "type: ClusterIP",
  },
  {
    key: "ingressClassName",
    type: "string",
    doc: "Name of the IngressClass controller handling this Ingress.",
    snippet: "ingressClassName: nginx",
  },
  {
    key: "scaleTargetRef",
    type: "CrossVersionObjectReference",
    doc: "Target Deployment/StatefulSet scaled by HPA, VPA, or KEDA ScaledObject.",
    snippet: "scaleTargetRef:\n    apiVersion: apps/v1\n    kind: Deployment\n    name: ",
  },
  {
    key: "minReplicas",
    type: "integer",
    doc: "Minimum number of replicas allowed by HPA or KEDA.",
    snippet: "minReplicas: 2",
  },
  {
    key: "maxReplicas",
    type: "integer",
    doc: "Maximum number of replicas allowed by HPA or KEDA.",
    snippet: "maxReplicas: 10",
  },
  {
    key: "metrics",
    type: "MetricSpec[]",
    doc: "HPA v2 target metrics (Resource CPU/memory, Pods, Object, External).",
    snippet:
      "metrics:\n    - type: Resource\n      resource:\n        name: cpu\n        target:\n          type: Utilization\n          averageUtilization: 75",
  },
  {
    key: "triggers",
    type: "ScaleTriggers[]",
    doc: "KEDA event-driven triggers (prometheus, kafka, rabbitmq, cron, cpu, memory).",
    snippet: "triggers:\n    - type: prometheus\n      metadata:\n        ",
  },
  {
    key: "devices",
    type: "DeviceClaim",
    doc: "Kubernetes DRA ResourceClaim device requests and constraints.",
    snippet: "devices:\n    requests:\n      - name: gpu\n        deviceClassName: ",
  },
  {
    key: "driverName",
    type: "string",
    doc: "DRA driver domain name for DeviceClass or ResourceSlice.",
    snippet: "driverName: ",
  },
  {
    key: "containers",
    type: "Container[]",
    doc: "List of application containers belonging to the Pod.",
    snippet: "containers:\n  - name: app\n    image: ",
  },
  {
    key: "initContainers",
    type: "Container[]",
    doc: "Containers executed sequentially to completion before app containers start.",
    snippet: "initContainers:\n  - name: init\n    image: ",
  },
  {
    key: "serviceAccountName",
    type: "string",
    doc: "ServiceAccount identity mounted into the Pod.",
    snippet: "serviceAccountName: ",
  },
  {
    key: "restartPolicy",
    type: "string",
    doc: "Pod restart policy: Always, OnFailure, or Never.",
    snippet: "restartPolicy: Always",
  },
  {
    key: "terminationGracePeriodSeconds",
    type: "integer",
    doc: "Seconds given for graceful SIGTERM shutdown before SIGKILL (default 30).",
    snippet: "terminationGracePeriodSeconds: 30",
  },
  {
    key: "nodeSelector",
    type: "map<string,string>",
    doc: "Simple key-value node label constraints for Pod scheduling.",
    snippet: "nodeSelector:\n    ",
  },
  {
    key: "tolerations",
    type: "Toleration[]",
    doc: "Tolerations allowing the Pod to schedule onto tainted nodes.",
    snippet: 'tolerations:\n    - key: ""\n      operator: Exists\n      effect: NoSchedule',
  },
  {
    key: "affinity",
    type: "Affinity",
    doc: "NodeAffinity, PodAffinity, and PodAntiAffinity scheduling rules.",
    snippet: "affinity:\n    podAntiAffinity:\n      ",
  },
  {
    key: "volumes",
    type: "Volume[]",
    doc: "Volumes mounted by containers in this Pod (configMap, secret, persistentVolumeClaim, emptyDir).",
    snippet: "volumes:\n    - name: data\n      emptyDir: {}",
  },
  {
    key: "resourceClaims",
    type: "PodResourceClaim[]",
    doc: "Kubernetes DRA ResourceClaims attached to this Pod.",
    snippet: "resourceClaims:\n    - name: gpu\n      resourceClaimName: ",
  },
  {
    key: "securityContext",
    type: "PodSecurityContext",
    doc: "Pod-level UID/GID, fsGroup, and seccomp security attributes.",
    snippet: "securityContext:\n    runAsNonRoot: true\n    fsGroup: 1000",
  },
];

const CONTAINER_FIELDS: KubeFieldDoc[] = [
  {
    key: "name",
    type: "string",
    doc: "DNS_LABEL name of the container unique within the Pod.",
    snippet: "name: ",
  },
  {
    key: "image",
    type: "string",
    doc: "Container image reference (registry/repo:tag or @sha256:digest).",
    snippet: "image: ",
  },
  {
    key: "imagePullPolicy",
    type: "string",
    doc: "Image pull policy: Always, IfNotPresent, or Never.",
    snippet: "imagePullPolicy: IfNotPresent",
  },
  {
    key: "command",
    type: "string[]",
    doc: "Entrypoint array overriding the container image ENTRYPOINT.",
    snippet: 'command: ["/bin/sh", "-c"]',
  },
  {
    key: "args",
    type: "string[]",
    doc: "Arguments passed to the container entrypoint.",
    snippet: "args:\n  - ",
  },
  {
    key: "ports",
    type: "ContainerPort[]",
    doc: "Ports exposed by this container.",
    snippet: "ports:\n  - containerPort: 8080\n    name: http",
  },
  {
    key: "env",
    type: "EnvVar[]",
    doc: "Environment variables injected into the container.",
    snippet: "env:\n  - name: \n    value: ",
  },
  {
    key: "envFrom",
    type: "EnvFromSource[]",
    doc: "Bulk import environment variables from ConfigMaps or Secrets.",
    snippet: "envFrom:\n  - configMapRef:\n      name: ",
  },
  {
    key: "resources",
    type: "ResourceRequirements",
    doc: "CPU, memory, ephemeral-storage, and GPU requests & limits.",
    snippet:
      'resources:\n  requests:\n    cpu: "100m"\n    memory: "128Mi"\n  limits:\n    cpu: "500m"\n    memory: "512Mi"',
  },
  {
    key: "livenessProbe",
    type: "Probe",
    doc: "Periodic probe restarting the container if it becomes deadlocked.",
    snippet:
      "livenessProbe:\n  httpGet:\n    path: /healthz\n    port: 8080\n  initialDelaySeconds: 15\n  periodSeconds: 10",
  },
  {
    key: "readinessProbe",
    type: "Probe",
    doc: "Probe removing the Pod from Service endpoints until ready to serve traffic.",
    snippet:
      "readinessProbe:\n  httpGet:\n    path: /readyz\n    port: 8080\n  initialDelaySeconds: 5\n  periodSeconds: 5",
  },
  {
    key: "startupProbe",
    type: "Probe",
    doc: "Probe delaying liveness/readiness checks for slow-starting containers.",
    snippet:
      "startupProbe:\n  httpGet:\n    path: /healthz\n    port: 8080\n  failureThreshold: 30\n  periodSeconds: 5",
  },
  {
    key: "volumeMounts",
    type: "VolumeMount[]",
    doc: "Pod volumes mounted into the container's filesystem.",
    snippet: "volumeMounts:\n  - name: \n    mountPath: ",
  },
  {
    key: "securityContext",
    type: "SecurityContext",
    doc: "Container privilege, capabilities, readOnlyRootFilesystem, and runAsUser settings.",
    snippet:
      'securityContext:\n  allowPrivilegeEscalation: false\n  readOnlyRootFilesystem: true\n  capabilities:\n    drop: ["ALL"]',
  },
  {
    key: "lifecycle",
    type: "Lifecycle",
    doc: "postStart and preStop container lifecycle hooks.",
    snippet: 'lifecycle:\n  preStop:\n    exec:\n      command: ["/bin/sh", "-c", "sleep 5"]',
  },
];

const RESOURCE_FIELDS: KubeFieldDoc[] = [
  {
    key: "requests",
    type: "ResourceList",
    doc: "Minimum guaranteed resources reserved for scheduling.",
    snippet: 'requests:\n  cpu: "100m"\n  memory: "128Mi"',
  },
  {
    key: "limits",
    type: "ResourceList",
    doc: "Maximum allowed resource consumption enforced by cgroups.",
    snippet: 'limits:\n  cpu: "500m"\n  memory: "512Mi"',
  },
  {
    key: "claims",
    type: "ResourceClaim[]",
    doc: "DRA ResourceClaim names consumed by this container.",
    snippet: "claims:\n  - name: ",
  },
  { key: "cpu", type: "Quantity", doc: "CPU cores (e.g. '250m', '1', '2.5').", snippet: 'cpu: "250m"' },
  {
    key: "memory",
    type: "Quantity",
    doc: "Memory quantity (e.g. '128Mi', '1Gi').",
    snippet: 'memory: "256Mi"',
  },
  {
    key: "ephemeral-storage",
    type: "Quantity",
    doc: "Local ephemeral disk quota (e.g. '2Gi').",
    snippet: 'ephemeral-storage: "2Gi"',
  },
  {
    key: "nvidia.com/gpu",
    type: "Quantity",
    doc: "NVIDIA GPU extended resource count.",
    snippet: 'nvidia.com/gpu: "1"',
  },
];

const VALUE_ENUMS: Record<string, string[]> = {
  apiVersion: [
    "v1",
    "apps/v1",
    "batch/v1",
    "networking.k8s.io/v1",
    "autoscaling/v2",
    "autoscaling.k8s.io/v1",
    "policy/v1",
    "rbac.authorization.k8s.io/v1",
    "storage.k8s.io/v1",
    "resource.k8s.io/v1beta1",
    "gateway.networking.k8s.io/v1",
    "keda.sh/v1alpha1",
    "karpenter.sh/v1",
    "argoproj.io/v1alpha1",
    "helm.toolkit.fluxcd.io/v2",
    "kustomize.toolkit.fluxcd.io/v1",
    "external-secrets.io/v1beta1",
  ],
  kind: [
    "Deployment",
    "StatefulSet",
    "DaemonSet",
    "Pod",
    "Service",
    "Ingress",
    "ConfigMap",
    "Secret",
    "Job",
    "CronJob",
    "PersistentVolumeClaim",
    "HorizontalPodAutoscaler",
    "VerticalPodAutoscaler",
    "PodDisruptionBudget",
    "NetworkPolicy",
    "ServiceAccount",
    "Role",
    "RoleBinding",
    "ClusterRole",
    "ClusterRoleBinding",
    "ScaledObject",
    "ScaledJob",
    "NodePool",
    "ResourceClaim",
    "ResourceClaimTemplate",
    "DeviceClass",
    "Gateway",
    "HTTPRoute",
    "Application",
    "HelmRelease",
  ],
  imagePullPolicy: ["IfNotPresent", "Always", "Never"],
  restartPolicy: ["Always", "OnFailure", "Never"],
  type: [
    "ClusterIP",
    "NodePort",
    "LoadBalancer",
    "ExternalName",
    "RollingUpdate",
    "Recreate",
    "Opaque",
    "kubernetes.io/tls",
  ],
  protocol: ["TCP", "UDP", "SCTP"],
  effect: ["NoSchedule", "PreferNoSchedule", "NoExecute"],
  operator: ["Equal", "Exists", "In", "NotIn", "DoesNotExist"],
};

const ALL_DOCS_MAP = new Map<string, KubeFieldDoc>();
for (const group of [ROOT_FIELDS, METADATA_FIELDS, SPEC_WORKLOAD_FIELDS, CONTAINER_FIELDS, RESOURCE_FIELDS]) {
  for (const item of group) {
    if (!ALL_DOCS_MAP.has(item.key)) ALL_DOCS_MAP.set(item.key, item);
  }
}

/** Resolve the ancestor YAML key chain at a given document offset. */
export function resolveYamlPath(doc: Text, pos: number): string[] {
  const curLine = doc.lineAt(pos);
  const curIndent = curLine.text.search(/\S|$/);
  const stack: Array<{ indent: number; key: string }> = [];

  for (let lineNo = curLine.number - 1; lineNo >= 1; lineNo--) {
    const text = doc.line(lineNo).text;
    const trimmed = text.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    if (trimmed === "---" || trimmed === "...") break;
    const indent = text.search(/\S|$/);
    const cleaned = trimmed.replace(/^-\s+/, "");
    const keyMatch = /^([A-Za-z0-9_.-]+)\s*:/.exec(cleaned);
    if (!keyMatch) continue;
    const effIndent = trimmed.startsWith("- ") ? indent + 2 : indent;
    const topIndent = stack.length > 0 ? stack[stack.length - 1].indent : curIndent;
    if (effIndent < topIndent) {
      stack.push({ indent: effIndent, key: keyMatch[1] });
      if (effIndent === 0) break;
    }
  }
  return stack.reverse().map((s) => s.key);
}

export function getKubeCompletionsForContext(doc: Text, pos: number): Completion[] {
  const line = doc.lineAt(pos);
  const before = line.text.slice(0, pos - line.from);
  const path = resolveYamlPath(doc, pos);
  const crdSchema = lookupDynamicCrdSchema(doc, pos);

  // Value completion after `key: `
  const valMatch = /^\s*(?:-\s*)?([A-Za-z0-9_.-]+):\s*([A-Za-z0-9_./-]*)$/.exec(before);
  if (valMatch) {
    const key = valMatch[1];
    if (crdSchema) {
      const parentFields = crdSchema.paths[path.join(".")];
      const fieldMeta = parentFields?.find((f) => f.key === key);
      if (fieldMeta && fieldMeta.enumValues.length > 0) {
        return fieldMeta.enumValues.map((v) => ({
          label: v,
          type: "enum",
          detail: `${crdSchema.kind} · ${key}`,
        }));
      }
    }
    const enums = VALUE_ENUMS[key];
    if (enums) {
      return enums.map((v) => ({ label: v, type: "enum", detail: key }));
    }
    return [];
  }

  // Live CRD OpenAPI v3 Schema fields for the exact YAML path
  if (crdSchema) {
    const dynamicFields = crdSchema.paths[path.join(".")];
    if (dynamicFields && dynamicFields.length > 0) {
      return dynamicFields.map(dynamicFieldToCompletion);
    }
  }

  const last = path[path.length - 1];
  let candidates: KubeFieldDoc[];
  if (path.length === 0) {
    candidates = ROOT_FIELDS;
  } else if (last === "metadata") {
    candidates = METADATA_FIELDS;
  } else if (last === "containers" || last === "initContainers" || last === "ephemeralContainers") {
    candidates = CONTAINER_FIELDS;
  } else if (last === "resources" || last === "requests" || last === "limits") {
    candidates = RESOURCE_FIELDS;
  } else {
    candidates = SPEC_WORKLOAD_FIELDS;
  }

  return candidates.map((item) => ({
    label: item.key,
    type: "property",
    detail: item.type,
    info: item.doc,
    apply: item.snippet ?? `${item.key}: `,
  }));
}

export function kubeYamlCompletionSource(context: CompletionContext): CompletionResult | null {
  const word = context.matchBefore(/[A-Za-z0-9_./-]*/);
  if (!word) return null;
  if (word.from === word.to && !context.explicit) {
    // Auto-trigger right after `key: `
    const line = context.state.doc.lineAt(context.pos);
    const before = line.text.slice(0, context.pos - line.from);
    if (!/:\s+$/.test(before)) return null;
  }
  const options = getKubeCompletionsForContext(context.state.doc, context.pos);
  if (options.length === 0) return null;
  return { from: word.from, options, validFor: /^[A-Za-z0-9_./-]*$/ };
}

export function kubeYamlHoverTooltip() {
  return hoverTooltip((view: EditorView, pos: number): Tooltip | null => {
    const line = view.state.doc.lineAt(pos);
    const offset = pos - line.from;
    const keyMatch = /^(\s*(?:-\s*)?)([A-Za-z0-9_.-]+)(\s*:)/.exec(line.text);
    if (!keyMatch) return null;
    const start = keyMatch[1].length;
    const end = start + keyMatch[2].length;
    if (offset < start || offset > end) return null;
    const fieldName = keyMatch[2];

    let doc: KubeFieldDoc | undefined;
    const crdSchema = lookupDynamicCrdSchema(view.state.doc, pos);
    if (crdSchema) {
      const path = resolveYamlPath(view.state.doc, line.from + start);
      const found = crdSchema.paths[path.join(".")]?.find((f) => f.key === fieldName);
      if (found) {
        doc = {
          key: `${found.key}${found.required ? " (required)" : ""}`,
          type: `${crdSchema.kind} · ${found.fieldType}`,
          doc:
            found.description ||
            (found.enumValues.length ? `Allowed: ${found.enumValues.join(", ")}` : "CRD OpenAPI v3 field."),
        };
      }
    }
    if (!doc) {
      doc = ALL_DOCS_MAP.get(fieldName);
    }
    if (!doc) return null;
    return {
      pos: line.from + start,
      end: line.from + end,
      above: true,
      create() {
        const dom = document.createElement("div");
        dom.className = "cm-conch-hover";
        const title = document.createElement("div");
        title.className = "cm-conch-hover-title";
        const nameSpan = document.createElement("span");
        nameSpan.textContent = doc.key;
        const typeSpan = document.createElement("span");
        typeSpan.className = "cm-conch-hover-type";
        typeSpan.textContent = doc.type;
        title.append(nameSpan, typeSpan);
        const desc = document.createElement("div");
        desc.className = "cm-conch-hover-desc";
        desc.textContent = doc.doc;
        dom.append(title, desc);
        return { dom };
      },
    };
  });
}

/** Fast structural YAML + Kubernetes policy linter for inline squiggles. */
export function lintKubeYamlText(doc: Text): Diagnostic[] {
  const diagnostics: Diagnostic[] = [];
  const scopeMaps: Array<{ indent: number; keys: Set<string> }> = [];
  let inBlockScalarIndent: number | null = null;

  for (let lineNo = 1; lineNo <= doc.lines; lineNo++) {
    const line = doc.line(lineNo);
    const raw = line.text;
    const trimmed = raw.trim();

    // Check literal tab indentation (forbidden in YAML)
    const tabIdx = raw.indexOf("\t");
    if (tabIdx !== -1 && tabIdx < raw.search(/\S|$/)) {
      diagnostics.push({
        from: line.from + tabIdx,
        to: line.from + tabIdx + 1,
        severity: "error",
        message: "YAML indentation cannot use Tab characters; use spaces instead.",
      });
    }

    if (!trimmed || trimmed.startsWith("#")) continue;

    const indent = raw.search(/\S|$/);
    if (inBlockScalarIndent !== null) {
      if (indent > inBlockScalarIndent) continue;
      inBlockScalarIndent = null;
    }

    if (trimmed === "---" || trimmed === "...") {
      scopeMaps.length = 0;
      continue;
    }

    // Pop deeper scopes
    while (scopeMaps.length > 0 && scopeMaps[scopeMaps.length - 1].indent > indent) {
      scopeMaps.pop();
    }

    // Sequence item `- ` starts a fresh sibling key set at its element indent
    if (trimmed.startsWith("- ") || trimmed === "-") {
      while (scopeMaps.length > 0 && scopeMaps[scopeMaps.length - 1].indent >= indent) {
        scopeMaps.pop();
      }
      const rest = trimmed.slice(2);
      const itemKey = /^([A-Za-z0-9_.-]+)\s*:(.*)$/.exec(rest);
      if (itemKey) {
        scopeMaps.push({ indent: indent + 2, keys: new Set([itemKey[1]]) });
        if (/^\s*[|>][-+]?\s*$/.test(itemKey[2])) inBlockScalarIndent = indent + 2;
      }
      continue;
    }

    const kv = /^([A-Za-z0-9_.-]+)\s*:(.*)$/.exec(trimmed);
    if (kv) {
      const key = kv[1];
      const val = kv[2].trim();
      let current = scopeMaps[scopeMaps.length - 1];
      if (!current || current.indent < indent) {
        current = { indent, keys: new Set() };
        scopeMaps.push(current);
      }
      if (current.keys.has(key)) {
        diagnostics.push({
          from: line.from + indent,
          to: line.from + indent + key.length,
          severity: "warning",
          message: `Duplicate YAML key "${key}" in the same mapping.`,
        });
      } else {
        current.keys.add(key);
      }
      if (/^[|>][-+]?$/.test(val)) {
        inBlockScalarIndent = indent;
      }
      // Validate strict Kubernetes enum policies
      if (
        key === "imagePullPolicy" &&
        val &&
        !VALUE_ENUMS.imagePullPolicy.includes(val.replace(/^['"]|['"]$/g, ""))
      ) {
        diagnostics.push({
          from: line.from + raw.indexOf(val),
          to: line.to,
          severity: "error",
          message: `Invalid imagePullPolicy "${val}". Expected Always, IfNotPresent, or Never.`,
        });
      } else if (
        key === "restartPolicy" &&
        val &&
        !VALUE_ENUMS.restartPolicy.includes(val.replace(/^['"]|['"]$/g, ""))
      ) {
        diagnostics.push({
          from: line.from + raw.indexOf(val),
          to: line.to,
          severity: "error",
          message: `Invalid restartPolicy "${val}". Expected Always, OnFailure, or Never.`,
        });
      }
    }
  }
  return diagnostics;
}
