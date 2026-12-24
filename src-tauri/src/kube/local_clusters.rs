use super::run_cli;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const LOCAL_DEV_CACHE_TTL: Duration = Duration::from_secs(60);
static LOCAL_DEV_CACHE: OnceLock<Mutex<Option<(Instant, LocalDevOverview)>>> = OnceLock::new();

fn local_dev_cache() -> &'static Mutex<Option<(Instant, LocalDevOverview)>> {
    LOCAL_DEV_CACHE.get_or_init(|| Mutex::new(None))
}

fn invalidate_local_dev_cache() {
    if let Ok(mut guard) = local_dev_cache().lock() {
        *guard = None;
    }
}

fn binary_in_path(bin: &str) -> bool {
    let Some(path_os) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_os) {
        let full = dir.join(bin);
        if full.is_file() {
            return true;
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{bin}.exe"));
            if exe.is_file() {
                return true;
            }
        }
    }
    // Also check common macOS Homebrew / OrbStack locations when launched from Finder.
    #[cfg(target_os = "macos")]
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/Applications/OrbStack.app/Contents/MacOS/bin"] {
        if std::path::Path::new(extra).join(bin).is_file() {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalDevCluster {
    pub name: String,
    pub provider: String,
    pub status: String,
    pub k8s_version: String,
    pub nodes: usize,
    pub kube_context: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalDevProviderInfo {
    pub id: String,
    pub label: String,
    pub available: bool,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalDevOverview {
    pub providers: Vec<LocalDevProviderInfo>,
    pub clusters: Vec<LocalDevCluster>,
}

pub fn validate_local_cluster_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 63 {
        return Err("集群名称长度需在 1-63 个字符之间。".into());
    }
    let bytes = name.as_bytes();
    let valid_edge = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if !valid_edge(bytes[0]) || !valid_edge(bytes[bytes.len() - 1]) {
        return Err("集群名称必须以小写字母或数字开头和结尾。".into());
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    {
        return Err("集群名称仅允许包含小写字母、数字和短横线 (-)。".into());
    }
    Ok(name.to_string())
}

pub fn validate_k8s_version(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let normalized = if trimmed.starts_with('v') {
        trimmed.to_string()
    } else {
        format!("v{trimmed}")
    };
    let parts: Vec<&str> = normalized[1..].split('.').collect();
    if parts.len() != 3 || !parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
        return Err("Kubernetes 版本号格式需为 v1.X.Y（例如 v1.31.2）。".into());
    }
    Ok(normalized)
}

fn first_line(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub fn parse_kind_clusters(raw: &str) -> Vec<LocalDevCluster> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("No kind clusters"))
        .filter(|line| validate_local_cluster_name(line).is_ok())
        .map(|name| LocalDevCluster {
            name: name.to_string(),
            provider: "kind".into(),
            status: "running".into(),
            k8s_version: String::new(),
            nodes: 1,
            kube_context: format!("kind-{name}"),
        })
        .collect()
}

pub fn parse_k3d_clusters_json(raw: &str) -> Vec<LocalDevCluster> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(name) = item.get("name").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let servers_running = item.get("serversRunning").and_then(Value::as_u64).unwrap_or(0);
        let servers_count = item.get("serversCount").and_then(Value::as_u64).unwrap_or(0);
        let agents_count = item.get("agentsCount").and_then(Value::as_u64).unwrap_or(0);
        let nodes = item
            .get("nodes")
            .and_then(Value::as_array)
            .map(|arr| arr.len())
            .unwrap_or((servers_count + agents_count) as usize)
            .max(1);
        let k8s_version = item
            .get("nodes")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .filter_map(|n| n.get("image").and_then(Value::as_str))
                    .find_map(|img| img.split(':').nth(1))
                    .map(|tag| tag.split('-').next().unwrap_or(tag).to_string())
            })
            .unwrap_or_default();
        out.push(LocalDevCluster {
            name: name.to_string(),
            provider: "k3d".into(),
            status: if servers_running > 0 { "running" } else { "stopped" }.into(),
            k8s_version,
            nodes,
            kube_context: format!("k3d-{name}"),
        });
    }
    out
}

pub fn parse_minikube_profiles_json(raw: &str) -> Vec<LocalDevCluster> {
    let Ok(doc) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(valid) = doc.get("valid").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in valid {
        let Some(name) = entry.get("Name").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let raw_status = entry
            .get("Status")
            .and_then(Value::as_str)
            .unwrap_or("Stopped")
            .to_ascii_lowercase();
        let status = if raw_status.contains("running") || raw_status == "ok" {
            "running"
        } else if raw_status.contains("stop") || raw_status.contains("pause") {
            "stopped"
        } else {
            "unknown"
        };
        let k8s_version = entry
            .pointer("/Config/KubernetesConfig/KubernetesVersion")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let nodes = entry
            .pointer("/Config/Nodes")
            .and_then(Value::as_array)
            .map(|a| a.len())
            .unwrap_or(1)
            .max(1);
        out.push(LocalDevCluster {
            name: name.to_string(),
            provider: "minikube".into(),
            status: status.into(),
            k8s_version,
            nodes,
            kube_context: name.to_string(),
        });
    }
    out
}

pub fn parse_orbstack_status(raw: &str) -> Option<LocalDevCluster> {
    let lower = raw.to_ascii_lowercase();
    if lower.trim().is_empty() {
        return None;
    }
    let status = if lower.contains("running") {
        "running"
    } else if lower.contains("stopped") {
        "stopped"
    } else {
        "unknown"
    };
    Some(LocalDevCluster {
        name: "orbstack".into(),
        provider: "orbstack".into(),
        status: status.into(),
        k8s_version: String::new(),
        nodes: 1,
        kube_context: "orbstack".into(),
    })
}

pub fn parse_colima_profiles_json(raw: &str) -> Vec<LocalDevCluster> {
    let mut objects = Vec::new();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed) {
        objects = arr;
    } else {
        for line in trimmed.lines() {
            if let Ok(obj) = serde_json::from_str::<Value>(line.trim()) {
                if obj.is_object() {
                    objects.push(obj);
                }
            }
        }
    }
    let mut out = Vec::new();
    for obj in objects {
        let Some(name) = obj.get("name").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let has_k8s = obj
            .get("kubernetes")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || obj
                .get("runtime")
                .and_then(Value::as_str)
                .is_some_and(|r| r.to_ascii_lowercase().contains("k"));
        if !has_k8s {
            continue;
        }
        let raw_status = obj
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let status = if raw_status.contains("running") {
            "running"
        } else if raw_status.contains("stopped") {
            "stopped"
        } else {
            "unknown"
        };
        let kube_context = if name == "default" {
            "colima".to_string()
        } else {
            format!("colima-{name}")
        };
        out.push(LocalDevCluster {
            name: name.to_string(),
            provider: "colima".into(),
            status: status.into(),
            k8s_version: String::new(),
            nodes: 1,
            kube_context,
        });
    }
    out
}

async fn probe_kind() -> (LocalDevProviderInfo, Vec<LocalDevCluster>) {
    if !binary_in_path("kind") {
        return (
            LocalDevProviderInfo {
                id: "kind".into(),
                label: "kind".into(),
                available: false,
                version: String::new(),
            },
            Vec::new(),
        );
    }
    let ver = run_cli("kind", &["version"], 16 * 1024, 4, None).await;
    let Ok(ver_bytes) = ver else {
        return (
            LocalDevProviderInfo {
                id: "kind".into(),
                label: "kind".into(),
                available: false,
                version: String::new(),
            },
            Vec::new(),
        );
    };
    let list_raw = run_cli("kind", &["get", "clusters"], 64 * 1024, 5, None)
        .await
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let clusters = parse_kind_clusters(&list_raw);
    (
        LocalDevProviderInfo {
            id: "kind".into(),
            label: "kind".into(),
            available: true,
            version: first_line(&ver_bytes),
        },
        clusters,
    )
}

async fn probe_k3d() -> (LocalDevProviderInfo, Vec<LocalDevCluster>) {
    if !binary_in_path("k3d") {
        return (
            LocalDevProviderInfo {
                id: "k3d".into(),
                label: "k3d".into(),
                available: false,
                version: String::new(),
            },
            Vec::new(),
        );
    }
    let ver = run_cli("k3d", &["version"], 16 * 1024, 4, None).await;
    let Ok(ver_bytes) = ver else {
        return (
            LocalDevProviderInfo {
                id: "k3d".into(),
                label: "k3d".into(),
                available: false,
                version: String::new(),
            },
            Vec::new(),
        );
    };
    let list_raw = run_cli("k3d", &["cluster", "list", "-o", "json"], 128 * 1024, 5, None)
        .await
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let clusters = parse_k3d_clusters_json(&list_raw);
    (
        LocalDevProviderInfo {
            id: "k3d".into(),
            label: "k3d".into(),
            available: true,
            version: first_line(&ver_bytes),
        },
        clusters,
    )
}

async fn probe_minikube() -> (LocalDevProviderInfo, Vec<LocalDevCluster>) {
    if !binary_in_path("minikube") {
        return (
            LocalDevProviderInfo {
                id: "minikube".into(),
                label: "minikube".into(),
                available: false,
                version: String::new(),
            },
            Vec::new(),
        );
    }
    let ver = run_cli("minikube", &["version", "--short"], 16 * 1024, 4, None).await;
    let Ok(ver_bytes) = ver else {
        return (
            LocalDevProviderInfo {
                id: "minikube".into(),
                label: "minikube".into(),
                available: false,
                version: String::new(),
            },
            Vec::new(),
        );
    };
    let list_raw = run_cli("minikube", &["profile", "list", "-o", "json"], 128 * 1024, 6, None)
        .await
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let clusters = parse_minikube_profiles_json(&list_raw);
    (
        LocalDevProviderInfo {
            id: "minikube".into(),
            label: "minikube".into(),
            available: true,
            version: first_line(&ver_bytes),
        },
        clusters,
    )
}

async fn probe_orbstack() -> (LocalDevProviderInfo, Vec<LocalDevCluster>) {
    if !binary_in_path("orbctl") {
        return (
            LocalDevProviderInfo {
                id: "orbstack".into(),
                label: "OrbStack".into(),
                available: false,
                version: String::new(),
            },
            Vec::new(),
        );
    }
    let ver = run_cli("orbctl", &["version"], 16 * 1024, 4, None).await;
    let Ok(ver_bytes) = ver else {
        return (
            LocalDevProviderInfo {
                id: "orbstack".into(),
                label: "OrbStack".into(),
                available: false,
                version: String::new(),
            },
            Vec::new(),
        );
    };
    let status_raw = run_cli("orbctl", &["status"], 16 * 1024, 4, None)
        .await
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let clusters = parse_orbstack_status(&status_raw).into_iter().collect();
    (
        LocalDevProviderInfo {
            id: "orbstack".into(),
            label: "OrbStack".into(),
            available: true,
            version: first_line(&ver_bytes),
        },
        clusters,
    )
}

async fn probe_colima() -> (LocalDevProviderInfo, Vec<LocalDevCluster>) {
    if !binary_in_path("colima") {
        return (
            LocalDevProviderInfo {
                id: "colima".into(),
                label: "Colima".into(),
                available: false,
                version: String::new(),
            },
            Vec::new(),
        );
    }
    let ver = run_cli("colima", &["version"], 16 * 1024, 4, None).await;
    let Ok(ver_bytes) = ver else {
        return (
            LocalDevProviderInfo {
                id: "colima".into(),
                label: "Colima".into(),
                available: false,
                version: String::new(),
            },
            Vec::new(),
        );
    };
    let list_raw = run_cli("colima", &["list", "--json"], 64 * 1024, 5, None)
        .await
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let clusters = parse_colima_profiles_json(&list_raw);
    (
        LocalDevProviderInfo {
            id: "colima".into(),
            label: "Colima".into(),
            available: true,
            version: first_line(&ver_bytes),
        },
        clusters,
    )
}

#[tauri::command]
pub async fn kube_local_dev_list(force: Option<bool>) -> Result<LocalDevOverview, String> {
    if !force.unwrap_or(false) {
        if let Ok(guard) = local_dev_cache().lock() {
            if let Some((ts, cached)) = guard.as_ref() {
                if ts.elapsed() < LOCAL_DEV_CACHE_TTL {
                    return Ok(cached.clone());
                }
            }
        }
    }
    let (kind, k3d, minikube, orbstack, colima) = tokio::join!(
        probe_kind(),
        probe_k3d(),
        probe_minikube(),
        probe_orbstack(),
        probe_colima(),
    );
    let mut providers = Vec::with_capacity(5);
    let mut clusters = Vec::new();
    for (p, cs) in [kind, k3d, minikube, orbstack, colima] {
        providers.push(p);
        clusters.extend(cs);
    }
    let overview = LocalDevOverview { providers, clusters };
    if let Ok(mut guard) = local_dev_cache().lock() {
        *guard = Some((Instant::now(), overview.clone()));
    }
    Ok(overview)
}

#[tauri::command]
pub async fn kube_local_dev_action(
    provider: String,
    name: String,
    action: String,
) -> Result<String, String> {
    let prov = provider.trim().to_ascii_lowercase();
    let act = action.trim().to_ascii_lowercase();
    if !matches!(act.as_str(), "start" | "stop" | "delete") {
        return Err("不支持的本地集群操作（仅支持 start / stop / delete）。".into());
    }
    let clean_name = validate_local_cluster_name(&name)?;

    let out = match (prov.as_str(), act.as_str()) {
        ("kind", "delete") => {
            run_cli("kind", &["delete", "cluster", "--name", &clean_name], 128 * 1024, 90, None).await?
        }
        ("kind", "start" | "stop") => {
            let filter = format!("label=io.x-k8s.kind.cluster={clean_name}");
            let containers = run_cli(
                "docker",
                &["ps", "-a", "--filter", &filter, "--format", "{{.Names}}"],
                64 * 1024,
                15,
                None,
            )
            .await?;
            let names: Vec<String> = String::from_utf8_lossy(&containers)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            if names.is_empty() {
                return Err(format!("未找到 kind 集群 {clean_name} 对应的容器节点。"));
            }
            let mut args: Vec<&str> = Vec::with_capacity(names.len() + 1);
            args.push(act.as_str());
            for n in &names {
                args.push(n.as_str());
            }
            run_cli("docker", &args, 128 * 1024, 90, None).await?
        }
        ("k3d", "start") => {
            run_cli("k3d", &["cluster", "start", &clean_name], 128 * 1024, 120, None).await?
        }
        ("k3d", "stop") => {
            run_cli("k3d", &["cluster", "stop", &clean_name], 128 * 1024, 120, None).await?
        }
        ("k3d", "delete") => {
            run_cli("k3d", &["cluster", "delete", &clean_name], 128 * 1024, 120, None).await?
        }
        ("minikube", "start") => {
            run_cli("minikube", &["start", "-p", &clean_name], 256 * 1024, 180, None).await?
        }
        ("minikube", "stop") => {
            run_cli("minikube", &["stop", "-p", &clean_name], 128 * 1024, 120, None).await?
        }
        ("minikube", "delete") => {
            run_cli("minikube", &["delete", "-p", &clean_name], 128 * 1024, 120, None).await?
        }
        ("orbstack", "start") => {
            run_cli("orbctl", &["start", "k8s"], 128 * 1024, 90, None).await?
        }
        ("orbstack", "stop") => {
            run_cli("orbctl", &["stop", "k8s"], 128 * 1024, 90, None).await?
        }
        ("orbstack", "delete") => {
            run_cli("orbctl", &["delete", "k8s"], 128 * 1024, 90, None).await?
        }
        ("colima", "start") => {
            run_cli("colima", &["start", "--profile", &clean_name, "--kubernetes"], 256 * 1024, 180, None).await?
        }
        ("colima", "stop") => {
            run_cli("colima", &["stop", "--profile", &clean_name], 128 * 1024, 120, None).await?
        }
        ("colima", "delete") => {
            run_cli("colima", &["delete", "--profile", &clean_name, "--force"], 128 * 1024, 120, None).await?
        }
        _ => return Err(format!("不支持的本地集群引擎：{provider}")),
    };
    invalidate_local_dev_cache();
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

#[tauri::command]
pub async fn kube_local_dev_create(
    provider: String,
    name: String,
    k8s_version: Option<String>,
) -> Result<String, String> {
    let prov = provider.trim().to_ascii_lowercase();
    let clean_name = validate_local_cluster_name(&name)?;
    let ver = match k8s_version.as_deref() {
        Some(v) if !v.trim().is_empty() => Some(validate_k8s_version(v)?),
        _ => None,
    };

    let out = match prov.as_str() {
        "kind" => {
            let image = ver.as_deref().map(|v| format!("kindest/node:{v}"));
            let mut args = vec!["create", "cluster", "--name", clean_name.as_str()];
            if let Some(ref img) = image {
                args.extend(["--image", img.as_str()]);
            }
            run_cli("kind", &args, 256 * 1024, 240, None).await?
        }
        "k3d" => {
            let image = ver.as_deref().map(|v| format!("rancher/k3s:{v}-k3s1"));
            let mut args = vec!["cluster", "create", clean_name.as_str()];
            if let Some(ref img) = image {
                args.extend(["--image", img.as_str()]);
            }
            run_cli("k3d", &args, 256 * 1024, 240, None).await?
        }
        "minikube" => {
            let flag = ver.as_deref().map(|v| format!("--kubernetes-version={v}"));
            let mut args = vec!["start", "-p", clean_name.as_str()];
            if let Some(ref f) = flag {
                args.push(f.as_str());
            }
            run_cli("minikube", &args, 256 * 1024, 300, None).await?
        }
        "colima" => {
            let mut args = vec!["start", "--profile", clean_name.as_str(), "--kubernetes"];
            if let Some(ref v) = ver {
                args.extend(["--kubernetes-version", v.as_str()]);
            }
            run_cli("colima", &args, 256 * 1024, 300, None).await?
        }
        "orbstack" => run_cli("orbctl", &["start", "k8s"], 128 * 1024, 120, None).await?,
        _ => return Err(format!("不支持创建的本地集群引擎：{provider}")),
    };
    invalidate_local_dev_cache();
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}
