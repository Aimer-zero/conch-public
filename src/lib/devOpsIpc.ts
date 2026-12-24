import { invoke } from "@tauri-apps/api/core";

// ── M3: Host Services, Cron, Proxy & TLS Certs ──────────────────────────────

export interface HostServiceItem {
  manager: "systemd" | "pm2" | "supervisor" | "launchd" | string;
  name: string;
  state: string;
  subState: string;
  description: string;
}

export interface HostCronEntry {
  source: string;
  schedule: string;
  command: string;
  nextRun: string;
}

export interface ProxyVhost {
  serverNames: string;
  listen: string;
  proxyPass: string;
  sslCert: string;
  sourceFile: string;
}

export interface HostProxySummary {
  engine: string;
  version: string;
  configPath: string;
  vhosts: ProxyVhost[];
  upstreams: string[];
  rawExcerpt: string;
}

export interface HostProxyActionResult {
  ok: boolean;
  validated: boolean;
  reloaded: boolean;
  output: string;
}

export interface TlsCertInfo {
  target: string;
  subject: string;
  issuer: string;
  sans: string[];
  notBefore: string;
  notAfter: string;
  daysRemaining: number;
  expired: boolean;
  warning: boolean;
  sha256Fingerprint: string;
  chainLength: number;
  protocolVersion: string;
  elapsedMs: number;
}

// ── M4: Object Storage (S3 / MinIO / R2 / OSS / COS) ────────────────────────

export interface ObjectStorageConnection {
  id: string;
  name: string;
  provider: "s3" | "minio" | "r2" | "oss" | "cos" | string;
  endpoint: string;
  region: string;
  bucket: string;
  accessKey: string;
  pathStyle: boolean;
  sslMode: "disable" | "prefer" | "require" | string;
  sshHostId: number | null;
  envTag: string;
  optionsJson: string;
  createdAt: string;
  updatedAt: string;
}

export interface ObjectStorageConnectionInput {
  id?: string | null;
  name: string;
  provider: string;
  endpoint: string;
  region?: string;
  bucket?: string;
  accessKey?: string;
  secretKey?: string | null;
  pathStyle?: boolean;
  sslMode?: string;
  sshHostId?: number | null;
  envTag?: string;
  optionsJson?: string;
}

export interface S3BucketInfo {
  name: string;
  creationDate: string;
}

export interface S3ObjectItem {
  key: string;
  name: string;
  isDir: boolean;
  size: number;
  lastModified: string;
  etag: string;
}

export interface S3ListObjectsResult {
  bucket: string;
  prefix: string;
  items: S3ObjectItem[];
  isTruncated: boolean;
  nextToken: string | null;
  elapsedMs: number;
}

export interface S3PreviewResult {
  bucket: string;
  key: string;
  contentType: string;
  size: number;
  text: string;
  truncated: boolean;
  elapsedMs: number;
}

// ── M5: Tunneled HTTP / gRPC / WebSocket Workbench ──────────────────────────

export interface KeyValueHeader {
  key: string;
  value: string;
  enabled: boolean;
}

export interface HttpSavedRequest {
  id: string;
  groupName?: string;
  name: string;
  protocol: "http" | "ws" | "grpc" | string;
  method: string;
  url: string;
  headersJson: string;
  body: string;
  authType: string;
  channelKind: string;
  sshHostId: number | null;
  kubeContext: string;
  kubeNamespace: string;
  kubeService: string;
  kubePort: number;
  envTag?: string;
  optionsJson?: string;
  createdAt: string;
  updatedAt: string;
}

export interface HttpSavedRequestInput {
  id?: string | null;
  groupName?: string;
  name: string;
  protocol: string;
  method: string;
  url: string;
  headersJson: string;
  body: string;
  authType: string;
  authSecret?: string | null;
  channelKind: string;
  sshHostId?: number | null;
  kubeContext?: string;
  kubeNamespace?: string;
  kubeService?: string;
  kubePort?: number;
  envTag?: string;
  optionsJson?: string;
}

export interface HttpWorkbenchRequest {
  savedId?: string | null;
  method: string;
  url: string;
  headers: KeyValueHeader[];
  body: string;
  authType: string;
  authSecret?: string | null;
  channelKind: string;
  sshHostId?: number | null;
  kubeContext?: string;
  kubeNamespace?: string;
  kubeService?: string;
  kubePort?: number;
  allowInvalidCerts?: boolean;
  timeoutSecs?: number;
}

export interface HttpTimingBreakdown {
  tunnelMs: number;
  requestMs: number;
  totalMs: number;
}

export interface HttpWorkbenchResponse {
  status: number;
  statusText: string;
  headers: KeyValueHeader[];
  body: string;
  contentType: string;
  sizeBytes: number;
  truncated: boolean;
  timing: HttpTimingBreakdown;
}

export interface WsExchangeRequest {
  url: string;
  messages: string[];
  channelKind: string;
  sshHostId?: number | null;
  kubeContext?: string;
  kubeNamespace?: string;
  kubeService?: string;
  kubePort?: number;
  waitMs?: number;
}

export interface WsFrameItem {
  direction: "sent" | "recv" | "info" | string;
  payload: string;
  elapsedMs: number;
}

export interface WsExchangeResponse {
  connected: boolean;
  frames: WsFrameItem[];
  totalMs: number;
}

export interface GrpcCallRequest {
  endpoint: string;
  method: string;
  payloadJson: string;
  headers: KeyValueHeader[];
  plaintext: boolean;
  channelKind: string;
  sshHostId?: number | null;
  kubeContext?: string;
  kubeNamespace?: string;
  kubeService?: string;
  kubePort?: number;
}

export interface GrpcCallResponse {
  ok: boolean;
  output: string;
  elapsedMs: number;
}

export interface ParsedCurlRequest {
  method: string;
  url: string;
  headers: KeyValueHeader[];
  body: string;
  authType: string;
  authSecret: string;
}

// ── Shared Infra Connection (M6–M8: MQ / Observability / Registry) ──────────

export interface InfraConnection {
  id: string;
  category: "mq" | "observability" | "registry" | string;
  kind: string;
  name: string;
  endpoint: string;
  port: number;
  username: string;
  namespace: string;
  sslMode: string;
  channelKind: "direct" | "ssh" | "kube" | string;
  sshHostId: number | null;
  kubeContext: string;
  kubeNamespace: string;
  kubeService: string;
  kubePort: number;
  envTag: string;
  readOnly: boolean;
  optionsJson: string;
  createdAt: string;
  updatedAt: string;
}

export interface InfraConnectionInput {
  id?: string | null;
  category: "mq" | "observability" | "registry";
  kind: string;
  name: string;
  endpoint: string;
  port?: number;
  username?: string;
  secret?: string | null;
  namespace?: string;
  sslMode?: string;
  channelKind?: string;
  sshHostId?: number | null;
  kubeContext?: string;
  kubeNamespace?: string;
  kubeService?: string;
  kubePort?: number;
  envTag?: string;
  readOnly?: boolean;
  optionsJson?: string;
}

// ── M6: Message Queues (Kafka / Redpanda / RabbitMQ / NATS JetStream) ───────

export interface MqOverview {
  kind: string;
  clusterName: string;
  version: string;
  brokerCount: number;
  topicCount: number;
  messageTotal: number;
  extra: [string, string][];
  elapsedMs: number;
}

export interface MqTopicInfo {
  name: string;
  vhostOrNs: string;
  partitions: number;
  messages: number;
  consumers: number;
  state: string;
  detail: string;
}

export interface MqConsumerGroupInfo {
  group: string;
  topic: string;
  state: string;
  members: number;
  lag: number;
  detail: string;
}

export interface MqMessageItem {
  topic: string;
  partition: number;
  offset: number;
  key: string;
  payload: string;
  timestamp: string;
  headers: [string, string][];
}

export interface MqPublishResult {
  ok: boolean;
  detail: string;
  elapsedMs: number;
}

// ── M7: Observability & Search (Elasticsearch / OpenSearch / Prometheus / Loki)

export interface ObsHealthSummary {
  kind: string;
  status: string;
  title: string;
  stats: [string, string][];
  elapsedMs: number;
}

export interface ObsIndexInfo {
  name: string;
  health: string;
  status: string;
  docsOrCount: string;
  size: string;
  shards: string;
}

export interface ObsAlertItem {
  name: string;
  state: string;
  severity: string;
  summary: string;
  labels: string;
  activeAt: string;
}

export interface ObsQueryItem {
  id: string;
  timestamp: string;
  labels: string;
  body: string;
  numericValues: number[];
}

export interface ObsQueryResult {
  kind: string;
  total: number;
  items: ObsQueryItem[];
  rawSummary: string;
  elapsedMs: number;
}

// ── M8: Config & Service Registry (etcd / Nacos / Consul) + Remote Net Diag ─

export interface RegistryKeyItem {
  key: string;
  group: string;
  value: string;
  version: string;
  contentType: string;
}

export interface RegistryHistoryItem {
  id: string;
  version: string;
  updatedAt: string;
  operator: string;
  content: string;
}

export interface RegistryServiceInstance {
  service: string;
  instanceId: string;
  address: string;
  port: number;
  healthy: boolean;
  metadata: string;
}

export interface RegistryWriteResult {
  ok: boolean;
  detail: string;
  elapsedMs: number;
}

export interface PortProbeResult {
  target: string;
  host: string;
  port: number;
  reachable: boolean;
  latencyMs: number;
  detail: string;
}

export interface RemoteTraceResult {
  target: string;
  dnsRecords: string[];
  traceOutput: string;
  elapsedMs: number;
}

export interface FirewallRuleItem {
  engine: string;
  chain: string;
  action: string;
  protocol: string;
  ports: string;
  source: string;
  raw: string;
}

export interface RemoteFirewallSummary {
  engine: string;
  status: string;
  rules: FirewallRuleItem[];
  rawOutput: string;
}

export const devOpsIpc = {
  // M3 Host Ops & TLS
  hostOpsListServices: (sid: string) => invoke<HostServiceItem[]>("host_ops_list_services", { sid }),
  hostOpsServiceLogs: (sid: string, manager: string, name: string, lines = 120) =>
    invoke<string>("host_ops_service_logs", { sid, manager, name, lines }),
  hostOpsServiceAction: (
    sid: string,
    manager: string,
    name: string,
    action: "start" | "stop" | "restart" | "reload",
    confirm: boolean,
  ) => invoke<string>("host_ops_service_action", { sid, manager, name, action, confirm }),
  hostOpsListCron: (sid: string) => invoke<HostCronEntry[]>("host_ops_list_cron", { sid }),
  hostOpsProxyInspect: (sid: string) => invoke<HostProxySummary>("host_ops_proxy_inspect", { sid }),
  hostOpsProxyValidateReload: (sid: string, engine: string, reload: boolean, confirm: boolean) =>
    invoke<HostProxyActionResult>("host_ops_proxy_validate_reload", { sid, engine, reload, confirm }),
  tlsInspectCert: (target: string, sshHostId?: number | null, warnDays = 30) =>
    invoke<TlsCertInfo>("tls_inspect_cert", {
      target,
      sshHostId: sshHostId ?? null,
      warnDays,
    }),

  // M4 Object Storage
  s3ConnectionList: () => invoke<ObjectStorageConnection[]>("s3_connection_list"),
  s3ConnectionSave: (input: ObjectStorageConnectionInput) =>
    invoke<ObjectStorageConnection>("s3_connection_save", { input }),
  s3ConnectionDelete: (id: string) => invoke<boolean>("s3_connection_delete", { id }),
  s3ListBuckets: (connectionId: string) => invoke<S3BucketInfo[]>("s3_list_buckets", { connectionId }),
  s3ListObjects: (connectionId: string, bucket: string, prefix = "", continuationToken?: string) =>
    invoke<S3ListObjectsResult>("s3_list_objects", {
      connectionId,
      bucket,
      prefix,
      continuationToken: continuationToken ?? null,
    }),
  s3PreviewObject: (connectionId: string, bucket: string, key: string, maxBytes = 65536) =>
    invoke<S3PreviewResult>("s3_preview_object", { connectionId, bucket, key, maxBytes }),
  s3PresignUrl: (connectionId: string, bucket: string, key: string, expiresSecs = 900) =>
    invoke<string>("s3_presign_url", { connectionId, bucket, key, expiresSecs }),
  s3UploadFileDialog: (connectionId: string, bucket: string, prefix = "") =>
    invoke<string | null>("s3_upload_file_dialog", { connectionId, bucket, prefix }),
  s3DownloadFileDialog: (connectionId: string, bucket: string, key: string) =>
    invoke<string | null>("s3_download_file_dialog", { connectionId, bucket, key }),
  s3DeleteObject: (connectionId: string, bucket: string, key: string, confirm: boolean) =>
    invoke<boolean>("s3_delete_object", { connectionId, bucket, key, confirm }),

  // M5 HTTP / gRPC / WS Workbench
  httpSavedRequestList: () => invoke<HttpSavedRequest[]>("http_saved_request_list"),
  httpSavedRequestSave: (input: HttpSavedRequestInput) =>
    invoke<HttpSavedRequest>("http_saved_request_save", { input }),
  httpSavedRequestDelete: (id: string) => invoke<boolean>("http_saved_request_delete", { id }),
  httpWorkbenchSend: (request: HttpWorkbenchRequest) =>
    invoke<HttpWorkbenchResponse>("http_workbench_send", { request }),
  httpWorkbenchWsExchange: (request: WsExchangeRequest) =>
    invoke<WsExchangeResponse>("http_workbench_ws_exchange", { request }),
  httpWorkbenchGrpcCall: (request: GrpcCallRequest) =>
    invoke<GrpcCallResponse>("http_workbench_grpc_call", { request }),
  httpWorkbenchParseCurl: (raw: string) => invoke<ParsedCurlRequest>("http_workbench_parse_curl", { raw }),

  // Shared Infra Connections (M6–M8)
  infraConnectionList: (category?: "mq" | "observability" | "registry") =>
    invoke<InfraConnection[]>("infra_connection_list", { category: category ?? null }),
  infraConnectionSave: (input: InfraConnectionInput) =>
    invoke<InfraConnection>("infra_connection_save", { input }),
  infraConnectionDelete: (id: string) => invoke<boolean>("infra_connection_delete", { id }),

  // M6 Message Queues
  mqOverview: (connectionId: string) => invoke<MqOverview>("mq_overview", { connectionId }),
  mqListTopics: (connectionId: string) => invoke<MqTopicInfo[]>("mq_list_topics", { connectionId }),
  mqListGroups: (connectionId: string, topic?: string | null) =>
    invoke<MqConsumerGroupInfo[]>("mq_list_groups", { connectionId, topic: topic ?? null }),
  mqSampleMessages: (connectionId: string, topic: string, partition?: number, limit = 20) =>
    invoke<MqMessageItem[]>("mq_sample_messages", {
      connectionId,
      topic,
      partition: partition ?? null,
      limit,
    }),
  mqPublishMessage: (
    connectionId: string,
    topic: string,
    key: string | null,
    payload: string,
    confirm: boolean,
  ) =>
    invoke<MqPublishResult>("mq_publish_message", {
      connectionId,
      topic,
      key,
      payload,
      confirm,
    }),

  // M7 Observability & Search
  obsHealth: (connectionId: string) => invoke<ObsHealthSummary>("obs_health", { connectionId }),
  obsListIndices: (connectionId: string) => invoke<ObsIndexInfo[]>("obs_list_indices", { connectionId }),
  obsListAlerts: (connectionId: string) => invoke<ObsAlertItem[]>("obs_list_alerts", { connectionId }),
  obsQuery: (
    connectionId: string,
    target: string | null,
    query: string,
    rangeMins?: number | null,
    limit = 50,
  ) =>
    invoke<ObsQueryResult>("obs_query", {
      connectionId,
      target,
      query,
      rangeMins: rangeMins ?? null,
      limit,
    }),

  // M8 Config & Service Registry
  registryListKeys: (connectionId: string, prefix?: string | null) =>
    invoke<RegistryKeyItem[]>("registry_list_keys", { connectionId, prefix: prefix ?? null }),
  registryGetHistory: (connectionId: string, key: string, group?: string | null) =>
    invoke<RegistryHistoryItem[]>("registry_get_history", {
      connectionId,
      key,
      group: group ?? null,
    }),
  registryListServices: (connectionId: string) =>
    invoke<RegistryServiceInstance[]>("registry_list_services", { connectionId }),
  registryPutKey: (
    connectionId: string,
    key: string,
    group: string | null,
    value: string,
    confirm: boolean,
  ) =>
    invoke<RegistryWriteResult>("registry_put_key", {
      connectionId,
      key,
      group,
      value,
      confirm,
    }),
  registryDeleteKey: (connectionId: string, key: string, group: string | null, confirm: boolean) =>
    invoke<RegistryWriteResult>("registry_delete_key", {
      connectionId,
      key,
      group,
      confirm,
    }),

  // M8 Remote Network & Firewall Diagnostics
  remoteNetPortMatrix: (sid: string, targets: string[]) =>
    invoke<PortProbeResult[]>("remote_net_port_matrix", { sid, targets }),
  remoteNetTraceDns: (sid: string, target: string) =>
    invoke<RemoteTraceResult>("remote_net_trace_dns", { sid, target }),
  remoteNetFirewallInspect: (sid: string) =>
    invoke<RemoteFirewallSummary>("remote_net_firewall_inspect", { sid }),
};
