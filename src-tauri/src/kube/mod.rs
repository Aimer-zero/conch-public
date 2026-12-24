use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

mod cli;
mod config;
mod workloads;
use cli::*;
use config::*;
#[cfg(target_os = "macos")]
pub(crate) use cli::cli_path;
pub(crate) use cli::{run_cli, run_cli_output};
pub(crate) use config::prepare_snapshot_root;
pub use workloads::*;

pub mod aks;
pub mod artifacthub;
pub mod client_pool;
pub mod cel;
pub mod connection;
pub(crate) mod exec_auth;
pub mod cloud;
pub(crate) mod cloud_login;
pub mod diagnose;
pub mod discovery;
pub mod distro_discovery;
pub mod create;
pub mod helm;
pub mod helm_repos;
pub mod history;
pub mod hpa_history;
pub mod integrations;
pub(crate) mod links;
pub mod loki;
pub mod local;
pub mod local_clusters;
pub mod netpol_sim;
pub mod object_actions;
pub mod operations;
pub mod node_shell;
pub mod pod_endpoints;
pub mod pod_tools;
pub mod quick_search;
pub mod rbac;
pub mod remediation;
pub mod relay_share;
pub mod resources;
pub mod route_grants;
mod rollout_wire;
pub mod gateway_routes;
pub mod scaling;
pub mod cost_pricing;
pub mod cost_usage;
pub mod external_secrets;
pub mod service_gateway;
pub(crate) mod streams;
pub mod watch;
pub mod volume_attachments;
pub mod topology;
pub mod health;
pub mod kubectl_versions;
pub mod security_center;
pub(crate) mod windows;

const PAGE: usize = 500;
const LOG_BYTES: usize = 65536;
const HISTORY_LOG_BYTES: usize = 512 * 1024;
pub(crate) const PARTIAL_OBJECT_METADATA_LIST_ACCEPT: &str =
    "application/json;as=PartialObjectMetadataList;v=v1;g=meta.k8s.io";

type PreviewLockKey = (u64, String, String);
static PREVIEW_CONFIG_LOCKS: OnceLock<Mutex<HashMap<PreviewLockKey, Arc<tokio::sync::Mutex<()>>>>> =
    OnceLock::new();

fn preview_inflight_lock(key: &PreviewLockKey) -> Arc<tokio::sync::Mutex<()>> {
    let map = PREVIEW_CONFIG_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= 64 {
        guard.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    guard
        .entry(key.clone())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

#[derive(Serialize)]
pub struct Context {
    pub(crate) name: String,
    pub(crate) namespace: String,
    #[serde(rename = "connectionId")]
    pub(crate) connection_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<String>,
    #[serde(rename = "sourceId", skip_serializing_if = "Option::is_none")]
    pub(crate) source_id: Option<String>,
    #[serde(rename = "duplicateOf", skip_serializing_if = "Option::is_none")]
    duplicate_of: Option<String>,
    #[serde(skip)]
    cluster_name: String,
    #[serde(skip)]
    user_name: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Scope {
    pub(crate) context: String,
    pub(crate) namespace: String,
    pub(crate) profile: Option<String>,
    #[serde(rename = "connectionId")]
    pub(crate) connection_id: Option<String>,
    #[serde(skip)]
    config: Option<PathBuf>,
}

impl Scope {
    pub(crate) fn from_context(
        context: String,
        namespace: String,
        profile: Option<String>,
        connection_id: Option<String>,
    ) -> Self {
        Self {
            context,
            namespace,
            profile,
            connection_id,
            config: None,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct PodRef {
    name: String,
    uid: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Container {
    name: String,
    kind: &'static str,
    ready: bool,
    restarts: Option<u64>,
    state: &'static str,
    stdin: bool,
    tty: bool,
    reason: String,
}

#[derive(Serialize)]
pub struct Pod {
    name: String,
    uid: String,
    namespace: String,
    phase: String,
    node: String,
    owner: String,
    #[serde(rename = "ownerUid")]
    owner_uid: String,
    #[serde(rename = "createdAt")]
    created_at: String,
    qos: String,
    reason: String,
    containers: Vec<Container>,
    #[serde(rename = "volumeClaims", skip_serializing_if = "Vec::is_empty")]
    volume_claims: Vec<pod_tools::VolumeClaim>,
    #[serde(rename = "argoTracking", skip_serializing_if = "Option::is_none")]
    argo_tracking: Option<String>,
    #[serde(rename = "argoLabelHint", skip_serializing_if = "Option::is_none")]
    argo_label_hint: Option<String>,
}

#[derive(Serialize)]
pub struct Deployment {
    name: String,
    uid: String,
    namespace: String,
    version: String,
    desired: u64,
    ready: u64,
    updated: u64,
    available: u64,
    status: &'static str,
    reason: String,
    message: String,
    #[serde(rename = "argoTracking", skip_serializing_if = "Option::is_none")]
    argo_tracking: Option<String>,
    #[serde(rename = "argoLabelHint", skip_serializing_if = "Option::is_none")]
    argo_label_hint: Option<String>,
    #[serde(rename = "fluxOwners", skip_serializing_if = "Vec::is_empty")]
    flux_owners: Vec<integrations::FluxOwnerRef>,
}

#[derive(Serialize)]
pub struct Page<T> {
    items: Vec<T>,
    limited: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    #[serde(rename = "resourceVersion", skip_serializing_if = "Option::is_none")]
    resource_version: Option<String>,
}

#[derive(Serialize)]
pub struct Event {
    time: String,
    kind: String,
    reason: String,
    message: String,
    count: u64,
}

#[derive(Serialize)]
pub struct Logs {
    text: String,
    limited: bool,
}

fn json(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|_| "kubectl 返回了无效的 JSON".to_string())
}

fn context_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
}

pub(crate) fn label(name: &str) -> bool {
    name.len() <= 63 && dns_fragment(name)
}

#[tauri::command]
pub async fn kube_cluster_uid(scope: Scope, profiles: tauri::State<'_, aks::Profiles>) -> Result<String, String> {
    if scope.connection_id.is_none() {
        return Err("请先刷新本机集群连接。".into());
    }
    let scope = scope.bind(&profiles)?;
    let fingerprint = scope.tool_config().await?;
    let uid = scope.cluster_uid(fingerprint).await?;
    scope.verify_source(&profiles)?;
    scope.verify_tool_config(fingerprint)?;
    Ok(uid)
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClusterProbe {
    reachable: bool,
    version: String,
    platform: String,
    latency_ms: u64,
    error: String,
}

fn parse_cluster_version(raw: &[u8]) -> Result<(String, String), String> {
    let data = json(raw)?;
    let version = text(&data["gitVersion"]).trim().to_owned();
    let platform = text(&data["platform"]).trim().to_owned();
    if version.is_empty() {
        return Err("集群未返回有效的 Kubernetes 版本信息。".into());
    }
    Ok((version, platform))
}

#[tauri::command]
pub async fn kube_cluster_probe(
    scope: Scope,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<ClusterProbe, String> {
    let started = std::time::Instant::now();
    let scope = match scope.bind(&profiles) {
        Ok(bound) => bound,
        Err(error) => {
            return Ok(ClusterProbe {
                reachable: false,
                version: String::new(),
                platform: String::new(),
                latency_ms: started.elapsed().as_millis() as u64,
                error,
            });
        }
    };
    let fetched = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        scope.get_api("/version", 64 * 1024),
    )
    .await;
    let latency_ms = started.elapsed().as_millis() as u64;
    match fetched {
        Ok(Ok(bytes)) => match parse_cluster_version(&bytes) {
            Ok((version, platform)) => Ok(ClusterProbe {
                reachable: true,
                version,
                platform,
                latency_ms,
                error: String::new(),
            }),
            Err(error) => Ok(ClusterProbe {
                reachable: false,
                version: String::new(),
                platform: String::new(),
                latency_ms,
                error,
            }),
        },
        Ok(Err(error)) => Ok(ClusterProbe {
            reachable: false,
            version: String::new(),
            platform: String::new(),
            latency_ms,
            error,
        }),
        Err(_) => Ok(ClusterProbe {
            reachable: false,
            version: String::new(),
            platform: String::new(),
            latency_ms,
            error: "连接探活超时（4s）。".into(),
        }),
    }
}

fn dns_fragment(name: &str) -> bool {
    let b = name.as_bytes();
    let alnum = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    b.first().is_some_and(alnum)
        && b.last().is_some_and(alnum)
        && b.iter().all(|c| alnum(c) || *c == b'-')
}

impl Scope {
    async fn cluster_uid(&self, fingerprint: Option<u64>) -> Result<String, String> {
        let data = json(&self.raw_api("/api/v1/namespaces/kube-system", 256 * 1024, None, fingerprint).await?)?;
        let uid = text(&data["metadata"]["uid"]);
        if data["kind"] != "Namespace" || data["metadata"]["name"] != "kube-system" || uid.is_empty()
            || uid.len() > 128 || !uid.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
            return Err("无法核对 kube-system 命名空间的 UID。".into());
        }
        Ok(uid.to_owned())
    }

    async fn verify_log_cluster(&self, expected: Option<&str>, fingerprint: Option<u64>) -> Result<(), String> {
        let Some(expected) = expected else { return Ok(()); };
        if fingerprint.is_none() {
            return Err("请先刷新本机集群连接。".into());
        }
        if expected.is_empty() || expected.len() > 128 || !expected.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
            return Err("日志链接的集群 UID 无效。".into());
        }
        if self.cluster_uid(fingerprint).await? != expected {
            return Err("当前的集群身份与原日志链接或交接不一致。".into());
        }
        Ok(())
    }

    fn bind(mut self, profiles: &aks::Profiles) -> Result<Self, String> {
        if let Some(profile) = &self.profile {
            if (!profile.starts_with("local@") || local::watched_source(profile)) && self.connection_id.is_none() {
                return Err("无法核对此集群的 kubeconfig，请重新读取集群来源。".into());
            }
            self.config = Some(if profile.starts_with("local@") {
                local::config(profiles, profile)?
            } else if profile.starts_with("cloud@") {
                cloud::config(profiles, profile, &self.context)?
            } else {
                profiles.config(profile, &self.context)?
            });
        }
        Ok(self)
    }

    async fn connection_matches(&self) -> Result<bool, String> {
        let Some(expected) = &self.connection_id else { return Ok(true); };
        if !context_name(&self.context) {
            return Err("请选择 Kubernetes 上下文。".into());
        }
        let paths = self.config.clone().map_or_else(local::default_paths, |path| vec![path]);
        let (_, authorities) = config_state(&paths, self.config.is_none())?;
        let (config, identities) =
            match parse_kubeconfig_files_pure_rust(&paths, self.config.is_none(), Some(&self.context)) {
                Ok(parsed) => parsed,
                Err(_) => context_config(&run_cli(
                    "kubectl",
                    &[
                        "config",
                        "view",
                        "--minify",
                        &format!("--context={}", self.context),
                        "--raw",
                        CONFIG_CONTEXT_JSON,
                    ],
                    4 * 1024 * 1024,
                    15,
                    self.config.as_deref().map(|path| path.as_os_str()),
                ).await?)?,
            };
        if external_certificate(&config["clusters"][0]["cluster"]).is_some()
            && !authorities.contains_key(text(&config["clusters"][0]["name"])) {
            return Err("无法读取 kubeconfig 引用的证书机构文件。".into());
        }
        Ok(config_contexts(&config, &authorities, &identities).iter().any(|row| row.name == self.context && row.connection_id == *expected))
    }

    async fn verify_connection(&self) -> Result<(), String> {
        if !self.connection_matches().await? {
            return Err("Kubernetes 集群连接已变更，请重新读取 kubeconfig 并连接。".into());
        }
        Ok(())
    }

    async fn preview_config(&self) -> Result<u64, String> {
        let Some(identity) = self.connection_id.as_ref() else { return self.config_fingerprint(); };
        let fingerprint = self.config_fingerprint()?;
        let key = (fingerprint, self.context.clone(), identity.clone());
        let already_verified = VERIFIED_CONFIGS.lock().is_ok_and(|configs| configs.contains(&key));
        if already_verified { return Ok(fingerprint); }
        // Per-key singleflight: coalesce concurrent config verifications on cluster connect.
        let gate = preview_inflight_lock(&key);
        let _inflight = gate.lock().await;
        if VERIFIED_CONFIGS.lock().is_ok_and(|configs| configs.contains(&key)) {
            return Ok(fingerprint);
        }
        self.verify_connection().await?;
        self.verify_config(fingerprint)?;
        if let Ok(mut configs) = VERIFIED_CONFIGS.lock() {
            if !configs.contains(&key) {
                if configs.len() >= 64 { configs.pop_front(); }
                configs.push_back(key);
            }
        }
        Ok(fingerprint)
    }

    async fn tool_config(&self) -> Result<Option<u64>, String> {
        if self.connection_id.is_some() { self.preview_config().await.map(Some) } else { Ok(None) }
    }

    fn verify_tool_config(&self, fingerprint: Option<u64>) -> Result<(), String> {
        fingerprint.map_or(Ok(()), |expected| self.verify_config(expected))
    }

    fn snapshot_config(&self, expected: Option<u64>) -> Result<Option<ConfigSnapshot>, String> {
        let Some(expected) = expected else { return Ok(None); };
        let paths = self.config.clone().map_or_else(local::default_paths, |path| vec![path]);
        let mut contents = ConfigContents { files: Vec::new(), certificates: HashMap::new() };
        let (actual, _) = inspect_config(&paths, self.config.is_none(), Some(&mut contents))?;
        if actual != expected {
            return Err("Kubernetes 配置已变化，请重新连接并预览变更。".into());
        }
        contents.materialize(self.profile.as_deref()).map(Some)
    }

    pub(super) fn config_os(&self) -> Option<&OsStr> {
        self.config.as_deref().map(Path::as_os_str)
    }

    fn command_config<'a>(&'a self, snapshot: &'a Option<ConfigSnapshot>) -> Option<&'a OsStr> {
        snapshot
            .as_ref()
            .map(|snapshot| snapshot.paths.as_os_str())
            .or_else(|| self.config_os())
    }

    fn config_fingerprint(&self) -> Result<u64, String> {
        let paths = self.config.clone().map_or_else(local::default_paths, |path| vec![path]);
        config_state(&paths, self.config.is_none()).map(|(fingerprint, _)| fingerprint)
    }

    fn verify_config(&self, expected: u64) -> Result<(), String> {
        if self.config_fingerprint()? != expected {
            return Err("Kubernetes 配置已变化，请重新连接并预览变更。".into());
        }
        Ok(())
    }

    fn verify_source(&self, profiles: &aks::Profiles) -> Result<(), String> {
        if self.profile.is_some() && self.clone().bind(profiles)?.config != self.config {
            return Err("Kubernetes 配置来源已变化，请重新连接并预览变更。".into());
        }
        Ok(())
    }

    fn path(&self, resource: &str) -> Result<String, String> {
        if !label(&self.namespace) {
            return Err("请选择有效的命名空间。".into());
        }
        let (api, name) = resource
            .strip_prefix("apps/")
            .map_or(("/api/v1", resource), |name| ("/apis/apps/v1", name));
        Ok(format!("{api}/namespaces/{}/{name}", self.namespace))
    }

    fn collection_path(&self, api: &str, resource: &str) -> Result<String, String> {
        if self.namespace.is_empty() {
            Ok(format!("{api}/{resource}"))
        } else if label(&self.namespace) {
            Ok(format!("{api}/namespaces/{}/{resource}", self.namespace))
        } else {
            Err("请选择有效的命名空间。".into())
        }
    }

    async fn get(&self, resource: &str, limit: usize) -> Result<Vec<u8>, String> {
        let path = self.path(resource)?;
        self.get_api(&path, limit).await
    }

    async fn get_api(&self, path: &str, limit: usize) -> Result<Vec<u8>, String> {
        let fingerprint = self.tool_config().await?;
        self.raw_api(path, limit, None, fingerprint).await
    }

    async fn get_api_with_accept(
        &self,
        path: &str,
        accept: &str,
        limit: usize,
    ) -> Result<Vec<u8>, String> {
        let fingerprint = self.tool_config().await?;
        self.raw_get_at(path, Some(accept), limit, fingerprint).await
    }

    async fn raw_get_at(
        &self,
        path: &str,
        accept: Option<&str>,
        limit: usize,
        fingerprint: Option<u64>,
    ) -> Result<Vec<u8>, String> {
        if let Some(accept_hdr) = accept {
            if !context_name(&self.context) {
                return Err("请选择 Kubernetes 上下文。".into());
            }
            self.verify_tool_config(fingerprint)?;
            if client_pool::is_auto_mode() {
                match client_pool::raw_get_with_accept(
                    self,
                    self.config_os(),
                    path,
                    Some(accept_hdr),
                    limit,
                    fingerprint,
                )
                .await
                {
                    Ok(client_pool::RawGetResult::Bytes(bytes)) => {
                        self.verify_tool_config(fingerprint)?;
                        return Ok(bytes);
                    }
                    Ok(client_pool::RawGetResult::ApiError(msg)) => {
                        let lower = msg.to_ascii_lowercase();
                        // Fall back cleanly to plain JSON if apiserver rejects PartialObjectMetadataList.
                        if !(lower.contains("406")
                            || lower.contains("notacceptable")
                            || lower.contains("not acceptable")
                            || lower.contains("partialobjectmetadata")
                            || lower.contains("415"))
                        {
                            self.verify_tool_config(fingerprint)?;
                            return Err(msg);
                        }
                    }
                    Err(()) => {
                        client_pool::record_cli_fallback();
                    }
                }
            }
        }
        self.raw_api(path, limit, None, fingerprint).await
    }

    async fn raw_api(
        &self,
        path: &str,
        limit: usize,
        payload: Option<&[u8]>,
        fingerprint: Option<u64>,
    ) -> Result<Vec<u8>, String> {
        let verb = if payload.is_some() { "replace" } else { "get" };
        self.raw_request(verb, path, limit, payload, fingerprint).await
    }

    async fn raw_request(
        &self,
        verb: &str,
        path: &str,
        limit: usize,
        payload: Option<&[u8]>,
        fingerprint: Option<u64>,
    ) -> Result<Vec<u8>, String> {
        if !context_name(&self.context) {
            return Err("请选择 Kubernetes 上下文。".into());
        }
        // Verify fingerprint in-memory first without creating TempDir snapshots on disk.
        self.verify_tool_config(fingerprint)?;
        let direct_config = self.config_os();
        if client_pool::is_auto_mode() {
            if verb == "get" && payload.is_none() {
                match client_pool::raw_get(self, direct_config, path, limit, fingerprint).await {
                    Ok(client_pool::RawGetResult::Bytes(bytes)) => {
                        self.verify_tool_config(fingerprint)?;
                        return Ok(bytes);
                    }
                    Ok(client_pool::RawGetResult::ApiError(msg)) => {
                        self.verify_tool_config(fingerprint)?;
                        return Err(msg);
                    }
                    Err(()) => {
                        client_pool::record_cli_fallback();
                    }
                }
            } else {
                let native_mutation = match (verb, payload) {
                    ("replace", Some(body)) => Some(
                        if fingerprint.is_some() || limit != 8 * 1024 * 1024 {
                            client_pool::raw_put_bytes(
                                self,
                                direct_config,
                                path,
                                body,
                                limit,
                                fingerprint,
                            )
                            .await
                        } else {
                            client_pool::raw_put(self, path, body)
                                .await
                                .map(String::into_bytes)
                        },
                    ),
                    ("create", Some(body)) => Some(
                        client_pool::raw_post_bytes(
                            self,
                            direct_config,
                            path,
                            body,
                            limit,
                            fingerprint,
                        )
                        .await,
                    ),
                    ("delete", body) => Some(
                        client_pool::raw_delete_bytes(
                            self,
                            direct_config,
                            path,
                            body,
                            limit,
                            fingerprint,
                        )
                        .await,
                    ),
                    ("patch", Some(body)) => Some(
                        client_pool::raw_patch_bytes(
                            self,
                            direct_config,
                            path,
                            body,
                            limit,
                            fingerprint,
                        )
                        .await,
                    ),
                    _ => None,
                };
                if let Some(mut_res) = native_mutation {
                    match mut_res {
                        Ok(bytes) => {
                            self.verify_tool_config(fingerprint)?;
                            return Ok(bytes);
                        }
                        Err(client_pool::RawRequestError::ApiError(msg))
                        | Err(client_pool::RawRequestError::AmbiguousTransport(msg)) => {
                            self.verify_tool_config(fingerprint)?;
                            return Err(msg);
                        }
                        Err(client_pool::RawRequestError::Fallback(reason)) => {
                            client_pool::record_cli_fallback_reason(reason);
                        }
                    }
                }
            }
        }
        // Only materialize a TempDir kubeconfig snapshot when falling back to kubectl CLI.
        let snapshot = self.snapshot_config(fingerprint)?;
        let config = self.command_config(&snapshot);
        let context = format!("--context={}", self.context);
        let route = format!("--raw={path}");
        let mut args = vec![context.as_str(), "--request-timeout=8s", verb, &route];
        if payload.is_some() {
            args.extend(["-f", "-"]);
        }
        let result = run_cli_input(
            "kubectl",
            &args,
            limit,
            15,
            config,
            payload,
        )
        .await;
        // A successful response is stale if the selected source moved during the request.
        self.verify_tool_config(fingerprint)?;
        result
    }

    async fn get_json(&self, resource: &str) -> Result<Value, String> {
        json(&self.get(resource, 8 * 1024 * 1024).await?)
    }

    async fn list_pages(&self, path: &str) -> Result<Value, String> {
        self.list_pages_from(path, None).await
    }

    async fn list_pages_from(&self, path: &str, cursor: Option<String>) -> Result<Value, String> {
        const MAX_PAGES: usize = 1;
        let mut items = Vec::new();
        let mut version = String::new();
        let mut continuation = cursor.unwrap_or_default();
        if continuation.len() > 8192 {
            return Err("分页游标无效。".into());
        }
        for _ in 0..MAX_PAGES {
            let next = if continuation.is_empty() {
                if path.contains("resourceVersion=") {
                    path.to_owned()
                } else {
                    let sep = if path.contains('?') { '&' } else { '?' };
                    format!("{path}{sep}resourceVersion=0")
                }
            } else {
                let token: String = url_encode(&continuation);
                format!("{path}&continue={token}")
            };
            let mut value = json(&self.get_api(&next, 8 * 1024 * 1024).await?)?;
            continuation = text(&value["metadata"]["continue"]).into();
            version = text(&value["metadata"]["resourceVersion"]).into();
            let page = value["items"]
                .as_array_mut()
                .ok_or("Kubernetes 返回了无效的列表")?;
            items.append(page);
            if continuation.is_empty() {
                break;
            }
        }
        Ok(
            serde_json::json!({ "items": items, "metadata": {"continue": continuation, "resourceVersion": version} }),
        )
    }
}

fn resource_version(value: &Value) -> Option<String> {
    value["metadata"]["resourceVersion"]
        .as_str()
        .filter(|version| !version.is_empty())
        .map(str::to_owned)
}

fn continuation(value: &Value) -> Option<String> {
    value["metadata"]["continue"]
        .as_str()
        .filter(|cursor| !cursor.is_empty())
        .map(str::to_owned)
}

fn url_encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> Result<&Vec<Value>, String> {
    value["items"]
        .as_array()
        .ok_or_else(|| "Kubernetes 返回了无效的列表".to_string())
}

fn limited(value: &Value, count: usize) -> bool {
    count > PAGE || !text(&value["metadata"]["continue"]).is_empty()
}

fn controller(value: &Value) -> Option<&Value> {
    value["metadata"]["ownerReferences"]
        .as_array()?
        .iter()
        .find(|owner| owner["controller"] == true)
}

fn owned_by<'a>(value: &'a Value, kind: &str) -> Option<&'a str> {
    let owner = controller(value)?;
    (owner["kind"] == kind)
        .then(|| text(&owner["uid"]))
        .filter(|uid| !uid.is_empty())
}

fn pod(value: &Value) -> Result<Pod, String> {
    let meta = &value["metadata"];
    let status = &value["status"];
    let mut containers = Vec::new();
    for (kind, spec, statuses) in [
        ("app", "containers", "containerStatuses"),
        ("init", "initContainers", "initContainerStatuses"),
        (
            "ephemeral",
            "ephemeralContainers",
            "ephemeralContainerStatuses",
        ),
    ] {
        for container in value["spec"][spec].as_array().into_iter().flatten() {
            let name = text(&container["name"]);
            if !label(name) {
                return Err("Pod 包含无效的容器名称".into());
            }
            let state = status[statuses]
                .as_array()
                .into_iter()
                .flatten()
                .find(|item| item["name"] == name)
                .unwrap_or(&Value::Null);
            let current = &state["state"];
            let state_name = ["waiting", "running", "terminated"]
                .into_iter()
                .find(|key| current[*key].is_object())
                .unwrap_or("unknown");
            containers.push(Container {
                name: name.into(),
                kind,
                state: state_name,
                stdin: container["stdin"] == true,
                tty: container["tty"] == true,
                reason: text(&current[state_name]["reason"]).into(),
                ready: state["ready"] == true,
                restarts: state["restartCount"].as_u64(),
            });
        }
    }
    let name = text(&meta["name"]);
    let uid = text(&meta["uid"]);
    PodRef {
        name: name.into(),
        uid: uid.into(),
    }
    .validate()?;
    let phase = if meta["deletionTimestamp"].is_string() {
        "Terminating"
    } else {
        text(&status["phase"])
    };
    Ok(Pod {
        name: name.into(),
        uid: uid.into(),
        namespace: text(&meta["namespace"]).into(),
        phase: phase.into(),
        node: text(&value["spec"]["nodeName"]).into(),
        owner: controller(value)
            .map(|owner| format!("{}/{}", text(&owner["kind"]), text(&owner["name"])))
            .unwrap_or_default(),
        owner_uid: controller(value)
            .map(|owner| text(&owner["uid"]))
            .unwrap_or_default()
            .into(),
        created_at: text(&meta["creationTimestamp"]).into(),
        qos: text(&status["qosClass"]).into(),
        reason: text(&status["reason"]).into(),
        containers,
        volume_claims: pod_tools::volume_claims(value).collect(),
        argo_tracking: integrations::argo_tracking_hint(value),
        argo_label_hint: integrations::argo_label_hint(value, "/Pod"),
    })
}

impl PodRef {
    fn validate(&self) -> Result<(), String> {
        if self.name.len() > 253
            || !self.name.split('.').all(dns_fragment)
            || self.uid.is_empty()
            || self.uid.len() > 128
            || !self
                .uid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("Pod 标识无效，请刷新 Pod 列表。".into());
        }
        Ok(())
    }

    async fn current_raw(&self, scope: &Scope) -> Result<Value, String> {
        self.current_raw_at(scope, scope.tool_config().await?).await
    }

    async fn current_raw_at(&self, scope: &Scope, fingerprint: Option<u64>) -> Result<Value, String> {
        self.validate()?;
        let path = scope.path(&format!("pods/{}", self.name))?;
        let current = json(&scope.raw_api(&path, 8 * 1024 * 1024, None, fingerprint).await?)?;
        let meta = &current["metadata"];
        if meta["name"] != self.name
            || meta["uid"] != self.uid
            || meta["namespace"] != scope.namespace
        {
            return Err("该 Pod 已被替换，请刷新列表并重新选择。".into());
        }
        Ok(current)
    }

    async fn current(&self, scope: &Scope) -> Result<Pod, String> {
        pod(&self.current_raw(scope).await?)
    }
}
