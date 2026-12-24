use super::{
    aks, continuation, integrations, label, limited, list, object_actions, owned_by, pod,
    resource_version, resources, text, url_encode, Deployment, Event, Logs, Page, Pod, PodRef,
    Scope, HISTORY_LOG_BYTES, LOG_BYTES, PAGE,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

#[tauri::command]
pub async fn kube_pods(
    scope: Scope,
    cursor: Option<String>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Page<Pod>, String> {
    read_pods_at(scope.bind(&profiles)?, cursor).await
}

pub(super) async fn read_pods_at(scope: Scope, cursor: Option<String>) -> Result<Page<Pod>, String> {
    let route = scope.collection_path("/api/v1", &format!("pods?limit={PAGE}"))?;
    let value = scope.list_pages_from(&route, cursor).await?;
    pods_page(&value, |_| true)
}

pub(super) fn pods_page(value: &Value, select: impl Fn(&Value) -> bool) -> Result<Page<Pod>, String> {
    let rows = list(value)?;
    let mut items = rows
        .iter()
        .filter(|row| select(row))
        .map(pod)
        .collect::<Result<Vec<_>, _>>()?;
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Page {
        items,
        limited: continuation(value).is_some(),
        cursor: continuation(value),
        resource_version: resource_version(value),
    })
}

pub(super) fn deployment(value: &Value) -> Result<Deployment, String> {
    let name = text(&value["metadata"]["name"]);
    let uid = text(&value["metadata"]["uid"]);
    PodRef {
        name: name.into(),
        uid: uid.into(),
    }
    .validate()?;
    let status = &value["status"];
    let desired = value["spec"]["replicas"].as_u64().unwrap_or(1);
    let ready = status["readyReplicas"].as_u64().unwrap_or(0);
    let updated = status["updatedReplicas"].as_u64().unwrap_or(0);
    let available = status["availableReplicas"].as_u64().unwrap_or(0);
    let pending_observation = status["observedGeneration"].as_u64().unwrap_or(0)
        < value["metadata"]["generation"].as_u64().unwrap_or(1);
    let failure = status["conditions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|cond| {
            (cond["type"] == "Progressing" && cond["status"] == "False")
                || (cond["type"] == "ReplicaFailure" && cond["status"] == "True")
        })
        .filter(|_| !pending_observation);
    let state = if value["metadata"]["deletionTimestamp"].is_string() {
        "terminating"
    } else if value["spec"]["paused"] == true {
        "paused"
    } else if failure.is_some() {
        "failed"
    } else if pending_observation
        || ready != desired
        || updated != desired
        || available != desired
        || status["replicas"].as_u64().unwrap_or(ready) != desired
    {
        "progressing"
    } else if desired == 0 {
        "scaledDown"
    } else {
        "ready"
    };
    Ok(Deployment {
        name: name.into(),
        version: text(&value["metadata"]["resourceVersion"]).into(),
        argo_tracking: integrations::argo_tracking_hint(value),
        argo_label_hint: integrations::argo_label_hint(value, "apps/Deployment"),
        flux_owners: integrations::flux_owner_refs(value),
        uid: uid.into(),
        namespace: text(&value["metadata"]["namespace"]).into(),
        desired,
        ready,
        updated,
        available,
        status: state,
        reason: failure
            .map(|cond| text(&cond["reason"]))
            .unwrap_or_default()
            .into(),
        message: failure
            .map(|cond| text(&cond["message"]))
            .unwrap_or_default()
            .chars()
            .take(2000)
            .collect(),
    })
}

#[tauri::command]
pub async fn kube_deployments(
    scope: Scope,
    cursor: Option<String>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Page<Deployment>, String> {
    read_deployments_at(scope.bind(&profiles)?, cursor).await
}

pub(super) async fn read_deployments_at(
    scope: Scope,
    cursor: Option<String>,
) -> Result<Page<Deployment>, String> {
    let route = scope.collection_path("/apis/apps/v1", &format!("deployments?limit={PAGE}"))?;
    let value = scope.list_pages_from(&route, cursor).await?;
    let rows = list(&value)?;
    let mut items = rows.iter().map(deployment).collect::<Result<Vec<_>, _>>()?;
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Page {
        items,
        limited: continuation(&value).is_some(),
        cursor: continuation(&value),
        resource_version: resource_version(&value),
    })
}

#[tauri::command]
pub async fn kube_deployment_pods(
    scope: Scope,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Page<Pod>, String> {
    read_deployment_pods(scope.bind(&profiles)?, target).await
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LogController {
    StatefulSet,
    DaemonSet,
    ReplicaSet,
    ReplicationController,
    Job,
    CronJob,
}

impl LogController {
    pub(super) fn kind(self) -> (resources::Kind, &'static str) {
        match self {
            Self::StatefulSet => (resources::Kind::StatefulSets, "StatefulSet"),
            Self::DaemonSet => (resources::Kind::DaemonSets, "DaemonSet"),
            Self::ReplicaSet => (resources::Kind::ReplicaSets, "ReplicaSet"),
            Self::ReplicationController => (
                resources::Kind::ReplicationControllers,
                "ReplicationController",
            ),
            Self::Job => (resources::Kind::Jobs, "Job"),
            Self::CronJob => (resources::Kind::CronJobs, "CronJob"),
        }
    }
}

#[tauri::command]
pub async fn kube_controller_pods(
    scope: Scope,
    target: PodRef,
    controller: LogController,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Page<Pod>, String> {
    let scope = scope.bind(&profiles)?;
    target.validate()?;
    if scope.namespace.is_empty() {
        return Err("请选择控制器的命名空间。".into());
    }
    let (kind, name) = controller.kind();
    let object = format!("{}/{}", kind.route(&scope)?, target.name);
    let current = object_actions::read_object(
        &scope,
        &object,
        &target.name,
        Some(&target.uid),
        &scope.namespace,
    )
    .await?;
    let selector = if matches!(controller, LogController::ReplicationController) {
        deployment_selector(&serde_json::json!({"matchLabels": current["spec"]["selector"]}))
    } else {
        deployment_selector(&current["spec"]["selector"])
    }
    .map_or_else(String::new, |selector| format!("&labelSelector={selector}"));
    let route = scope.path(&format!("pods?limit={PAGE}{selector}"))?;
    let mut page = if matches!(controller, LogController::CronJob) {
        let jobs = format!("{}?limit={PAGE}", resources::Kind::Jobs.route(&scope)?);
        let (jobs, pods) = tokio::try_join!(scope.list_pages(&jobs), scope.list_pages(&route))?;
        pods_owned_through(&jobs, &pods, &target.uid, name, "Job")?
    } else {
        let pods = scope.list_pages(&route).await?;
        pods_page(&pods, |pod| owned_by(pod, name) == Some(&target.uid))?
    };
    page.cursor = None;
    Ok(page)
}

pub(super) fn deployment_selector(selector: &Value) -> Option<String> {
    let mut requirements = Vec::new();
    for (key, value) in selector["matchLabels"].as_object().into_iter().flatten() {
        requirements.push(format!("{key}={}", value.as_str()?));
    }
    for expression in selector["matchExpressions"].as_array().into_iter().flatten() {
        let key = expression["key"].as_str()?;
        let operator = expression["operator"].as_str()?;
        requirements.push(match operator {
            "Exists" => key.to_owned(),
            "DoesNotExist" => format!("!{key}"),
            "In" | "NotIn" => {
                let values = expression["values"].as_array()?.iter().map(Value::as_str)
                    .collect::<Option<Vec<_>>>()?.join(",");
                let operation = if operator == "In" { "in" } else { "notin" };
                format!("{key} {operation} ({values})")
            }
            _ => return None,
        });
    }
    (!requirements.is_empty()).then(|| url_encode(&requirements.join(",")))
}

pub(super) async fn read_deployment_selector(scope: &Scope, target: &PodRef) -> Result<Option<String>, String> {
    target
        .validate()
        .map_err(|_| "Deployment 标识无效，请刷新列表。".to_string())?;
    let current = scope
        .get_json(&format!("apps/deployments/{}", target.name))
        .await?;
    if current["metadata"]["uid"] != target.uid {
        return Err("该 Deployment 已被替换，请刷新列表并重新选择。".into());
    }
    Ok(deployment_selector(&current["spec"]["selector"]))
}

pub(super) async fn read_deployment_pods(scope: Scope, target: PodRef) -> Result<Page<Pod>, String> {
    let selector = read_deployment_selector(&scope, &target).await?
        .map_or_else(String::new, |selector| format!("&labelSelector={selector}"));
    let rs_route = scope.path(&format!("apps/replicasets?limit={PAGE}{selector}"))?;
    let pod_route = scope.path(&format!("pods?limit={PAGE}{selector}"))?;
    let (sets, pods) = tokio::try_join!(scope.list_pages(&rs_route), scope.list_pages(&pod_route))?;
    pods_owned_through(&sets, &pods, &target.uid, "Deployment", "ReplicaSet")
}

pub(super) fn pods_owned_through(
    children: &Value,
    pods: &Value,
    uid: &str,
    owner_kind: &str,
    child_kind: &str,
) -> Result<Page<Pod>, String> {
    let owners: HashSet<_> = list(children)?
        .iter()
        .filter(|child| owned_by(child, owner_kind) == Some(uid))
        .map(|child| text(&child["metadata"]["uid"]))
        .filter(|uid| !uid.is_empty())
        .collect();
    let mut page = pods_page(pods, |row| {
        owned_by(row, child_kind).is_some_and(|uid| owners.contains(uid))
    })?;
    page.limited |= continuation(children).is_some();
    page.cursor = None;
    Ok(page)
}

#[tauri::command]
pub async fn kube_events(
    scope: Scope,
    pod: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Page<Event>, String> {
    read_events(scope.bind(&profiles)?, pod).await
}

pub(super) async fn read_events(scope: Scope, pod: PodRef) -> Result<Page<Event>, String> {
    pod.validate()?;
    let value = scope
        .get_json(&format!(
            "events?fieldSelector=involvedObject.uid%3D{}&limit={PAGE}",
            pod.uid
        ))
        .await?;
    let rows = list(&value)?;
    let mut items: Vec<_> = rows
        .iter()
        .take(PAGE)
        .filter(|v| v["involvedObject"]["uid"] == pod.uid)
        .map(project_event)
        .collect();
    items.sort_by(|a, b| compare_event_times(&a.time, &b.time));
    Ok(Page {
        items,
        limited: limited(&value, rows.len()),
        cursor: None,
        resource_version: None,
    })
}

pub(super) fn compare_event_times(left: &str, right: &str) -> std::cmp::Ordering {
    chrono::DateTime::parse_from_rfc3339(right).ok().cmp(&chrono::DateTime::parse_from_rfc3339(left).ok())
}

pub(super) fn project_event(v: &Value) -> Event {
    let message = text(&v["message"]);
    let involved = &v["involvedObject"];
    let message = if involved["kind"] == "Receiver"
        && text(&involved["apiVersion"]).starts_with("notification.toolkit.fluxcd.io/")
    {
        integrations::flux_condition_message(resources::Kind::FluxReceivers, message, 2000)
    } else {
        message.chars().take(2000).collect()
    };
    Event {
        time: [
            &v["series"]["lastObservedTime"],
            &v["lastTimestamp"],
            &v["eventTime"],
            &v["metadata"]["creationTimestamp"],
        ]
        .into_iter()
        .find_map(|value| value.as_str().filter(|time| !time.is_empty()))
        .unwrap_or_default()
        .into(),
        kind: text(&v["type"]).into(),
        reason: text(&v["reason"]).into(),
        message,
        count: v["series"]["count"]
            .as_u64()
            .or_else(|| v["count"].as_u64())
            .unwrap_or(1),
    }
}

#[tauri::command]
pub async fn kube_logs(
    scope: Scope,
    pod: PodRef,
    container: String,
    previous: bool,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Logs, String> {
    read_logs(scope.bind(&profiles)?, pod, container, previous).await
}

pub(super) async fn read_logs(
    scope: Scope,
    pod: PodRef,
    container: String,
    previous: bool,
) -> Result<Logs, String> {
    if !label(&container)
        || !pod
            .current(&scope)
            .await?
            .containers
            .iter()
            .any(|item| item.name == container)
    {
        return Err("所选容器不在这个 Pod 中，请刷新列表。".into());
    }
    let bytes = scope.get(&format!("pods/{}/log?container={container}&tailLines=100&limitBytes={LOG_BYTES}&timestamps=true&previous={previous}", pod.name), LOG_BYTES).await?;
    // Logs are retrieved by name; verify it still refers to the listed Pod.
    pod.current(&scope).await?;
    Ok(Logs {
        limited: bytes.len() >= LOG_BYTES,
        text: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogWindow {
    pub(super) since: String,
    pub(super) before: String,
}

pub(super) fn log_time(time: &str) -> Result<chrono::DateTime<chrono::FixedOffset>, String> {
    if time.len() > 40 {
        return Err("日志时间无效。".into());
    }
    chrono::DateTime::parse_from_rfc3339(time).map_err(|_| "日志时间无效。".into())
}

#[tauri::command]
pub async fn kube_log_history(
    scope: Scope,
    target: PodRef,
    container: String,
    previous: bool,
    window: LogWindow,
    expected_cluster_uid: Option<String>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Logs, String> {
    let scope = scope.bind(&profiles)?;
    let start = log_time(&window.since)?;
    let end = log_time(&window.before)?;
    if end <= start || end - start > chrono::Duration::days(31) {
        return Err("日志时段必须大于零且不超过 31 天。".into());
    }
    let fingerprint = scope.tool_config().await?;
    scope.verify_log_cluster(expected_cluster_uid.as_deref(), fingerprint).await?;
    if !label(&container)
        || !pod(&target.current_raw_at(&scope, fingerprint).await?)?
            .containers
            .iter()
            .any(|item| item.name == container)
    {
        return Err("所选容器不在这个 Pod 中，请刷新列表。".into());
    }
    let from = url_encode(&start.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true));
    let path = scope.path(&format!("pods/{}/log?container={container}&sinceTime={from}&limitBytes={HISTORY_LOG_BYTES}&timestamps=true&previous={previous}", target.name))?;
    let bytes = scope.raw_api(&path, HISTORY_LOG_BYTES, None, fingerprint).await?;
    pod(&target.current_raw_at(&scope, fingerprint).await?)?;
    scope.verify_log_cluster(expected_cluster_uid.as_deref(), fingerprint).await?;
    scope.verify_source(&profiles)?;
    let limited = bytes.len() >= HISTORY_LOG_BYTES;
    Ok(Logs {
        text: filter_log_window(&String::from_utf8_lossy(&bytes), start, end, limited),
        limited,
    })
}

pub(super) fn filter_log_window(
    raw: &str,
    start: chrono::DateTime<chrono::FixedOffset>,
    end: chrono::DateTime<chrono::FixedOffset>,
    limited: bool,
) -> String {
    let mut output = String::new();
    for line in raw.split_inclusive('\n') {
        if limited && !line.ends_with('\n') {
            break;
        }
        let Some((stamp, _)) = line.split_once(' ') else {
            continue;
        };
        let Ok(stamp) = log_time(stamp) else { continue };
        if stamp >= start && stamp < end {
            output.push_str(line);
        }
    }
    output
}

#[tauri::command]
pub async fn kube_export_log(
    window: tauri::WebviewWindow,
    filename: String,
    content: String,
) -> Result<bool, String> {
    if filename.len() > 240
        || !filename.ends_with(".log")
        || filename.is_empty()
        || !filename
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        || content.len() > 2 * HISTORY_LOG_BYTES
        || content.is_empty()
    {
        return Err("日志名称无效，或文本超过 1 MiB。".into());
    }
    save_kube_export(window, filename, content, "导出 Kubernetes 日志").await
}

#[tauri::command]
pub async fn kube_export_csv(
    window: tauri::WebviewWindow,
    filename: String,
    content: String,
) -> Result<bool, String> {
    if filename.len() > 100
        || !filename.ends_with(".csv")
        || !filename.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        || !content.starts_with('\u{feff}')
        || content.len() > 8 * 1024 * 1024
    {
        return Err("CSV 文件名无效，或导出内容超过 8 MiB。".into());
    }
    save_kube_export(window, filename, content, "导出 Kubernetes 资源表").await
}

pub(super) fn filter_resource_rows(pattern: &str, case_sensitive: bool, rows: &[Vec<String>]) -> Result<Vec<usize>, String> {
    if pattern.len() > 512 || rows.len() > 100_000
        || rows.iter().flatten().map(String::len).sum::<usize>() > 16 * 1024 * 1024
    {
        return Err("正则表达式或资源列表超过搜索上限。请缩小命名空间范围。".into());
    }
    let regex = regex::RegexBuilder::new(pattern)
        .case_insensitive(!case_sensitive)
        .size_limit(1_000_000)
        .build()
        .map_err(|error| format!("正则表达式无效或使用了不支持的语法。{error}"))?;
    Ok(rows.iter().enumerate().filter_map(|(index, row)| {
        row.iter().any(|field| regex.is_match(field)).then_some(index)
    }).collect())
}

#[tauri::command]
pub async fn kube_filter_resources(pattern: String, case_sensitive: bool, rows: Vec<Vec<String>>) -> Result<Vec<usize>, String> {
    tauri::async_runtime::spawn_blocking(move || filter_resource_rows(&pattern, case_sensitive, &rows))
        .await.map_err(|error| error.to_string())?
}

pub(super) async fn save_kube_export(window: tauri::WebviewWindow, filename: String, content: String, title: &str) -> Result<bool, String> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .set_title(title)
        .set_file_name(&filename)
        .save_file()
        .await
    else {
        return Ok(false);
    };
    let path = file.path().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Write;
        let parent = path.parent().ok_or("无法确定保存目录。")?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|err| err.to_string())?;
        tmp.write_all(content.as_bytes())
            .map_err(|err| err.to_string())?;
        tmp.persist(path).map_err(|err| err.to_string())?;
        Ok(true)
    })
    .await
    .map_err(|err| err.to_string())?
}
