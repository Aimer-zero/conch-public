//! ArtifactHub.io online Helm Chart search + 1-Click Essential Cluster Add-on Bootstrapper.
//!
//! Respects Conch's Air-Gapped isolation mode and supports Helm Dry-Run manifest previews
//! before installing cluster stacks (metrics-server, kube-prometheus-stack, trivy-operator,
//! ingress-nginx, cert-manager).

use super::{aks, run_cli, text, url_encode, Scope};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use tauri::State;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactHubChartItem {
    pub package_id: String,
    pub name: String,
    pub normalized_name: String,
    pub version: String,
    pub app_version: String,
    pub description: String,
    pub repo_name: String,
    pub repo_url: String,
    pub official: bool,
    pub verified_publisher: bool,
    pub cncf: bool,
    pub stars: u64,
    pub security_alerts: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClusterAddonStatus {
    pub id: String,
    pub name: String,
    pub description: String,
    pub repo_name: String,
    pub repo_url: String,
    pub chart_ref: String,
    pub release_name: String,
    pub namespace: String,
    pub installed: bool,
    pub detected_reason: String,
}

struct AddonSpec {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    repo_name: &'static str,
    repo_url: &'static str,
    chart_ref: &'static str,
    release_name: &'static str,
    namespace: &'static str,
    probe_api_path: &'static str,
    extra_set_args: &'static [&'static str],
}

const CLUSTER_ADDONS: &[AddonSpec] = &[
    AddonSpec {
        id: "metrics-server",
        name: "Kubernetes Metrics Server",
        description: "Enables real-time CPU/Memory metrics for Nodes, Pods, and HPA autoscaling (`metrics.k8s.io/v1beta1`).",
        repo_name: "metrics-server",
        repo_url: "https://kubernetes-sigs.github.io/metrics-server/",
        chart_ref: "metrics-server/metrics-server",
        release_name: "metrics-server",
        namespace: "kube-system",
        probe_api_path: "/apis/metrics.k8s.io/v1beta1",
        extra_set_args: &[],
    },
    AddonSpec {
        id: "kube-prometheus-stack",
        name: "Prometheus & Alertmanager Stack",
        description: "Installs Prometheus Operator, kube-state-metrics, and node-exporter for historical Pod/Node/PVC/Ingress charts.",
        repo_name: "prometheus-community",
        repo_url: "https://prometheus-community.github.io/helm-charts",
        chart_ref: "prometheus-community/kube-prometheus-stack",
        release_name: "kube-prometheus-stack",
        namespace: "monitoring",
        probe_api_path: "/apis/monitoring.coreos.com/v1",
        extra_set_args: &[],
    },
    AddonSpec {
        id: "trivy-operator",
        name: "Aqua Trivy Operator",
        description: "Continuously scans container images into VulnerabilityReport CRDs for Conch Security Center & SBOM exports.",
        repo_name: "aqua",
        repo_url: "https://aquasecurity.github.io/helm-charts/",
        chart_ref: "aqua/trivy-operator",
        release_name: "trivy-operator",
        namespace: "trivy-system",
        probe_api_path: "/apis/aquasecurity.github.io/v1alpha1",
        extra_set_args: &[],
    },
    AddonSpec {
        id: "ingress-nginx",
        name: "NGINX Ingress Controller",
        description: "Industry-standard Kubernetes Ingress controller with Prometheus QPS & 5xx error metrics.",
        repo_name: "ingress-nginx",
        repo_url: "https://kubernetes.github.io/ingress-nginx",
        chart_ref: "ingress-nginx/ingress-nginx",
        release_name: "ingress-nginx",
        namespace: "ingress-nginx",
        probe_api_path: "/apis/networking.k8s.io/v1/ingressclasses/nginx",
        extra_set_args: &["--set", "controller.metrics.enabled=true"],
    },
    AddonSpec {
        id: "cert-manager",
        name: "cert-manager",
        description: "Automated X.509 TLS certificate issuance and renewal for Ingress and Gateway API resources.",
        repo_name: "jetstack",
        repo_url: "https://charts.jetstack.io",
        chart_ref: "jetstack/cert-manager",
        release_name: "cert-manager",
        namespace: "cert-manager",
        probe_api_path: "/apis/cert-manager.io/v1",
        extra_set_args: &["--set", "crds.enabled=true"],
    },
];

pub fn parse_artifacthub_search_json(raw: &str) -> Result<Vec<ArtifactHubChartItem>, String> {
    let doc: Value =
        serde_json::from_str(raw).map_err(|e| format!("ArtifactHub 响应解析失败：{e}"))?;
    let Some(packages) = doc["packages"].as_array() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for pkg in packages.iter().take(40) {
        let name = text(&pkg["name"]).trim().to_string();
        if name.is_empty() {
            continue;
        }
        let repo = &pkg["repository"];
        let sec = &pkg["security_report_summary"];
        let alerts = sec["critical"].as_u64().unwrap_or(0) + sec["high"].as_u64().unwrap_or(0);
        out.push(ArtifactHubChartItem {
            package_id: text(&pkg["package_id"]).trim().to_string(),
            normalized_name: {
                let n = text(&pkg["normalized_name"]).trim();
                if n.is_empty() { name.clone() } else { n.to_string() }
            },
            name,
            version: text(&pkg["version"]).trim().to_string(),
            app_version: text(&pkg["app_version"]).trim().to_string(),
            description: text(&pkg["description"]).trim().to_string(),
            repo_name: text(&repo["name"]).trim().to_string(),
            repo_url: text(&repo["url"]).trim().to_string(),
            official: pkg["official"].as_bool().unwrap_or(false)
                || repo["official"].as_bool().unwrap_or(false),
            verified_publisher: repo["verified_publisher"].as_bool().unwrap_or(false),
            cncf: pkg["cncf"].as_bool().unwrap_or(false)
                || repo["cncf"].as_bool().unwrap_or(false),
            stars: pkg["stars"].as_u64().unwrap_or(0),
            security_alerts: alerts,
        });
    }
    Ok(out)
}

#[tauri::command]
pub async fn kube_artifacthub_search(
    query: String,
    limit: Option<usize>,
) -> Result<Vec<ArtifactHubChartItem>, String> {
    if crate::enterprise::runtime_config().air_gapped {
        return Err("已开启离线（Air-Gapped）模式，已拦截 ArtifactHub 在线检索请求。".into());
    }
    let clean = query.trim();
    if clean.len() > 160 {
        return Err("搜索关键词过长。".into());
    }
    let max_items = limit.unwrap_or(24).clamp(1, 40);
    let url = if clean.is_empty() {
        format!("https://artifacthub.io/api/v1/packages/search?kind=0&limit={max_items}&sort=stars")
    } else {
        format!(
            "https://artifacthub.io/api/v1/packages/search?kind=0&limit={max_items}&ts_query_web={}",
            url_encode(clean)
        )
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent(format!("Conch/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("连接 ArtifactHub 失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("ArtifactHub 返回 HTTP {}。", resp.status().as_u16()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取 ArtifactHub 响应失败：{e}"))?;
    if body.len() > 2 * 1024 * 1024 {
        return Err("ArtifactHub 响应超过安全大小上限。".into());
    }
    parse_artifacthub_search_json(&body)
}

#[tauri::command]
pub async fn kube_cluster_addons_status(
    scope: Scope,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<ClusterAddonStatus>, String> {
    let bound = scope.bind(&profiles)?;
    let mut results = Vec::with_capacity(CLUSTER_ADDONS.len());
    for spec in CLUSTER_ADDONS {
        let probe = tokio::time::timeout(
            Duration::from_secs(4),
            bound.get_api(spec.probe_api_path, 256 * 1024),
        )
        .await;
        let (installed, reason) = match probe {
            Ok(Ok(_)) => (true, format!("API detected: {}", spec.probe_api_path)),
            _ => (false, format!("Not detected ({})", spec.probe_api_path)),
        };
        results.push(ClusterAddonStatus {
            id: spec.id.into(),
            name: spec.name.into(),
            description: spec.description.into(),
            repo_name: spec.repo_name.into(),
            repo_url: spec.repo_url.into(),
            chart_ref: spec.chart_ref.into(),
            release_name: spec.release_name.into(),
            namespace: spec.namespace.into(),
            installed,
            detected_reason: reason,
        });
    }
    Ok(results)
}

#[tauri::command]
pub async fn kube_cluster_addon_install(
    scope: Scope,
    addon_id: String,
    dry_run: bool,
    profiles: State<'_, aks::Profiles>,
) -> Result<String, String> {
    if crate::enterprise::runtime_config().air_gapped {
        return Err("已开启离线（Air-Gapped）模式，请改用内网私有 Helm 仓库安装组件。".into());
    }
    let spec = CLUSTER_ADDONS
        .iter()
        .find(|s| s.id == addon_id.trim())
        .ok_or_else(|| format!("未知的集群组件 ID：{addon_id}"))?;
    let bound = scope.bind(&profiles)?;
    let fingerprint = bound.tool_config().await?;
    let snapshot = bound.snapshot_config(fingerprint)?;
    let config = bound.command_config(&snapshot);

    // Ensure repo is registered & fresh
    run_cli(
        "helm",
        &["repo", "add", spec.repo_name, spec.repo_url, "--force-update"],
        512 * 1024,
        30,
        config,
    )
    .await?;

    let ctx_flag = format!("--kube-context={}", bound.context);
    let mut args = vec![
        "upgrade",
        "--install",
        spec.release_name,
        spec.chart_ref,
        "--namespace",
        spec.namespace,
        "--create-namespace",
        &ctx_flag,
    ];
    args.extend_from_slice(spec.extra_set_args);
    if dry_run {
        args.extend(["--dry-run", "--debug"]);
    }
    let out = run_cli("helm", &args, 2 * 1024 * 1024, 120, config).await?;
    bound.verify_tool_config(fingerprint)?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}
