//! Kubeconfig in-memory cache + bounded-timeout async `ExecCredential` resolver
//! for `kube-client 2.0` (AWS EKS, GCP GKE, Azure AKS `kubelogin`, etc.).

use super::{
    cli::{cli_command, read_cap, CliChild},
    cloud,
    config::external_certificate,
    local, Scope,
};
use base64::Engine;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use kube_client::config::{Cluster, ExecConfig, ExecInteractiveMode, Kubeconfig};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    ffi::OsStr,
    hash::{Hash, Hasher},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::time::timeout;

const MAX_PARSED_CONFIGS: usize = 16;
const MAX_EXEC_CREDS: usize = 32;
const EXEC_TIMEOUT_SECS: u64 = 12;
const EXEC_STDOUT_LIMIT: usize = 512 * 1024;
const EXEC_STDERR_LIMIT: usize = 16 * 1024;
const DEFAULT_CRED_TTL_SECS: i64 = 300;
const REFRESH_SKEW_SECS: i64 = 30;

#[derive(Clone, Hash, PartialEq, Eq)]
struct ConfigCacheKey {
    paths: Vec<PathBuf>,
    profile: Option<String>,
    fingerprint: u64,
}

struct CachedKubeconfig {
    kubeconfig: Kubeconfig,
    last_used: Instant,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct ExecCacheKey {
    context: String,
    connection_id: Option<String>,
    config_fingerprint: u64,
    exec_digest: u64,
}

#[derive(Clone)]
struct ResolvedExecCred {
    token: Option<String>,
    client_certificate_pem: Option<String>,
    client_key_pem: Option<String>,
    expires_at: DateTime<Utc>,
    last_used: Instant,
}

#[derive(Deserialize)]
struct ExecCredentialResponse {
    status: Option<ExecCredentialStatus>,
}

#[derive(Deserialize)]
struct ExecCredentialStatus {
    token: Option<String>,
    #[serde(rename = "expirationTimestamp")]
    expiration_timestamp: Option<String>,
    #[serde(rename = "clientCertificateData")]
    client_certificate_data: Option<String>,
    #[serde(rename = "clientKeyData")]
    client_key_data: Option<String>,
}

static CONFIG_CACHE: OnceLock<Mutex<HashMap<ConfigCacheKey, CachedKubeconfig>>> = OnceLock::new();
static EXEC_CACHE: OnceLock<Mutex<HashMap<ExecCacheKey, ResolvedExecCred>>> = OnceLock::new();
static EXEC_INFLIGHT: OnceLock<Mutex<HashMap<ExecCacheKey, Arc<tokio::sync::Mutex<()>>>>> =
    OnceLock::new();

fn config_cache() -> &'static Mutex<HashMap<ConfigCacheKey, CachedKubeconfig>> {
    CONFIG_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn exec_cache() -> &'static Mutex<HashMap<ExecCacheKey, ResolvedExecCred>> {
    EXEC_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn exec_inflight_lock(key: &ExecCacheKey) -> Arc<tokio::sync::Mutex<()>> {
    let map = EXEC_INFLIGHT.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= 64 {
        guard.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    guard
        .entry(key.clone())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

pub(crate) fn clear_all_caches() {
    if let Ok(mut guard) = config_cache().lock() {
        guard.clear();
    }
    if let Ok(mut guard) = exec_cache().lock() {
        guard.clear();
    }
    if let Some(map) = EXEC_INFLIGHT.get() {
        if let Ok(mut guard) = map.lock() {
            guard.retain(|_, lock| Arc::strong_count(lock) > 1);
        }
    }
}

pub(crate) fn evict_exec_cache(context: &str, connection_id: Option<&str>, fingerprint: u64) {
    if let Ok(mut guard) = exec_cache().lock() {
        guard.retain(|k, _| {
            !(k.context == context
                && k.connection_id.as_deref() == connection_id
                && k.config_fingerprint == fingerprint)
        });
    }
}

fn resolve_paths(config_os: Option<&OsStr>) -> Vec<PathBuf> {
    match config_os {
        Some(raw) => std::env::split_paths(raw)
            .filter(|p| !p.as_os_str().is_empty())
            .collect(),
        None => local::default_paths(),
    }
}

fn resolve_relative_value(value: &mut Value, parent: &Path) -> Result<(), String> {
    if let Some(path) = value.as_str().filter(|p| !p.is_empty()) {
        *value = parent
            .join(path)
            .to_str()
            .ok_or("认证路径不是有效的 UTF-8。")?
            .into();
    }
    Ok(())
}

/// Read, normalize (absolute paths, inlined external CA, EKS profile pinning), and merge
/// kubeconfig files purely in memory without creating temporary snapshot directories on disk.
pub(crate) fn load_merged_kubeconfig(
    config_os: Option<&OsStr>,
    profile: Option<&str>,
) -> Result<Kubeconfig, String> {
    let paths = resolve_paths(config_os);
    if paths.is_empty() {
        return Err("未找到可用的 kubeconfig 路径。".into());
    }
    let mut merged: Option<Kubeconfig> = None;
    for path in paths {
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("读取 kubeconfig 失败：{e}"))?;
        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        let parent = std::path::absolute(if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        })
        .map_err(|_| "无法解析 kubeconfig 目录。")?;

        let mut value: Value =
            serde_saphyr::from_slice(&bytes).map_err(|e| format!("解析 kubeconfig 失败：{e}"))?;
        if let Some(id) = profile.filter(|id| id.starts_with("cloud@eks@")) {
            cloud::pin_eks_auth(&mut value, id)?;
        }
        if let Some(clusters) = value.get_mut("clusters").and_then(Value::as_array_mut) {
            for cluster in clusters {
                let entry = &mut cluster["cluster"];
                if let Some(ca) = external_certificate(entry).map(str::to_owned) {
                    let ca_path = parent.join(&ca);
                    if let Ok(ca_bytes) = std::fs::read(&ca_path) {
                        if !ca_bytes.is_empty() && ca_bytes.len() <= 1024 * 1024 {
                            let b64 = base64::engine::general_purpose::STANDARD.encode(&ca_bytes);
                            if let Some(obj) = entry.as_object_mut() {
                                obj.remove("certificate-authority");
                                obj.insert("certificate-authority-data".into(), Value::String(b64));
                            }
                            continue;
                        }
                    }
                    if let Some(abs) = ca_path.to_str() {
                        entry["certificate-authority"] = Value::String(abs.to_owned());
                    }
                }
            }
        }
        if let Some(users) = value.get_mut("users").and_then(Value::as_array_mut) {
            for row in users {
                let user = &mut row["user"];
                for field in ["client-certificate", "client-key", "tokenFile"] {
                    if let Some(v) = user.get_mut(field) {
                        resolve_relative_value(v, &parent)?;
                    }
                }
                if let Some(exec) = user.get_mut("exec").filter(|e| e.is_object()) {
                    if exec["command"]
                        .as_str()
                        .is_some_and(|c| c.contains('/') || (cfg!(windows) && c.contains('\\')))
                    {
                        resolve_relative_value(&mut exec["command"], &parent)?;
                    }
                }
            }
        }
        let kc: Kubeconfig =
            serde_json::from_value(value).map_err(|e| format!("读取 kubeconfig 结构失败：{e}"))?;
        merged = Some(match merged {
            None => kc,
            Some(prev) => prev
                .merge(kc)
                .map_err(|e| format!("合并 kubeconfig 失败：{e}"))?,
        });
    }
    merged.ok_or_else(|| "kubeconfig 文件不存在或为空。".into())
}

pub(crate) fn load_cached_kubeconfig(
    config_os: Option<&OsStr>,
    profile: Option<&str>,
    fingerprint: u64,
) -> Result<Kubeconfig, String> {
    let paths = resolve_paths(config_os);
    if paths.is_empty() {
        return Err("未找到可用的 kubeconfig 路径。".into());
    }
    let key = ConfigCacheKey {
        paths,
        profile: profile.map(str::to_owned),
        fingerprint,
    };
    if let Ok(mut guard) = config_cache().lock() {
        if let Some(entry) = guard.get_mut(&key) {
            entry.last_used = Instant::now();
            return Ok(entry.kubeconfig.clone());
        }
    }
    let kc = load_merged_kubeconfig(config_os, profile)?;
    if let Ok(mut guard) = config_cache().lock() {
        if guard.len() >= MAX_PARSED_CONFIGS {
            if let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, v)| v.last_used)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest);
            }
        }
        guard.insert(
            key,
            CachedKubeconfig {
                kubeconfig: kc.clone(),
                last_used: Instant::now(),
            },
        );
    }
    Ok(kc)
}

/// Returns `true` only for auth mechanisms that cannot safely run non-interactively
/// through `kube-rs`: legacy `auth-provider` (OIDC/old GCP) or `exec` with
/// `interactiveMode: Always` (or missing command).
/// Standard cloud exec plugins (`aws eks get-token`, `gke-gcloud-auth-plugin`,
/// Azure `kubelogin` with `Never` / `IfAvailable` / omitted) return `false`.
pub(crate) fn context_uses_unsupported_auth(kc: &Kubeconfig, context_name: &str) -> bool {
    let Some(named_ctx) = kc.contexts.iter().find(|c| c.name == context_name) else {
        return false;
    };
    let Some(user_name) = named_ctx.context.as_ref().and_then(|c| c.user.as_deref()) else {
        return false;
    };
    let Some(named_auth) = kc.auth_infos.iter().find(|a| a.name == user_name) else {
        return false;
    };
    let Some(auth) = named_auth.auth_info.as_ref() else {
        return false;
    };
    if auth.auth_provider.is_some() {
        return true;
    }
    if let Some(exec) = &auth.exec {
        if exec.interactive_mode == Some(ExecInteractiveMode::Always) {
            return true;
        }
        if exec.command.as_deref().map(str::trim).unwrap_or("").is_empty() {
            return true;
        }
    }
    false
}

fn digest_exec_config(exec: &ExecConfig) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    exec.api_version.hash(&mut hasher);
    exec.command.hash(&mut hasher);
    exec.args.hash(&mut hasher);
    if let Some(envs) = &exec.env {
        for map in envs {
            map.get("name").hash(&mut hasher);
            map.get("value").hash(&mut hasher);
        }
    }
    exec.provide_cluster_info.hash(&mut hasher);
    hasher.finish()
}

fn build_exec_info_env(exec: &ExecConfig, cluster: Option<&Cluster>) -> Result<String, String> {
    let mut spec = json!({ "interactive": false });
    if exec.provide_cluster_info {
        if let Some(cl) = cluster {
            let mut c_obj = serde_json::Map::new();
            if let Some(server) = &cl.server {
                c_obj.insert("server".into(), json!(server));
            }
            if let Some(ca_data) = &cl.certificate_authority_data {
                c_obj.insert("certificate-authority-data".into(), json!(ca_data));
            }
            if let Some(skip) = cl.insecure_skip_tls_verify {
                c_obj.insert("insecure-skip-tls-verify".into(), json!(skip));
            }
            if let Some(proxy) = &cl.proxy_url {
                c_obj.insert("proxy-url".into(), json!(proxy));
            }
            spec["cluster"] = Value::Object(c_obj);
        }
    }
    let payload = json!({
        "apiVersion": exec.api_version.as_deref().unwrap_or("client.authentication.k8s.io/v1"),
        "kind": "ExecCredential",
        "spec": spec,
    });
    serde_json::to_string(&payload).map_err(|e| format!("序列化 KUBERNETES_EXEC_INFO 失败：{e}"))
}

async fn run_exec_credential_plugin(
    exec: &ExecConfig,
    cluster: Option<&Cluster>,
) -> Result<ResolvedExecCred, String> {
    let program = exec
        .command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("exec 认证插件缺少 command")?;

    let mut command = cli_command(program, None)?;
    if let Some(args) = &exec.args {
        command.args(args);
    }
    if let Some(envs) = &exec.env {
        for item in envs {
            if let (Some(k), Some(v)) = (item.get("name"), item.get("value")) {
                command.env(k, v);
            }
        }
    }
    if let Some(drop_envs) = &exec.drop_env {
        for key in drop_envs {
            command.env_remove(key);
        }
    }
    command.env("KUBERNETES_EXEC_INFO", build_exec_info_env(exec, cluster)?);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut process = CliChild::spawn(&mut command)
        .map_err(|e| format!("启动 exec 认证插件 {program} 失败：{e}"))?;
    let stdout = process.child.stdout.take().ok_or("exec 插件 stdout 不可用")?;
    let stderr = process.child.stderr.take().ok_or("exec 插件 stderr 不可用")?;

    let result = timeout(Duration::from_secs(EXEC_TIMEOUT_SECS), async {
        let (out, err) = tokio::try_join!(
            read_cap(stdout, EXEC_STDOUT_LIMIT),
            read_cap(stderr, EXEC_STDERR_LIMIT)
        )?;
        let status = process.child.wait().await?;
        Ok::<_, std::io::Error>((status, out, err))
    })
    .await;

    let (status, out, err) = match result {
        Ok(Ok(tuple)) => tuple,
        Ok(Err(e)) => {
            let _ = process.kill().await;
            return Err(format!("读取 exec 认证插件输出失败：{e}"));
        }
        Err(_) => {
            let _ = process.kill().await;
            return Err(format!("exec 认证插件 {program} 超时（{EXEC_TIMEOUT_SECS}s）。"));
        }
    };

    if !status.success() {
        let detail: String = String::from_utf8_lossy(&err)
            .trim()
            .chars()
            .take(300)
            .collect();
        return Err(if detail.is_empty() {
            format!("exec 认证插件 {program} 退出异常：{status}")
        } else {
            format!("exec 认证插件 {program} 失败：{detail}")
        });
    }

    let parsed: ExecCredentialResponse = serde_json::from_slice(&out)
        .map_err(|e| format!("解析 exec 认证插件 JSON 失败：{e}"))?;
    let cred_status = parsed
        .status
        .ok_or_else(|| "exec 认证插件响应缺少 status 字段。".to_string())?;

    let token = cred_status.token.filter(|t| !t.trim().is_empty());
    let cert = cred_status
        .client_certificate_data
        .filter(|s| !s.trim().is_empty());
    let key = cred_status.client_key_data.filter(|s| !s.trim().is_empty());

    if token.is_none() && !(cert.is_some() && key.is_some()) {
        return Err("exec 认证插件未返回有效的 token 或客户端证书。".into());
    }

    let expires_at = match cred_status.expiration_timestamp {
        Some(ts) if !ts.trim().is_empty() => ts
            .parse::<DateTime<Utc>>()
            .map_err(|e| format!("exec 认证过期时间格式无效：{e}"))?,
        _ => Utc::now() + ChronoDuration::seconds(DEFAULT_CRED_TTL_SECS),
    };

    Ok(ResolvedExecCred {
        token,
        client_certificate_pem: cert,
        client_key_pem: key,
        expires_at,
        last_used: Instant::now(),
    })
}

/// If the selected context uses a supported non-interactive `ExecConfig`, asynchronously
/// resolves (or reuses cached) `ExecCredential` with bounded timeout and injects the resolved
/// bearer token / client certificate into a cloned `Kubeconfig` for `kube-client 2.0`.
pub(crate) async fn resolve_exec_auth_if_needed(
    scope: &Scope,
    kc: &Kubeconfig,
    fingerprint: u64,
) -> Result<(Kubeconfig, Option<DateTime<Utc>>), String> {
    let Some(named_ctx) = kc.contexts.iter().find(|c| c.name == scope.context) else {
        return Ok((kc.clone(), None));
    };
    let Some(ctx_inner) = named_ctx.context.as_ref() else {
        return Ok((kc.clone(), None));
    };
    let Some(user_name) = ctx_inner.user.as_deref() else {
        return Ok((kc.clone(), None));
    };
    let Some(named_auth) = kc.auth_infos.iter().find(|a| a.name == user_name) else {
        return Ok((kc.clone(), None));
    };
    let Some(auth) = named_auth.auth_info.as_ref() else {
        return Ok((kc.clone(), None));
    };
    let Some(exec) = auth.exec.as_ref() else {
        return Ok((kc.clone(), None));
    };

    if exec.interactive_mode == Some(ExecInteractiveMode::Always) {
        return Err("当前上下文使用交互式 exec 认证插件，回退 kubectl CLI。".into());
    }

    let key = ExecCacheKey {
        context: scope.context.clone(),
        connection_id: scope.connection_id.clone(),
        config_fingerprint: fingerprint,
        exec_digest: digest_exec_config(exec),
    };

    let lookup_cached = || {
        exec_cache().lock().ok().and_then(|mut guard| {
            if let Some(entry) = guard.get_mut(&key) {
                if Utc::now() + ChronoDuration::seconds(REFRESH_SKEW_SECS) < entry.expires_at {
                    entry.last_used = Instant::now();
                    return Some(entry.clone());
                }
                guard.remove(&key);
            }
            None
        })
    };

    let resolved = if let Some(c) = lookup_cached() {
        c
    } else {
        // Per-key singleflight: coalesce concurrent exec plugin calls on cluster connect.
        let gate = exec_inflight_lock(&key);
        let _inflight = gate.lock().await;
        if let Some(c) = lookup_cached() {
            c
        } else {
            let cluster = kc
                .clusters
                .iter()
                .find(|c| c.name == ctx_inner.cluster)
                .and_then(|c| c.cluster.as_ref());
            let fresh = run_exec_credential_plugin(exec, cluster).await?;
            if let Ok(mut guard) = exec_cache().lock() {
                if guard.len() >= MAX_EXEC_CREDS {
                    if let Some(oldest) = guard
                        .iter()
                        .min_by_key(|(_, v)| v.last_used)
                        .map(|(k, _)| k.clone())
                    {
                        guard.remove(&oldest);
                    }
                }
                guard.insert(key, fresh.clone());
            }
            fresh
        }
    };

    let mut kc_json =
        serde_json::to_value(kc).map_err(|e| format!("序列化 kubeconfig 失败：{e}"))?;
    if let Some(users) = kc_json.get_mut("users").and_then(Value::as_array_mut) {
        for row in users {
            if row["name"].as_str() == Some(user_name) {
                if let Some(user_obj) = row.get_mut("user").and_then(Value::as_object_mut) {
                    user_obj.remove("exec");
                    if let (Some(cert_pem), Some(key_pem)) = (
                        resolved.client_certificate_pem.as_deref(),
                        resolved.client_key_pem.as_deref(),
                    ) {
                        let cert_b64 = base64::engine::general_purpose::STANDARD.encode(cert_pem);
                        let key_b64 = base64::engine::general_purpose::STANDARD.encode(key_pem);
                        user_obj.remove("client-certificate");
                        user_obj.remove("client-key");
                        user_obj.insert("client-certificate-data".into(), Value::String(cert_b64));
                        user_obj.insert("client-key-data".into(), Value::String(key_b64));
                    } else if let Some(tok) = resolved.token.as_deref() {
                        user_obj.remove("tokenFile");
                        user_obj.insert("token".into(), Value::String(tok.to_owned()));
                    }
                }
            }
        }
    }
    let materialized: Kubeconfig =
        serde_json::from_value(kc_json).map_err(|e| format!("重建 kubeconfig 失败：{e}"))?;
    Ok((materialized, Some(resolved.expires_at)))
}

fn ip_in_cidr(ip: IpAddr, cidr: &str) -> bool {
    let Some((net_raw, bits_raw)) = cidr.split_once('/') else {
        return false;
    };
    let Ok(bits) = bits_raw.trim().parse::<u32>() else {
        return false;
    };
    match (ip, net_raw.trim().parse::<IpAddr>()) {
        (IpAddr::V4(addr), Ok(IpAddr::V4(net))) if bits <= 32 => {
            let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            (u32::from(addr) & mask) == (u32::from(net) & mask)
        }
        (IpAddr::V6(addr), Ok(IpAddr::V6(net))) if bits <= 128 => {
            let mask = if bits == 0 { 0 } else { u128::MAX << (128 - bits) };
            (u128::from(addr) & mask) == (u128::from(net) & mask)
        }
        _ => false,
    }
}

pub(crate) fn should_bypass_proxy(cluster_url: &http::Uri, no_proxy_env: Option<&str>) -> bool {
    let Some(raw_host) = cluster_url.host() else {
        return false;
    };
    let host = raw_host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    let parsed_ip = host.parse::<IpAddr>().ok();
    if let Some(ip) = parsed_ip {
        let is_loopback = match ip {
            IpAddr::V4(v4) => v4.is_loopback() || v4 == Ipv4Addr::UNSPECIFIED,
            IpAddr::V6(v6) => v6.is_loopback() || v6 == Ipv6Addr::UNSPECIFIED,
        };
        if is_loopback {
            return true;
        }
    }
    let Some(no_proxy) = no_proxy_env else {
        return false;
    };
    let target_port = cluster_url.port_u16().unwrap_or_else(|| {
        if cluster_url.scheme_str() == Some("http") {
            80
        } else {
            443
        }
    });
    for raw_entry in no_proxy.split(',') {
        let entry = raw_entry.trim();
        if entry.is_empty() {
            continue;
        }
        if entry == "*" {
            return true;
        }
        if let Some(ip) = parsed_ip {
            if ip_in_cidr(ip, entry) {
                return true;
            }
        }
        let (pattern_host, pattern_port) = if let Some(rest) = entry.strip_prefix('[') {
            match rest.split_once(']') {
                Some((h, tail)) => (h, tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok())),
                None => (entry, None),
            }
        } else if entry.matches(':').count() == 1 {
            match entry.split_once(':') {
                Some((h, p)) => (h, p.parse::<u16>().ok()),
                None => (entry, None),
            }
        } else {
            (entry, None)
        };
        if let Some(port) = pattern_port {
            if port != target_port {
                continue;
            }
        }
        let pattern = pattern_host.trim().to_ascii_lowercase();
        let bare = pattern.trim_start_matches('.');
        if bare.is_empty() {
            continue;
        }
        if host == bare || host.ends_with(&format!(".{bare}")) {
            return true;
        }
    }
    false
}

pub(crate) fn current_no_proxy_env() -> Option<String> {
    let upper = std::env::var("NO_PROXY").ok().filter(|s| !s.trim().is_empty());
    let lower = std::env::var("no_proxy").ok().filter(|s| !s.trim().is_empty());
    match (upper, lower) {
        (Some(u), Some(l)) => Some(format!("{u},{l}")),
        (Some(u), None) => Some(u),
        (None, Some(l)) => Some(l),
        (None, None) => None,
    }
}
