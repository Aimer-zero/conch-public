//! Explicit 3-state Kubernetes ClusterConnection state machine (`Offline`,
//! `AccessDenied`, `AccessGranted`) with step-by-step progress events,
//! SelfSubjectAccessReview pre-flight RBAC capability probing, and heartbeat checks.

use super::{aks, json, text, Scope};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, State};

const VERSION_LIMIT: usize = 64 * 1024;
const SSAR_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionPhase {
    Offline,
    AccessDenied,
    AccessGranted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStep {
    pub id: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClusterCapabilitySnapshot {
    pub can_list_pods: bool,
    pub can_list_nodes: bool,
    pub can_list_namespaces: bool,
    pub can_list_secrets: bool,
    pub can_create_exec: bool,
    pub can_list_vuln_reports: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClusterConnectionState {
    pub key: String,
    pub context: String,
    pub phase: ConnectionPhase,
    pub steps: Vec<ConnectionStep>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub k8s_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    pub capabilities: ClusterCapabilitySnapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    pub checked_at_ms: u64,
}

#[derive(Clone, Default)]
pub struct ClusterConnections {
    states: Arc<Mutex<HashMap<String, ClusterConnectionState>>>,
}

impl ClusterConnections {
    fn store(&self, state: &ClusterConnectionState) {
        if let Ok(mut guard) = self.states.lock() {
            if guard.len() >= 128 && !guard.contains_key(&state.key) {
                guard.clear();
            }
            guard.insert(state.key.clone(), state.clone());
        }
    }

    pub fn get(&self, key: &str) -> Option<ClusterConnectionState> {
        self.states.lock().ok()?.get(key).cloned()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn scope_key(scope: &Scope) -> String {
    format!(
        "{}::{}::{}::{}",
        scope.connection_id.as_deref().unwrap_or(""),
        scope.profile.as_deref().unwrap_or(""),
        scope.context,
        scope.namespace
    )
}

/// Strictly classify a Kubernetes API error into `AccessDenied` (401/403/auth) vs
/// `Offline` (network refused, DNS, TLS, timeout).
pub fn classify_connection_error(err: &str) -> (ConnectionPhase, &'static str) {
    let lower = err.to_ascii_lowercase();
    if lower.contains("401")
        || lower.contains("403")
        || lower.contains("unauthorized")
        || lower.contains("forbidden")
        || lower.contains("must be logged in")
        || lower.contains("exec credential")
        || lower.contains("token has expired")
        || lower.contains("invalid bearer token")
        || lower.contains("sso")
        || lower.contains("login")
    {
        return (ConnectionPhase::AccessDenied, "auth");
    }
    if lower.contains("timeout") || lower.contains("timed out") || lower.contains("超时") {
        return (ConnectionPhase::Offline, "timeout");
    }
    if lower.contains("certificate") || lower.contains("tls") || lower.contains("x509") {
        return (ConnectionPhase::Offline, "tls");
    }
    if lower.contains("connection refused") || lower.contains("dns") || lower.contains("no such host") {
        return (ConnectionPhase::Offline, "network");
    }
    (ConnectionPhase::Offline, "unreachable")
}

pub fn ssar_request_body(
    group: &str,
    resource: &str,
    subresource: Option<&str>,
    verb: &str,
    namespace: &str,
) -> Vec<u8> {
    let mut attrs = serde_json::Map::new();
    attrs.insert("group".into(), json!(group));
    attrs.insert("resource".into(), json!(resource));
    attrs.insert("verb".into(), json!(verb));
    if let Some(sub) = subresource {
        attrs.insert("subresource".into(), json!(sub));
    }
    if !namespace.is_empty() {
        attrs.insert("namespace".into(), json!(namespace));
    }
    json!({
        "apiVersion": "authorization.k8s.io/v1",
        "kind": "SelfSubjectAccessReview",
        "spec": { "resourceAttributes": attrs }
    })
    .to_string()
    .into_bytes()
}

pub fn parse_ssar_allowed(raw: &[u8]) -> bool {
    json(raw)
        .ok()
        .and_then(|v| v["status"]["allowed"].as_bool())
        .unwrap_or(false)
}

async fn check_ssar(
    scope: &Scope,
    fingerprint: Option<u64>,
    group: &str,
    resource: &str,
    subresource: Option<&str>,
    verb: &str,
    namespace: &str,
) -> bool {
    let body = ssar_request_body(group, resource, subresource, verb, namespace);
    match scope
        .raw_request(
            "create",
            "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
            SSAR_LIMIT,
            Some(&body),
            fingerprint,
        )
        .await
    {
        Ok(bytes) => parse_ssar_allowed(&bytes),
        Err(_) => false,
    }
}

fn emit_state(
    app: &AppHandle,
    store: &ClusterConnections,
    state: &ClusterConnectionState,
) {
    store.store(state);
    let _ = app.emit("kube-connection-update", state);
}

const PROBE_CACHE_TTL_MS: u64 = 60_000;

#[tauri::command]
pub async fn kube_connection_probe(
    scope: Scope,
    profiles: State<'_, aks::Profiles>,
    connections: State<'_, ClusterConnections>,
    app: AppHandle,
    force: Option<bool>,
) -> Result<ClusterConnectionState, String> {
    let key = scope_key(&scope);
    if !force.unwrap_or(false) {
        if let Some(prev) = connections.get(&key) {
            if prev.phase == ConnectionPhase::AccessGranted
                && now_ms().saturating_sub(prev.checked_at_ms) < PROBE_CACHE_TTL_MS
            {
                emit_state(&app, &connections, &prev);
                return Ok(prev);
            }
        }
    }
    let mut state = ClusterConnectionState {
        key: key.clone(),
        context: scope.context.clone(),
        phase: ConnectionPhase::Offline,
        steps: vec![
            ConnectionStep { id: "config".into(), status: "running".into(), detail: None },
            ConnectionStep { id: "version".into(), status: "pending".into(), detail: None },
            ConnectionStep { id: "rbac".into(), status: "pending".into(), detail: None },
            ConnectionStep { id: "ready".into(), status: "pending".into(), detail: None },
        ],
        k8s_version: None,
        latency_ms: None,
        capabilities: ClusterCapabilitySnapshot::default(),
        error: None,
        error_kind: None,
        checked_at_ms: now_ms(),
    };
    emit_state(&app, &connections, &state);

    // Step 1: Validate kubeconfig binding & fingerprint
    let bound = match scope.bind(&profiles) {
        Ok(b) => b,
        Err(err) => {
            let (phase, kind) = classify_connection_error(&err);
            state.phase = phase;
            state.steps[0].status = "error".into();
            state.steps[0].detail = Some(err.clone());
            state.error = Some(err);
            state.error_kind = Some(kind.into());
            state.checked_at_ms = now_ms();
            emit_state(&app, &connections, &state);
            return Ok(state);
        }
    };
    let fingerprint = match bound.tool_config().await {
        Ok(fp) => fp,
        Err(err) => {
            let (phase, kind) = classify_connection_error(&err);
            state.phase = phase;
            state.steps[0].status = "error".into();
            state.steps[0].detail = Some(err.clone());
            state.error = Some(err);
            state.error_kind = Some(kind.into());
            state.checked_at_ms = now_ms();
            emit_state(&app, &connections, &state);
            return Ok(state);
        }
    };
    state.steps[0].status = "done".into();
    state.steps[1].status = "running".into();
    state.checked_at_ms = now_ms();
    emit_state(&app, &connections, &state);

    // Step 2: Probe /version and measure RTT
    let started = Instant::now();
    let version_res = bound.raw_api("/version", VERSION_LIMIT, None, fingerprint).await;
    let latency = started.elapsed().as_millis() as u64;
    match version_res {
        Ok(bytes) => {
            let parsed = json(&bytes).ok();
            let git_ver = parsed
                .as_ref()
                .map(|v| text(&v["gitVersion"]).to_string())
                .filter(|s| !s.is_empty());
            state.k8s_version = git_ver.clone();
            state.latency_ms = Some(latency);
            state.steps[1].status = "done".into();
            state.steps[1].detail = git_ver;
        }
        Err(err) => {
            let (phase, kind) = classify_connection_error(&err);
            state.phase = phase;
            state.latency_ms = Some(latency);
            state.steps[1].status = "error".into();
            state.steps[1].detail = Some(err.clone());
            state.error = Some(err);
            state.error_kind = Some(kind.into());
            state.checked_at_ms = now_ms();
            emit_state(&app, &connections, &state);
            return Ok(state);
        }
    }

    // Step 3: Parallel SelfSubjectAccessReview pre-flight capability snapshot
    state.steps[2].status = "running".into();
    state.checked_at_ms = now_ms();
    emit_state(&app, &connections, &state);

    let ns = bound.namespace.as_str();
    let (pods, nodes, namespaces, secrets, exec, vulns) = tokio::join!(
        check_ssar(&bound, fingerprint, "", "pods", None, "list", ns),
        check_ssar(&bound, fingerprint, "", "nodes", None, "list", ""),
        check_ssar(&bound, fingerprint, "", "namespaces", None, "list", ""),
        check_ssar(&bound, fingerprint, "", "secrets", None, "list", ns),
        check_ssar(&bound, fingerprint, "", "pods", Some("exec"), "create", ns),
        check_ssar(
            &bound,
            fingerprint,
            "aquasecurity.github.io",
            "vulnerabilityreports",
            None,
            "list",
            ns
        ),
    );
    state.capabilities = ClusterCapabilitySnapshot {
        can_list_pods: pods,
        can_list_nodes: nodes,
        can_list_namespaces: namespaces,
        can_list_secrets: secrets,
        can_create_exec: exec,
        can_list_vuln_reports: vulns,
    };
    state.steps[2].status = "done".into();

    // If neither pods nor namespaces nor nodes can be listed, treat as AccessDenied even if /version was open.
    if !pods && !nodes && !namespaces {
        state.phase = ConnectionPhase::AccessDenied;
        state.steps[3].status = "error".into();
        state.error = Some("当前凭据通过了 /version 探测，但缺少列出 Pods/Nodes/Namespaces 的 RBAC 权限。".into());
        state.error_kind = Some("rbac".into());
    } else {
        state.phase = ConnectionPhase::AccessGranted;
        state.steps[3].status = "done".into();
    }
    state.checked_at_ms = now_ms();
    emit_state(&app, &connections, &state);
    Ok(state)
}

#[tauri::command]
pub async fn kube_connection_heartbeat(
    scope: Scope,
    profiles: State<'_, aks::Profiles>,
    connections: State<'_, ClusterConnections>,
    app: AppHandle,
) -> Result<ClusterConnectionState, String> {
    let key = scope_key(&scope);
    let prior = connections.get(&key);
    let context_name = scope.context.clone();
    let bound = scope.bind(&profiles)?;
    let fingerprint = bound.tool_config().await?;
    let started = Instant::now();
    let version_res = bound.raw_api("/version", VERSION_LIMIT, None, fingerprint).await;
    let latency = started.elapsed().as_millis() as u64;
    let state = match version_res {
        Ok(bytes) => {
            let git_ver = json(&bytes)
                .ok()
                .map(|v| text(&v["gitVersion"]).to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| prior.as_ref().and_then(|p| p.k8s_version.clone()));
            ClusterConnectionState {
                key,
                context: context_name,
                phase: prior
                    .as_ref()
                    .filter(|p| p.phase == ConnectionPhase::AccessDenied)
                    .map_or(ConnectionPhase::AccessGranted, |p| p.phase),
                steps: prior.as_ref().map_or_else(Vec::new, |p| p.steps.clone()),
                k8s_version: git_ver,
                latency_ms: Some(latency),
                capabilities: prior
                    .as_ref()
                    .map_or_else(ClusterCapabilitySnapshot::default, |p| p.capabilities.clone()),
                error: None,
                error_kind: None,
                checked_at_ms: now_ms(),
            }
        }
        Err(err) => {
            let (phase, kind) = classify_connection_error(&err);
            ClusterConnectionState {
                key,
                context: context_name,
                phase,
                steps: prior.as_ref().map_or_else(Vec::new, |p| p.steps.clone()),
                k8s_version: prior.as_ref().and_then(|p| p.k8s_version.clone()),
                latency_ms: Some(latency),
                capabilities: prior
                    .as_ref()
                    .map_or_else(ClusterCapabilitySnapshot::default, |p| p.capabilities.clone()),
                error: Some(err),
                error_kind: Some(kind.into()),
                checked_at_ms: now_ms(),
            }
        }
    };
    emit_state(&app, &connections, &state);
    Ok(state)
}
