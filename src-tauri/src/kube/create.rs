use super::{aks, json, label, text, Scope};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};
use std::time::{Duration, Instant};
use tauri::State;

const LIMIT: usize = 1024 * 1024;

#[derive(Clone, Serialize)]
pub struct PreviewItem {
    pub kind: String,
    pub name: String,
    pub namespace: String,
}

#[derive(Clone, Serialize)]
pub struct Preview {
    id: u64,
    kind: String,
    name: String,
    namespace: String,
    #[serde(default)]
    count: usize,
    #[serde(default)]
    items: Vec<PreviewItem>,
}

struct PlanEntry {
    path: String,
    data: Vec<u8>,
    item: PreviewItem,
}

struct Plan {
    target: Preview,
    scope: Scope,
    fingerprint: u64,
    entries: Vec<PlanEntry>,
    expires: Instant,
}

#[derive(Default)]
pub struct Plans {
    id: AtomicU64,
    latest: Mutex<std::collections::HashMap<String, Plan>>,
}

fn validate_single_manifest(value: Value) -> Result<Value, String> {
    let metadata = &value["metadata"];
    let name = text(&metadata["name"]);
    if text(&value["kind"]).is_empty() || name.is_empty() || name.len() > 253 || name.contains('/')
    {
        return Err("请指定 kind 和明确的 metadata.name。".into());
    }
    if ["uid", "resourceVersion", "generateName"]
        .iter()
        .any(|key| !metadata[key].is_null())
    {
        return Err("请移除 metadata 中的 UID、资源版本和 generateName。".into());
    }
    Ok(value)
}

pub(super) fn manifests(content: &str) -> Result<Vec<Value>, String> {
    if content.len() > LIMIT {
        return Err("YAML 超过 1 MiB。".into());
    }
    let documents: Vec<Value> = serde_saphyr::from_str_multiple(content)
        .map_err(|_| "YAML 格式无效，请核对语法和缩进。")?;
    let non_empty: Vec<Value> = documents.into_iter().filter(|d| !d.is_null()).collect();
    if non_empty.is_empty() {
        return Err("请提供至少一份有效的 YAML 文档。".into());
    }
    if non_empty.len() > 64 {
        return Err("单次最多同时创建 64 个资源文档。".into());
    }
    non_empty.into_iter().map(validate_single_manifest).collect()
}

pub(super) fn manifest(content: &str) -> Result<Value, String> {
    let mut docs = manifests(content)?;
    if docs.len() != 1 {
        return Err("每次创建一个资源。请保留一份 YAML 文档。".into());
    }
    Ok(docs.remove(0))
}

pub(super) fn discovery_path(version: &str) -> Result<String, String> {
    if let Some((group, version)) = version.split_once('/') {
        if !group.is_empty() && group.split('.').all(label) && label(version) {
            return Ok(format!("/apis/{group}/{version}"));
        }
    } else if label(version) {
        return Ok(format!("/api/{version}"));
    }
    Err("请填写有效的 apiVersion。".into())
}

pub(super) fn collection(
    discovery: &Value,
    api: &str,
    scope: &Scope,
    value: &mut Value,
) -> Result<String, String> {
    let mut candidates = discovery["resources"]
        .as_array()
        .ok_or("无法读取 API 资源目录。")?
        .iter()
        .filter(|entry| {
            entry["kind"] == value["kind"]
                && label(text(&entry["name"]))
                && entry["verbs"]
                    .as_array()
                    .is_some_and(|verbs| verbs.iter().any(|verb| verb == "create"))
        });
    let entry = candidates
        .next()
        .filter(|_| candidates.next().is_none())
        .ok_or("此 API 版本没有唯一可创建的资源类型。")?;
    let metadata = &mut value["metadata"];
    let supplied = &metadata["namespace"];
    let resource = text(&entry["name"]);
    match entry["namespaced"].as_bool() {
        Some(true) if !scope.namespace.is_empty() => {
            if !supplied.is_null() && supplied != &scope.namespace {
                return Err("YAML 中的命名空间与选择的目标不同。".into());
            }
            metadata["namespace"] = json!(scope.namespace);
            scope.collection_path(api, resource)
        }
        Some(true) if supplied.as_str().is_some_and(|ns| !ns.trim().is_empty()) => {
            // Multi-document / cluster-scope mode: honor explicit `metadata.namespace` on namespaced objects
            let doc_ns = supplied.as_str().unwrap_or_default().trim().to_string();
            let mut doc_scope = scope.clone();
            doc_scope.namespace = doc_ns;
            doc_scope.collection_path(api, resource)
        }
        Some(false) if supplied.is_null() => {
            let mut cluster_scope = scope.clone();
            cluster_scope.namespace.clear();
            cluster_scope.collection_path(api, resource)
        }
        Some(true) => Err("此资源需要选择一个命名空间或在 YAML metadata.namespace 中显式指定。".into()),
        Some(false) => Err("此资源是集群级资源，请移除 YAML 中的 namespace。".into()),
        None => Err("API 资源目录缺少作用域。".into()),
    }
}

#[tauri::command]
pub async fn kube_create_preview(
    window: tauri::WebviewWindow,
    scope: Scope,
    content: String,
    profiles: State<'_, aks::Profiles>,
    plans: State<'_, Plans>,
) -> Result<Preview, String> {
    let objects = manifests(&content)?;
    let scope = scope.bind(&profiles)?;
    let fingerprint = scope.preview_config().await?;
    let mut discovery_cache: std::collections::HashMap<String, Value> =
        std::collections::HashMap::new();
    let mut entries = Vec::with_capacity(objects.len());

    for mut object in objects {
        let api = discovery_path(text(&object["apiVersion"]))?;
        let discovery = if let Some(cached) = discovery_cache.get(&api) {
            cached.clone()
        } else {
            let fetched = json(&scope.raw_api(&api, LIMIT, None, Some(fingerprint)).await?)?;
            discovery_cache.insert(api.clone(), fetched.clone());
            fetched
        };
        let path = collection(&discovery, &api, &scope, &mut object)?;
        let data = serde_json::to_vec(&object).map_err(|e| e.to_string())?;
        let response = scope
            .raw_request(
                "create",
                &format!("{path}?dryRun=All&fieldValidation=Strict"),
                LIMIT,
                Some(&data),
                Some(fingerprint),
            )
            .await?;
        let confirmed = json(&response)?;
        let name = text(&object["metadata"]["name"]);
        let expected_ns = text(&object["metadata"]["namespace"]);
        if confirmed["metadata"]["name"] != name
            || text(&confirmed["metadata"]["namespace"]) != expected_ns
        {
            return Err("试运行返回的资源名称或作用域与预期不同。".into());
        }
        entries.push(PlanEntry {
            path,
            data,
            item: PreviewItem {
                kind: text(&object["kind"]).into(),
                name: name.into(),
                namespace: expected_ns.into(),
            },
        });
    }

    let id = plans.id.fetch_add(1, Ordering::Relaxed) + 1;
    let first = entries[0].item.clone();
    let items: Vec<PreviewItem> = entries.iter().map(|e| e.item.clone()).collect();
    let count = items.len();
    let target = Preview {
        id,
        kind: first.kind,
        name: first.name,
        namespace: first.namespace,
        count,
        items,
    };
    let mut latest = plans.latest.lock().map_err(|e| e.to_string())?;
    latest.retain(|_, plan| plan.expires > Instant::now());
    latest.insert(
        window.label().into(),
        Plan {
            target: target.clone(),
            scope,
            fingerprint,
            entries,
            expires: Instant::now() + Duration::from_secs(180),
        },
    );
    Ok(target)
}

#[tauri::command]
pub async fn kube_create_commit(
    window: tauri::WebviewWindow,
    id: u64,
    plans: State<'_, Plans>,
    profiles: State<'_, aks::Profiles>,
    store: State<'_, Mutex<crate::store::Store>>,
) -> Result<Preview, String> {
    let plan = {
        let mut latest = plans.latest.lock().map_err(|e| e.to_string())?;
        if !latest
            .get(window.label())
            .is_some_and(|plan| plan.target.id == id && plan.expires > Instant::now())
        {
            return Err("预览已过期，请重新预览。".into());
        }
        latest.remove(window.label()).unwrap()
    };
    plan.scope.verify_source(&profiles)?;
    for entry in &plan.entries {
        let result = plan
            .scope
            .raw_request(
                "create",
                &format!("{}?fieldValidation=Strict", entry.path),
                LIMIT,
                Some(&entry.data),
                Some(plan.fingerprint),
            )
            .await;
        crate::ops_activity::record(
            &store,
            "Kubernetes",
            "create",
            &format!("{}/{}/{}", plan.scope.context, entry.path, entry.item.name),
            result.is_ok(),
        );
        result?;
    }
    Ok(plan.target)
}
