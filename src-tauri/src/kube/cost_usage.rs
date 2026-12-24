use super::{
    aks,
    history::{range_endpoint, series, Source},
    json, label, text, url_encode, Scope,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    namespace: String,
    cpu_hours: Option<f64>,
    cpu_seconds: i64,
    gib_hours: Option<f64>,
    memory_seconds: i64,
}

// Integrate adjacent observations only. Monitoring outages must not become billable hours.
fn observed_hours(points: &[(i64, f64)], step: i64) -> Option<(f64, i64)> {
    let mut integral = 0.;
    let mut seconds = 0;
    for pair in points.windows(2) {
        let elapsed = pair[1].0 - pair[0].0;
        if elapsed == step {
            integral += (pair[0].1 + pair[1].1) * 0.5 * elapsed as f64 / 3600.;
            seconds += elapsed;
        }
    }
    (seconds > 0).then_some((integral, seconds))
}

fn add_series(
    rows: &mut BTreeMap<String, Usage>,
    matrix: &Value,
    start: i64,
    end: i64,
    step: i64,
    cpu: bool,
) -> Result<(), String> {
    if matrix["status"] != "success" || matrix["data"]["resultType"] != "matrix" {
        return Err("成本估算需要 Prometheus 区间指标。".into());
    }
    let values = matrix["data"]["result"]
        .as_array()
        .ok_or("指标结果无效。")?;
    let mut seen = std::collections::BTreeSet::new();
    for val in values {
        let ns = text(&val["metric"]["namespace"]);
        if !label(ns) || !seen.insert(ns) {
            return Err("用量指标包含无效或重复的命名空间。".into());
        }
        let singleton =
            serde_json::json!({"status":"success","data":{"resultType":"matrix","result":[val]}});
        let points = series(&singleton, start, end)?;
        let row = rows.entry(ns.into()).or_insert_with(|| Usage {
            namespace: ns.into(),
            ..Usage::default()
        });
        if let Some((hours, covered)) = observed_hours(&points, step) {
            if cpu {
                row.cpu_hours = Some(hours);
                row.cpu_seconds = covered;
            } else {
                row.gib_hours = Some(hours / 1024_f64.powi(3));
                row.memory_seconds = covered;
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn kube_cost_usage(
    scope: Scope,
    source: Source,
    tenant: Option<String>,
    window: String,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Vec<Usage>, String> {
    if !source.valid() {
        return Err("指标服务无效。".into());
    }
    let (days, step) = match window.as_str() {
        "24h" => (1, 300),
        "7d" => (7, 1800),
        "30d" => (30, 7200),
        _ => return Err("成本估算时段无效。".into()),
    };
    let end = chrono::Utc::now().timestamp().div_euclid(step) * step;
    let start = end - days * 86400;
    let endpoint = range_endpoint(tenant.as_deref())?;
    let scope = scope.bind(&profiles)?;
    let fingerprint = scope.tool_config().await?;
    let query = |expr: &str| {
        let path = format!("/api/v1/namespaces/{}/services/{}:{}/proxy/{endpoint}?query={}&start={start}&end={end}&step={step}",
            source.namespace, source.name, source.port, url_encode(expr));
        let scope = &scope;
        async move { json(&scope.get_api(&path, 8 * 1024 * 1024).await?) }
    };
    let (cpu, memory) = tokio::try_join!(
        query(
            r#"sum by (cluster,namespace) (max by (cluster,namespace,pod,container) (rate(container_cpu_usage_seconds_total{namespace!="",pod!="",container!="",container!="POD"}[5m])))"#
        ),
        query(
            r#"sum by (cluster,namespace) (max by (cluster,namespace,pod,container) (container_memory_working_set_bytes{namespace!="",pod!="",container!="",container!="POD"}))"#
        )
    )?;
    scope.verify_source(&profiles)?;
    scope.verify_tool_config(fingerprint)?;
    let clusters: std::collections::BTreeSet<_> = [&cpu, &memory]
        .into_iter()
        .flat_map(|matrix| matrix["data"]["result"].as_array().into_iter().flatten())
        .map(|row| text(&row["metric"]["cluster"]))
        .collect();
    if clusters.len() > 1 {
        return Err("指标源包含多个集群，请使用此集群的专属指标源或租户。".into());
    }
    let mut rows = BTreeMap::new();
    add_series(&mut rows, &cpu, start, end, step, true)?;
    add_series(&mut rows, &memory, start, end, step, false)?;
    Ok(rows.into_values().collect())
}
