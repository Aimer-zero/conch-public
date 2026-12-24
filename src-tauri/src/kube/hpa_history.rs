use super::{
    aks,
    history::{range_endpoint, sample_points, Range, Source},
    json, label,
    object_actions::read_object,
    resources::Kind,
    url_encode, PodRef, Scope,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

const METRICS: [(&str, &str); 4] = [
    ("status_current_replicas", "current"),
    ("status_desired_replicas", "desired"),
    ("spec_min_replicas", "min"),
    ("spec_max_replicas", "max"),
];

type ReplicaSeries = BTreeMap<&'static str, Vec<(i64, u32)>>;

#[derive(Serialize)]
pub struct ReplicaHistory {
    start: i64,
    end: i64,
    step: i64,
    series: ReplicaSeries,
}

fn expression(namespace: &str, name: &str, created: i64) -> String {
    let fields = METRICS.map(|(field, _)| field).join("|");
    let labels = format!(r#"namespace="{namespace}",horizontalpodautoscaler="{name}""#);
    // Match the creation gauge from the same exporter at each evaluation time.
    format!(
        r#"{{__name__=~"kube_horizontalpodautoscaler_({fields})",{labels}}} and ignoring(__name__) (kube_horizontalpodautoscaler_created{{{labels}}} == {created})"#
    )
}

fn replica_series(data: &Value, first: i64, end: i64) -> Result<ReplicaSeries, String> {
    if data["status"] != "success" || data["data"]["resultType"] != "matrix" {
        return Err("指标服务未返回副本历史。".into());
    }
    let sets = data["data"]["result"]
        .as_array()
        .ok_or("副本历史序列无效。")?;
    let mut series = BTreeMap::<_, BTreeMap<_, _>>::new();
    for set in sets {
        let metric = set["metric"]["__name__"]
            .as_str()
            .and_then(|s| s.strip_prefix("kube_horizontalpodautoscaler_"));
        let (_, key) = METRICS
            .iter()
            .find(|(field, _)| Some(*field) == metric)
            .ok_or("指标服务返回了未知的 HPA 指标。")?;
        let values = series.entry(*key).or_default();
        for (t, value) in sample_points(set, first, end)? {
            if value.fract() != 0. || value > f64::from(u32::MAX) {
                return Err("副本历史包含无效的副本数。".into());
            }
            let count = value as u32;
            if values.insert(t, count).is_some_and(|old| old != count) {
                return Err("不同采集器对同一时刻返回了不同的副本数。".into());
            }
        }
    }
    Ok(series
        .into_iter()
        .map(|(key, values)| (key, values.into_iter().collect()))
        .collect())
}

#[tauri::command]
pub async fn kube_hpa_history(
    scope: Scope,
    target: PodRef,
    range: Range,
    source: Source,
    tenant: Option<String>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<ReplicaHistory, String> {
    target.validate()?;
    let scope = scope.bind(&profiles)?;
    if !source.valid() || !label(&scope.namespace) {
        return Err("请选择 HPA 所在的命名空间及有效的指标服务。".into());
    }
    let endpoint = range_endpoint(tenant.as_deref())?;
    let fingerprint = scope.tool_config().await?;
    let path = format!(
        "{}/{}",
        Kind::HorizontalPodAutoscalers.route(&scope)?,
        target.name
    );
    let hpa = read_object(
        &scope,
        &path,
        &target.name,
        Some(&target.uid),
        &scope.namespace,
    )
    .await?;
    let created = hpa["metadata"]["creationTimestamp"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .ok_or("无法核实 HPA 创建时间。")?
        .timestamp();
    let (duration, step) = range.window();
    let end = Utc::now().timestamp();
    let start = end - duration;
    let query = expression(&scope.namespace, &target.name, created);
    let url = format!("/api/v1/namespaces/{}/services/{}:{}/proxy/{endpoint}?query={}&start={start}&end={end}&step={step}",
        source.namespace, source.name, source.port, url_encode(&query));
    let data = json(&scope.get_api(&url, 4 * 1024 * 1024).await?)?;
    let series = replica_series(&data, start.max(created), end)?;
    scope.verify_source(&profiles)?;
    scope.verify_tool_config(fingerprint)?;
    Ok(ReplicaHistory {
        start,
        end,
        step,
        series,
    })
}
