//! Hybrid `kube-rs` (`kube-client`) HTTP/2 + TLS connection pool keyed by
//! `(context, connection_id, config_fingerprint)` with automatic `kubectl` CLI fallback.

use super::{
    exec_auth::{
        clear_all_caches, context_uses_unsupported_auth, current_no_proxy_env, evict_exec_cache,
        load_cached_kubeconfig, resolve_exec_auth_if_needed, should_bypass_proxy,
    },
    Scope,
};
use crate::store::Store;
use chrono::{DateTime, Utc};
use http::{Method, Request};
use http_body_util::BodyExt;
use kube_client::{client::Body, config::KubeConfigOptions, Client, Config};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ffi::OsStr,
    sync::{
        atomic::{AtomicU64, AtomicU8, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use tauri::State;

pub const BACKEND_MODE_SETTING_KEY: &str = "kube.backend.mode.v1";

const MODE_AUTO: u8 = 0;
const MODE_CLI_FALLBACK: u8 = 1;
const MAX_CACHED_CLIENTS: usize = 16;
const MAX_CACHED_VERSIONS: usize = 32;
const VERSION_CACHE_TTL: Duration = Duration::from_secs(600);
const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(45);
const MIN_WS_EXEC_MINOR: u32 = 30;

static BACKEND_MODE: AtomicU8 = AtomicU8::new(MODE_AUTO);
static NATIVE_REQUESTS: AtomicU64 = AtomicU64::new(0);
static CLI_FALLBACKS: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KubeBackendMode {
    Auto,
    CliFallback,
}

impl KubeBackendMode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "auto" => Ok(Self::Auto),
            "cli_fallback" => Ok(Self::CliFallback),
            _ => Err("不支持的 Kubernetes 引擎模式（仅支持 auto 或 cli_fallback）。".into()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::CliFallback => "cli_fallback",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KubeBackendStatus {
    pub mode: &'static str,
    pub cached_clients: usize,
    pub native_requests: u64,
    pub cli_fallbacks: u64,
    #[serde(default)]
    pub last_fallback_reason: Option<String>,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct PoolKey {
    context: String,
    connection_id: Option<String>,
    config_fingerprint: u64,
}

struct CachedClient {
    client: Client,
    expires_at: Option<DateTime<Utc>>,
    last_used: Instant,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct VersionKey {
    context: String,
    connection_id: Option<String>,
    config_fingerprint: u64,
}

struct CachedVersion {
    major: u32,
    minor: u32,
    fetched_at: Instant,
}

static POOL: OnceLock<Mutex<HashMap<PoolKey, CachedClient>>> = OnceLock::new();
static VERSIONS: OnceLock<Mutex<HashMap<VersionKey, CachedVersion>>> = OnceLock::new();
static NEGATIVE_CACHE: OnceLock<Mutex<HashMap<PoolKey, (Instant, String)>>> = OnceLock::new();
static LAST_FALLBACK_REASON: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static CLIENT_BUILD_LOCKS: OnceLock<Mutex<HashMap<PoolKey, Arc<tokio::sync::Mutex<()>>>>> =
    OnceLock::new();

fn pool() -> &'static Mutex<HashMap<PoolKey, CachedClient>> {
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn versions() -> &'static Mutex<HashMap<VersionKey, CachedVersion>> {
    VERSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn negative_cache() -> &'static Mutex<HashMap<PoolKey, (Instant, String)>> {
    NEGATIVE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn last_fallback_slot() -> &'static Mutex<Option<String>> {
    LAST_FALLBACK_REASON.get_or_init(|| Mutex::new(None))
}

fn build_inflight_lock(key: &PoolKey) -> Arc<tokio::sync::Mutex<()>> {
    let map = CLIENT_BUILD_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= 64 {
        guard.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    guard
        .entry(key.clone())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

pub fn init_mode_from_store(store: &Store) {
    let mode = store
        .setting_get(BACKEND_MODE_SETTING_KEY)
        .ok()
        .flatten()
        .and_then(|raw| KubeBackendMode::parse(&raw).ok())
        .unwrap_or(KubeBackendMode::Auto);
    BACKEND_MODE.store(
        match mode {
            KubeBackendMode::Auto => MODE_AUTO,
            KubeBackendMode::CliFallback => MODE_CLI_FALLBACK,
        },
        Ordering::Relaxed,
    );
}

pub fn current_mode() -> KubeBackendMode {
    if BACKEND_MODE.load(Ordering::Relaxed) == MODE_CLI_FALLBACK {
        KubeBackendMode::CliFallback
    } else {
        KubeBackendMode::Auto
    }
}

pub fn is_auto_mode() -> bool {
    current_mode() == KubeBackendMode::Auto
}

pub fn set_mode_in_memory(mode: KubeBackendMode) {
    BACKEND_MODE.store(
        match mode {
            KubeBackendMode::Auto => MODE_AUTO,
            KubeBackendMode::CliFallback => MODE_CLI_FALLBACK,
        },
        Ordering::Relaxed,
    );
    if mode == KubeBackendMode::CliFallback {
        invalidate_all();
    }
}

pub fn invalidate_all() {
    if let Ok(mut guard) = pool().lock() {
        guard.clear();
    }
    if let Ok(mut guard) = versions().lock() {
        guard.clear();
    }
    if let Ok(mut guard) = negative_cache().lock() {
        guard.clear();
    }
    if let Ok(mut guard) = last_fallback_slot().lock() {
        *guard = None;
    }
    if let Some(map) = CLIENT_BUILD_LOCKS.get() {
        if let Ok(mut guard) = map.lock() {
            guard.retain(|_, lock| Arc::strong_count(lock) > 1);
        }
    }
    clear_all_caches();
    super::resources::clear_metrics_api_cache();
    super::resources::clear_resolved_route_cache();
}

/// Clear transient negative-cache entries and evict idle HTTP/2 clients after OS sleep/wake
/// or Wi-Fi/VPN changes so Kubernetes clusters recover immediately without waiting 45s.
pub fn on_network_resume() {
    if let Ok(mut guard) = negative_cache().lock() {
        guard.clear();
    }
    if let Ok(mut guard) = pool().lock() {
        guard.retain(|_, entry| entry.last_used.elapsed() < Duration::from_secs(15));
    }
}

pub(crate) fn set_last_fallback_reason(reason: impl Into<String>) {
    let text: String = reason.into().chars().take(300).collect();
    if !text.is_empty() {
        if let Ok(mut guard) = last_fallback_slot().lock() {
            *guard = Some(text);
        }
    }
}

pub fn record_cli_fallback() {
    CLI_FALLBACKS.fetch_add(1, Ordering::Relaxed);
}

pub fn record_cli_fallback_reason(reason: impl Into<String>) {
    set_last_fallback_reason(reason);
    CLI_FALLBACKS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn record_native_request() {
    NATIVE_REQUESTS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn evict_scope(scope: &Scope, fingerprint: Option<u64>) {
    let Ok(fp) = fingerprint.map_or_else(|| scope.config_fingerprint(), Ok) else {
        return;
    };
    if let Ok(mut guard) = pool().lock() {
        guard.remove(&PoolKey {
            context: scope.context.clone(),
            connection_id: scope.connection_id.clone(),
            config_fingerprint: fp,
        });
    }
    if let Ok(mut guard) = negative_cache().lock() {
        guard.remove(&PoolKey {
            context: scope.context.clone(),
            connection_id: scope.connection_id.clone(),
            config_fingerprint: fp,
        });
    }
    evict_exec_cache(&scope.context, scope.connection_id.as_deref(), fp);
}

pub fn status_snapshot() -> KubeBackendStatus {
    let cached_clients = pool().lock().map(|g| g.len()).unwrap_or(0);
    let last_fallback_reason = last_fallback_slot().lock().ok().and_then(|g| g.clone());
    KubeBackendStatus {
        mode: current_mode().as_str(),
        cached_clients,
        native_requests: NATIVE_REQUESTS.load(Ordering::Relaxed),
        cli_fallbacks: CLI_FALLBACKS.load(Ordering::Relaxed),
        last_fallback_reason,
    }
}

fn evict_key(key: &PoolKey) {
    if let Ok(mut guard) = pool().lock() {
        guard.remove(key);
    }
    if let Ok(mut guard) = negative_cache().lock() {
        guard.remove(key);
    }
    evict_exec_cache(
        &key.context,
        key.connection_id.as_deref(),
        key.config_fingerprint,
    );
}

fn lookup_cached_client(key: &PoolKey) -> Option<Client> {
    let mut guard = pool().lock().ok()?;
    let entry = guard.get_mut(key)?;
    let cutoff = Utc::now() + chrono::Duration::seconds(30);
    let client_expired = entry.client.valid_until().is_some_and(|exp| exp <= cutoff);
    let exec_expired = entry.expires_at.is_some_and(|exp| exp <= cutoff);
    if !client_expired && !exec_expired {
        entry.last_used = Instant::now();
        return Some(entry.client.clone());
    }
    guard.remove(key);
    None
}

fn lookup_negative_cache(key: &PoolKey) -> Option<String> {
    let mut guard = negative_cache().lock().ok()?;
    if let Some((ts, reason)) = guard.get(key) {
        if ts.elapsed() < NEGATIVE_CACHE_TTL {
            return Some(reason.clone());
        }
        guard.remove(key);
    }
    None
}

fn store_negative_cache(key: &PoolKey, reason: &str) {
    set_last_fallback_reason(reason);
    if let Ok(mut guard) = negative_cache().lock() {
        if guard.len() >= 32 {
            if let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, (ts, _))| *ts)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest);
            }
        }
        guard.insert(key.clone(), (Instant::now(), reason.to_owned()));
    }
}

async fn get_or_build_client(
    scope: &Scope,
    config_os: Option<&OsStr>,
    fingerprint: u64,
) -> Result<(PoolKey, Client), String> {
    let key = PoolKey {
        context: scope.context.clone(),
        connection_id: scope.connection_id.clone(),
        config_fingerprint: fingerprint,
    };
    if let Some(client) = lookup_cached_client(&key) {
        return Ok((key, client));
    }
    if let Some(reason) = lookup_negative_cache(&key) {
        return Err(reason);
    }

    // Per-key singleflight: coalesce concurrent client builds on initial cluster connect.
    let gate = build_inflight_lock(&key);
    let _inflight = gate.lock().await;
    if let Some(client) = lookup_cached_client(&key) {
        return Ok((key, client));
    }
    if let Some(reason) = lookup_negative_cache(&key) {
        return Err(reason);
    }

    let raw_kubeconfig = match load_cached_kubeconfig(config_os, scope.profile.as_deref(), fingerprint) {
        Ok(kc) => kc,
        Err(err) => {
            store_negative_cache(&key, &err);
            return Err(err);
        }
    };
    if context_uses_unsupported_auth(&raw_kubeconfig, &scope.context) {
        let err = "当前上下文使用交互式 exec/auth-provider 认证插件，回退 kubectl CLI。".to_string();
        store_negative_cache(&key, &err);
        return Err(err);
    }
    let (kubeconfig, exec_expires_at) =
        match resolve_exec_auth_if_needed(scope, &raw_kubeconfig, fingerprint).await {
            Ok(resolved) => resolved,
            Err(err) => {
                set_last_fallback_reason(&err);
                return Err(err);
            }
        };

    let options = KubeConfigOptions {
        context: Some(scope.context.clone()),
        cluster: None,
        user: None,
    };
    let mut cfg = match Config::from_custom_kubeconfig(kubeconfig, &options).await {
        Ok(cfg) => cfg,
        Err(e) => {
            let err = format!("kube-rs 配置初始化失败：{e}");
            store_negative_cache(&key, &err);
            return Err(err);
        }
    };
    let no_proxy = current_no_proxy_env();
    let bypass_proxy = should_bypass_proxy(&cfg.cluster_url, no_proxy.as_deref());
    if bypass_proxy {
        cfg.proxy_url = None;
    }
    crate::enterprise::apply_to_kube_config(&mut cfg, bypass_proxy).await;
    cfg.connect_timeout = Some(Duration::from_secs(8));
    cfg.write_timeout = Some(Duration::from_secs(10));
    // Unified HTTP/2 pool: leave client-level read_timeout unbounded for Watch/Log streams,
    // and enforce strict per-request timeouts on unary GET/mutation reads at call sites.
    cfg.read_timeout = None;
    let client = match Client::try_from(cfg) {
        Ok(client) => client,
        Err(e) => {
            let err = format!("kube-rs 客户端初始化失败：{e}");
            store_negative_cache(&key, &err);
            return Err(err);
        }
    };

    if let Ok(mut guard) = pool().lock() {
        if guard.len() >= MAX_CACHED_CLIENTS {
            if let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, v)| v.last_used)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest);
            }
        }
        guard.insert(
            key.clone(),
            CachedClient {
                client: client.clone(),
                expires_at: exec_expires_at,
                last_used: Instant::now(),
            },
        );
    }
    Ok((key, client))
}

pub(super) enum RawGetResult {
    Bytes(Vec<u8>),
    ApiError(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawRequestError {
    /// Pre-flight rejection (cli_fallback mode, interactive exec/auth-provider, client init, 401 before mutation)
    /// or transport error on a `dryRun=All` / read-only SSAR request — safe to fall back to `kubectl`.
    Fallback(String),
    /// Server-side HTTP API error (e.g. 409 Conflict, 422 Unprocessable Entity, 403, 404).
    /// Must be surfaced directly WITHOUT falling back to `kubectl`.
    ApiError(String),
    /// Mid-flight transport/timeout error on a live (non-dryRun) mutation where the apiserver
    /// may have already committed. Must NEVER blindly retry or fall back to `kubectl`.
    AmbiguousTransport(String),
}

fn is_retry_safe_mutation_path(path: &str) -> bool {
    path.contains("dryRun=All")
        || path == "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews"
}

pub(super) fn format_api_error(status: http::StatusCode, body: &[u8]) -> String {
    let msg = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            let reason = v["reason"].as_str().unwrap_or("");
            let message = v["message"].as_str().unwrap_or("");
            if !message.is_empty() {
                if !reason.is_empty() {
                    Some(format!("Error from server ({reason}): {message}"))
                } else {
                    Some(format!("Error from server ({}): {message}", status.as_u16()))
                }
            } else {
                None
            }
        })
        .unwrap_or_else(|| {
            let fallback: String = String::from_utf8_lossy(body)
                .trim()
                .chars()
                .take(400)
                .collect();
            if status == http::StatusCode::NOT_FOUND
                && (fallback.is_empty() || fallback.eq_ignore_ascii_case("404 page not found"))
            {
                return "Error from server (NotFound): the server could not find the requested resource"
                    .into();
            }
            let mapped = match status {
                http::StatusCode::NOT_FOUND => Some("NotFound"),
                http::StatusCode::FORBIDDEN => Some("Forbidden"),
                http::StatusCode::UNAUTHORIZED => Some("Unauthorized"),
                http::StatusCode::GONE => Some("Expired"),
                http::StatusCode::SERVICE_UNAVAILABLE => Some("ServiceUnavailable"),
                _ => None,
            };
            if let Some(reason) = mapped {
                if fallback.is_empty() {
                    format!("Error from server ({reason}): {status}")
                } else {
                    format!("Error from server ({reason}): {fallback}")
                }
            } else if fallback.is_empty() {
                format!("Error from server ({status})")
            } else {
                format!("Error from server ({}): {fallback}", status.as_u16())
            }
        });
    msg.chars().take(600).collect()
}

/// Fast-path unary raw GET over pooled `kube::Client`.
/// Returns `Err(())` only on client-init/transport failures so callers can transparently fall back to `kubectl`.
pub(super) async fn raw_get(
    scope: &Scope,
    config_os: Option<&OsStr>,
    path: &str,
    limit: usize,
    fingerprint: Option<u64>,
) -> Result<RawGetResult, ()> {
    raw_get_with_accept(scope, config_os, path, None, limit, fingerprint).await
}

pub(super) async fn raw_get_with_accept(
    scope: &Scope,
    config_os: Option<&OsStr>,
    path: &str,
    accept: Option<&str>,
    limit: usize,
    fingerprint: Option<u64>,
) -> Result<RawGetResult, ()> {
    if !is_auto_mode() {
        return Err(());
    }
    let fp = match fingerprint {
        Some(v) => v,
        None => scope.config_fingerprint().map_err(|_| ())?,
    };
    let (key, client) = get_or_build_client(scope, config_os, fp)
        .await
        .map_err(|_| ())?;

    let accept_header = accept.unwrap_or("application/json, text/plain, */*");
    let req = Request::get(path)
        .header(http::header::ACCEPT, accept_header)
        .body(Body::empty())
        .map_err(|_| ())?;

    let resp = match tokio::time::timeout(Duration::from_secs(14), client.send(req)).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            set_last_fallback_reason(format!("kube-rs GET 传输失败：{e}"));
            evict_key(&key);
            return Err(());
        }
        Err(_) => {
            set_last_fallback_reason("kube-rs GET 请求超时（14s）");
            // Keep healthy HTTP/2 pool and cached exec auth tokens intact on transient slow responses.
            return Err(());
        }
    };

    let status = resp.status();
    if status == http::StatusCode::UNAUTHORIZED {
        set_last_fallback_reason("kube-rs 凭证过期（401）");
        evict_key(&key);
        return Err(());
    }
    let mut body = resp.into_body();
    let mut out = Vec::new();
    let read_res = tokio::time::timeout(Duration::from_secs(12), async {
        while let Some(frame_res) = body.frame().await {
            let Ok(frame) = frame_res else {
                return Err(false);
            };
            if let Some(chunk) = frame.data_ref() {
                if out.len() + chunk.len() > limit {
                    return Err(true);
                }
                out.extend_from_slice(chunk);
            }
        }
        Ok(())
    })
    .await;
    match read_res {
        Ok(Ok(())) => {}
        Ok(Err(true)) => {
            return Ok(RawGetResult::ApiError(
                "Kubernetes API 返回数据超出单次读取上限。".into(),
            ));
        }
        Ok(Err(false)) | Err(_) => {
            evict_key(&key);
            return Err(());
        }
    }

    NATIVE_REQUESTS.fetch_add(1, Ordering::Relaxed);
    if status.is_success() {
        Ok(RawGetResult::Bytes(out))
    } else {
        Ok(RawGetResult::ApiError(format_api_error(status, &out)))
    }
}

#[allow(clippy::too_many_arguments)]
async fn raw_mutate_bytes(
    method: Method,
    content_type: Option<&str>,
    scope: &Scope,
    config_os: Option<&OsStr>,
    path: &str,
    body: Option<&[u8]>,
    limit: usize,
    fingerprint: Option<u64>,
) -> Result<Vec<u8>, RawRequestError> {
    if !is_auto_mode() {
        return Err(RawRequestError::Fallback(
            "已配置为回退 kubectl CLI 模式".into(),
        ));
    }
    let fp = match fingerprint {
        Some(v) => v,
        None => scope
            .config_fingerprint()
            .map_err(RawRequestError::Fallback)?,
    };
    let (key, client) = get_or_build_client(scope, config_os, fp)
        .await
        .map_err(RawRequestError::Fallback)?;

    let mut builder = Request::builder()
        .method(method.clone())
        .uri(path)
        .header(http::header::ACCEPT, "application/json, text/plain, */*");
    let req_body = match body {
        Some(bytes) => {
            if let Some(ct) = content_type {
                builder = builder.header(http::header::CONTENT_TYPE, ct);
            }
            Body::from(bytes.to_vec())
        }
        None => Body::empty(),
    };
    let req = builder
        .body(req_body)
        .map_err(|e| RawRequestError::Fallback(format!("构造 {method} 请求失败：{e}")))?;

    let retry_safe = is_retry_safe_mutation_path(path);
    let resp = match tokio::time::timeout(Duration::from_secs(14), client.send(req)).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            evict_key(&key);
            return Err(if retry_safe {
                RawRequestError::Fallback(format!("kube-rs {method} 传输失败：{e}"))
            } else {
                RawRequestError::AmbiguousTransport(format!(
                    "Kubernetes API 写入连接中断（服务端可能已提交变更，未自动回退 kubectl）：{e}"
                ))
            });
        }
        Err(_) => {
            evict_key(&key);
            return Err(if retry_safe {
                RawRequestError::Fallback(format!("kube-rs {method} 超时"))
            } else {
                RawRequestError::AmbiguousTransport(
                    "Kubernetes API 写入请求超时（服务端可能已提交变更，未自动回退 kubectl）。"
                        .into(),
                )
            });
        }
    };

    let status = resp.status();
    if status == http::StatusCode::UNAUTHORIZED {
        evict_key(&key);
        return Err(RawRequestError::Fallback(
            "kube-rs 凭证过期（401），回退 kubectl。".into(),
        ));
    }

    let mut resp_body = resp.into_body();
    let mut out = Vec::new();
    let read_res: Result<Result<(), Option<String>>, _> = tokio::time::timeout(Duration::from_secs(12), async {
        while let Some(frame_res) = resp_body.frame().await {
            let frame = frame_res.map_err(|e| Some(e.to_string()))?;
            if let Some(chunk) = frame.data_ref() {
                if out.len() + chunk.len() > limit {
                    return Err(None);
                }
                out.extend_from_slice(chunk);
            }
        }
        Ok(())
    })
    .await;
    match read_res {
        Ok(Ok(())) => {}
        Ok(Err(None)) => {
            return Err(RawRequestError::ApiError(
                "Kubernetes API 返回数据超出单次读取上限。".into(),
            ));
        }
        Ok(Err(Some(e))) => {
            evict_key(&key);
            return Err(if retry_safe {
                RawRequestError::Fallback(format!("kube-rs {method} 响应读取失败：{e}"))
            } else {
                RawRequestError::AmbiguousTransport(format!(
                    "Kubernetes API 写入响应中断（服务端可能已提交变更，未自动回退 kubectl）：{e}"
                ))
            });
        }
        Err(_) => {
            evict_key(&key);
            return Err(if retry_safe {
                RawRequestError::Fallback(format!("kube-rs {method} 响应读取超时"))
            } else {
                RawRequestError::AmbiguousTransport(
                    "Kubernetes API 写入响应超时（服务端可能已提交变更，未自动回退 kubectl）。"
                        .into(),
                )
            });
        }
    }

    NATIVE_REQUESTS.fetch_add(1, Ordering::Relaxed);
    if status.is_success() {
        Ok(out)
    } else {
        Err(RawRequestError::ApiError(format_api_error(status, &out)))
    }
}

/// Native `kube-rs` JSON PUT mutation over the pooled client.
pub async fn raw_put(scope: &Scope, path: &str, body: &[u8]) -> Result<String, RawRequestError> {
    let bytes = raw_put_bytes(scope, scope.config_os(), path, body, 8 * 1024 * 1024, None).await?;
    String::from_utf8(bytes)
        .map_err(|e| RawRequestError::ApiError(format!("Kubernetes API 返回了无效的 UTF-8：{e}")))
}

pub(super) async fn raw_put_bytes(
    scope: &Scope,
    config_os: Option<&OsStr>,
    path: &str,
    body: &[u8],
    limit: usize,
    fingerprint: Option<u64>,
) -> Result<Vec<u8>, RawRequestError> {
    raw_mutate_bytes(
        Method::PUT,
        Some("application/json"),
        scope,
        config_os,
        path,
        Some(body),
        limit,
        fingerprint,
    )
    .await
}

/// Native `kube-rs` JSON POST (`create`) over the pooled client.
pub(super) async fn raw_post_bytes(
    scope: &Scope,
    config_os: Option<&OsStr>,
    path: &str,
    body: &[u8],
    limit: usize,
    fingerprint: Option<u64>,
) -> Result<Vec<u8>, RawRequestError> {
    raw_mutate_bytes(
        Method::POST,
        Some("application/json"),
        scope,
        config_os,
        path,
        Some(body),
        limit,
        fingerprint,
    )
    .await
}

/// Native `kube-rs` HTTP DELETE (`delete`) over the pooled client (optional `DeleteOptions` JSON body).
pub(super) async fn raw_delete_bytes(
    scope: &Scope,
    config_os: Option<&OsStr>,
    path: &str,
    body: Option<&[u8]>,
    limit: usize,
    fingerprint: Option<u64>,
) -> Result<Vec<u8>, RawRequestError> {
    raw_mutate_bytes(
        Method::DELETE,
        body.map(|_| "application/json"),
        scope,
        config_os,
        path,
        body,
        limit,
        fingerprint,
    )
    .await
}

/// Native `kube-rs` HTTP PATCH (`patch`) over the pooled client.
/// Automatically selects `application/json-patch+json` for RFC 6902 array patches and
/// `application/merge-patch+json` for object merge patches.
pub(super) async fn raw_patch_bytes(
    scope: &Scope,
    config_os: Option<&OsStr>,
    path: &str,
    body: &[u8],
    limit: usize,
    fingerprint: Option<u64>,
) -> Result<Vec<u8>, RawRequestError> {
    let trimmed = body
        .iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace());
    let content_type = if trimmed == Some(b'[') {
        "application/json-patch+json"
    } else {
        "application/merge-patch+json"
    };
    raw_mutate_bytes(
        Method::PATCH,
        Some(content_type),
        scope,
        config_os,
        path,
        Some(body),
        limit,
        fingerprint,
    )
    .await
}

pub(crate) fn parse_k8s_major_minor(
    major_raw: &str,
    minor_raw: &str,
    git_version: &str,
) -> Option<(u32, u32)> {
    let parse_leading = |s: &str| -> Option<u32> {
        let digits: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            None
        } else {
            digits.parse().ok()
        }
    };
    if let (Some(maj), Some(min)) = (parse_leading(major_raw), parse_leading(minor_raw)) {
        return Some((maj, min));
    }
    let trimmed = git_version.trim().trim_start_matches('v');
    let mut parts = trimmed.split('.');
    let maj = parse_leading(parts.next()?)?;
    let min = parse_leading(parts.next()?)?;
    Some((maj, min))
}

fn supports_ws_exec(major: u32, minor: u32) -> bool {
    major > 1 || (major == 1 && minor >= MIN_WS_EXEC_MINOR)
}

/// Obtain a pooled streaming `kube_client::Client` if the cluster supports Kubernetes >= 1.30
/// WebSocket exec/attach.
pub(crate) async fn streaming_client_for_ws(
    scope: &Scope,
    config_os: Option<&OsStr>,
    fingerprint: Option<u64>,
) -> Result<Client, String> {
    if !is_auto_mode() {
        return Err("已配置为回退 kubectl CLI 模式".into());
    }
    let fp = match fingerprint {
        Some(v) => v,
        None => scope.config_fingerprint()?,
    };
    let (key, client) = get_or_build_client(scope, config_os, fp).await?;
    let vkey = VersionKey {
        context: scope.context.clone(),
        connection_id: scope.connection_id.clone(),
        config_fingerprint: fp,
    };
    let cached = versions().lock().ok().and_then(|g| {
        g.get(&vkey)
            .filter(|v| v.fetched_at.elapsed() < VERSION_CACHE_TTL)
            .map(|v| (v.major, v.minor))
    });
    let (major, minor) = match cached {
        Some(ver) => ver,
        None => {
            let info = match tokio::time::timeout(
                Duration::from_secs(5),
                client.apiserver_version(),
            )
            .await
            {
                Ok(Ok(info)) => info,
                Ok(Err(e)) => {
                    evict_key(&key);
                    return Err(format!("获取集群版本失败，回退 kubectl：{e}"));
                }
                Err(_) => {
                    evict_key(&key);
                    return Err("获取集群版本超时，回退 kubectl。".into());
                }
            };
            let Some(ver) =
                parse_k8s_major_minor(&info.major, &info.minor, &info.git_version)
            else {
                return Err("无法解析集群版本，回退 kubectl。".into());
            };
            if let Ok(mut guard) = versions().lock() {
                if guard.len() >= MAX_CACHED_VERSIONS {
                    if let Some(oldest) = guard
                        .iter()
                        .min_by_key(|(_, v)| v.fetched_at)
                        .map(|(k, _)| k.clone())
                    {
                        guard.remove(&oldest);
                    }
                }
                guard.insert(
                    vkey,
                    CachedVersion {
                        major: ver.0,
                        minor: ver.1,
                        fetched_at: Instant::now(),
                    },
                );
            }
            ver
        }
    };
    if !supports_ws_exec(major, minor) {
        return Err(format!(
            "集群版本 v{major}.{minor} 低于 1.30，回退 kubectl SPDY。"
        ));
    }
    Ok(client)
}

/// Open a streaming HTTP GET response (Watch / Log Follow) over pooled `kube::Client`.
pub(super) async fn open_stream(
    scope: &Scope,
    config_os: Option<&OsStr>,
    path: &str,
    fingerprint: Option<u64>,
) -> Result<http::Response<Body>, String> {
    if !is_auto_mode() {
        return Err("已配置为回退 kubectl CLI 模式".into());
    }
    let fp = match fingerprint {
        Some(v) => v,
        None => scope.config_fingerprint()?,
    };
    let (key, client) = get_or_build_client(scope, config_os, fp).await?;
    let req = Request::get(path)
        .header(http::header::ACCEPT, "application/json, text/plain, */*")
        .body(Body::empty())
        .map_err(|e| format!("构造请求失败：{e}"))?;
    let resp = match tokio::time::timeout(Duration::from_secs(15), client.send(req)).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            evict_key(&key);
            return Err(format!("kube-rs 打开流失败：{e}"));
        }
        Err(_) => {
            evict_key(&key);
            return Err("kube-rs 连接流超时".to_string());
        }
    };
    if resp.status() == http::StatusCode::UNAUTHORIZED {
        evict_key(&key);
        return Err("kube-rs 凭证过期（401），回退 kubectl。".into());
    }
    NATIVE_REQUESTS.fetch_add(1, Ordering::Relaxed);
    Ok(resp)
}

#[tauri::command]
pub fn kube_backend_mode_get() -> KubeBackendStatus {
    status_snapshot()
}

#[tauri::command]
pub fn kube_backend_mode_set(
    state: State<'_, Mutex<Store>>,
    mode: String,
) -> Result<KubeBackendStatus, String> {
    let parsed = KubeBackendMode::parse(&mode)?;
    let store = state.lock().map_err(|e| e.to_string())?;
    store.setting_set(BACKEND_MODE_SETTING_KEY, parsed.as_str())?;
    set_mode_in_memory(parsed);
    Ok(status_snapshot())
}
