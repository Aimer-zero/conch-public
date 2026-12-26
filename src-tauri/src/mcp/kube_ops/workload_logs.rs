//! Cross-Pod chronological merged workload logs with time bounds, filters, trace_id, and rollout gap detection.

use super::{
    prepare_exec_ctx, run_kubectl, run_kubectl_json, validate_k8s_label, validate_selector_safe,
    TOOL_WORKLOAD_LOGS,
};
use crate::{
    agent_tools,
    mcp::{
        tools::{redacted_excerpt, DispatchErr, DispatchOk, MAX_OUTPUT_BYTES},
        ServerShared,
    },
};
use chrono::{DateTime, Duration as ChronoDuration, Local, NaiveTime, TimeZone, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

// ── 2. Cross-Pod Workload Logs Engine ────────────────────────────────────────

#[derive(Debug, Clone)]
pub(crate) struct WorkloadLogFilter {
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub include_any: bool,
    pub case_insensitive: bool,
    pub tail: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct PodLogChunk {
    pub deployment: String,
    pub pod: String,
    pub container: String,
    pub previous: bool,
    pub raw_logs: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RolloutLogGap {
    pub deployment: String,
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MergedLogEntry {
    pub timestamp: String,
    pub deployment: String,
    pub pod: String,
    pub container: String,
    pub previous: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PodLogQuerySummary {
    pub deployment: String,
    pub pod: String,
    pub container: String,
    pub previous: bool,
    pub matched_lines: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkloadLogsReport {
    pub matched_count: usize,
    pub returned_count: usize,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_match_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_match_time: Option<String>,
    pub pods_queried: Vec<PodLogQuerySummary>,
    pub rollout_log_gaps: Vec<RolloutLogGap>,
    pub entries: Vec<MergedLogEntry>,
    pub output: String,
}

pub(crate) fn parse_time_bound_utc(raw: &str, now: DateTime<Utc>) -> Result<DateTime<Utc>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("时间参数不能为空".into());
    }
    // 1. Relative duration: 15m, 2h, 30s, 1d
    if trimmed.len() <= 8 {
        let (digits, unit) = trimmed.split_at(trimmed.len().saturating_sub(1));
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            let n: i64 = digits.parse().unwrap_or(0);
            match unit {
                "s" => return Ok(now - ChronoDuration::seconds(n)),
                "m" => return Ok(now - ChronoDuration::minutes(n)),
                "h" => return Ok(now - ChronoDuration::hours(n)),
                "d" => return Ok(now - ChronoDuration::days(n)),
                _ => {}
            }
        }
    }
    // 2. RFC3339
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.with_timezone(&Utc));
    }
    // 3. Naive YYYY-MM-DD[T| ]HH:MM[:SS] (interpreted in local timezone)
    let norm = trimmed.replacen(' ', "T", 1);
    for fmt in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(&norm, fmt) {
            let dt = Local
                .from_local_datetime(&naive)
                .single()
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|| Utc.from_utc_datetime(&naive));
            return Ok(dt);
        }
    }
    // 4. Time-of-day HH:MM or HH:MM:SS (local today)
    for fmt in ["%H:%M:%S", "%H:%M"] {
        if let Ok(nt) = NaiveTime::parse_from_str(trimmed, fmt) {
            let today = Local::now().date_naive();
            let naive = today.and_time(nt);
            let dt = Local
                .from_local_datetime(&naive)
                .single()
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|| Utc.from_utc_datetime(&naive));
            return Ok(dt);
        }
    }
    Err(format!(
        "无法解析时间参数「{raw}」（支持 15m、2h、14:40 或 RFC3339 时间戳）"
    ))
}

pub(crate) fn detect_rollout_log_gaps(
    deployments: &[String],
    deployments_json: &Value,
    replicasets_json: &Value,
    pods_json: &Value,
    events_json: &Value,
) -> Vec<RolloutLogGap> {
    let mut gaps = Vec::new();
    let deps = deployments_json["items"].as_array().cloned().unwrap_or_default();
    let rsets = replicasets_json["items"].as_array().cloned().unwrap_or_default();
    let pods = pods_json["items"].as_array().cloned().unwrap_or_default();
    let events = events_json["items"].as_array().cloned().unwrap_or_default();

    let mut known_old_rs_names: HashMap<String, (String, Option<u64>)> = HashMap::new();
    for dep_name in deployments {
        let dep_uid = deps
            .iter()
            .find(|d| d["metadata"]["name"].as_str() == Some(dep_name.as_str()))
            .and_then(|d| d["metadata"]["uid"].as_str())
            .unwrap_or("");
        let mut owned: Vec<(String, Option<u64>, u64, String)> = rsets
            .iter()
            .filter(|rs| {
                rs["metadata"]["ownerReferences"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|o| {
                        o["kind"].as_str() == Some("Deployment")
                            && (o["name"].as_str() == Some(dep_name.as_str())
                                || (!dep_uid.is_empty() && o["uid"].as_str() == Some(dep_uid)))
                    })
            })
            .map(|rs| {
                let name = rs["metadata"]["name"].as_str().unwrap_or("").to_string();
                let rev = rs["metadata"]["annotations"]["deployment.kubernetes.io/revision"]
                    .as_str()
                    .and_then(|s| s.parse::<u64>().ok());
                let reps = rs["status"]["replicas"].as_u64().unwrap_or(0);
                let created = rs["metadata"]["creationTimestamp"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                (name, rev, reps, created)
            })
            .collect();
        owned.sort_by_key(|replica_set| std::cmp::Reverse(replica_set.1.unwrap_or(0)));
        let latest_rev = owned.first().and_then(|(_, r, _, _)| *r).unwrap_or(0);
        for (rs_name, rev, reps, created) in owned.into_iter().skip(1).take(3) {
            if reps == 0 && rev.unwrap_or(0) < latest_rev {
                known_old_rs_names.insert(rs_name.clone(), (dep_name.clone(), rev));
                gaps.push(RolloutLogGap {
                    deployment: dep_name.clone(),
                    kind: "ReplicaSet".into(),
                    name: rs_name,
                    revision: rev,
                    timestamp: (!created.is_empty()).then_some(created),
                    reason: format!(
                        "滚动发布至修订 #{} 后，该旧 ReplicaSet 已缩容为 0，旧副本日志无法再从 K8s API 取回",
                        latest_rev
                    ),
                });
            }
        }
    }

    // Check Evicted / Failed / Deleting pods whose logs may be gone or incomplete
    for pod in &pods {
        let pod_name = pod["metadata"]["name"].as_str().unwrap_or("");
        let phase = pod["status"]["phase"].as_str().unwrap_or("");
        let reason = pod["status"]["reason"].as_str().unwrap_or("");
        let deleting = pod["metadata"]["deletionTimestamp"].is_string();
        if reason == "Evicted" || phase == "Failed" || deleting {
            let matching_dep = deployments
                .iter()
                .find(|d| pod_name.starts_with(&format!("{d}-")))
                .cloned();
            if let Some(dep_name) = matching_dep {
                gaps.push(RolloutLogGap {
                    deployment: dep_name,
                    kind: "Pod".into(),
                    name: pod_name.to_string(),
                    revision: None,
                    timestamp: pod["metadata"]["deletionTimestamp"]
                        .as_str()
                        .or_else(|| pod["status"]["startTime"].as_str())
                        .map(str::to_string),
                    reason: if reason == "Evicted" {
                        "旧 Pod 已被驱逐（Evicted），容器日志可能已无法取回".into()
                    } else if deleting {
                        "旧 Pod 正在终止（Terminating），滚动替换后日志将不可取回".into()
                    } else {
                        "旧 Pod 处于 Failed 状态，日志可能已不完整".into()
                    },
                });
            }
        }
    }

    // Check Killing / ScalingReplicaSet events for deleted pods during recent rollout
    let mut seen_events = BTreeSet::new();
    for ev in &events {
        let ev_reason = ev["reason"].as_str().unwrap_or("");
        if !matches!(ev_reason, "Killing" | "ScalingReplicaSet" | "SuccessfulDelete") {
            continue;
        }
        let obj_name = ev["involvedObject"]["name"].as_str().unwrap_or("");
        let msg = ev["message"].as_str().unwrap_or("");
        let ts = ev["lastTimestamp"]
            .as_str()
            .or_else(|| ev["eventTime"].as_str())
            .unwrap_or("")
            .to_string();
        let dep_match = deployments.iter().find(|d| {
            obj_name == d.as_str()
                || obj_name.starts_with(&format!("{d}-"))
                || known_old_rs_names.contains_key(obj_name)
        });
        if let Some(dep_name) = dep_match {
            if ev_reason == "Killing" || ev_reason == "SuccessfulDelete" {
                let key = format!("{dep_name}:{obj_name}:{ev_reason}");
                if seen_events.insert(key) {
                    gaps.push(RolloutLogGap {
                        deployment: dep_name.clone(),
                        kind: "Event".into(),
                        name: obj_name.to_string(),
                        revision: known_old_rs_names.get(obj_name).and_then(|(_, r)| *r),
                        timestamp: (!ts.is_empty()).then_some(ts),
                        reason: format!("发布事件 [{ev_reason}]：{msg}（对应旧容器日志可能已回收）"),
                    });
                }
            }
        }
    }
    gaps.truncate(20);
    gaps
}

pub(crate) fn merge_workload_logs(
    chunks: Vec<PodLogChunk>,
    filter: &WorkloadLogFilter,
    rollout_gaps: Vec<RolloutLogGap>,
) -> WorkloadLogsReport {
    let inc_norm: Vec<String> = filter
        .include
        .iter()
        .map(|s| {
            if filter.case_insensitive {
                s.to_lowercase()
            } else {
                s.clone()
            }
        })
        .collect();
    let exc_norm: Vec<String> = filter
        .exclude
        .iter()
        .map(|s| {
            if filter.case_insensitive {
                s.to_lowercase()
            } else {
                s.clone()
            }
        })
        .collect();

    let mut all_entries: Vec<(i64, MergedLogEntry)> = Vec::new();
    let mut pods_queried = Vec::with_capacity(chunks.len());

    for chunk in chunks {
        let mut matched_for_pod = 0usize;
        if chunk.error.is_none() {
            for raw_line in chunk.raw_logs.lines() {
                if raw_line.trim().is_empty() {
                    continue;
                }
                let (ts_str, msg) = match raw_line.split_once(' ') {
                    Some((first, rest)) if agent_tools::extract_iso_timestamp(first).is_some() => {
                        (first.trim().to_string(), rest.to_string())
                    }
                    _ => (String::new(), raw_line.to_string()),
                };
                let parsed_ts = if !ts_str.is_empty() {
                    DateTime::parse_from_rfc3339(&ts_str)
                        .ok()
                        .map(|d| d.with_timezone(&Utc))
                } else {
                    None
                };
                if let (Some(since), Some(dt)) = (filter.since, parsed_ts) {
                    if dt < since {
                        continue;
                    }
                }
                if let (Some(until), Some(dt)) = (filter.until, parsed_ts) {
                    if dt > until {
                        continue;
                    }
                }
                let hay = if filter.case_insensitive {
                    raw_line.to_lowercase()
                } else {
                    raw_line.to_string()
                };
                if !inc_norm.is_empty() {
                    let ok = if filter.include_any {
                        inc_norm.iter().any(|t| hay.contains(t))
                    } else {
                        inc_norm.iter().all(|t| hay.contains(t))
                    };
                    if !ok {
                        continue;
                    }
                }
                if exc_norm.iter().any(|t| hay.contains(t)) {
                    continue;
                }
                matched_for_pod += 1;
                let sort_key = parsed_ts
                    .map(|d| d.timestamp_nanos_opt().unwrap_or(d.timestamp_millis() * 1_000_000))
                    .unwrap_or(0);
                all_entries.push((
                    sort_key,
                    MergedLogEntry {
                        timestamp: ts_str,
                        deployment: chunk.deployment.clone(),
                        pod: chunk.pod.clone(),
                        container: chunk.container.clone(),
                        previous: chunk.previous,
                        message: msg,
                    },
                ));
            }
        }
        pods_queried.push(PodLogQuerySummary {
            deployment: chunk.deployment,
            pod: chunk.pod,
            container: chunk.container,
            previous: chunk.previous,
            matched_lines: matched_for_pod,
            error: chunk.error,
        });
    }

    all_entries.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.pod.cmp(&b.1.pod)));
    let matched_count = all_entries.len();
    let first_match_time = all_entries
        .iter()
        .find(|(_, e)| !e.timestamp.is_empty())
        .map(|(_, e)| e.timestamp.clone());
    let last_match_time = all_entries
        .iter()
        .rev()
        .find(|(_, e)| !e.timestamp.is_empty())
        .map(|(_, e)| e.timestamp.clone());

    let truncated_by_tail = matched_count > filter.tail;
    let start = matched_count.saturating_sub(filter.tail);
    let kept: Vec<MergedLogEntry> = all_entries
        .into_iter()
        .skip(start)
        .map(|(_, e)| e)
        .collect();
    let formatted_lines: Vec<String> = kept
        .iter()
        .map(|e| {
            let prev = if e.previous { ":prev" } else { "" };
            if e.timestamp.is_empty() {
                format!("[{}/{}{}] {}", e.pod, e.container, prev, e.message)
            } else {
                format!(
                    "{} [{}/{}{}] {}",
                    e.timestamp, e.pod, e.container, prev, e.message
                )
            }
        })
        .collect();
    let joined = formatted_lines.join("\n");
    let (output, capped) = redacted_excerpt(&joined, MAX_OUTPUT_BYTES.saturating_sub(4096));

    WorkloadLogsReport {
        matched_count,
        returned_count: kept.len(),
        truncated: truncated_by_tail || capped,
        first_match_time,
        last_match_time,
        pods_queried,
        rollout_log_gaps: rollout_gaps,
        entries: kept,
        output,
    }
}


fn parse_str_or_array(val: Option<&Value>) -> Vec<String> {
    match val {
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() { vec![] } else { vec![t.to_string()] }
        }
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .take(8)
            .map(str::to_string)
            .collect(),
        _ => vec![],
    }
}

pub(super) async fn dispatch_workload_logs(
    shared: &ServerShared,
    args: &Value,
) -> Result<DispatchOk, DispatchErr> {
    let exec_ctx = prepare_exec_ctx(shared, args, TOOL_WORKLOAD_LOGS).await?;
    let ns_raw = args.get("namespace").and_then(Value::as_str).unwrap_or("");
    let ns = validate_k8s_label(ns_raw, "namespace")
        .map_err(|e| ("kube".into(), TOOL_WORKLOAD_LOGS.into(), true, e))?;

    let mut dep_names = Vec::new();
    if let Some(d) = args.get("deployment").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        dep_names.push(validate_k8s_label(d, "deployment").map_err(|e| ("kube".into(), TOOL_WORKLOAD_LOGS.into(), true, e))?);
    }
    if let Some(arr) = args.get("deployments").and_then(Value::as_array) {
        for item in arr.iter().take(6) {
            if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                let valid = validate_k8s_label(s, "deployments[]")
                    .map_err(|e| ("kube".into(), TOOL_WORKLOAD_LOGS.into(), true, e))?;
                if !dep_names.contains(&valid) {
                    dep_names.push(valid);
                }
            }
        }
    }
    let selector = match args.get("selector").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        Some(sel) => Some(validate_selector_safe(sel).map_err(|e| ("kube".into(), TOOL_WORKLOAD_LOGS.into(), true, e))?),
        None => None,
    };
    if dep_names.is_empty() && selector.is_none() {
        return Err((
            "kube".into(),
            TOOL_WORKLOAD_LOGS.into(),
            true,
            "请至少提供 deployment、deployments 或 selector 之一。".into(),
        ));
    }

    let container_filter = match args.get("container").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => Some(validate_k8s_label(c, "container").map_err(|e| ("kube".into(), TOOL_WORKLOAD_LOGS.into(), true, e))?),
        None => None,
    };

    let now = Utc::now();
    let since_raw = args.get("since").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let until_raw = args.get("until").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let since_dt = match since_raw {
        Some(s) => Some(parse_time_bound_utc(s, now).map_err(|e| ("kube".into(), TOOL_WORKLOAD_LOGS.into(), true, e))?),
        None => None,
    };
    let until_dt = match until_raw {
        Some(s) => Some(parse_time_bound_utc(s, now).map_err(|e| ("kube".into(), TOOL_WORKLOAD_LOGS.into(), true, e))?),
        None => None,
    };

    let mut include = parse_str_or_array(args.get("include"));
    let exclude = parse_str_or_array(args.get("exclude"));
    let trace_id = args
        .get("traceId")
        .or_else(|| args.get("trace_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref tid) = trace_id {
        if !include.contains(tid) {
            include.push(tid.clone());
        }
    }
    let include_any = args.get("include_mode").and_then(Value::as_str) == Some("any");
    let case_insensitive = args.get("case_insensitive").and_then(Value::as_bool).unwrap_or(false);
    let include_previous = args.get("include_previous").and_then(Value::as_bool).unwrap_or(false);
    let tail = args.get("tail").and_then(Value::as_u64).unwrap_or(200).clamp(1, 2000) as usize;

    let dep_args = vec!["-n".into(), ns.clone(), "get".into(), "deployments".into(), "-o".into(), "json".into()];
    let rs_args = vec!["-n".into(), ns.clone(), "get".into(), "replicasets".into(), "-o".into(), "json".into()];
    let mut pod_args = vec!["-n".into(), ns.clone(), "get".into(), "pods".into(), "-o".into(), "json".into()];
    if let Some(ref sel) = selector {
        if dep_names.is_empty() {
            pod_args.extend(["-l".into(), sel.clone()]);
        }
    }
    let ev_args = vec!["-n".into(), ns.clone(), "get".into(), "events".into(), "-o".into(), "json".into()];

    let (dep_res, rs_res, pod_res, ev_res) = tokio::join!(
        run_kubectl_json(shared, &exec_ctx, &dep_args, 20),
        run_kubectl_json(shared, &exec_ctx, &rs_args, 20),
        run_kubectl_json(shared, &exec_ctx, &pod_args, 20),
        run_kubectl_json(shared, &exec_ctx, &ev_args, 15),
    );
    let dep_json = dep_res.unwrap_or_else(|_| json!({ "items": [] }));
    let rs_json = rs_res.unwrap_or_else(|_| json!({ "items": [] }));
    let pod_json = pod_res.map_err(|e| (exec_ctx.target.context.clone(), TOOL_WORKLOAD_LOGS.into(), false, e))?;
    let ev_json = ev_res.unwrap_or_else(|_| json!({ "items": [] }));

    // Map ReplicaSets -> owning Deployment name
    let mut rs_to_dep: HashMap<String, String> = HashMap::new();
    for rs in rs_json["items"].as_array().into_iter().flatten() {
        let rs_name = rs["metadata"]["name"].as_str().unwrap_or("");
        for owner in rs["metadata"]["ownerReferences"].as_array().into_iter().flatten() {
            if owner["kind"].as_str() == Some("Deployment") {
                if let Some(dn) = owner["name"].as_str() {
                    if dep_names.is_empty() || dep_names.iter().any(|want| want == dn) {
                        rs_to_dep.insert(rs_name.to_string(), dn.to_string());
                    }
                }
            }
        }
    }

    // Collect (deployment, pod_name, container_name, previous) targets
    let mut log_targets: Vec<(String, String, String, bool)> = Vec::new();
    for pod in pod_json["items"].as_array().into_iter().flatten() {
        let pod_name = pod["metadata"]["name"].as_str().unwrap_or("").to_string();
        let dep_for_pod = if dep_names.is_empty() {
            Some(selector.clone().unwrap_or_else(|| "selector".into()))
        } else {
            pod["metadata"]["ownerReferences"]
                .as_array()
                .into_iter()
                .flatten()
                .find_map(|o| {
                    if o["kind"].as_str() == Some("ReplicaSet") {
                        rs_to_dep.get(o["name"].as_str().unwrap_or("")).cloned()
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    dep_names
                        .iter()
                        .find(|d| pod_name.starts_with(&format!("{d}-")))
                        .cloned()
                })
        };
        let Some(dep_label) = dep_for_pod else {
            continue;
        };
        let containers: Vec<(String, u64)> = pod["status"]["containerStatuses"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|cs| {
                        Some((
                            cs["name"].as_str()?.to_string(),
                            cs["restartCount"].as_u64().unwrap_or(0),
                        ))
                    })
                    .collect()
            })
            .filter(|v: &Vec<_>| !v.is_empty())
            .unwrap_or_else(|| {
                pod["spec"]["containers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| Some((c["name"].as_str()?.to_string(), 0)))
                    .collect()
            });
        for (cname, restarts) in containers {
            if container_filter.as_deref().is_some_and(|want| want != cname.as_str()) {
                continue;
            }
            log_targets.push((dep_label.clone(), pod_name.clone(), cname.clone(), false));
            if include_previous && restarts > 0 {
                log_targets.push((dep_label.clone(), pod_name.clone(), cname, true));
            }
        }
    }
    log_targets.truncate(16);

    let rollout_gaps =
        detect_rollout_log_gaps(&dep_names, &dep_json, &rs_json, &pod_json, &ev_json);

    let since_flag = since_dt.map(|dt| format!("--since-time={}", dt.to_rfc3339()));
    let has_text_filter = !include.is_empty() || !exclude.is_empty();
    let per_pod_tail = if has_text_filter {
        if since_flag.is_some() {
            None
        } else {
            Some(5000usize)
        }
    } else {
        Some(tail.min(1000))
    };

    let futs = log_targets.into_iter().map(|(dep_label, pod_name, cname, prev)| {
        let ns_c = ns.clone();
        let since_c = since_flag.clone();
        let exec_ref = &exec_ctx;
        async move {
            let mut l_args = vec![
                "-n".into(),
                ns_c,
                "logs".into(),
                pod_name.clone(),
                "-c".into(),
                cname.clone(),
                "--timestamps".into(),
            ];
            if prev {
                l_args.push("--previous".into());
            }
            if let Some(sf) = since_c {
                l_args.push(sf);
            }
            if let Some(t) = per_pod_tail {
                l_args.push(format!("--tail={t}"));
            }
            match run_kubectl(shared, exec_ref, &l_args, 20).await {
                Ok(raw_logs) => PodLogChunk {
                    deployment: dep_label,
                    pod: pod_name,
                    container: cname,
                    previous: prev,
                    raw_logs,
                    error: None,
                },
                Err(e) => PodLogChunk {
                    deployment: dep_label,
                    pod: pod_name,
                    container: cname,
                    previous: prev,
                    raw_logs: String::new(),
                    error: Some(e),
                },
            }
        }
    });
    let chunks: Vec<PodLogChunk> = futures_util::future::join_all(futs).await;

    let report = merge_workload_logs(
        chunks,
        &WorkloadLogFilter {
            since: since_dt,
            until: until_dt,
            include,
            exclude,
            include_any,
            case_insensitive,
            tail,
        },
        rollout_gaps,
    );

    let payload = json!({
        "cluster": exec_ctx.target.echo_json(),
        "namespace": ns,
        "deployments": dep_names,
        "traceId": trace_id,
        "matchedCount": report.matched_count,
        "returnedCount": report.returned_count,
        "truncated": report.truncated,
        "firstMatchTime": report.first_match_time,
        "lastMatchTime": report.last_match_time,
        "podsQueried": report.pods_queried,
        "rolloutLogGaps": report.rollout_log_gaps,
        "output": report.output,
    });
    let audit = format!(
        "kube:workload_logs · {} / {} ({})",
        exec_ctx.target.context,
        ns,
        if dep_names.is_empty() {
            selector.unwrap_or_default()
        } else {
            dep_names.join(",")
        }
    );
    Ok((
        exec_ctx.target.context,
        audit,
        serde_json::to_string_pretty(&payload).unwrap_or_default(),
    ))
}
