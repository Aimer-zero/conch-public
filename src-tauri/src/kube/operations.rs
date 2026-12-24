use super::{aks, deployment, json, list, owned_by, text, Deployment, PodRef, Scope, PAGE};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant, SystemTime},
};

const MANIFEST_LIMIT: usize = 1024 * 1024;
const RESPONSE_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    deployment: Deployment,
    version: String,
    generation: u64,
    observed_generation: u64,
    strategy: String,
    max_surge: String,
    max_unavailable: String,
    revision: String,
    images: Vec<(String, String)>,
    labels: Vec<(String, String)>,
}

fn images(value: &Value) -> Vec<(String, String)> {
    value["spec"]["template"]["spec"]["containers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| (text(&item["name"]).into(), text(&item["image"]).into()))
        .collect()
}

fn detail(value: &Value) -> Result<Detail, String> {
    let value_string = |v: &Value| {
        v.as_str()
            .map(str::to_owned)
            .or_else(|| v.as_u64().map(|n| n.to_string()))
            .unwrap_or_default()
    };
    let strategy = &value["spec"]["strategy"];
    let meta = &value["metadata"];
    Ok(Detail {
        deployment: deployment(value)?,
        version: text(&meta["resourceVersion"]).into(),
        generation: meta["generation"].as_u64().unwrap_or_default(),
        observed_generation: value["status"]["observedGeneration"]
            .as_u64()
            .unwrap_or_default(),
        strategy: text(&strategy["type"]).into(),
        max_surge: value_string(&strategy["rollingUpdate"]["maxSurge"]),
        max_unavailable: value_string(&strategy["rollingUpdate"]["maxUnavailable"]),
        revision: text(&meta["annotations"]["deployment.kubernetes.io/revision"]).into(),
        images: images(value),
        labels: meta["labels"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.into())))
            .collect(),
    })
}

async fn current(scope: &Scope, target: &PodRef) -> Result<Value, String> {
    target.validate()?;
    let value = scope
        .get_json(&format!("apps/deployments/{}", target.name))
        .await?;
    let meta = &value["metadata"];
    if meta["uid"] != target.uid
        || meta["name"] != target.name
        || meta["namespace"] != scope.namespace
    {
        return Err("Deployment 已被替换，请重新选择。".into());
    }
    Ok(value)
}

#[tauri::command]
pub async fn kube_deployment_detail(
    scope: Scope,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Detail, String> {
    detail(&current(&scope.bind(&profiles)?, &target).await?)
}

pub(super) fn clean_document(value: &mut Value) {
    if let Some(root) = value.as_object_mut() {
        root.remove("status");
    }
    if let Some(meta) = value["metadata"].as_object_mut() {
        meta.remove("managedFields");
    }
}

pub(super) fn yaml(mut value: Value) -> Result<String, String> {
    clean_document(&mut value);
    let content = serde_saphyr::to_string(&value).map_err(|_| "无法生成 Deployment YAML。")?;
    if content.len() > MANIFEST_LIMIT {
        return Err("YAML 超过 1 MiB 编辑上限。".into());
    }
    Ok(content)
}

#[derive(Serialize)]
pub struct Manifest {
    version: String,
    content: String,
}

#[tauri::command]
pub async fn kube_deployment_yaml(
    scope: Scope,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Manifest, String> {
    let value = current(&scope.bind(&profiles)?, &target).await?;
    Ok(Manifest {
        version: text(&value["metadata"]["resourceVersion"]).into(),
        content: yaml(value)?,
    })
}

async fn replica_sets(scope: &Scope, uid: &str) -> Result<Vec<Value>, String> {
    let path = scope.path(&format!("apps/replicasets?limit={PAGE}"))?;
    let mut value = scope.list_pages(&path).await?;
    if !text(&value["metadata"]["continue"]).is_empty() {
        return Err("ReplicaSet 列表不完整，无法核对修订历史。".into());
    }
    let mut sets = value["items"]
        .as_array_mut()
        .map(std::mem::take)
        .unwrap_or_default();
    sets.retain(|item| owned_by(item, "Deployment") == Some(uid));
    Ok(sets)
}

fn revision(value: &Value) -> Option<u64> {
    text(&value["metadata"]["annotations"]["deployment.kubernetes.io/revision"])
        .parse()
        .ok()
}

#[derive(Serialize)]
pub struct Revision {
    revision: u64,
    name: String,
    images: Vec<(String, String)>,
}

#[tauri::command]
pub async fn kube_deployment_revisions(
    scope: Scope,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Vec<Revision>, String> {
    let scope = scope.bind(&profiles)?;
    current(&scope, &target).await?;
    let mut revisions: Vec<_> = replica_sets(&scope, &target.uid)
        .await?
        .iter()
        .filter_map(|item| {
            Some(Revision {
                revision: revision(item)?,
                name: text(&item["metadata"]["name"]).into(),
                images: images(item),
            })
        })
        .collect();
    revisions.sort_by_key(|item| std::cmp::Reverse(item.revision));
    Ok(revisions)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Edit { content: String },
    Restart,
    Pause { paused: bool },
    Scale { replicas: u32 },
    Image { container: String, image: String },
    Rollback { revision: u64 },
}

pub(super) fn parse_edit(content: &str, live: &Value) -> Result<Value, String> {
    if content.len() > MANIFEST_LIMIT {
        return Err("YAML 超过 1 MiB 编辑上限。".into());
    }
    let mut next: Value =
        serde_saphyr::from_str(content).map_err(|e| format!("YAML 无法解析：{e}"))?;
    let meta = &next["metadata"];
    if next["apiVersion"] != live["apiVersion"]
        || next["kind"] != live["kind"]
        || ["name", "namespace", "uid", "resourceVersion"]
            .iter()
            .any(|key| meta[key] != live["metadata"][key])
    {
        return Err(
            "仅可编辑当前资源。请保留 apiVersion、kind、名称、命名空间、UID 和资源版本。".into(),
        );
    }
    clean_document(&mut next);
    Ok(next)
}

pub(super) async fn hpa_notice(
    scope: &Scope,
    name: &str,
    kind: &str,
) -> Result<Option<String>, String> {
    let path = scope.collection_path(
        "/apis/autoscaling/v2",
        &format!("horizontalpodautoscalers?limit={PAGE}"),
    )?;
    let value = match scope.list_pages(&path).await {
        Ok(value) => value,
        Err(_) => {
            return Ok(Some(
                "无法核对 HPA。请确认这个 Deployment 的副本数未由自动伸缩控制。".into(),
            ))
        }
    };
    if list(&value)?.iter().any(|item| {
        let target = &item["spec"]["scaleTargetRef"];
        target["kind"] == kind && target["name"] == name
    }) {
        return Err("此工作负载由 HPA 管理，请调整 HPA 的副本范围。".into());
    }
    Ok((!text(&value["metadata"]["continue"]).is_empty())
        .then(|| "HPA 列表不完整，请确认副本数未由自动伸缩控制。".into()))
}

struct Plan {
    scope: Scope,
    config_fingerprint: u64,
    target: PodRef,
    path: String,
    input: Vec<u8>,
    expires: Instant,
}

#[derive(Default)]
pub struct Plans {
    next: AtomicU64,
    latest: Mutex<std::collections::HashMap<u64, Plan>>,
}

#[derive(Serialize)]
pub struct Preview {
    pub(super) id: u64,
    before: String,
    after: String,
    notices: Vec<String>,
}

pub(super) async fn prepare(
    scope: Scope,
    target: PodRef,
    expected: &str,
    action: Action,
    plans: &Plans,
) -> Result<Preview, String> {
    let config_fingerprint = scope.preview_config().await?;
    let live = current(&scope, &target).await?;
    let meta = &live["metadata"];
    if expected.is_empty() || meta["resourceVersion"] != expected {
        return Err("资源已更新。请重新读取最新版本并核对修改后重试。".into());
    }
    if meta["deletionTimestamp"].is_string() {
        return Err("Deployment 正在删除。".into());
    }
    if live["spec"]["paused"] == true
        && matches!(
            action,
            Action::Restart | Action::Image { .. } | Action::Rollback { .. }
        )
    {
        return Err("Deployment 已暂停。请恢复发布后再执行此操作。".into());
    }
    let route = scope.path(&format!("apps/deployments/{}", target.name))?;
    let scale = matches!(action, Action::Scale { .. });
    let mut notices = Vec::new();
    let mut next = live.clone();
    let mut before_scale = None;
    let path = match action {
        Action::Edit { content } => {
            next = parse_edit(&content, &live)?;
            route
        }
        Action::Restart => {
            let time = chrono::DateTime::<chrono::Utc>::from(SystemTime::now());
            next["spec"]["template"]["metadata"]["annotations"]
                ["kubectl.kubernetes.io/restartedAt"] =
                json!(time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
            route
        }
        Action::Pause { paused } => {
            if (live["spec"]["paused"] == true) == paused {
                return Err(if paused { "Deployment 已经处于暂停状态。" } else { "Deployment 未处于暂停状态。" }.into());
            }
            if paused {
                next["spec"]["paused"] = json!(true);
                notices.push("暂停后，新的模板变更不会触发滚动更新，直到恢复发布。".into());
            } else if let Some(spec) = next["spec"].as_object_mut() {
                spec.remove("paused");
                notices.push("恢复后，Kubernetes 将继续执行等待中的滚动更新。".into());
            }
            route
        }
        Action::Scale { replicas } => {
            if replicas > i32::MAX as u32 {
                return Err("副本数超过 Kubernetes 支持的范围。".into());
            }
            if let Some(notice) = hpa_notice(&scope, &target.name, "Deployment").await? {
                notices.push(notice);
            }
            let path = format!("{route}/scale");
            next = json(&scope.get_api(&path, RESPONSE_LIMIT).await?)?;
            if next["metadata"]["resourceVersion"] != expected {
                return Err("副本数或资源版本已更新，请重新读取。".into());
            }
            before_scale = next["spec"]["replicas"].as_u64();
            if replicas == 0 {
                notices.push("缩到 0 后，此 Deployment 将不再运行 Pod。".into());
            }
            next["spec"]["replicas"] = json!(replicas);
            path
        }
        Action::Image { container, image } => {
            if image.is_empty()
                || image.len() > 512
                || image.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err("请输入有效的容器镜像引用。".into());
            }
            let containers = next["spec"]["template"]["spec"]["containers"]
                .as_array_mut()
                .ok_or("没有容器可更新。")?;
            let selected = containers
                .iter_mut()
                .find(|item| item["name"] == container)
                .ok_or("该容器已不存在。")?;
            selected["image"] = json!(image);
            route
        }
        Action::Rollback {
            revision: desired_revision,
        } => {
            let sets = replica_sets(&scope, &target.uid).await?;
            let mut matching = sets
                .iter()
                .filter(|item| revision(item) == Some(desired_revision));
            let previous = matching.next().ok_or("这个修订版本已不可用。")?;
            if matching.next().is_some() {
                return Err("这个修订版本不唯一，请刷新历史。".into());
            }
            let mut template = previous["spec"]["template"].clone();
            if !template.is_object() {
                return Err("历史修订缺少 Pod 模板。".into());
            }
            if let Some(labels) = template["metadata"]["labels"].as_object_mut() {
                labels.remove("pod-template-hash");
            }
            next["spec"]["template"] = template;
            notices.push(format!(
                "仅将 Pod 模板恢复到修订 {desired_revision}，保留当前副本数和 Deployment 策略。"
            ));
            route
        }
    };
    if !scale {
        if next["spec"]["replicas"] != live["spec"]["replicas"] {
            return Err("请通过「扩缩容」修改副本数。".into());
        }
        if next["spec"]["template"] != live["spec"]["template"]
            && next["spec"]["strategy"]["type"] == "Recreate"
        {
            notices.push("Recreate 策略会先停止现有 Pod，再创建新 Pod，服务可能中断。".into());
        }
        clean_document(&mut next);
    }
    let input = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
    let query = if scale {
        "dryRun=All"
    } else {
        "dryRun=All&fieldValidation=Strict"
    };
    let checked = json(
        &scope
            .raw_api(&format!("{path}?{query}"), RESPONSE_LIMIT, Some(&input), Some(config_fingerprint))
            .await?,
    )?;
    let (before, after) = if scale {
        (
            format!("副本数: {}", before_scale.ok_or("无法读取当前副本数。")?),
            format!(
                "副本数: {}",
                checked["spec"]["replicas"]
                    .as_u64()
                    .ok_or("无法核对预览副本数。")?
            ),
        )
    } else {
        (yaml(live)?, yaml(checked)?)
    };
    if before == after {
        return Err("服务端预览没有可提交的变更。".into());
    }
    scope.verify_config(config_fingerprint)?;
    let id = plans.next.fetch_add(1, Ordering::Relaxed) + 1;
    let mut latest = plans.latest.lock().map_err(|e| e.to_string())?;
    latest.retain(|_, plan| plan.expires > Instant::now());
    if latest.len() >= 128 {
        return Err("变更预览过多，请稍后重试。".into());
    }
    latest.insert(
        id,
        Plan {
            scope,
            config_fingerprint,
            target,
            path,
            input,
            expires: Instant::now() + Duration::from_secs(300),
        },
    );
    Ok(Preview {
        id,
        before,
        after,
        notices,
    })
}

#[tauri::command]
pub async fn kube_deployment_prepare(
    scope: Scope,
    target: PodRef,
    expected: String,
    action: Action,
    profiles: tauri::State<'_, aks::Profiles>,
    plans: tauri::State<'_, Plans>,
) -> Result<Preview, String> {
    prepare(scope.bind(&profiles)?, target, &expected, action, &plans).await
}

pub(super) async fn commit(id: u64, plans: &Plans, profiles: &aks::Profiles) -> Result<Detail, String> {
    let plan = plans
        .latest
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&id)
        .ok_or("此变更预览已失效，请重新预览。")?;
    if plan.expires <= Instant::now() {
        return Err("变更预览已过期，请重新预览。".into());
    }
    plan.scope.verify_source(profiles)?;
    plan.scope.verify_config(plan.config_fingerprint)?;
    // PUT preserves the original resourceVersion, so a competing update fails on the server.
    current(&plan.scope, &plan.target).await?;
    let query = if plan.path.ends_with("/scale") {
        hpa_notice(&plan.scope, &plan.target.name, "Deployment").await?;
        ""
    } else {
        "?fieldValidation=Strict"
    };
    plan.scope.verify_source(profiles)?;
    plan.scope.verify_config(plan.config_fingerprint)?;
    let written = plan
        .scope
        .raw_api(
            &format!("{}{query}", plan.path),
            RESPONSE_LIMIT,
            Some(&plan.input),
            Some(plan.config_fingerprint),
        )
        .await
        .map_err(|error| format!("{error}\n请先重新读取资源，核对变更是否生效，再发起新操作。"))?;
    if query.is_empty() {
        return detail(
            &current(&plan.scope, &plan.target)
                .await
                .map_err(|error| format!("副本变更已提交，读取结果失败：{error}"))?,
        );
    }
    detail(&json(&written)?)
}

#[tauri::command]
pub async fn kube_deployment_commit(
    id: u64,
    plans: tauri::State<'_, Plans>,
    profiles: tauri::State<'_, aks::Profiles>,
    store: tauri::State<'_, Mutex<crate::store::Store>>,
) -> Result<Detail, String> {
    let target = plans
        .latest
        .lock()
        .map_err(|e| e.to_string())?
        .get(&id)
        .filter(|plan| plan.expires > Instant::now())
        .map(|plan| {
            format!(
                "{}/{}/Deployment/{}",
                plan.scope.context, plan.scope.namespace, plan.target.name
            )
        });
    let result = commit(id, &plans, &profiles).await;
    if let Some(target) = target {
        crate::ops_activity::record(
            &store,
            "Kubernetes",
            "deployment-change",
            &target,
            result.is_ok(),
        );
    }
    result
}

#[tauri::command]
pub async fn kube_deployment_batch_prepare(
    scope: Scope,
    target: PodRef,
    replicas: Option<u32>,
    profiles: tauri::State<'_, aks::Profiles>,
    plans: tauri::State<'_, Plans>,
) -> Result<Preview, String> {
    let scope = scope.bind(&profiles)?;
    scope.verify_connection().await?;
    let live = current(&scope, &target).await?;
    let version = text(&live["metadata"]["resourceVersion"]).to_owned();
    let action = replicas.map_or(Action::Restart, |replicas| Action::Scale { replicas });
    prepare(scope, target, &version, action, &plans).await
}
