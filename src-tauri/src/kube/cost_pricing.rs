//! Cloud & node instance pricing catalog for zero-config Kubernetes cost estimation.
//! Matches cluster nodes by cloud provider (`spec.providerID`) and `node.kubernetes.io/instance-type`,
//! applies Spot/Preemptible discounts, tracks pricing provenance + catalog date, and supports
//! on-demand live refresh against Azure's public Retail Prices API.

use super::{aks, json, text, Scope};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

pub const CATALOG_DATE: &str = "2026-04-01";
pub const DEFAULT_SPOT_DISCOUNT_PCT: f64 = 65.0;
const CPU_COST_WEIGHT: f64 = 0.65;
const MEM_COST_WEIGHT: f64 = 0.35;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodePricingRow {
    pub node: String,
    pub provider: String,
    pub region: String,
    pub instance_type: String,
    pub lifecycle: String, // "on-demand" | "spot"
    pub vcpu: f64,
    pub gib: f64,
    pub on_demand_hourly_usd: Option<f64>,
    pub effective_hourly_usd: Option<f64>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClusterPricingEstimate {
    pub provider: String,
    pub region: String,
    pub catalog_date: String,
    pub source: String,
    pub live_refreshed: bool,
    pub total_nodes: usize,
    pub matched_nodes: usize,
    pub spot_nodes: usize,
    pub default_spot_discount_pct: f64,
    pub total_vcpu: f64,
    pub total_gib: f64,
    pub cpu_hourly_usd: Option<f64>,
    pub gib_hourly_usd: Option<f64>,
    pub on_demand_cpu_hourly_usd: Option<f64>,
    pub on_demand_gib_hourly_usd: Option<f64>,
    pub nodes: Vec<NodePricingRow>,
    pub warnings: Vec<String>,
}

fn parse_k8s_cpu_cores(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(milli) = s.strip_suffix('m') {
        milli.parse::<f64>().ok().map(|v| v / 1000.0)
    } else if let Some(nano) = s.strip_suffix('n') {
        nano.parse::<f64>().ok().map(|v| v / 1_000_000_000.0)
    } else {
        s.parse::<f64>().ok()
    }
}

fn parse_k8s_memory_gib(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (num_str, bytes_mult) = if let Some(v) = s.strip_suffix("Ki") {
        (v, 1024_f64)
    } else if let Some(v) = s.strip_suffix("Mi") {
        (v, 1024_f64.powi(2))
    } else if let Some(v) = s.strip_suffix("Gi") {
        (v, 1024_f64.powi(3))
    } else if let Some(v) = s.strip_suffix("Ti") {
        (v, 1024_f64.powi(4))
    } else if let Some(v) = s.strip_suffix('K') {
        (v, 1_000_f64)
    } else if let Some(v) = s.strip_suffix('M') {
        (v, 1_000_000_f64)
    } else if let Some(v) = s.strip_suffix('G') {
        (v, 1_000_000_000_f64)
    } else if let Some(v) = s.strip_suffix('T') {
        (v, 1_000_000_000_000_f64)
    } else {
        (s, 1.0)
    };
    num_str
        .parse::<f64>()
        .ok()
        .map(|v| (v * bytes_mult) / 1024_f64.powi(3))
}

fn detect_provider(provider_id: &str, instance_type: &str, labels: &Value) -> &'static str {
    let pid = provider_id.trim().to_ascii_lowercase();
    if pid.starts_with("aws://") {
        return "aws";
    }
    if pid.starts_with("azure://") {
        return "azure";
    }
    if pid.starts_with("gce://") {
        return "gcp";
    }
    if pid.starts_with("alicloud://") || pid.contains("alibabacloud") {
        return "alicloud";
    }
    if labels.get("eks.amazonaws.com/nodegroup").is_some()
        || labels.get("karpenter.k8s.aws/instance-family").is_some()
    {
        return "aws";
    }
    if labels.get("kubernetes.azure.com/cluster").is_some()
        || labels.get("kubernetes.azure.com/agentpool").is_some()
    {
        return "azure";
    }
    if labels.get("cloud.google.com/gke-nodepool").is_some() {
        return "gcp";
    }
    if labels.get("alibabacloud.com/nodepool-id").is_some() {
        return "alicloud";
    }
    let it = instance_type.trim();
    if it.starts_with("Standard_") {
        return "azure";
    }
    if it.starts_with("ecs.") {
        return "alicloud";
    }
    if it.starts_with("e2-")
        || it.starts_with("n2-")
        || it.starts_with("n2d-")
        || it.starts_with("c2-")
        || it.starts_with("c3-")
        || it.starts_with("a2-")
    {
        return "gcp";
    }
    if it.contains('.')
        && matches!(
            it.split('.').next().unwrap_or(""),
            "m5" | "m5a"
                | "m6i"
                | "m6a"
                | "m6g"
                | "m7i"
                | "m7g"
                | "c5"
                | "c6i"
                | "c6a"
                | "c6g"
                | "c7i"
                | "c7g"
                | "r5"
                | "r6i"
                | "r6a"
                | "r6g"
                | "r7i"
                | "t3"
                | "t3a"
                | "t4g"
                | "g5"
                | "g6"
                | "p4d"
        )
    {
        return "aws";
    }
    "unknown"
}

fn is_spot_node(labels: &Value) -> bool {
    let cap = text(&labels["karpenter.sh/capacity-type"]).to_ascii_lowercase();
    if cap == "spot" {
        return true;
    }
    let eks = text(&labels["eks.amazonaws.com/capacityType"]).to_ascii_lowercase();
    if eks == "spot" {
        return true;
    }
    let azure = text(&labels["kubernetes.azure.com/scalesetpriority"]).to_ascii_lowercase();
    if azure == "spot" {
        return true;
    }
    if text(&labels["cloud.google.com/gke-spot"]).eq_ignore_ascii_case("true")
        || text(&labels["cloud.google.com/gke-preemptible"]).eq_ignore_ascii_case("true")
    {
        return true;
    }
    if text(&labels["alibabacloud.com/spot"]).eq_ignore_ascii_case("true")
        || text(&labels["node.kubernetes.io/lifecycle"]).eq_ignore_ascii_case("spot")
    {
        return true;
    }
    false
}

/// Look up built-in Linux On-Demand USD/hour for common cloud VM SKUs (catalog dated `CATALOG_DATE`).
/// Returns `(hourly_usd, match_kind)` where `match_kind` is `"catalog-sku"` or `"catalog-family"`.
pub(crate) fn catalog_lookup_hourly_usd(
    provider: &str,
    instance_type: &str,
    vcpu: f64,
    gib: f64,
) -> Option<(f64, &'static str)> {
    let sku = instance_type.trim();
    if sku.is_empty() {
        return None;
    }
    let exact: Option<f64> = match (provider, sku) {
        // AWS EC2 Linux On-Demand (us-east-1 reference)
        ("aws", "t3.medium") => Some(0.0416),
        ("aws", "t3.large") => Some(0.0832),
        ("aws", "t3.xlarge") => Some(0.1664),
        ("aws", "t3.2xlarge") => Some(0.3328),
        ("aws", "t3a.medium") => Some(0.0376),
        ("aws", "t3a.large") => Some(0.0752),
        ("aws", "t3a.xlarge") => Some(0.1504),
        ("aws", "t4g.medium") => Some(0.0336),
        ("aws", "t4g.large") => Some(0.0672),
        ("aws", "t4g.xlarge") => Some(0.1344),
        ("aws", "m5.large") | ("aws", "m6i.large") => Some(0.096),
        ("aws", "m5.xlarge") | ("aws", "m6i.xlarge") => Some(0.192),
        ("aws", "m5.2xlarge") | ("aws", "m6i.2xlarge") => Some(0.384),
        ("aws", "m5.4xlarge") | ("aws", "m6i.4xlarge") => Some(0.768),
        ("aws", "m5.8xlarge") | ("aws", "m6i.8xlarge") => Some(1.536),
        ("aws", "m6g.large") => Some(0.077),
        ("aws", "m6g.xlarge") => Some(0.154),
        ("aws", "m6g.2xlarge") => Some(0.308),
        ("aws", "m7i.large") => Some(0.1008),
        ("aws", "m7i.xlarge") => Some(0.2016),
        ("aws", "m7i.2xlarge") => Some(0.4032),
        ("aws", "m7i.4xlarge") => Some(0.8064),
        ("aws", "c5.large") | ("aws", "c6i.large") => Some(0.085),
        ("aws", "c5.xlarge") | ("aws", "c6i.xlarge") => Some(0.170),
        ("aws", "c5.2xlarge") | ("aws", "c6i.2xlarge") => Some(0.340),
        ("aws", "c5.4xlarge") | ("aws", "c6i.4xlarge") => Some(0.680),
        ("aws", "c6g.xlarge") => Some(0.136),
        ("aws", "c6g.2xlarge") => Some(0.272),
        ("aws", "c7i.xlarge") => Some(0.1785),
        ("aws", "c7i.2xlarge") => Some(0.357),
        ("aws", "r5.large") | ("aws", "r6i.large") => Some(0.126),
        ("aws", "r5.xlarge") | ("aws", "r6i.xlarge") => Some(0.252),
        ("aws", "r5.2xlarge") | ("aws", "r6i.2xlarge") => Some(0.504),
        ("aws", "r5.4xlarge") | ("aws", "r6i.4xlarge") => Some(1.008),
        ("aws", "g5.xlarge") => Some(1.006),
        ("aws", "g5.2xlarge") => Some(1.212),
        ("aws", "p4d.24xlarge") => Some(32.7726),

        // Azure VM Linux On-Demand (eastus reference)
        ("azure", "Standard_B2ms") => Some(0.0832),
        ("azure", "Standard_B4ms") => Some(0.166),
        ("azure", "Standard_D2s_v5") | ("azure", "Standard_D2ds_v5") => Some(0.096),
        ("azure", "Standard_D4s_v5") | ("azure", "Standard_D4ds_v5") => Some(0.192),
        ("azure", "Standard_D8s_v5") | ("azure", "Standard_D8ds_v5") => Some(0.384),
        ("azure", "Standard_D16s_v5") | ("azure", "Standard_D16ds_v5") => Some(0.768),
        ("azure", "Standard_D2s_v3") => Some(0.096),
        ("azure", "Standard_D4s_v3") => Some(0.192),
        ("azure", "Standard_D8s_v3") => Some(0.384),
        ("azure", "Standard_E2s_v5") => Some(0.126),
        ("azure", "Standard_E4s_v5") => Some(0.252),
        ("azure", "Standard_E8s_v5") => Some(0.504),
        ("azure", "Standard_E16s_v5") => Some(1.008),
        ("azure", "Standard_F4s_v2") => Some(0.169),
        ("azure", "Standard_F8s_v2") => Some(0.338),
        ("azure", "Standard_NC6s_v3") => Some(3.06),
        ("azure", "Standard_NC24ads_A100_v4") => Some(3.67),

        // GCP Compute Engine Linux On-Demand (us-central1 reference)
        ("gcp", "e2-standard-2") => Some(0.0670),
        ("gcp", "e2-standard-4") => Some(0.1340),
        ("gcp", "e2-standard-8") => Some(0.2680),
        ("gcp", "e2-standard-16") => Some(0.5360),
        ("gcp", "n2-standard-2") => Some(0.0971),
        ("gcp", "n2-standard-4") => Some(0.1942),
        ("gcp", "n2-standard-8") => Some(0.3885),
        ("gcp", "n2-standard-16") => Some(0.7770),
        ("gcp", "n2d-standard-4") => Some(0.1690),
        ("gcp", "n2d-standard-8") => Some(0.3380),
        ("gcp", "c2-standard-4") => Some(0.2088),
        ("gcp", "c2-standard-8") => Some(0.4176),
        ("gcp", "a2-highgpu-1g") => Some(3.6734),

        // Alibaba Cloud ECS Linux On-Demand (USD-equivalent reference)
        ("alicloud", "ecs.g7.large") | ("alicloud", "ecs.g8i.large") => Some(0.092),
        ("alicloud", "ecs.g7.xlarge") | ("alicloud", "ecs.g8i.xlarge") => Some(0.184),
        ("alicloud", "ecs.g7.2xlarge") | ("alicloud", "ecs.g8i.2xlarge") => Some(0.368),
        ("alicloud", "ecs.g7.4xlarge") | ("alicloud", "ecs.g8i.4xlarge") => Some(0.736),
        ("alicloud", "ecs.c7.large") | ("alicloud", "ecs.c8i.large") => Some(0.078),
        ("alicloud", "ecs.c7.xlarge") | ("alicloud", "ecs.c8i.xlarge") => Some(0.156),
        ("alicloud", "ecs.c7.2xlarge") | ("alicloud", "ecs.c8i.2xlarge") => Some(0.312),
        ("alicloud", "ecs.r7.xlarge") | ("alicloud", "ecs.r8i.xlarge") => Some(0.238),
        ("alicloud", "ecs.r7.2xlarge") | ("alicloud", "ecs.r8i.2xlarge") => Some(0.476),
        ("alicloud", "ecs.gn7i-c8g1.2xlarge") => Some(1.48),
        _ => None,
    };
    if let Some(price) = exact {
        return Some((price, "catalog-sku"));
    }

    // Provider-aware resource interpolation when a recognized cloud provider has an unlisted SKU size.
    if vcpu > 0.0 && gib > 0.0 {
        let rates = match provider {
            "aws" => Some((0.0312, 0.0042)),
            "azure" => Some((0.0315, 0.0042)),
            "gcp" => Some((0.0316, 0.0042)),
            "alicloud" => Some((0.0298, 0.0040)),
            _ => None,
        };
        if let Some((cpu_rate, gib_rate)) = rates {
            return Some((vcpu * cpu_rate + gib * gib_rate, "catalog-provider-rate"));
        }
    }
    None
}

fn safe_azure_filter_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

fn parse_azure_retail_price(body: &Value) -> Option<f64> {
    let items = body["Items"].as_array()?;
    items
        .iter()
        .filter(|item| {
            let sku_name = text(&item["skuName"]).to_ascii_lowercase();
            let meter = text(&item["meterName"]).to_ascii_lowercase();
            let prod = text(&item["productName"]).to_ascii_lowercase();
            let ptype = text(&item["type"]);
            ptype == "Consumption"
                && !prod.contains("windows")
                && !sku_name.contains("spot")
                && !sku_name.contains("low priority")
                && !meter.contains("spot")
                && !meter.contains("low priority")
                && text(&item["unitOfMeasure"]).eq_ignore_ascii_case("1 Hour")
        })
        .filter_map(|item| item["retailPrice"].as_f64())
        .find(|p| p.is_finite() && *p > 0.0)
}

async fn fetch_azure_retail_prices(
    sku_regions: &[(String, String)],
) -> (HashMap<(String, String), f64>, Vec<String>) {
    let mut out = HashMap::new();
    let mut warnings = Vec::new();
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            warnings.push(format!("Azure Retail API 客户端初始化失败：{e}"));
            return (out, warnings);
        }
    };

    for (sku, region) in sku_regions.iter().take(6) {
        if !safe_azure_filter_token(sku) || !safe_azure_filter_token(region) {
            continue;
        }
        let filter = format!(
            "serviceName eq 'Virtual Machines' and armRegionName eq '{region}' and armSkuName eq '{sku}' and priceType eq 'Consumption'"
        );
        let url = format!(
            "https://prices.azure.com/api/retail/prices?api-version=2023-01-01-preview&$filter={}",
            super::url_encode(&filter)
        );
        match client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => match resp.json::<Value>().await {
                Ok(v) => {
                    if let Some(price) = parse_azure_retail_price(&v) {
                        out.insert((sku.clone(), region.clone()), price);
                    }
                }
                Err(e) => warnings.push(format!("解析 Azure {sku}/{region} 价格响应失败：{e}")),
            },
            Ok(resp) => warnings.push(format!(
                "Azure 价格接口返回 HTTP {} ({sku}/{region})",
                resp.status().as_u16()
            )),
            Err(e) => warnings.push(format!("请求 Azure 实时价格失败 ({sku}/{region})：{e}")),
        }
    }
    (out, warnings)
}

pub(crate) fn estimate_cluster_pricing_from_nodes(
    node_items: &[Value],
    spot_discount_pct: f64,
    azure_live_prices: &HashMap<(String, String), f64>,
    live_date: Option<&str>,
    extra_warnings: Vec<String>,
) -> ClusterPricingEstimate {
    let discount = spot_discount_pct.clamp(0.0, 95.0);
    let spot_factor = 1.0 - (discount / 100.0);

    let mut provider_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut region_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut rows = Vec::with_capacity(node_items.len());
    let mut matched_nodes = 0usize;
    let mut spot_nodes = 0usize;
    let mut total_vcpu = 0.0_f64;
    let mut total_gib = 0.0_f64;
    let mut matched_vcpu = 0.0_f64;
    let mut matched_gib = 0.0_f64;
    let mut total_effective_hourly = 0.0_f64;
    let mut total_ondemand_hourly = 0.0_f64;
    let mut used_live = false;

    for item in node_items {
        let name = text(&item["metadata"]["name"]).to_string();
        let labels = &item["metadata"]["labels"];
        let provider_id = text(&item["spec"]["providerID"]);
        let instance_type = {
            let modern = text(&labels["node.kubernetes.io/instance-type"]);
            if !modern.is_empty() {
                modern
            } else {
                text(&labels["beta.kubernetes.io/instance-type"])
            }
        }
        .to_string();
        let region = {
            let modern = text(&labels["topology.kubernetes.io/region"]);
            if !modern.is_empty() {
                modern
            } else {
                text(&labels["failure-domain.beta.kubernetes.io/region"])
            }
        }
        .to_string();
        let provider = detect_provider(provider_id, &instance_type, labels);
        if provider != "unknown" {
            *provider_counts.entry(provider).or_insert(0) += 1;
        }
        if !region.is_empty() {
            *region_counts.entry(region.clone()).or_insert(0) += 1;
        }

        let cap = &item["status"]["capacity"];
        let alloc = &item["status"]["allocatable"];
        let vcpu = parse_k8s_cpu_cores(text(&cap["cpu"]))
            .or_else(|| parse_k8s_cpu_cores(text(&alloc["cpu"])))
            .unwrap_or(0.0);
        let gib = parse_k8s_memory_gib(text(&cap["memory"]))
            .or_else(|| parse_k8s_memory_gib(text(&alloc["memory"])))
            .unwrap_or(0.0);

        total_vcpu += vcpu;
        total_gib += gib;

        let spot = is_spot_node(labels);
        if spot {
            spot_nodes += 1;
        }

        let live_key = (instance_type.clone(), region.clone());
        let (on_demand, match_source) = if provider == "azure" {
            if let Some(&live_p) = azure_live_prices.get(&live_key) {
                used_live = true;
                (Some(live_p), "azure-retail-live")
            } else if let Some((p, src)) = catalog_lookup_hourly_usd(provider, &instance_type, vcpu, gib) {
                (Some(p), src)
            } else {
                (None, "unmatched")
            }
        } else if let Some((p, src)) = catalog_lookup_hourly_usd(provider, &instance_type, vcpu, gib) {
            (Some(p), src)
        } else {
            (None, "unmatched")
        };

        let effective = on_demand.map(|p| if spot { p * spot_factor } else { p });
        if let (Some(od), Some(eff)) = (on_demand, effective) {
            if vcpu > 0.0 && gib > 0.0 {
                matched_nodes += 1;
                matched_vcpu += vcpu;
                matched_gib += gib;
                total_ondemand_hourly += od;
                total_effective_hourly += eff;
            }
        }

        rows.push(NodePricingRow {
            node: name,
            provider: provider.into(),
            region,
            instance_type,
            lifecycle: if spot { "spot".into() } else { "on-demand".into() },
            vcpu: (vcpu * 100.0).round() / 100.0,
            gib: (gib * 100.0).round() / 100.0,
            on_demand_hourly_usd: on_demand.map(|v| (v * 10000.0).round() / 10000.0),
            effective_hourly_usd: effective.map(|v| (v * 10000.0).round() / 10000.0),
            source: match_source.into(),
        });
    }

    let primary_provider = provider_counts
        .into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(p, _)| p)
        .unwrap_or("unknown");
    let primary_region = region_counts
        .into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(r, _)| r)
        .unwrap_or_default();

    let (cpu_hourly_usd, gib_hourly_usd, on_demand_cpu_hourly_usd, on_demand_gib_hourly_usd) =
        if matched_nodes > 0 && matched_vcpu > 0.0 && matched_gib > 0.0 {
            let round6 = |v: f64| (v * 1_000_000.0).round() / 1_000_000.0;
            (
                Some(round6((total_effective_hourly * CPU_COST_WEIGHT) / matched_vcpu)),
                Some(round6((total_effective_hourly * MEM_COST_WEIGHT) / matched_gib)),
                Some(round6((total_ondemand_hourly * CPU_COST_WEIGHT) / matched_vcpu)),
                Some(round6((total_ondemand_hourly * MEM_COST_WEIGHT) / matched_gib)),
            )
        } else {
            (None, None, None, None)
        };

    let mut warnings = extra_warnings;
    if node_items.is_empty() {
        warnings.push("集群未返回任何节点信息，无法匹配内置云价格目录。".into());
    } else if matched_nodes == 0 {
        warnings.push(
            "未识别到受支持云厂商（AWS / Azure / GCP / 阿里云）或标准节点机型标签，请手动输入 CPU 与内存单价。"
                .into(),
        );
    } else if matched_nodes < node_items.len() {
        warnings.push(format!(
            "仅 {} / {} 个节点匹配到云机型价格，其余节点未计入加权单价。",
            matched_nodes,
            node_items.len()
        ));
    }

    ClusterPricingEstimate {
        provider: primary_provider.into(),
        region: primary_region,
        catalog_date: if used_live {
            live_date.unwrap_or(CATALOG_DATE).into()
        } else {
            CATALOG_DATE.into()
        },
        source: if used_live {
            "Azure Retail Prices API (live)".into()
        } else if matched_nodes > 0 {
            format!("Conch Cloud Pricing Catalog ({primary_provider})")
        } else {
            "manual".into()
        },
        live_refreshed: used_live,
        total_nodes: node_items.len(),
        matched_nodes,
        spot_nodes,
        default_spot_discount_pct: discount,
        total_vcpu: (total_vcpu * 100.0).round() / 100.0,
        total_gib: (total_gib * 100.0).round() / 100.0,
        cpu_hourly_usd,
        gib_hourly_usd,
        on_demand_cpu_hourly_usd,
        on_demand_gib_hourly_usd,
        nodes: rows,
        warnings,
    }
}

#[tauri::command]
pub async fn kube_cost_node_pricing(
    scope: Scope,
    refresh_azure: Option<bool>,
    spot_discount_pct: Option<f64>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<ClusterPricingEstimate, String> {
    let scope = scope.bind(&profiles)?;
    let raw = scope.get_api("/api/v1/nodes?limit=200", 8 * 1024 * 1024).await?;
    let val = json(&raw)?;
    let items = val["items"].as_array().cloned().unwrap_or_default();

    let mut azure_live = HashMap::new();
    let mut extra_warnings = Vec::new();
    let mut live_date: Option<String> = None;

    if refresh_azure.unwrap_or(false) {
        let mut pairs: Vec<(String, String)> = Vec::new();
        for item in &items {
            let labels = &item["metadata"]["labels"];
            let sku = {
                let m = text(&labels["node.kubernetes.io/instance-type"]);
                if !m.is_empty() {
                    m
                } else {
                    text(&labels["beta.kubernetes.io/instance-type"])
                }
            };
            let region = {
                let m = text(&labels["topology.kubernetes.io/region"]);
                if !m.is_empty() {
                    m
                } else {
                    text(&labels["failure-domain.beta.kubernetes.io/region"])
                }
            };
            let provider = detect_provider(text(&item["spec"]["providerID"]), sku, labels);
            if provider == "azure" && !sku.is_empty() && !region.is_empty() {
                let pair = (sku.to_string(), region.to_string());
                if !pairs.contains(&pair) {
                    pairs.push(pair);
                }
            }
        }
        if !pairs.is_empty() {
            let (fetched, warns) = fetch_azure_retail_prices(&pairs).await;
            if !fetched.is_empty() {
                live_date = Some(chrono::Utc::now().format("%Y-%m-%d").to_string());
            }
            azure_live = fetched;
            extra_warnings = warns;
        }
    }

    Ok(estimate_cluster_pricing_from_nodes(
        &items,
        spot_discount_pct.unwrap_or(DEFAULT_SPOT_DISCOUNT_PCT),
        &azure_live,
        live_date.as_deref(),
        extra_warnings,
    ))
}
