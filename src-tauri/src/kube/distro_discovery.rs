//! Open-Source Kubernetes Distro & China Cloud Cluster Discovery + Safe Kubeconfig Import.
//!
//! Supports CLI-backed discovery without shell interpolation for:
//! - China Cloud Providers: Aliyun ACK (`aliyun`), Tencent TKE (`tccli`), Huawei CCE (`hcloud`)
//! - Open-Source Distros & Local Runtimes: Rancher (`rancher`), OpenShift (`oc`),
//!   Talos Linux (`talosctl`), `kind`, `k3d`, and `minikube`.

use super::{aks::Profiles, local, run_cli};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use tauri::State;

const MAX_CLI_BYTES: usize = 2 * 1024 * 1024;
const CLI_TIMEOUT_SECS: u64 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DistroProvider {
    Ack,
    Tke,
    Cce,
    Rancher,
    Openshift,
    Talos,
    Kind,
    K3d,
    Minikube,
}

impl DistroProvider {
    pub const ALL: [Self; 9] = [
        Self::Ack,
        Self::Tke,
        Self::Cce,
        Self::Rancher,
        Self::Openshift,
        Self::Talos,
        Self::Kind,
        Self::K3d,
        Self::Minikube,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Ack => "ack",
            Self::Tke => "tke",
            Self::Cce => "cce",
            Self::Rancher => "rancher",
            Self::Openshift => "openshift",
            Self::Talos => "talos",
            Self::Kind => "kind",
            Self::K3d => "k3d",
            Self::Minikube => "minikube",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ack => "阿里云 ACK",
            Self::Tke => "腾讯云 TKE",
            Self::Cce => "华为云 CCE",
            Self::Rancher => "Rancher",
            Self::Openshift => "OpenShift (oc)",
            Self::Talos => "Talos Linux",
            Self::Kind => "kind",
            Self::K3d => "k3d",
            Self::Minikube => "minikube",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Ack => "Alibaba Cloud ACK",
            Self::Tke => "Tencent Cloud TKE",
            Self::Cce => "Huawei Cloud CCE",
            Self::Rancher => "Rancher",
            Self::Openshift => "OpenShift (oc)",
            Self::Talos => "Talos Linux",
            Self::Kind => "kind",
            Self::K3d => "k3d",
            Self::Minikube => "minikube",
        }
    }

    pub fn category(self) -> &'static str {
        match self {
            Self::Ack | Self::Tke | Self::Cce => "china_cloud",
            Self::Rancher | Self::Openshift | Self::Talos | Self::Kind | Self::K3d | Self::Minikube => {
                "open_distro"
            }
        }
    }

    pub fn cli_binary(self) -> &'static str {
        match self {
            Self::Ack => "aliyun",
            Self::Tke => "tccli",
            Self::Cce => "hcloud",
            Self::Rancher => "rancher",
            Self::Openshift => "oc",
            Self::Talos => "talosctl",
            Self::Kind => "kind",
            Self::K3d => "k3d",
            Self::Minikube => "minikube",
        }
    }

    pub fn needs_region(self) -> bool {
        matches!(self, Self::Tke | Self::Cce)
    }

    pub fn supports_private_endpoint(self) -> bool {
        matches!(self, Self::Ack | Self::Tke)
    }

    pub fn install_hint(self) -> &'static str {
        match self {
            Self::Ack => "brew install aliyun-cli && aliyun configure",
            Self::Tke => "pip install tccli && tccli configure",
            Self::Cce => "curl -sSL https://hwcloudcli.obs.cn-north-1.myhuaweicloud.com/cli/latest/hcloud_install.sh -o install.sh && bash install.sh",
            Self::Rancher => "brew install rancher-cli && rancher login <server>",
            Self::Openshift => "brew install openshift-cli && oc login <server>",
            Self::Talos => "brew install siderolabs/tap/talosctl",
            Self::Kind => "brew install kind",
            Self::K3d => "brew install k3d",
            Self::Minikube => "brew install minikube",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DistroProviderStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub name_en: &'static str,
    pub category: &'static str,
    pub cli: &'static str,
    pub available: bool,
    pub needs_region: bool,
    pub supports_private_endpoint: bool,
    pub install_hint: &'static str,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredDistroCluster {
    pub id: String,
    pub name: String,
    pub provider: DistroProvider,
    pub region: String,
    pub status: String,
    pub version: String,
    pub endpoint: String,
}

pub fn valid_safe_token(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 160
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/@".contains(&b))
}

fn sanitize_filename_token(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(64)
        .collect();
    if out.is_empty() {
        out.push_str("cluster");
    }
    out
}

fn binary_available(bin: &str) -> bool {
    #[cfg(target_os = "macos")]
    let path_env = super::cli_path().ok().or_else(|| std::env::var_os("PATH"));
    #[cfg(not(target_os = "macos"))]
    let path_env = std::env::var_os("PATH");

    let Some(paths) = path_env else {
        return false;
    };
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return true;
        }
        #[cfg(windows)]
        for ext in [".exe", ".cmd", ".bat"] {
            if dir.join(format!("{bin}{ext}")).is_file() {
                return true;
            }
        }
    }
    Path::new(bin).is_file()
}

pub fn validate_kubeconfig_yaml(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2 * 1024 * 1024 {
        return Err("返回的 kubeconfig 内容为空或过大。".into());
    }
    let val: Value =
        serde_saphyr::from_str(trimmed).map_err(|_| "返回的 kubeconfig YAML 解析失败。".to_string())?;
    let has_clusters = val["clusters"]
        .as_array()
        .is_some_and(|arr| !arr.is_empty());
    let has_contexts = val["contexts"]
        .as_array()
        .is_some_and(|arr| !arr.is_empty());
    if !has_clusters || !has_contexts {
        return Err("返回的 kubeconfig 缺少有效的 clusters 或 contexts 定义。".into());
    }
    Ok(())
}

pub fn parse_ack_clusters(raw: &str) -> Result<Vec<DiscoveredDistroCluster>, String> {
    let val: Value = serde_json::from_str(raw).map_err(|_| "阿里云 ACK 返回了无效 JSON。")?;
    let arr = val
        .get("clusters")
        .and_then(Value::as_array)
        .or_else(|| val.as_array())
        .ok_or("阿里云 ACK 响应缺少 clusters 列表。")?;
    let mut out = Vec::new();
    for item in arr {
        let id = item["cluster_id"].as_str().unwrap_or("").trim();
        let name = item["name"].as_str().unwrap_or(id).trim();
        if id.is_empty() {
            continue;
        }
        out.push(DiscoveredDistroCluster {
            id: id.to_string(),
            name: name.to_string(),
            provider: DistroProvider::Ack,
            region: item["region_id"].as_str().unwrap_or("").to_string(),
            status: item["state"].as_str().unwrap_or("unknown").to_string(),
            version: item["current_version"].as_str().unwrap_or("").to_string(),
            endpoint: item["master_url"].as_str().unwrap_or("").to_string(),
        });
    }
    Ok(out)
}

pub fn parse_tke_clusters(raw: &str, region: &str) -> Result<Vec<DiscoveredDistroCluster>, String> {
    let val: Value = serde_json::from_str(raw).map_err(|_| "腾讯云 TKE 返回了无效 JSON。")?;
    let arr = val["Clusters"]
        .as_array()
        .or_else(|| val["Response"]["Clusters"].as_array())
        .ok_or("腾讯云 TKE 响应缺少 Clusters 列表。")?;
    let mut out = Vec::new();
    for item in arr {
        let id = item["ClusterId"].as_str().unwrap_or("").trim();
        if id.is_empty() {
            continue;
        }
        let name = item["ClusterName"].as_str().unwrap_or(id).trim();
        out.push(DiscoveredDistroCluster {
            id: id.to_string(),
            name: name.to_string(),
            provider: DistroProvider::Tke,
            region: region.to_string(),
            status: item["ClusterStatus"].as_str().unwrap_or("unknown").to_string(),
            version: item["ClusterVersion"].as_str().unwrap_or("").to_string(),
            endpoint: String::new(),
        });
    }
    Ok(out)
}

pub fn parse_cce_clusters(raw: &str, region: &str) -> Result<Vec<DiscoveredDistroCluster>, String> {
    let val: Value = serde_json::from_str(raw).map_err(|_| "华为云 CCE 返回了无效 JSON。")?;
    let arr = val["items"]
        .as_array()
        .ok_or("华为云 CCE 响应缺少 items 列表。")?;
    let mut out = Vec::new();
    for item in arr {
        let id = item["metadata"]["uid"].as_str().unwrap_or("").trim();
        if id.is_empty() {
            continue;
        }
        let name = item["metadata"]["name"].as_str().unwrap_or(id).trim();
        let endpoint = item["status"]["endpoints"]
            .as_array()
            .and_then(|eps| eps.first())
            .and_then(|ep| ep["url"].as_str())
            .unwrap_or("");
        out.push(DiscoveredDistroCluster {
            id: id.to_string(),
            name: name.to_string(),
            provider: DistroProvider::Cce,
            region: region.to_string(),
            status: item["status"]["phase"].as_str().unwrap_or("unknown").to_string(),
            version: item["spec"]["version"].as_str().unwrap_or("").to_string(),
            endpoint: endpoint.to_string(),
        });
    }
    Ok(out)
}

pub fn parse_rancher_clusters(raw: &str) -> Result<Vec<DiscoveredDistroCluster>, String> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            let id = val["Cluster"]["id"]
                .as_str()
                .or_else(|| val["id"].as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                continue;
            }
            let name = val["Cluster"]["name"]
                .as_str()
                .or_else(|| val["name"].as_str())
                .unwrap_or(id)
                .trim();
            let state = val["Cluster"]["state"]
                .as_str()
                .or_else(|| val["state"].as_str())
                .unwrap_or("active");
            let version = val["Cluster"]["version"]["gitVersion"]
                .as_str()
                .unwrap_or("");
            out.push(DiscoveredDistroCluster {
                id: id.to_string(),
                name: name.to_string(),
                provider: DistroProvider::Rancher,
                region: val["Cluster"]["provider"].as_str().unwrap_or("rancher").to_string(),
                status: state.to_string(),
                version: version.to_string(),
                endpoint: String::new(),
            });
        }
    }
    Ok(out)
}

pub fn parse_line_contexts(raw: &str, provider: DistroProvider) -> Vec<DiscoveredDistroCluster> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("CURRENT") && !line.starts_with("NAME"))
        .filter_map(|line| {
            // Handle `talosctl config contexts` table (`* name endpoints nodes`) or bare names (`oc`, `kind`)
            let cleaned = line.trim_start_matches('*').trim();
            let mut cols = cleaned.split_whitespace();
            let name = cols.next()?;
            let endpoint = cols.next().unwrap_or("").to_string();
            Some(DiscoveredDistroCluster {
                id: name.to_string(),
                name: name.to_string(),
                provider,
                region: "local".into(),
                status: "detected".into(),
                version: String::new(),
                endpoint,
            })
        })
        .collect()
}

pub fn parse_k3d_clusters(raw: &str) -> Result<Vec<DiscoveredDistroCluster>, String> {
    let arr: Vec<Value> = serde_json::from_str(raw).map_err(|_| "k3d 返回了无效 JSON。")?;
    let mut out = Vec::new();
    for item in arr {
        let name = item["name"].as_str().unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        let running = item["serversRunning"].as_u64().unwrap_or(0);
        let count = item["serversCount"].as_u64().unwrap_or(0);
        out.push(DiscoveredDistroCluster {
            id: name.to_string(),
            name: name.to_string(),
            provider: DistroProvider::K3d,
            region: "local".into(),
            status: format!("{running}/{count} servers"),
            version: String::new(),
            endpoint: String::new(),
        });
    }
    Ok(out)
}

pub fn parse_minikube_profiles(raw: &str) -> Result<Vec<DiscoveredDistroCluster>, String> {
    let val: Value = serde_json::from_str(raw).map_err(|_| "minikube 返回了无效 JSON。")?;
    let mut out = Vec::new();
    for bucket in ["valid", "invalid"] {
        if let Some(arr) = val[bucket].as_array() {
            for item in arr {
                let name = item["Name"].as_str().unwrap_or("").trim();
                if name.is_empty() {
                    continue;
                }
                out.push(DiscoveredDistroCluster {
                    id: name.to_string(),
                    name: name.to_string(),
                    provider: DistroProvider::Minikube,
                    region: item["Config"]["Driver"].as_str().unwrap_or("local").to_string(),
                    status: item["Status"].as_str().unwrap_or(bucket).to_string(),
                    version: item["Config"]["KubernetesConfig"]["KubernetesVersion"]
                        .as_str()
                        .unwrap_or("")
                        .to_string(),
                    endpoint: item["Config"]["Nodes"]
                        .as_array()
                        .and_then(|n| n.first())
                        .and_then(|n| n["IP"].as_str())
                        .unwrap_or("")
                        .to_string(),
                });
            }
        }
    }
    Ok(out)
}

fn extract_ack_or_tke_kubeconfig(raw: &str, field_names: &[&str]) -> Result<String, String> {
    if let Ok(val) = serde_json::from_str::<Value>(raw) {
        for field in field_names {
            if let Some(s) = val.get(*field).and_then(Value::as_str) {
                if !s.trim().is_empty() {
                    return Ok(s.to_string());
                }
            }
            if let Some(s) = val["Response"].get(*field).and_then(Value::as_str) {
                if !s.trim().is_empty() {
                    return Ok(s.to_string());
                }
            }
        }
        // CCE returns a full JSON kubeconfig object directly
        if val["clusters"].is_array() && val["contexts"].is_array() {
            return serde_json::to_string_pretty(&val).map_err(|e| e.to_string());
        }
    }
    Ok(raw.to_string())
}

#[tauri::command(async)]
pub fn kube_distro_probe() -> Vec<DistroProviderStatus> {
    DistroProvider::ALL
        .into_iter()
        .map(|p| DistroProviderStatus {
            id: p.id(),
            name: p.label(),
            name_en: p.label_en(),
            category: p.category(),
            cli: p.cli_binary(),
            available: binary_available(p.cli_binary()),
            needs_region: p.needs_region(),
            supports_private_endpoint: p.supports_private_endpoint(),
            install_hint: p.install_hint(),
        })
        .collect()
}

#[tauri::command]
pub async fn kube_distro_discover(
    provider: DistroProvider,
    region: Option<String>,
    profile: Option<String>,
) -> Result<Vec<DiscoveredDistroCluster>, String> {
    let region_clean = region.unwrap_or_default().trim().to_string();
    let profile_clean = profile.unwrap_or_default().trim().to_string();
    if !region_clean.is_empty() && !valid_safe_token(&region_clean) {
        return Err("区域参数格式无效。".into());
    }
    if !profile_clean.is_empty() && !valid_safe_token(&profile_clean) {
        return Err("Profile 参数格式无效。".into());
    }

    match provider {
        DistroProvider::Ack => {
            let mut args = vec!["cs", "DescribeClustersV1"];
            let profile_flag;
            if !profile_clean.is_empty() {
                profile_flag = profile_clean.clone();
                args.push("--profile");
                args.push(&profile_flag);
            }
            let out = run_cli("aliyun", &args, MAX_CLI_BYTES, CLI_TIMEOUT_SECS, None).await?;
            parse_ack_clusters(&String::from_utf8_lossy(&out))
        }
        DistroProvider::Tke => {
            if region_clean.is_empty() {
                return Err("请填写腾讯云地域（如 ap-shanghai、ap-beijing）。".into());
            }
            let mut args = vec!["tke", "DescribeClusters", "--region", &region_clean];
            let profile_flag;
            if !profile_clean.is_empty() {
                profile_flag = profile_clean.clone();
                args.push("--profile");
                args.push(&profile_flag);
            }
            let out = run_cli("tccli", &args, MAX_CLI_BYTES, CLI_TIMEOUT_SECS, None).await?;
            parse_tke_clusters(&String::from_utf8_lossy(&out), &region_clean)
        }
        DistroProvider::Cce => {
            if region_clean.is_empty() {
                return Err("请填写华为云区域（如 cn-north-4、cn-east-3）。".into());
            }
            let region_arg = format!("--cli-region={region_clean}");
            let mut args = vec!["CCE", "ListClusters", &region_arg];
            let profile_arg;
            if !profile_clean.is_empty() {
                profile_arg = format!("--cli-profile={profile_clean}");
                args.push(&profile_arg);
            }
            let out = run_cli("hcloud", &args, MAX_CLI_BYTES, CLI_TIMEOUT_SECS, None).await?;
            parse_cce_clusters(&String::from_utf8_lossy(&out), &region_clean)
        }
        DistroProvider::Rancher => {
            let out = run_cli(
                "rancher",
                &["clusters", "--format", "json"],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?;
            parse_rancher_clusters(&String::from_utf8_lossy(&out))
        }
        DistroProvider::Openshift => {
            let out = run_cli(
                "oc",
                &["config", "get-contexts", "-o", "name"],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?;
            Ok(parse_line_contexts(
                &String::from_utf8_lossy(&out),
                DistroProvider::Openshift,
            ))
        }
        DistroProvider::Talos => {
            let out = run_cli(
                "talosctl",
                &["config", "contexts"],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?;
            Ok(parse_line_contexts(
                &String::from_utf8_lossy(&out),
                DistroProvider::Talos,
            ))
        }
        DistroProvider::Kind => {
            let out = run_cli(
                "kind",
                &["get", "clusters"],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?;
            Ok(parse_line_contexts(
                &String::from_utf8_lossy(&out),
                DistroProvider::Kind,
            ))
        }
        DistroProvider::K3d => {
            let out = run_cli(
                "k3d",
                &["cluster", "list", "-o", "json"],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?;
            parse_k3d_clusters(&String::from_utf8_lossy(&out))
        }
        DistroProvider::Minikube => {
            let out = run_cli(
                "minikube",
                &["profile", "list", "-o", "json"],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?;
            parse_minikube_profiles(&String::from_utf8_lossy(&out))
        }
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_distro_import(
    profiles: State<'_, Profiles>,
    provider: DistroProvider,
    cluster_id: String,
    region: Option<String>,
    profile: Option<String>,
    private_endpoint: Option<bool>,
) -> Result<local::LinkResult, String> {
    let cid = cluster_id.trim().to_string();
    if !valid_safe_token(&cid) {
        return Err("集群 ID / 名称格式无效。".into());
    }
    let region_clean = region.unwrap_or_default().trim().to_string();
    let profile_clean = profile.unwrap_or_default().trim().to_string();
    if !region_clean.is_empty() && !valid_safe_token(&region_clean) {
        return Err("区域参数格式无效。".into());
    }
    if !profile_clean.is_empty() && !valid_safe_token(&profile_clean) {
        return Err("Profile 参数格式无效。".into());
    }
    let is_private = private_endpoint.unwrap_or(false);

    let raw_bytes = match provider {
        DistroProvider::Ack => {
            let priv_arg = if is_private { "true" } else { "false" };
            let mut args = vec![
                "cs",
                "DescribeClusterUserKubeconfig",
                "--ClusterId",
                &cid,
                "--PrivateIpAddress",
                priv_arg,
            ];
            let profile_flag;
            if !profile_clean.is_empty() {
                profile_flag = profile_clean.clone();
                args.push("--profile");
                args.push(&profile_flag);
            }
            run_cli("aliyun", &args, MAX_CLI_BYTES, CLI_TIMEOUT_SECS, None).await?
        }
        DistroProvider::Tke => {
            if region_clean.is_empty() {
                return Err("导入 TKE 集群需要指定地域。".into());
            }
            let mut args = vec![
                "tke",
                "DescribeClusterKubeconfig",
                "--ClusterId",
                &cid,
                "--region",
                &region_clean,
                "--IsExtranet",
                if is_private { "false" } else { "true" },
            ];
            let profile_flag;
            if !profile_clean.is_empty() {
                profile_flag = profile_clean.clone();
                args.push("--profile");
                args.push(&profile_flag);
            }
            run_cli("tccli", &args, MAX_CLI_BYTES, CLI_TIMEOUT_SECS, None).await?
        }
        DistroProvider::Cce => {
            if region_clean.is_empty() {
                return Err("导入 CCE 集群需要指定区域。".into());
            }
            let region_arg = format!("--cli-region={region_clean}");
            let cluster_arg = format!("--cluster_id={cid}");
            let mut args = vec![
                "CCE",
                "CreateKubernetesClusterCert",
                &cluster_arg,
                "--duration=30",
                &region_arg,
            ];
            let profile_arg;
            if !profile_clean.is_empty() {
                profile_arg = format!("--cli-profile={profile_clean}");
                args.push(&profile_arg);
            }
            run_cli("hcloud", &args, MAX_CLI_BYTES, CLI_TIMEOUT_SECS, None).await?
        }
        DistroProvider::Rancher => {
            run_cli(
                "rancher",
                &["clusters", "kf", &cid],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?
        }
        DistroProvider::Openshift => {
            run_cli(
                "oc",
                &["config", "view", "--minify", "--raw", "--context", &cid],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?
        }
        DistroProvider::Talos => {
            run_cli(
                "talosctl",
                &["kubeconfig", "--context", &cid, "-"],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?
        }
        DistroProvider::Kind => {
            run_cli(
                "kind",
                &["get", "kubeconfig", "--name", &cid],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?
        }
        DistroProvider::K3d => {
            run_cli(
                "k3d",
                &["kubeconfig", "get", &cid],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?
        }
        DistroProvider::Minikube => {
            run_cli(
                "minikube",
                &[
                    "kubectl",
                    "--profile",
                    &cid,
                    "--",
                    "config",
                    "view",
                    "--minify",
                    "--raw",
                ],
                MAX_CLI_BYTES,
                CLI_TIMEOUT_SECS,
                None,
            )
            .await?
        }
    };

    let raw_text = String::from_utf8_lossy(&raw_bytes);
    let kubeconfig_text = match provider {
        DistroProvider::Ack => extract_ack_or_tke_kubeconfig(&raw_text, &["config"])?,
        DistroProvider::Tke => extract_ack_or_tke_kubeconfig(&raw_text, &["Kubeconfig"])?,
        DistroProvider::Cce => extract_ack_or_tke_kubeconfig(&raw_text, &["config"])?,
        _ => raw_text.into_owned(),
    };
    validate_kubeconfig_yaml(&kubeconfig_text)?;

    let filename = format!("{}-{}.yaml", provider.id(), sanitize_filename_token(&cid));
    local::save_and_link_managed_kubeconfig(&profiles, "distro-kubeconfigs", &filename, &kubeconfig_text)
        .await
}
