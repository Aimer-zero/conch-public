//! Business-Unit Cost Attribution & Spend Delta Decomposition (`conch_business_cost`).
//!
//! Combines `ServiceTopology` (multi-cluster K8s workloads + dedicated VMs + shared infra) with
//! resource pricing and business transaction volume (orders / requests) to answer:
//! - "Which business got more expensive per 10k orders, and why?"
//! - Decomposes spend changes into 4 additive drivers:
//!   1. Business volume growth (`volumeGrowthUsd`)
//!   2. Replica count change beyond volume (`replicaGrowthUsd`)
//!   3. Node instance-type / rate change (`instanceTypeChangeUsd`)
//!   4. Idle capacity change (`idleCapacityDeltaUsd`)
//! - Lists shared resources (DB / Redis / MQ / shared clusters) separately with explicit
//!   allocation basis so teams can distinguish organic growth from release-induced waste.

use super::{
    auth::CallerAuthContext,
    runner::OpsRuntime,
    topology,
};
use crate::{
    observability_client,
    redact::redact_sensitive,
    store::Store,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
    time::{Duration, Instant},
};

fn default_configured_source() -> String {
    "configured".into()
}

fn normalize_cost_source(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "actual" | "collected" | "prometheus" | "billing" => "actual",
        "estimated" | "default" | "fallback" => "estimated",
        _ => "configured",
    }
}

fn combine_sources<'a>(sources: impl IntoIterator<Item = &'a str>) -> String {
    let mut seen_actual = false;
    let mut seen_configured = false;
    let mut seen_estimated = false;
    for s in sources {
        match s {
            "actual" => seen_actual = true,
            "estimated" => seen_estimated = true,
            "mixed" => {
                seen_actual = true;
                seen_estimated = true;
            }
            _ => seen_configured = true,
        }
    }
    match (seen_actual, seen_configured, seen_estimated) {
        (true, false, false) => "actual".into(),
        (false, true, false) => "configured".into(),
        (false, false, true) => "estimated".into(),
        (false, false, false) => "configured".into(),
        _ => "mixed".into(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceCostWorkloadSnapshot {
    pub asset_id: String,
    pub label: String,
    /// `"kube_workload" | "dedicated_vm"`
    pub kind: String,
    #[serde(default)]
    pub cluster_or_group: String,
    #[serde(default)]
    pub prev_replicas: f64,
    #[serde(default)]
    pub curr_replicas: f64,
    #[serde(default)]
    pub prev_instance_type: String,
    #[serde(default)]
    pub curr_instance_type: String,
    /// Hourly USD per replica/VM in previous period
    #[serde(default)]
    pub prev_unit_hourly_usd: f64,
    /// Hourly USD per replica/VM in current period
    #[serde(default)]
    pub curr_unit_hourly_usd: f64,
    /// Fraction of allocated capacity idle (`0.0..=1.0`)
    #[serde(default)]
    pub prev_idle_ratio: f64,
    #[serde(default)]
    pub curr_idle_ratio: f64,
    /// Provenance of hourly pricing: `"actual" | "configured" | "estimated"`
    #[serde(default = "default_configured_source")]
    pub pricing_source: String,
    /// Provenance of idle ratio: `"actual" | "configured" | "estimated"`
    #[serde(default = "default_configured_source")]
    pub idle_source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedResourceCostInput {
    pub asset_id: String,
    pub label: String,
    pub kind: String, // "database" | "redis" | "mq" | "shared_cluster"
    pub prev_period_usd: f64,
    pub curr_period_usd: f64,
    /// `"volume_share" | "equal_split" | "custom_weight"`
    #[serde(default = "default_alloc_mode")]
    pub allocation_mode: String,
    /// Services sharing this resource (`service_name -> optional explicit weight`)
    #[serde(default)]
    pub consumer_services: Vec<String>,
    #[serde(default)]
    pub custom_weights: BTreeMap<String, f64>,
    /// Provenance of pool pricing: `"actual" | "configured" | "estimated"`
    #[serde(default = "default_configured_source")]
    pub pricing_source: String,
}

fn default_alloc_mode() -> String {
    "volume_share".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusinessServiceCostInput {
    pub service_name: String,
    #[serde(default)]
    pub env: String,
    #[serde(default = "default_window_hours")]
    pub window_hours: f64,
    /// Unit label, e.g. `"orders"` / `"requests"` / `"logins"`
    #[serde(default = "default_volume_unit")]
    pub volume_unit: String,
    /// Business volume (e.g. orders) in previous period
    #[serde(default)]
    pub prev_volume: f64,
    /// Business volume (e.g. orders) in current period
    #[serde(default)]
    pub curr_volume: f64,
    /// Optional PromQL to fetch current/previous period business volume automatically
    #[serde(default)]
    pub volume_promql: Option<String>,
    /// Provenance of business volume: `"actual" | "configured" | "estimated"`
    #[serde(default = "default_configured_source")]
    pub volume_source: String,
    #[serde(default)]
    pub workloads: Vec<ServiceCostWorkloadSnapshot>,
}

fn default_window_hours() -> f64 {
    24.0
}

fn default_volume_unit() -> String {
    "orders".into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusinessCostRequest {
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default = "default_window_hours")]
    pub window_hours: f64,
    #[serde(default)]
    pub obs_connection_id: Option<String>,
    #[serde(default)]
    pub prom_url: Option<String>,
    #[serde(default)]
    pub services: Vec<BusinessServiceCostInput>,
    #[serde(default)]
    pub shared_resources: Vec<SharedResourceCostInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostDeltaAttribution {
    pub total_delta_usd: f64,
    pub dedicated_delta_usd: f64,
    pub shared_delta_usd: f64,
    pub volume_growth_usd: f64,
    pub replica_growth_usd: f64,
    pub instance_type_change_usd: f64,
    pub idle_capacity_delta_usd: f64,
    pub primary_driver: String,
    pub primary_driver_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedResourceAllocationItem {
    pub asset_id: String,
    pub label: String,
    pub kind: String,
    pub total_pool_usd: f64,
    pub prev_allocated_usd: f64,
    pub curr_allocated_usd: f64,
    pub delta_usd: f64,
    pub share_pct: f64,
    pub allocation_basis: String,
    /// `"actual" | "configured" | "estimated"`
    #[serde(default = "default_configured_source")]
    pub data_source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkloadCostBreakdownItem {
    pub asset_id: String,
    pub label: String,
    pub kind: String,
    pub cluster_or_group: String,
    pub prev_cost_usd: f64,
    pub curr_cost_usd: f64,
    pub delta_usd: f64,
    pub prev_replicas: f64,
    pub curr_replicas: f64,
    pub prev_instance_type: String,
    pub curr_instance_type: String,
    pub prev_idle_pct: f64,
    pub curr_idle_pct: f64,
    /// `"actual" | "configured" | "estimated"`
    #[serde(default = "default_configured_source")]
    pub pricing_source: String,
    /// `"actual" | "configured" | "estimated"`
    #[serde(default = "default_configured_source")]
    pub idle_source: String,
    /// `"actual" | "configured" | "estimated" | "mixed"`
    #[serde(default = "default_configured_source")]
    pub data_source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceBusinessCostSummary {
    pub service_name: String,
    pub env: String,
    pub window_hours: f64,
    pub volume_unit: String,
    pub prev_volume: f64,
    pub curr_volume: f64,
    pub volume_delta_pct: Option<f64>,
    pub prev_dedicated_usd: f64,
    pub curr_dedicated_usd: f64,
    pub prev_shared_usd: f64,
    pub curr_shared_usd: f64,
    pub prev_total_usd: f64,
    pub curr_total_usd: f64,
    pub total_delta_usd: f64,
    pub total_delta_pct: Option<f64>,
    /// Cost per 10,000 business units (e.g. USD / 万笔订单)
    pub prev_cost_per_10k_usd: Option<f64>,
    pub curr_cost_per_10k_usd: Option<f64>,
    pub unit_cost_delta_pct: Option<f64>,
    /// `"healthy_growth" | "efficiency_regression" | "optimized" | "stable"`
    pub verdict: String,
    pub verdict_label: String,
    pub attribution: CostDeltaAttribution,
    pub workloads: Vec<WorkloadCostBreakdownItem>,
    pub shared_allocations: Vec<SharedResourceAllocationItem>,
    /// `"actual" | "configured" | "estimated" | "mixed"`
    #[serde(default = "default_configured_source")]
    pub data_source: String,
    /// `"actual" | "configured" | "estimated"`
    #[serde(default = "default_configured_source")]
    pub volume_source: String,
    #[serde(default)]
    pub estimated_share_pct: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostDataProvenanceSummary {
    pub actual_usd: f64,
    pub configured_usd: f64,
    pub estimated_usd: f64,
    pub actual_pct: f64,
    pub configured_pct: f64,
    pub estimated_pct: f64,
    pub has_estimated_defaults: bool,
    #[serde(default)]
    pub default_assumptions: Vec<String>,
    pub disclaimer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusinessCostReport {
    pub window_hours: f64,
    pub total_prev_usd: f64,
    pub total_curr_usd: f64,
    pub total_delta_usd: f64,
    pub total_delta_pct: Option<f64>,
    pub services: Vec<ServiceBusinessCostSummary>,
    #[serde(default)]
    pub provenance: CostDataProvenanceSummary,
    pub data_sources: Vec<String>,
    pub gaps: Vec<String>,
    pub elapsed_ms: u64,
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

fn pct_delta(prev: f64, curr: f64) -> Option<f64> {
    if prev.abs() < 1e-9 {
        return None;
    }
    Some(round2(((curr - prev) / prev) * 100.0))
}

/// Pure additive 4-factor cost delta decomposition for a service's dedicated resources:
///   `dedicated_delta = volume_growth + replica_growth + instance_type_change + idle_capacity_delta`
pub fn decompose_service_cost(
    svc: &BusinessServiceCostInput,
    shared_allocations: Vec<SharedResourceAllocationItem>,
) -> ServiceBusinessCostSummary {
    let hours = svc.window_hours.max(1.0);
    let mut prev_dedicated = 0.0f64;
    let mut curr_dedicated = 0.0f64;
    let mut prev_active = 0.0f64;
    let mut curr_active = 0.0f64;
    let mut prev_idle = 0.0f64;
    let mut curr_idle = 0.0f64;

    let mut raw_replica_effect = 0.0f64;
    let mut raw_rate_effect = 0.0f64;
    let mut workload_items = Vec::with_capacity(svc.workloads.len());

    for w in &svc.workloads {
        let p_rep = w.prev_replicas.max(0.0);
        let c_rep = w.curr_replicas.max(0.0);
        let p_rate = w.prev_unit_hourly_usd.max(0.0);
        let c_rate = w.curr_unit_hourly_usd.max(0.0);
        let p_idle_r = w.prev_idle_ratio.clamp(0.0, 1.0);
        let c_idle_r = w.curr_idle_ratio.clamp(0.0, 1.0);

        let p_cost = p_rep * p_rate * hours;
        let c_cost = c_rep * c_rate * hours;
        let p_idle_cost = p_cost * p_idle_r;
        let c_idle_cost = c_cost * c_idle_r;
        let p_act_cost = p_cost - p_idle_cost;
        let c_act_cost = c_cost - c_idle_cost;

        prev_dedicated += p_cost;
        curr_dedicated += c_cost;
        prev_idle += p_idle_cost;
        curr_idle += c_idle_cost;
        prev_active += p_act_cost;
        curr_active += c_act_cost;

        // Decompose active cost delta into replica change vs unit-rate/SKU change:
        // Active cost = rep * (1 - idle) * rate * hours; hold rate at prev for replica effect,
        // and evaluate rate delta at current active capacity so sum equals active delta cleanly.
        let p_eff_rate = p_rate * (1.0 - p_idle_r);
        let c_eff_rate = c_rate * (1.0 - c_idle_r);
        // Split active delta:
        // 1) Capacity / replica scaling at previous unit rate & previous utilization
        // 2) Unit hourly rate (SKU / Spot) change on current active replicas
        let rate_delta_active = c_rep * (1.0 - c_idle_r) * (c_rate - p_rate) * hours;
        let active_delta = c_act_cost - p_act_cost;
        let rep_and_util_active = active_delta - rate_delta_active;
        let _ = (p_eff_rate, c_eff_rate);
        raw_rate_effect += rate_delta_active;
        raw_replica_effect += rep_and_util_active;

        let p_src = normalize_cost_source(&w.pricing_source);
        let i_src = normalize_cost_source(&w.idle_source);
        let w_src = combine_sources([p_src, i_src]);
        workload_items.push(WorkloadCostBreakdownItem {
            asset_id: w.asset_id.clone(),
            label: w.label.clone(),
            kind: w.kind.clone(),
            cluster_or_group: w.cluster_or_group.clone(),
            prev_cost_usd: round2(p_cost),
            curr_cost_usd: round2(c_cost),
            delta_usd: round2(c_cost - p_cost),
            prev_replicas: p_rep,
            curr_replicas: c_rep,
            prev_instance_type: w.prev_instance_type.clone(),
            curr_instance_type: w.curr_instance_type.clone(),
            prev_idle_pct: round2(p_idle_r * 100.0),
            curr_idle_pct: round2(c_idle_r * 100.0),
            pricing_source: p_src.into(),
            idle_source: i_src.into(),
            data_source: w_src,
        });
    }

    let idle_delta = curr_idle - prev_idle;
    let dedicated_delta = curr_dedicated - prev_dedicated;

    // Split `raw_replica_effect` into organic business volume growth vs excess replica change!
    let volume_growth_ratio = if svc.prev_volume > 0.0 {
        (svc.curr_volume - svc.prev_volume) / svc.prev_volume
    } else {
        0.0
    };
    let expected_volume_cost = prev_active * volume_growth_ratio;
    let volume_growth_usd = if expected_volume_cost > 0.0 && raw_replica_effect > 0.0 {
        expected_volume_cost.min(raw_replica_effect)
    } else if expected_volume_cost < 0.0 && raw_replica_effect < 0.0 {
        expected_volume_cost.max(raw_replica_effect)
    } else {
        0.0
    };
    let replica_growth_usd = raw_replica_effect - volume_growth_usd;
    let instance_type_change_usd = raw_rate_effect;

    let prev_shared: f64 = shared_allocations.iter().map(|s| s.prev_allocated_usd).sum();
    let curr_shared: f64 = shared_allocations.iter().map(|s| s.curr_allocated_usd).sum();
    let shared_delta = curr_shared - prev_shared;

    let prev_total = prev_dedicated + prev_shared;
    let curr_total = curr_dedicated + curr_shared;
    let total_delta = curr_total - prev_total;

    let prev_cost_per_10k = (svc.prev_volume > 0.0).then(|| round4(prev_total / (svc.prev_volume / 10_000.0)));
    let curr_cost_per_10k = (svc.curr_volume > 0.0).then(|| round4(curr_total / (svc.curr_volume / 10_000.0)));
    let unit_cost_delta_pct = match (prev_cost_per_10k, curr_cost_per_10k) {
        (Some(p), Some(c)) => pct_delta(p, c),
        _ => None,
    };

    let drivers = [
        ("volume_growth", "业务量增长", volume_growth_usd),
        ("replica_growth", "副本数变化", replica_growth_usd),
        ("instance_type_change", "节点机型/单价变更", instance_type_change_usd),
        ("idle_capacity", "空闲容量变化", idle_delta),
        ("shared_infra", "共享资源分摊变化", shared_delta),
    ];
    let (primary_driver, primary_driver_label, _) = drivers
        .iter()
        .max_by(|a, b| a.2.abs().total_cmp(&b.2.abs()))
        .copied()
        .unwrap_or(("stable", "无明显变动", 0.0));

    let (verdict, verdict_label) = match unit_cost_delta_pct {
        Some(u) if u > 5.0 => (
            "efficiency_regression",
            format!("单位成本上涨 +{u:.1}%（主因：{primary_driver_label}）"),
        ),
        Some(u) if total_delta > 0.01 && volume_growth_ratio > 0.05 && u <= 5.0 => (
            "healthy_growth",
            if u < -5.0 {
                format!("业务增长带动正常花费（规模效应使单位成本下降 {u:.1}%）")
            } else {
                "业务量增长带动正常花费（单位成本稳定）".into()
            },
        ),
        Some(u) if u < -5.0 => (
            "optimized",
            format!("单位成本下降 {u:.1}%（资源效率提升）"),
        ),
        _ if total_delta > 0.01 && (idle_delta > 0.01 || replica_growth_usd > 0.01) => (
            "efficiency_regression",
            format!("费用上涨（主因：{primary_driver_label}）"),
        ),
        _ => ("stable", "成本基本稳定".into()),
    };

    let estimated_spend: f64 = workload_items
        .iter()
        .filter(|w| w.pricing_source == "estimated")
        .map(|w| w.curr_cost_usd)
        .sum::<f64>()
        + shared_allocations
            .iter()
            .filter(|s| s.data_source == "estimated")
            .map(|s| s.curr_allocated_usd)
            .sum::<f64>();
    let estimated_share_pct = if curr_total > 1e-9 {
        round2((estimated_spend / curr_total).clamp(0.0, 1.0) * 100.0)
    } else {
        0.0
    };
    let svc_vol_src = normalize_cost_source(&svc.volume_source);
    let svc_data_source = combine_sources(
        workload_items
            .iter()
            .map(|w| w.data_source.as_str())
            .chain(shared_allocations.iter().map(|s| s.data_source.as_str())),
    );

    let _ = (prev_active, curr_active);
    ServiceBusinessCostSummary {
        service_name: svc.service_name.clone(),
        env: svc.env.clone(),
        window_hours: hours,
        volume_unit: svc.volume_unit.clone(),
        prev_volume: svc.prev_volume,
        curr_volume: svc.curr_volume,
        volume_delta_pct: pct_delta(svc.prev_volume, svc.curr_volume),
        prev_dedicated_usd: round2(prev_dedicated),
        curr_dedicated_usd: round2(curr_dedicated),
        prev_shared_usd: round2(prev_shared),
        curr_shared_usd: round2(curr_shared),
        prev_total_usd: round2(prev_total),
        curr_total_usd: round2(curr_total),
        total_delta_usd: round2(total_delta),
        total_delta_pct: pct_delta(prev_total, curr_total),
        prev_cost_per_10k_usd: prev_cost_per_10k,
        curr_cost_per_10k_usd: curr_cost_per_10k,
        unit_cost_delta_pct,
        verdict: verdict.into(),
        verdict_label,
        attribution: CostDeltaAttribution {
            total_delta_usd: round2(total_delta),
            dedicated_delta_usd: round2(dedicated_delta),
            shared_delta_usd: round2(shared_delta),
            volume_growth_usd: round2(volume_growth_usd),
            replica_growth_usd: round2(replica_growth_usd),
            instance_type_change_usd: round2(instance_type_change_usd),
            idle_capacity_delta_usd: round2(idle_delta),
            primary_driver: primary_driver.into(),
            primary_driver_label: primary_driver_label.into(),
        },
        workloads: workload_items,
        shared_allocations,
        data_source: svc_data_source,
        volume_source: svc_vol_src.into(),
        estimated_share_pct,
    }
}

pub fn evaluate_business_cost(
    services: &[BusinessServiceCostInput],
    shared_resources: &[SharedResourceCostInput],
    window_hours: f64,
    data_sources: Vec<String>,
    gaps: Vec<String>,
    elapsed_ms: u64,
) -> BusinessCostReport {
    let volume_by_svc: HashMap<&str, (f64, f64)> = services
        .iter()
        .map(|s| (s.service_name.as_str(), (s.prev_volume, s.curr_volume)))
        .collect();

    // Allocate shared resources per service with explicit basis!
    let mut alloc_by_service: HashMap<String, Vec<SharedResourceAllocationItem>> = HashMap::new();
    for res in shared_resources {
        let consumers: Vec<String> = if !res.consumer_services.is_empty() {
            res.consumer_services.clone()
        } else {
            services.iter().map(|s| s.service_name.clone()).collect()
        };
        if consumers.is_empty() {
            continue;
        }
        let total_prev_vol: f64 = consumers
            .iter()
            .map(|c| volume_by_svc.get(c.as_str()).map(|v| v.0).unwrap_or(0.0))
            .sum();
        let total_curr_vol: f64 = consumers
            .iter()
            .map(|c| volume_by_svc.get(c.as_str()).map(|v| v.1).unwrap_or(0.0))
            .sum();
        let total_custom_w: f64 = consumers
            .iter()
            .map(|c| res.custom_weights.get(c).copied().unwrap_or(0.0).max(0.0))
            .sum();

        for svc_name in &consumers {
            let (prev_share, curr_share, basis) = match res.allocation_mode.as_str() {
                "custom_weight" if total_custom_w > 0.0 => {
                    let w = res.custom_weights.get(svc_name).copied().unwrap_or(0.0).max(0.0);
                    let ratio = w / total_custom_w;
                    (
                        ratio,
                        ratio,
                        format!("按预设权重分摊 ({:.1}%)", ratio * 100.0),
                    )
                }
                "volume_share" if total_curr_vol > 0.0 => {
                    let (pv, cv) = volume_by_svc.get(svc_name.as_str()).copied().unwrap_or((0.0, 0.0));
                    let p_ratio = if total_prev_vol > 0.0 {
                        pv / total_prev_vol
                    } else {
                        1.0 / consumers.len() as f64
                    };
                    let c_ratio = cv / total_curr_vol;
                    (
                        p_ratio,
                        c_ratio,
                        format!("按业务量占比分摊 ({:.1}%)", c_ratio * 100.0),
                    )
                }
                _ => {
                    let ratio = 1.0 / consumers.len() as f64;
                    (
                        ratio,
                        ratio,
                        format!("按关联服务均摊 (1/{} = {:.1}%)", consumers.len(), ratio * 100.0),
                    )
                }
            };
            let prev_alloc = round2(res.prev_period_usd * prev_share);
            let curr_alloc = round2(res.curr_period_usd * curr_share);
            alloc_by_service
                .entry(svc_name.clone())
                .or_default()
                .push(SharedResourceAllocationItem {
                    asset_id: res.asset_id.clone(),
                    label: res.label.clone(),
                    kind: res.kind.clone(),
                    total_pool_usd: round2(res.curr_period_usd),
                    prev_allocated_usd: prev_alloc,
                    curr_allocated_usd: curr_alloc,
                    delta_usd: round2(curr_alloc - prev_alloc),
                    share_pct: round2(curr_share * 100.0),
                    allocation_basis: basis,
                    data_source: normalize_cost_source(&res.pricing_source).into(),
                });
        }
    }

    let mut summaries: Vec<ServiceBusinessCostSummary> = services
        .iter()
        .map(|svc| {
            let allocs = alloc_by_service.remove(&svc.service_name).unwrap_or_default();
            decompose_service_cost(svc, allocs)
        })
        .collect();
    summaries.sort_by(|a, b| {
        b.total_delta_usd
            .total_cmp(&a.total_delta_usd)
            .then(b.curr_total_usd.total_cmp(&a.curr_total_usd))
    });

    let total_prev_usd = round2(summaries.iter().map(|s| s.prev_total_usd).sum());
    let total_curr_usd = round2(summaries.iter().map(|s| s.curr_total_usd).sum());
    let total_delta_usd = round2(total_curr_usd - total_prev_usd);

    // Aggregate explicit data provenance across all dedicated workloads and shared allocations.
    let mut actual_usd = 0.0f64;
    let mut configured_usd = 0.0f64;
    let mut estimated_usd = 0.0f64;
    let mut est_kube_cnt = 0usize;
    let mut est_vm_cnt = 0usize;
    let mut est_shared_cnt = 0usize;
    let mut est_idle_cnt = 0usize;
    for s in &summaries {
        for w in &s.workloads {
            match w.pricing_source.as_str() {
                "actual" => actual_usd += w.curr_cost_usd,
                "estimated" => {
                    estimated_usd += w.curr_cost_usd;
                    if w.kind == "kube_workload" {
                        est_kube_cnt += 1;
                    } else {
                        est_vm_cnt += 1;
                    }
                }
                _ => configured_usd += w.curr_cost_usd,
            }
            if w.idle_source == "estimated" {
                est_idle_cnt += 1;
            }
        }
        for sh in &s.shared_allocations {
            match sh.data_source.as_str() {
                "actual" => actual_usd += sh.curr_allocated_usd,
                "estimated" => {
                    estimated_usd += sh.curr_allocated_usd;
                    est_shared_cnt += 1;
                }
                _ => configured_usd += sh.curr_allocated_usd,
            }
        }
    }
    let prov_total = (actual_usd + configured_usd + estimated_usd).max(0.0);
    let actual_pct = if prov_total > 1e-9 {
        round2((actual_usd / prov_total) * 100.0)
    } else {
        0.0
    };
    let configured_pct = if prov_total > 1e-9 {
        round2((configured_usd / prov_total) * 100.0)
    } else {
        0.0
    };
    let estimated_pct = if prov_total > 1e-9 {
        round2((estimated_usd / prov_total) * 100.0)
    } else {
        0.0
    };
    let mut default_assumptions = Vec::new();
    if est_kube_cnt > 0 {
        default_assumptions.push(format!("K8s 工作负载默认单价 $0.192/h（{est_kube_cnt} 项）"));
    }
    if est_vm_cnt > 0 {
        default_assumptions.push(format!("专属虚机默认单价 $0.12/h（{est_vm_cnt} 项）"));
    }
    if est_shared_cnt > 0 {
        default_assumptions.push(format!("共享 DB/Redis/MQ 默认单价 $0.25/h（{est_shared_cnt} 项）"));
    }
    if est_idle_cnt > 0 {
        default_assumptions.push(format!("默认空闲率 15%（{est_idle_cnt} 项）"));
    }
    let has_estimated_defaults = !default_assumptions.is_empty();
    let disclaimer = if has_estimated_defaults {
        format!(
            "当前成本报表包含 {:.1}% 默认估算项（{}），仅供趋势归因参考，不可直接等同于云厂商真实账单；请在服务拓扑中补充实际小时价与空闲率。",
            estimated_pct,
            default_assumptions.join("；")
        )
    } else if actual_pct > 0.0 && configured_pct > 0.0 {
        format!(
            "数据由 {:.1}% 实际采集指标与 {:.1}% 人工配置单价构成，未使用默认兜底估算。",
            actual_pct, configured_pct
        )
    } else if actual_pct > 0.0 {
        "数据全部来自实际采集计费与监控指标。".into()
    } else {
        "当前成本基于人工配置的资源单价与快照计算，未使用默认兜底估算。".into()
    };

    let provenance = CostDataProvenanceSummary {
        actual_usd: round2(actual_usd),
        configured_usd: round2(configured_usd),
        estimated_usd: round2(estimated_usd),
        actual_pct,
        configured_pct,
        estimated_pct,
        has_estimated_defaults,
        default_assumptions,
        disclaimer,
    };

    BusinessCostReport {
        window_hours,
        total_prev_usd,
        total_curr_usd,
        total_delta_usd,
        total_delta_pct: pct_delta(total_prev_usd, total_curr_usd),
        services: summaries,
        provenance,
        data_sources,
        gaps,
        elapsed_ms,
    }
}

async fn query_prom_scalar_at(
    store: &Mutex<Store>,
    obs_id: Option<&str>,
    prom_url: Option<&str>,
    promql: &str,
    offset_hours: Option<u64>,
) -> Result<f64, String> {
    let query = match offset_hours {
        Some(h) if h > 0 => format!("({promql}) offset {h}h"),
        _ => promql.to_string(),
    };
    if let Some(oid) = obs_id.map(str::trim).filter(|s| !s.is_empty()) {
        let res = observability_client::obs_query_internal(store, oid, None, &query, None, Some(10)).await?;
        let val = res
            .items
            .iter()
            .filter_map(|it| it.numeric_values.last().copied())
            .sum::<f64>();
        return Ok(val);
    }
    if let Some(base) = prom_url.map(str::trim).filter(|s| !s.is_empty()) {
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err("Prometheus URL 必须以 http:// 或 https:// 开头".into());
        }
        if base.contains("169.254.169.254") || base.contains("metadata.google.internal") {
            return Err("已拦截云元数据地址访问".into());
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|e| e.to_string())?;
        let url = format!("{}/api/v1/query", base.trim_end_matches('/'));
        let resp = client
            .get(&url)
            .query(&[("query", query.as_str())])
            .send()
            .await
            .map_err(|e| redact_sensitive(&e.to_string()))?;
        let v: Value = resp.json().await.map_err(|e| e.to_string())?;
        let sum = v["data"]["result"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                item["value"]
                    .as_array()
                    .and_then(|pair| pair.get(1))
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<f64>().ok())
            })
            .sum::<f64>();
        return Ok(sum);
    }
    Err("未配置 Prometheus 连接".into())
}

/// Build business cost report from explicit inputs OR automatically synthesized from saved `ServiceTopology`.
pub async fn run_business_cost_analysis<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    req: &BusinessCostRequest,
) -> Result<BusinessCostReport, String> {
    let started = Instant::now();
    let hours = if req.window_hours > 0.0 { req.window_hours } else { 24.0 };
    let mut services = req.services.clone();
    let mut shared_resources = req.shared_resources.clone();
    let mut data_sources = Vec::new();
    let mut gaps = Vec::new();

    if services.is_empty() {
        let topo = topology::query_service_topology(
            store,
            runtime,
            auth,
            req.service.as_deref(),
            req.env.as_deref(),
            true,
        )
        .await?;
        data_sources.push("service_topology".into());
        gaps.extend(topo.gaps);

        // Track how many services reference each DB/Redis/MQ asset to detect shared infra automatically!
        type SharedRefEntry = (String, Vec<String>, f64, f64, String);
        let mut shared_refs: HashMap<(String, String), SharedRefEntry> = HashMap::new();
        let mut used_default_estimates = false;
        for svc in &topo.services {
            let mut workloads = Vec::new();
            let mut svc_vol_promql = None;
            let mut prev_vol = 0.0f64;
            let mut curr_vol = 0.0f64;
            let mut has_configured_vol = false;
            for edge in &svc.edges {
                let meta = &edge.metadata;
                if let Some(q) = meta["volumePromql"].as_str() {
                    svc_vol_promql = Some(q.to_string());
                }
                if let Some(v) = meta["prevVolume"].as_f64() {
                    prev_vol = v;
                    has_configured_vol = true;
                }
                if let Some(v) = meta["currVolume"].as_f64() {
                    curr_vol = v;
                    has_configured_vol = true;
                }
                match edge.target_kind.as_str() {
                    "kube_cluster" | "kube_workload" | "host" | "host_group" => {
                        let is_shared = meta["shared"].as_bool().unwrap_or(false);
                        let explicit_hourly = meta["hourlyUsd"].as_f64();
                        let pricing_source = match (
                            explicit_hourly.is_some(),
                            meta["priceSource"].as_str(),
                        ) {
                            (true, Some(src)) => normalize_cost_source(src).to_string(),
                            (true, None) => "configured".into(),
                            (false, _) => {
                                used_default_estimates = true;
                                "estimated".into()
                            }
                        };
                        let hourly = explicit_hourly.unwrap_or_else(|| {
                            if edge.target_kind.starts_with("kube") { 0.192 } else { 0.12 }
                        });
                        let prev_hourly = meta["prevHourlyUsd"].as_f64().unwrap_or(hourly);
                        let curr_rep = meta["replicas"].as_f64().unwrap_or(1.0);
                        let prev_rep = meta["prevReplicas"].as_f64().unwrap_or(curr_rep);
                        let explicit_idle = meta["idleRatio"].as_f64();
                        let idle_source = match (
                            explicit_idle.is_some(),
                            meta["idleSource"].as_str(),
                        ) {
                            (true, Some(src)) => normalize_cost_source(src).to_string(),
                            (true, None) => "configured".into(),
                            (false, _) => {
                                used_default_estimates = true;
                                "estimated".into()
                            }
                        };
                        if is_shared {
                            let entry = shared_refs
                                .entry((edge.target_kind.clone(), edge.target_id.clone()))
                                .or_insert_with(|| {
                                    (
                                        edge.target_label.clone(),
                                        Vec::new(),
                                        prev_hourly * hours,
                                        hourly * hours,
                                        pricing_source.clone(),
                                    )
                                });
                            if !entry.1.contains(&svc.name) {
                                entry.1.push(svc.name.clone());
                            }
                        } else {
                            workloads.push(ServiceCostWorkloadSnapshot {
                                asset_id: edge.target_id.clone(),
                                label: edge.target_label.clone(),
                                kind: if edge.target_kind.starts_with("kube") {
                                    "kube_workload".into()
                                } else {
                                    "dedicated_vm".into()
                                },
                                cluster_or_group: edge.source_label.clone(),
                                prev_replicas: prev_rep,
                                curr_replicas: curr_rep,
                                prev_instance_type: meta["prevInstanceType"]
                                    .as_str()
                                    .unwrap_or("standard")
                                    .into(),
                                curr_instance_type: meta["instanceType"]
                                    .as_str()
                                    .unwrap_or("standard")
                                    .into(),
                                prev_unit_hourly_usd: prev_hourly,
                                curr_unit_hourly_usd: hourly,
                                prev_idle_ratio: meta["prevIdleRatio"]
                                    .as_f64()
                                    .unwrap_or_else(|| explicit_idle.unwrap_or(0.15)),
                                curr_idle_ratio: explicit_idle.unwrap_or(0.15),
                                pricing_source,
                                idle_source,
                            });
                        }
                    }
                    "database" | "redis" | "mq" => {
                        let explicit_hourly = meta["hourlyUsd"].as_f64();
                        let pricing_source = match (
                            explicit_hourly.is_some(),
                            meta["priceSource"].as_str(),
                        ) {
                            (true, Some(src)) => normalize_cost_source(src).to_string(),
                            (true, None) => "configured".into(),
                            (false, _) => {
                                used_default_estimates = true;
                                "estimated".into()
                            }
                        };
                        let hourly = explicit_hourly.unwrap_or(0.25);
                        let prev_hourly = meta["prevHourlyUsd"].as_f64().unwrap_or(hourly);
                        let entry = shared_refs
                            .entry((edge.target_kind.clone(), edge.target_id.clone()))
                            .or_insert_with(|| {
                                (
                                    edge.target_label.clone(),
                                    Vec::new(),
                                    prev_hourly * hours,
                                    hourly * hours,
                                    pricing_source.clone(),
                                )
                            });
                        if !entry.1.contains(&svc.name) {
                            entry.1.push(svc.name.clone());
                        }
                    }
                    _ => {}
                }
            }
            if !workloads.is_empty() || !svc.edges.is_empty() {
                services.push(BusinessServiceCostInput {
                    service_name: svc.name.clone(),
                    env: svc.env.clone(),
                    window_hours: hours,
                    volume_unit: "orders".into(),
                    prev_volume: prev_vol,
                    curr_volume: curr_vol,
                    volume_promql: svc_vol_promql,
                    volume_source: if has_configured_vol {
                        "configured".into()
                    } else {
                        "estimated".into()
                    },
                    workloads,
                });
            }
        }
        if used_default_estimates {
            data_sources.push("default_estimated_rates".into());
        }
        for ((kind, id), (label, consumers, prev_usd, curr_usd, pricing_source)) in shared_refs {
            shared_resources.push(SharedResourceCostInput {
                asset_id: id,
                label,
                kind,
                prev_period_usd: prev_usd,
                curr_period_usd: curr_usd,
                allocation_mode: if consumers.len() > 1 {
                    "volume_share".into()
                } else {
                    "equal_split".into()
                },
                consumer_services: consumers,
                custom_weights: BTreeMap::new(),
                pricing_source,
            });
        }
        if services.is_empty() {
            gaps.push("当前尚未配置服务拓扑与工作负载映射，请先在「服务拓扑」中关联服务与集群/主机，或直接传入成本快照。".into());
        }
    } else {
        data_sources.push("explicit_snapshot".into());
    }

    // Hydrate business volume via Prometheus when `volume_promql` is provided!
    if req.obs_connection_id.is_some() || req.prom_url.is_some() {
        let offset_h = (hours.round() as u64).max(1);
        for svc in &mut services {
            if let Some(ref q) = svc.volume_promql {
                let (curr_res, prev_res) = tokio::join!(
                    query_prom_scalar_at(store, req.obs_connection_id.as_deref(), req.prom_url.as_deref(), q, None),
                    query_prom_scalar_at(store, req.obs_connection_id.as_deref(), req.prom_url.as_deref(), q, Some(offset_h)),
                );
                match (curr_res, prev_res) {
                    (Ok(c), Ok(p)) => {
                        svc.curr_volume = c;
                        svc.prev_volume = p;
                        svc.volume_source = "actual".into();
                        if !data_sources.iter().any(|s| s == "prometheus_volume") {
                            data_sources.push("prometheus_volume".into());
                        }
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        gaps.push(format!("服务「{}」Prometheus 业务量查询失败：{e}", svc.service_name));
                    }
                }
            }
        }
    }

    Ok(evaluate_business_cost(
        &services,
        &shared_resources,
        hours,
        data_sources,
        gaps,
        started.elapsed().as_millis() as u64,
    ))
}
