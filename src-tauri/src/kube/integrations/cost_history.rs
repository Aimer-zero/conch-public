use super::{aks, grouped_allocations, Allocation, CostGrouping, CostSource, Scope};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use tauri::State;

#[derive(Serialize)]
pub struct CostBucket {
    start: i64,
    end: i64,
    // None is an interval with no samples. A measured zero has a named entry worth zero.
    costs: Option<BTreeMap<String, f64>>,
}

struct Periods {
    first: i64,
    until: i64,
    step: i64,
    count: usize,
}

impl Periods {
    fn new(window: &str, until: i64) -> Result<Self, String> {
        let (step, count) = match window {
            "24h" => (3600, 24),
            "7d" => (86400, 7),
            "30d" => (86400, 30),
            _ => return Err("成本查询时段无效。".into()),
        };
        let first = ((until - 1).div_euclid(step) - count + 1) * step;
        Ok(Self {
            first,
            until,
            step,
            count: count as usize,
        })
    }

    fn buckets(&self, data: &Value, grouping: CostGrouping) -> Result<Vec<CostBucket>, String> {
        let sets = data["data"].as_array().ok_or("成本服务未返回分时数据。")?;
        let mut buckets: Vec<_> = (0..self.count)
            .map(|i| {
                let start = self.first + i as i64 * self.step;
                CostBucket {
                    start,
                    end: (start + self.step).min(self.until),
                    costs: None,
                }
            })
            .collect();
        for set in sets {
            let rows = set.as_object().ok_or("成本服务返回了无效的分时时段。")?;
            let mut amounts = BTreeMap::new();
            let mut index = None;
            for (key, row) in rows {
                let timestamp = |field: &str| {
                    row["window"][field]
                        .as_str()
                        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                        .map(|t| t.timestamp())
                };
                let (Some(start), Some(end)) = (timestamp("start"), timestamp("end")) else {
                    return Err("成本数据缺少分时时段边界。".into());
                };
                let offset = start - self.first;
                if start >= self.until
                    || offset < 0
                    || offset % self.step != 0
                    || !(end == start + self.step || end == (start + self.step).min(self.until))
                {
                    return Err("成本服务返回的时段与所选分组不符。".into());
                }
                let slot = (offset / self.step) as usize;
                if index.replace(slot).is_some_and(|previous| previous != slot) {
                    return Err("同一分时结果包含了不同的时段。".into());
                }
                let suffix = key.rsplit('/').next().unwrap_or(key);
                let name = if suffix == "__idle__" {
                    "__idle__"
                } else if matches!(grouping, CostGrouping::Namespace) {
                    row["properties"]["namespace"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(key)
                } else if let Some((namespace, resource)) = key.split_once('/') {
                    if namespace.is_empty() || resource.is_empty() || resource.contains('/') {
                        return Err("成本服务返回了无效的复合分组。".into());
                    }
                    namespace
                } else if key.starts_with("__") {
                    key.as_str()
                } else {
                    return Err("成本服务未按命名空间和所选资源分组。".into());
                };
                let cost = row["totalCost"]
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or("分时数据缺少有效的总费用。")?;
                *amounts.entry(name.to_owned()).or_insert(0.0) += cost;
            }
            if let Some(i) = index {
                if buckets[i].costs.replace(amounts).is_some() {
                    return Err("成本服务重复返回了同一时段。".into());
                }
            }
        }
        Ok(buckets)
    }

    async fn read(
        &self,
        scope: &Scope,
        source: &CostSource,
        grouping: CostGrouping,
        idle: bool,
    ) -> Result<Value, String> {
        // Node totals need the namespace dimension as well to construct the chart from the same records.
        let aggregate = if matches!(grouping, CostGrouping::Node) {
            "namespace,node"
        } else {
            grouping.aggregate()
        };
        let range = format!("{},{}", self.first, self.until);
        let step = if self.step == 3600 { "1h" } else { "1d" };
        source
            .read_allocations(scope, &range, aggregate, idle, Some(step))
            .await
    }

    fn report(&self, data: &Value, grouping: CostGrouping) -> Result<CostReport, String> {
        Ok(CostReport {
            buckets: self.buckets(data, grouping)?,
            rows: grouped_allocations(data, grouping, matches!(grouping, CostGrouping::Node))?,
        })
    }
}

#[derive(Serialize)]
pub struct CostReport {
    buckets: Vec<CostBucket>,
    rows: Vec<Allocation>,
}

#[tauri::command]
pub async fn kube_cost_report(
    scope: Scope,
    source: CostSource,
    window: String,
    include_idle: bool,
    grouping: CostGrouping,
    profiles: State<'_, aks::Profiles>,
) -> Result<CostReport, String> {
    let periods = Periods::new(&window, Utc::now().timestamp())?;
    let data = periods
        .read(&scope.bind(&profiles)?, &source, grouping, include_idle)
        .await?;
    periods.report(&data, grouping)
}

#[tauri::command]
pub async fn kube_cost_history(
    scope: Scope,
    source: CostSource,
    window: String,
    include_idle: bool,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<CostBucket>, String> {
    let periods = Periods::new(&window, Utc::now().timestamp())?;
    let grouping = CostGrouping::Namespace;
    let data = periods
        .read(&scope.bind(&profiles)?, &source, grouping, include_idle)
        .await?;
    periods.buckets(&data, grouping)
}
