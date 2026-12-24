use super::{
    history::{service_sources, Source},
    dns_fragment, json, label, log_time, text, url_encode, LogController, LogWindow, PodRef, Scope,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const LOG_LIMIT: usize = 2_000;
const PAGE_BYTES: usize = 960 * 1024;
const OWNER_UID: &str = "conch_workload_uid";
const POD_UID_LABELS: [&str; 3] = ["pod_uid", "kubernetes_pod_uid", "k8s_pod_uid"];

fn candidate(service: &Value) -> Option<(u8, Source)> {
    let meta = &service["metadata"];
    let name = text(&meta["name"]);
    if !name.contains("loki") && meta["labels"]["app.kubernetes.io/name"] != "loki" {
        return None;
    }
    let gateway = name.ends_with("-gateway");
    let ports = service["spec"]["ports"].as_array()?;
    let port = ports
        .iter()
        .filter(|port| matches!(text(&port["protocol"]), "" | "TCP"))
        .find(|port| port["port"] == 3100 || (gateway && port["port"] == 80))?;
    let source = Source {
        namespace: text(&meta["namespace"]).into(),
        name: name.into(),
        port: port["port"].as_u64()?.try_into().ok()?,
        path_prefix: None,
        provider: Some("loki".into()),
    };
    source
        .valid()
        .then_some((if gateway { 0 } else { 1 }, source))
}

#[tauri::command]
pub async fn kube_loki_sources(
    scope: Scope,
    profiles: tauri::State<'_, super::aks::Profiles>,
) -> Result<Vec<Source>, String> {
    service_sources(&scope.bind(&profiles)?, candidate).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LogQuery {
    source: Source,
    target: PodRef,
    deployment: bool,
    controller: Option<LogController>,
    window: LogWindow,
    pod: String,
    container: String,
    cluster: String,
    keyword: String,
    prefixed_labels: bool,
    older_than: Option<String>,
    archive_cluster_uid: Option<String>,
    selection: Option<Vec<SelectedPod>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectedPod {
    namespace: String,
    name: String,
    uid: String,
    containers: Option<Vec<String>>,
}

impl LogQuery {
    fn uid_labels(&self) -> &'static [&'static str] {
        if self.deployment || self.controller.is_some() { &[OWNER_UID] } else { &POD_UID_LABELS }
    }
}

#[derive(Serialize)]
struct LogRow {
    time: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    namespace: Option<String>,
    pod: String,
    container: String,
    message: String,
    #[serde(rename = "targetUidVerified")]
    target_uid_verified: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LokiLogs {
    older_than: Option<String>,
    blocked: bool,
    items: Vec<LogRow>,
    limited: bool,
}

fn query_selector(
    namespace: &str,
    query: &LogQuery,
    labels: [&str; 3],
) -> Result<(String, Regex), String> {
    if !query.source.valid()
        || query.cluster.len() > 200
        || query.cluster.chars().any(char::is_control)
        || query.keyword.len() > 500
        || (!query.container.is_empty() && !label(&query.container))
    {
        return Err("Loki 服务或日志筛选条件无效。".into());
    }
    if let Some(selection) = &query.selection {
        return selection_selector(namespace, query, selection, labels);
    }
    if !label(namespace) { return Err("请选择日志命名空间。".into()); }
    let name = &query.target.name;
    if query.deployment && query.controller.is_some() {
        return Err("日志工作负载类型无效。".into());
    }
    let suffix = if query.deployment {
        "-[a-z0-9]+-[a-z0-9]+"
    } else {
        ""
    };
    let pattern = if query.controller.is_some() {
        "^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$".into()
    } else {
        format!("^{}{suffix}$", regex::escape(name))
    };
    let pods = Regex::new(&pattern).map_err(|_| "工作负载名称无效。")?;
    if !query.pod.is_empty() && (query.pod.len() > 253 || !query.pod.split('.').all(dns_fragment) || !pods.is_match(&query.pod)) {
        return Err("指定 Pod 不属于这个日志查询范围。".into());
    }
    let quoted = |s: &str| serde_json::to_string(s).expect("serialize string");
    let [ns_label, pod_label, container_label] = labels;
    let mut selector = format!("{{{ns_label}={}", quoted(namespace));
    if query.controller.is_some() {
        if !query.pod.is_empty() {
            selector.push_str(&format!(",{pod_label}={}", quoted(&query.pod)));
        }
    } else if !query.pod.is_empty() || !query.deployment {
        let pod = if query.pod.is_empty() {
            name
        } else {
            &query.pod
        };
        selector.push_str(&format!(",{pod_label}={}", quoted(pod)));
    } else {
        selector.push_str(&format!(",{pod_label}=~{}", quoted(&pattern)));
    }
    if !query.container.is_empty() {
        selector.push_str(&format!(",{container_label}={}", quoted(&query.container)));
    }
    if !query.cluster.is_empty() {
        selector.push_str(&format!(",cluster={}", quoted(&query.cluster)));
    }
    selector.push('}');
    if query.controller.is_some() {
        selector.push_str(&format!(" | {OWNER_UID}={}", quoted(&query.target.uid)));
    } else {
        let uid = quoted(&query.target.uid);
        for label in query.uid_labels() {
            selector.push_str(&format!(r#" | ({label}="" or {label}={uid})"#));
        }
        if query.archive_cluster_uid.is_some() {
            let matches = query.uid_labels().iter().map(|label| format!("{label}={uid}")).collect::<Vec<_>>().join(" or ");
            selector.push_str(&format!(" | ({matches})"));
        }
    }
    if !query.keyword.is_empty() {
        selector.push_str(&format!(
            " |~ {}",
            quoted(&format!("(?i){}", regex::escape(&query.keyword)))
        ));
    }
    Ok((selector, pods))
}

fn selection_selector(
    namespace: &str, query: &LogQuery, selection: &[SelectedPod], labels: [&str; 3],
) -> Result<(String, Regex), String> {
    let mut seen = std::collections::HashSet::new();
    if query.archive_cluster_uid.is_some() && !matches!(selection, [item]
        if item.namespace == namespace && item.name == query.target.name && item.uid == query.target.uid
            && item.containers.is_some()) {
        return Err("归档日志必须匹配链接中的 Pod 实例和容器。".into());
    }
    if selection.is_empty() || selection.len() > 20 || query.deployment || query.controller.is_some()
        || selection.iter().any(|item| !label(&item.namespace)
            || (!namespace.is_empty() && item.namespace != namespace)
            || !seen.insert((&item.namespace, &item.name))
            || item.containers.as_ref().is_some_and(|names| names.is_empty() || names.iter().any(|name| !label(name))
                || names.iter().collect::<std::collections::HashSet<_>>().len() != names.len())
            || (PodRef { name: item.name.clone(), uid: item.uid.clone() }).validate().is_err()) {
        return Err("请选择日志范围内的 1 到 20 个 Pod 实例。".into());
    }
    if selection.iter().filter_map(|item| item.containers.as_ref()).map(Vec::len).sum::<usize>() > 8 {
        return Err("请选择不超过 8 个指定容器的日志来源。".into());
    }
    let selected: Vec<_> = selection.iter().filter(|item| query.pod.is_empty()
        || query.pod == format!("{}/{}", item.namespace, item.name)).collect();
    if selected.is_empty() { return Err("Pod 不在所选日志范围内。".into()); }
    let alternatives = |values: Vec<&str>| {
        let mut values = values;
        values.sort_unstable();
        values.dedup();
        format!("^({})$", values.into_iter().map(regex::escape).collect::<Vec<_>>().join("|"))
    };
    let ns_pattern = alternatives(selected.iter().map(|item| item.namespace.as_str()).collect());
    let pod_pattern = alternatives(selected.iter().map(|item| item.name.as_str()).collect());
    let quoted = |value: &str| serde_json::to_string(value).expect("serialize string");
    let [ns, pod, container] = labels;
    let mut selector = format!("{{{ns}=~{},{pod}=~{}", quoted(&ns_pattern), quoted(&pod_pattern));
    if !query.container.is_empty() {
        selector.push_str(&format!(",{container}={}", quoted(&query.container)));
    }
    if !query.cluster.is_empty() {
        selector.push_str(&format!(",cluster={}", quoted(&query.cluster)));
    }
    let clauses = selected.iter().map(|item| {
        let uid = quoted(&item.uid);
        let identities = POD_UID_LABELS.iter().map(|label| format!("{label}={uid}")).collect::<Vec<_>>().join(" or ");
        let containers = item.containers.as_ref().map_or_else(String::new, |names| {
            let alternatives = names.iter().map(|name| format!("{container}={}", quoted(name))).collect::<Vec<_>>().join(" or ");
            format!(" and ({alternatives})")
        });
        format!("({ns}={} and {pod}={} and ({identities}){containers})", quoted(&item.namespace), quoted(&item.name))
    }).collect::<Vec<_>>().join(" or ");
    selector.push_str(&format!("}} | ({clauses})"));
    if !query.keyword.is_empty() {
        selector.push_str(&format!(" |~ {}", quoted(&format!("(?i){}", regex::escape(&query.keyword)))));
    }
    Ok((selector, Regex::new(&pod_pattern).map_err(|_| "Pod 名称无效。")?))
}

async fn check_target(scope: &Scope, query: &LogQuery) -> Result<(), String> {
    if let Some(controller) = query.controller {
        let (kind, _) = controller.kind();
        let root = kind.route(scope)?;
        return super::object_actions::read_object(
            scope, &format!("{root}/{}", query.target.name), &query.target.name,
            Some(&query.target.uid), &scope.namespace,
        ).await.map(|_| ());
    }
    let path = if query.deployment {
        "apps/deployments"
    } else {
        "pods"
    };
    let current = scope
        .get_json(&format!("{path}/{}", query.target.name))
        .await?;
    if current["metadata"]["uid"] != query.target.uid {
        return Err("该资源已被替换，请刷新列表并重新选择。".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn kube_loki_logs(
    scope: Scope,
    query: LogQuery,
    profiles: tauri::State<'_, super::aks::Profiles>,
) -> Result<LokiLogs, String> {
    let scope = scope.bind(&profiles)?;
    let verify_connection = query.archive_cluster_uid.is_some() || query.selection.is_some();
    let result = read_loki_logs(&scope, query).await?;
    if verify_connection { scope.verify_source(&profiles)?; }
    Ok(result)
}

async fn read_loki_logs(scope: &Scope, query: LogQuery) -> Result<LokiLogs, String> {
    query.target.validate()?;
    let start = log_time(&query.window.since)?
        .timestamp_nanos_opt()
        .ok_or("日志开始时间超出范围。")?;
    let end = log_time(&query.window.before)?
        .timestamp_nanos_opt()
        .ok_or("日志结束时间超出范围。")?;
    if start < 0 || end <= start || end - start > 90 * 86_400 * 1_000_000_000 {
        return Err("请选择有效的日志时段，单次最多查询 90 天。".into());
    }
    let page_end = match &query.older_than {
        Some(cursor) => cursor.parse::<i64>().ok().filter(|cursor| (start + 1..end).contains(cursor))
            .ok_or("Loki 翻页位置不在原查询范围内。")?,
        None => end,
    };
    let labels = if query.prefixed_labels {
        [
            "kubernetes_namespace_name",
            "kubernetes_pod_name",
            "kubernetes_container_name",
        ]
    } else {
        ["namespace", "pod", "container"]
    };
    let (selector, pods) = query_selector(&scope.namespace, &query, labels)?;
    let fingerprint = if let Some(cluster_uid) = &query.archive_cluster_uid {
        PodRef { name: query.target.name.clone(), uid: cluster_uid.clone() }.validate()?;
        if scope.connection_id.is_none() { return Err("请先刷新本机集群连接。".into()); }
        let fingerprint = scope.tool_config().await?;
        if scope.cluster_uid(fingerprint).await? != *cluster_uid {
            return Err("请选择此归档链接对应的原集群。".into());
        }
        fingerprint
    } else if query.selection.is_some() {
        scope.tool_config().await?
    } else {
        check_target(scope, &query).await?;
        None
    };
    let read = |since, before| query_range(scope, &query, &selector, since, before, labels, &pods, fingerprint);
    let mut rows = read(start, page_end).await?;
    let limited = rows.len() >= LOG_LIMIT;
    let mut truncated_bucket = false;
    if limited {
        let boundary = rows.first().expect("full page").0;
        let same_stamp = read(boundary, boundary + 1).await?;
        if same_stamp.len() >= LOG_LIMIT {
            truncated_bucket = true;
        } else {
            rows.retain(|row| row.0 != boundary);
            rows.splice(..0, same_stamp);
        }
    }
    if let Some(cluster_uid) = &query.archive_cluster_uid {
        if scope.cluster_uid(fingerprint).await? != *cluster_uid { return Err("归档链接的集群已变化。".into()); }
        scope.verify_tool_config(fingerprint)?;
    } else if query.selection.is_some() {
        scope.verify_tool_config(fingerprint)?;
    } else {
        check_target(scope, &query).await?;
    }
    Ok(fit_page(rows, start, limited, truncated_bucket))
}

fn row_bytes(row: &LogRow) -> usize {
    row.time.len() + row.namespace.as_deref().map_or(0, str::len) + row.pod.len() + row.container.len() + row.message.len() + 10
}

fn fit_page(mut rows: Vec<(i64, LogRow)>, start: i64, limited: bool, truncated_bucket: bool) -> LokiLogs {
    let mut first = rows.len();
    let mut bytes = 0;
    let mut blocked = false;
    while first > 0 {
        let stamp = rows[first - 1].0;
        let begin = rows[..first].partition_point(|(time, _)| *time < stamp);
        let bucket_bytes = rows[begin..first].iter().map(|(_, row)| row_bytes(row)).sum::<usize>();
        if bytes + bucket_bytes > PAGE_BYTES {
            if first == rows.len() {
                blocked = true;
                while first > begin && bytes + row_bytes(&rows[first - 1].1) <= PAGE_BYTES {
                    first -= 1;
                    bytes += row_bytes(&rows[first].1);
                }
            }
            break;
        }
        first = begin;
        bytes += bucket_bytes;
    }
    blocked |= first == 0 && truncated_bucket;
    let oldest_visible = rows.get(first).map(|(stamp, _)| *stamp);
    let older_than = oldest_visible.filter(|stamp| !blocked && (limited || first > 0) && *stamp > start)
        .map(|stamp| stamp.to_string());
    let limited = limited || first > 0;
    LokiLogs { older_than, blocked, limited, items: rows.split_off(first).into_iter().map(|(_, row)| row).collect() }
}

fn uid_verified(uid: &str, fields: &[&str], labels: &Value, metadata: &Value) -> Option<bool> {
    let mut matched = false;
    for &field in fields {
        for source in [labels, metadata] {
            match &source[field] {
                Value::String(value) if value == uid => matched = true,
                Value::String(value) if value.is_empty() => (),
                Value::Null => (),
                _ => return None,
            }
        }
    }
    Some(matched)
}

fn selected_uid<'a>(query: &'a LogQuery, namespace: &str, pod: &str, container: &str) -> Option<&'a str> {
    if !query.pod.is_empty() && query.pod != format!("{namespace}/{pod}") { return None; }
    query.selection.as_ref()?.iter().find(|item| item.namespace == namespace && item.name == pod)
        .filter(|item| item.containers.as_ref().is_none_or(|names| names.iter().any(|name| name == container)))
        .map(|item| item.uid.as_str())
}

#[allow(clippy::too_many_arguments)]
async fn query_range(
    scope: &Scope, query: &LogQuery, selector: &str, start: i64, end: i64, labels: [&str; 3], pods: &Regex,
    fingerprint: Option<u64>,
) -> Result<Vec<(i64, LogRow)>, String> {
    let Source {
        namespace,
        name,
        port,
        ..
    } = &query.source;
    let path = format!("/api/v1/namespaces/{namespace}/services/{name}:{port}/proxy/loki/api/v1/query_range?query={}&start={start}&end={end}&direction=backward&limit={LOG_LIMIT}",
        url_encode(selector));
    let bytes = if fingerprint.is_some() { scope.raw_api(&path, 4 * 1024 * 1024, None, fingerprint).await? }
        else { scope.get_api(&path, 4 * 1024 * 1024).await? };
    let response = json(&bytes)?;
    let streams = response["data"]["result"]
        .as_array()
        .filter(|_| response["status"] == "success" && response["data"]["resultType"] == "streams")
        .ok_or("Loki 未返回有效的日志流。")?;
    let [ns_label, pod_label, container_label] = labels;
    let uid_labels = query.uid_labels();
    let mut rows = Vec::new();
    for stream in streams {
        let meta = &stream["stream"];
        let namespace = text(&meta[ns_label]);
        let pod = text(&meta[pod_label]);
        let container = text(&meta[container_label]);
        let uid = if query.selection.is_some() {
            let Some(uid) = selected_uid(query, namespace, pod, container) else { continue };
            uid
        } else {
            if namespace != scope.namespace || (!query.pod.is_empty() && query.pod != pod) { continue; }
            &query.target.uid
        };
        if !pods.is_match(pod)
            || (!query.container.is_empty() && query.container != container)
            || (!query.cluster.is_empty() && meta["cluster"] != query.cluster)
        {
            continue;
        }
        for pair in stream["values"].as_array().into_iter().flatten() {
            let Some(stamp) = pair[0].as_str().and_then(|value| value.parse::<i64>().ok()) else {
                continue;
            };
            let Some(message) = pair[1].as_str() else {
                continue;
            };
            if !(start..end).contains(&stamp) {
                continue;
            }
            let Some(verified) = uid_verified(uid, uid_labels, meta, &pair[2]) else { continue };
            if (query.controller.is_some() || query.archive_cluster_uid.is_some() || query.selection.is_some()) && !verified {
                continue;
            }
            rows.push((stamp, LogRow {
                time: chrono::DateTime::from_timestamp_nanos(stamp).to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
                namespace: query.selection.is_some().then(|| namespace.to_owned()),
                pod: pod.into(), container: container.into(), message: message.into(),
                target_uid_verified: verified,
            }));
        }
    }
    rows.sort_by(|(a_time, a), (b_time, b)| {
        a_time.cmp(b_time).then_with(|| a.namespace.cmp(&b.namespace)).then_with(|| a.pod.cmp(&b.pod))
            .then_with(|| a.container.cmp(&b.container)).then_with(|| a.message.cmp(&b.message))
    });
    Ok(rows)
}
