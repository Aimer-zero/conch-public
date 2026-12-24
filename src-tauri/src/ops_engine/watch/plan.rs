//! A flat list keeps target limits and authorization identical for single and grouped watches.
use super::{WatchConfig, MAX_ACTIVE_WATCHES};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug)]
pub(super) struct Plan {
    pub label: String,
    pub grouped: bool,
    pub targets: Vec<WatchConfig>,
    pub interval_secs: u64,
    pub max_duration_secs: u64,
    pub max_unchanged_cycles: Option<u32>,
    pub stop_condition: String,
}

const COMMON: &[&str] = &[
    "action",
    "label",
    "interval_secs",
    "max_duration_secs",
    "max_unchanged_cycles",
    "stop_condition",
    "targets",
];

impl Plan {
    pub fn parse(args: &Value) -> Result<Self, String> {
        let interval_secs = args["interval_secs"].as_u64().unwrap_or(15).clamp(5, 300);
        let max_duration_secs = args["max_duration_secs"]
            .as_u64()
            .unwrap_or(600)
            .clamp(15, 3600);
        let max_unchanged_cycles = args["max_unchanged_cycles"]
            .as_u64()
            .map(|n| n.clamp(1, 500) as u32);
        let stop_condition = args["stop_condition"]
            .as_str()
            .unwrap_or("manual")
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            stop_condition.as_str(),
            "manual" | "on_change" | "on_zero" | "on_threshold" | "on_anomaly"
        ) {
            return Err("无效的停止条件 / Invalid stop_condition".into());
        }
        let grouped = args.get("targets").is_some();
        let mut targets = Vec::new();
        if grouped {
            if args
                .as_object()
                .is_some_and(|options| options.keys().any(|k| !COMMON.contains(&k.as_str())))
            {
                return Err(
                    "请把目标参数放在 targets 内 / Place each target's options inside targets"
                        .into(),
                );
            }
            let items = args["targets"]
                .as_array()
                .filter(|v| (1..=MAX_ACTIVE_WATCHES).contains(&v.len()))
                .ok_or("targets 需要 1 到 8 个目标 / Expected 1–8 watch targets")?;
            let mut labels = HashSet::new();
            for (index, item) in items.iter().enumerate() {
                let mut cfg = parse_target(item.clone(), interval_secs)
                    .map_err(|e| format!("targets[{index}] {e}"))?;
                let label = cfg
                    .label
                    .get_or_insert_with(|| format!("{}-{}", cfg.kind, index + 1));
                if !labels.insert(label.clone()) {
                    return Err("组合内的标签必须唯一 / Duplicate target label".into());
                }
                targets.push(cfg);
            }
        } else {
            let mut item = args.clone();
            let opt = item
                .as_object_mut()
                .ok_or("需要监控参数 / Expected watch options")?;
            for field in COMMON {
                if *field != "label" {
                    opt.remove(*field);
                }
            }
            targets.push(parse_target(item, interval_secs)?);
        }
        let kind = if grouped {
            "group"
        } else {
            targets[0].kind.as_str()
        };
        let label = args["label"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("watch:{kind}"));
        Ok(Self {
            label,
            grouped,
            targets,
            interval_secs,
            max_duration_secs,
            max_unchanged_cycles,
            stop_condition,
        })
    }

    pub fn kind(&self) -> &str {
        if self.grouped {
            "group"
        } else {
            &self.targets[0].kind
        }
    }
}

fn parse_target(mut item: Value, interval_secs: u64) -> Result<WatchConfig, String> {
    if !item.is_object() {
        return Err("监控目标格式无效 / Expected a target object".into());
    }
    if let Some(query) = item["query"].as_str() {
        item["query"] = serde_json::json!([query]);
    }
    let mut cfg: WatchConfig = serde_json::from_value(item)
        .map_err(|e| format!("监控参数无效 / Invalid watch options: {e}"))?;
    cfg.interval_secs = interval_secs;
    cfg.kind = cfg.kind.trim().to_ascii_lowercase();
    cfg.label = cfg
        .label
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    cfg.query = cfg
        .query
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    cfg.threshold_op = cfg.threshold_op.trim().to_ascii_lowercase();
    if !matches!(
        cfg.kind.as_str(),
        "sql" | "logs" | "http" | "docker" | "kube_pod" | "mq" | "redis" | "host_metrics"
    ) {
        return Err("不支持的监控类型 / Unsupported watch kind".into());
    }
    if !matches!(
        cfg.threshold_op.as_str(),
        "gte" | "lte" | "gt" | "lt" | "eq"
    ) {
        return Err("无效的阈值运算符 / Invalid threshold_op".into());
    }
    cfg.validate_columns()?;
    Ok(cfg)
}
