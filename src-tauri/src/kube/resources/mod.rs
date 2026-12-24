mod custom;
mod delivery;
mod devices;
mod keda_auth;
mod kind;
mod metrics;
mod project;
mod project_ext;
mod secrets;

pub use custom::*;
pub use devices::*;
pub use kind::*;
pub(in crate::kube) use kind::clear_resolved_route_cache;
pub use metrics::*;
pub(in crate::kube) use metrics::clear_metrics_api_cache;
pub use secrets::*;
pub(super) use project::row;
use delivery::*;
use project_ext::project_ext;

use super::{aks, context_name, json, label, list, run_cli, text, Page, PodRef, Scope, PAGE};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Serialize, PartialEq, Eq)]
pub(super) struct Related {
    pub(super) kind: String,
    pub(super) name: String,
    pub(super) uid: String,
    pub(super) namespace: String,
}

#[derive(Serialize)]
pub struct Row {
    pub(super) uid: String,
    pub(super) name: String,
    pub(super) namespace: String,
    pub(super) columns: [String; 3],
    pub(super) details: Vec<(&'static str, String)>,
    pub(super) attention: bool,
    #[serde(rename = "resourceVersion", skip_serializing_if = "Option::is_none")]
    pub(super) resource_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) related: Option<Related>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) references: Vec<Related>,
    #[serde(rename = "ephemeralClaimOwner", skip_serializing_if = "Option::is_none")]
    pub(super) ephemeral_claim_owner: Option<PodRef>,
    #[serde(rename = "argoTracking", skip_serializing_if = "Option::is_none")]
    pub(super) argo_tracking: Option<String>,
    #[serde(rename = "argoLabelHint", skip_serializing_if = "Option::is_none")]
    pub(super) argo_label_hint: Option<String>,
    #[serde(rename = "fluxState", skip_serializing_if = "Option::is_none")]
    pub(super) flux_state: Option<&'static str>,
    #[serde(rename = "fluxOwners", skip_serializing_if = "Vec::is_empty")]
    pub(super) flux_owners: Vec<super::integrations::FluxOwnerRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    node: Option<NodeDetails>,
}


pub(super) fn strings(value: &Value) -> String {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn addresses(value: &Value) -> String {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["ip"].as_str().or_else(|| entry["hostname"].as_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn pairs(value: &Value) -> String {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, val)| val.as_str().map(|val| format!("{key}={val}")))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn key_names(value: &Value) -> String {
    value
        .as_object()
        .into_iter()
        .flat_map(|data| data.keys().map(String::as_str))
        .take(PAGE)
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn entry_count(value: &Value) -> usize {
    value.as_object().map_or(0, |data| data.len())
}

pub(super) fn objects(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

async fn read_resources_at(
    scope: Scope,
    kind: Kind,
    cursor: Option<String>,
) -> Result<Page<Row>, String> {
    if matches!(kind, Kind::HelmCharts | Kind::HelmReleases) {
        return read_helm(scope, kind).await;
    }
    if matches!(kind, Kind::CustomDefinitions) {
        return read_custom_definitions_fast(&scope, cursor).await;
    }
    if matches!(kind, Kind::KarpenterNodeClasses) {
        return read_karpenter_node_classes(&scope).await;
    }
    let route = format!("{}?limit={PAGE}{}", kind.resolved_route(&scope).await?, kind.argo_secret_query());
    read_rows(scope, kind, &route, cursor).await
}

/// Discovers and lists Karpenter provider NodeClasses across AWS (`EC2NodeClass`),
/// Azure (`AKSNodeClass`), GCP (`GCENodeClass`), and Alibaba Cloud (`ECSNodeClass`).
async fn read_karpenter_node_classes(scope: &Scope) -> Result<Page<Row>, String> {
    let mut items = Vec::new();
    let mut found_any_provider = false;
    let mut last_forbidden: Option<String> = None;
    let mut last_error: Option<String> = None;

    for &(group, versions, plural, provider_kind) in KARPENTER_NODE_CLASS_PROVIDERS {
        let mut provider_done = false;
        for &version in versions {
            let route = format!("/apis/{group}/{version}/{plural}?limit={PAGE}");
            match scope.list_pages_from(&route, None).await {
                Ok(val) => {
                    found_any_provider = true;
                    provider_done = true;
                    for raw in list(&val)? {
                        let mut enriched = raw.clone();
                        if enriched.get("kind").and_then(Value::as_str).unwrap_or("").is_empty() {
                            enriched["kind"] = Value::String(provider_kind.into());
                        }
                        if enriched.get("apiVersion").and_then(Value::as_str).unwrap_or("").is_empty() {
                            enriched["apiVersion"] = Value::String(format!("{group}/{version}"));
                        }
                        items.push(row(Kind::KarpenterNodeClasses, &enriched)?);
                    }
                    break;
                }
                Err(err) if not_found(&err) => continue,
                Err(err) if err.contains("(Forbidden)") => {
                    last_forbidden = Some(err);
                    provider_done = true;
                    break;
                }
                Err(err) => {
                    last_error = Some(err);
                    break;
                }
            }
        }
        let _ = provider_done;
    }

    if !found_any_provider {
        if let Some(err) = last_forbidden.or(last_error) {
            return Err(err);
        }
        return Err(
            "the server could not find the requested resource (Karpenter provider NodeClass CRDs not installed)"
                .into(),
        );
    }

    items.sort_by(|a, b| b.attention.cmp(&a.attention).then(a.name.cmp(&b.name)));
    Ok(Page {
        items,
        limited: false,
        cursor: None,
        resource_version: None,
    })
}

/// Resolves the exact Kubernetes API path for a named Karpenter provider NodeClass
/// across AWS, Azure, GCP, and Alibaba Cloud provider CRDs.
pub(in crate::kube) async fn resolve_karpenter_node_class_path(
    scope: &Scope,
    name: &str,
) -> Result<String, String> {
    let mut last_forbidden: Option<String> = None;
    for &(group, versions, plural, _) in KARPENTER_NODE_CLASS_PROVIDERS {
        for &version in versions {
            let path = format!("/apis/{group}/{version}/{plural}/{name}");
            match scope.get_api(&path, 512 * 1024).await {
                Ok(_) => return Ok(path),
                Err(err) if not_found(&err) => continue,
                Err(err) if err.contains("(Forbidden)") => {
                    last_forbidden = Some(err);
                    break;
                }
                Err(_) => continue,
            }
        }
    }
    Err(last_forbidden.unwrap_or_else(|| {
        format!("未在集群中找到名为 {name} 的 Karpenter 供应商 NodeClass（已探测 EC2 / AKS / GCE / ECS）。")
    }))
}

/// Stream-deserialize CRD lists directly into a minimal struct so serde skips
/// multi-megabyte `openAPIV3Schema` blobs with zero Value-tree allocation.
async fn read_custom_definitions_fast(
    scope: &Scope,
    cursor: Option<String>,
) -> Result<Page<Row>, String> {
    #[derive(serde::Deserialize)]
    struct CrdListMinimal {
        #[serde(default)]
        metadata: CrdListMeta,
        #[serde(default)]
        items: Vec<CrdItemMinimal>,
    }
    #[derive(Default, serde::Deserialize)]
    struct CrdListMeta {
        #[serde(default, rename = "continue")]
        continuation: String,
        #[serde(default, rename = "resourceVersion")]
        resource_version: String,
    }
    #[derive(serde::Deserialize)]
    struct CrdItemMinimal {
        #[serde(default)]
        metadata: CrdObjMeta,
        #[serde(default)]
        spec: CrdSpecMinimal,
    }
    #[derive(Default, serde::Deserialize)]
    struct CrdObjMeta {
        #[serde(default)]
        name: String,
        #[serde(default)]
        uid: String,
        #[serde(default, rename = "resourceVersion")]
        resource_version: String,
    }
    #[derive(Default, serde::Deserialize)]
    struct CrdSpecMinimal {
        #[serde(default)]
        group: String,
        #[serde(default)]
        scope: String,
        #[serde(default)]
        names: CrdNamesMinimal,
        #[serde(default)]
        versions: Vec<CrdVersionMinimal>,
    }
    #[derive(Default, serde::Deserialize)]
    struct CrdNamesMinimal {
        #[serde(default)]
        kind: String,
    }
    #[derive(Default, serde::Deserialize)]
    struct CrdVersionMinimal {
        #[serde(default)]
        name: String,
        #[serde(default)]
        served: bool,
    }

    const CRD_MAX_BYTES: usize = 32 * 1024 * 1024;
    let base = format!("{DEFINITIONS}?limit={PAGE}");
    let mut continuation = cursor.unwrap_or_default();
    if continuation.len() > 8192 {
        return Err("分页游标无效。".into());
    }
    let mut rows = Vec::new();
    let mut version = String::new();
    for _ in 0..2 {
        let next = if continuation.is_empty() {
            format!("{base}&resourceVersion=0")
        } else {
            let token = super::url_encode(&continuation);
            format!("{base}&continue={token}")
        };
        let bytes = scope.get_api(&next, CRD_MAX_BYTES).await?;
        let parsed: CrdListMinimal =
            serde_json::from_slice(&bytes).map_err(|_| "Kubernetes 返回了无效的 CRD 列表".to_string())?;
        continuation = parsed.metadata.continuation;
        if !parsed.metadata.resource_version.is_empty() {
            version = parsed.metadata.resource_version;
        }
        for item in parsed.items {
            if item.metadata.name.is_empty() || item.metadata.uid.is_empty() {
                continue;
            }
            let served_versions = item
                .spec
                .versions
                .iter()
                .filter(|v| v.served && !v.name.is_empty())
                .map(|v| v.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            rows.push(Row {
                uid: item.metadata.uid,
                name: item.metadata.name,
                namespace: String::new(),
                columns: [item.spec.group, item.spec.names.kind, item.spec.scope],
                details: vec![("可用版本", served_versions)],
                attention: false,
                resource_version: if item.metadata.resource_version.is_empty() {
                    None
                } else {
                    Some(item.metadata.resource_version)
                },
                related: None,
                references: Vec::new(),
                ephemeral_claim_owner: None,
                argo_tracking: None,
                argo_label_hint: None,
                flux_state: None,
                flux_owners: Vec::new(),
                node: None,
            });
        }
        if continuation.is_empty() {
            break;
        }
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Page {
        items: rows,
        limited: !continuation.is_empty(),
        cursor: if continuation.is_empty() {
            None
        } else {
            Some(continuation)
        },
        resource_version: if version.is_empty() {
            None
        } else {
            Some(version)
        },
    })
}

async fn read_rows(
    scope: Scope,
    kind: Kind,
    route: &str,
    cursor: Option<String>,
) -> Result<Page<Row>, String> {
    let value = scope.list_pages_from(route, cursor).await?;
    let rows = list(&value)?;
    let mut items = rows
        .iter()
        .map(|value| row(kind, value))
        .collect::<Result<Vec<_>, _>>()?;
    if matches!(kind, Kind::Events) {
        items.sort_by(|a, b| super::compare_event_times(&a.columns[2], &b.columns[2]).then(a.name.cmp(&b.name)));
    } else {
        items.sort_by(|a, b| a.name.cmp(&b.name));
    }
    Ok(Page {
        items,
        limited: super::continuation(&value).is_some(),
        cursor: super::continuation(&value),
        resource_version: super::resource_version(&value),
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_resources(
    window: tauri::WebviewWindow,
    scope: Scope,
    kind: Kind,
    cursor: Option<String>,
    involved_uid: Option<String>,
    template_hash: Option<String>,
    profiles: tauri::State<'_, aks::Profiles>,
    plans: tauri::State<'_, super::object_actions::Plans>,
) -> Result<Page<Row>, String> {
    let scope = scope.bind(&profiles)?;
    if template_hash.as_ref().is_some_and(|hash| !matches!(kind, Kind::ReplicaSets | Kind::ArgoAnalysisRuns)
        || involved_uid.is_none() || !label(hash)) {
        return Err("请选择有效的 Rollout 和 Pod 模板哈希。".into());
    }
    if let Some(uid) = involved_uid {
        if matches!(kind, Kind::Events) {
            return read_object_event_rows(scope, &uid, cursor).await;
        }
        if !matches!(kind, Kind::ArgoApplications | Kind::ArgoAnalysisRuns | Kind::ArgoExperiments | Kind::ReplicaSets) {
            return Err("此资源不支持按关联对象筛选。".into());
        }
        if !label(&scope.namespace) || uid.is_empty() || uid.len() > 128
            || !uid.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err("请选择有效的关联对象和命名空间。".into());
        }
        let mut page = if let Some(hash) = &template_hash {
            let route = format!("{}?limit={PAGE}&labelSelector=rollouts-pod-template-hash%3D{hash}", kind.route(&scope)?);
            read_rows(scope, kind, &route, cursor).await
        } else {
            read_resources_at(scope, kind, cursor).await
        }?;
        page.items.retain(|row| {
            row.related.as_ref().is_some_and(|link| link.uid == uid && match kind {
                Kind::ArgoApplications => link.kind == "ApplicationSet",
                Kind::ArgoAnalysisRuns if template_hash.is_none() => matches!(link.kind.as_str(), "Rollout" | "Experiment"),
                _ => link.kind == "Rollout",
            }) && template_hash.as_ref().is_none_or(|hash| {
                row.details.iter().any(|(key, value)| *key == "Pod 模板哈希" && value == hash)
            })
        });
        return Ok(page);
    }
    if !matches!(kind, Kind::ArgoRollouts) {
        return read_resources_at(scope, kind, cursor).await;
    }
    let page = read_resources_at(scope.clone(), kind, cursor).await?;
    let stopped = page.items.iter().filter(|row| {
        let yes = |label: &str| row.details.iter().any(|(key, value)| *key == label && value == "是");
        yes("已中止") && !yes("手动暂停")
    }).map(|row| (row.namespace.clone(), super::PodRef { name: row.name.clone(), uid: row.uid.clone() }));
    plans.warm_rollouts(window.label(), scope, stopped);
    Ok(page)
}

async fn read_object_event_rows(scope: Scope, uid: &str, cursor: Option<String>) -> Result<Page<Row>, String> {
    if (!scope.namespace.is_empty() && !label(&scope.namespace)) || uid.is_empty() || uid.len() > 128
        || !uid.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
        return Err("请选择有效的事件对象与命名空间。".into());
    }
    let kind = Kind::Events;
    let route = format!("{}?fieldSelector=involvedObject.uid%3D{uid}&limit={PAGE}", kind.route(&scope)?);
    let mut page = read_rows(scope, kind, &route, cursor).await?;
    page.items.retain(|row| row.related.as_ref().is_some_and(|item| item.uid == uid));
    Ok(page)
}

#[tauri::command]
pub async fn kube_flux_events(scope: Scope, cursor: Option<String>, profiles: tauri::State<'_, aks::Profiles>) -> Result<Page<Row>, String> {
    read_gitops_events(scope.bind(&profiles)?, cursor, super::integrations::flux_event).await
}

#[tauri::command]
pub async fn kube_argo_events(scope: Scope, cursor: Option<String>, profiles: tauri::State<'_, aks::Profiles>) -> Result<Page<Row>, String> {
    read_gitops_events(scope.bind(&profiles)?, cursor, super::integrations::argo_event).await
}

async fn read_gitops_events(scope: Scope, cursor: Option<String>, matches: fn(&Value) -> bool) -> Result<Page<Row>, String> {
    let kind = Kind::Events;
    let route = format!("{}?limit={PAGE}", kind.route(&scope)?);
    let value = scope.list_pages_from(&route, cursor).await?;
    let items = list(&value)?.iter().filter(|event| matches(event))
        .map(|item| row(kind, item)).collect::<Result<Vec<_>, _>>()?;
    Ok(Page { items, limited: super::continuation(&value).is_some(),
        cursor: super::continuation(&value), resource_version: super::resource_version(&value) })
}

async fn read_namespaces(scope: Scope) -> Result<Vec<String>, String> {
    let value = json(
        &scope
            .get_api_with_accept(
                "/api/v1/namespaces?resourceVersion=0",
                super::PARTIAL_OBJECT_METADATA_LIST_ACCEPT,
                8 * 1024 * 1024,
            )
            .await?,
    )?;
    let mut names = list(&value)?
        .iter()
        .map(|item| text(&item["metadata"]["name"]))
        .filter(|name| label(name))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

#[tauri::command]
pub async fn kube_namespaces(
    scope: Scope,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Vec<String>, String> {
    read_namespaces(scope.bind(&profiles)?).await
}

pub(super) async fn read_helm(scope: Scope, kind: Kind) -> Result<Page<Row>, String> {
    let releases = matches!(kind, Kind::HelmReleases);
    let maximum = if releases { PAGE } else { 1000 };
    let max = (maximum + 1).to_string();
    let context = format!("--kube-context={}", scope.context);
    let namespace = format!("--namespace={}", scope.namespace);
    let mut args = if releases {
        if !context_name(&scope.context)
            || (!scope.namespace.is_empty() && !label(&scope.namespace))
        {
            return Err("请选择有效的 Kubernetes 查询范围。".into());
        }
        // Helm 4 removed --all. These status flags are available in both versions.
        vec![
            "list",
            "--max",
            &max,
            "--deployed",
            "--failed",
            "--pending",
            "--superseded",
            "--uninstalled",
            "--uninstalling",
            &context,
            if scope.namespace.is_empty() {
                "--all-namespaces"
            } else {
                &namespace
            },
        ]
    } else {
        vec!["search", "repo"]
    };
    args.extend(["--output", "json"]);
    let identity = if releases { scope.tool_config().await? } else { None };
    let snapshot = scope.snapshot_config(identity)?;
    let config = scope.command_config(&snapshot);
    let data = match run_cli(
        "helm",
        &args,
        4 * 1024 * 1024,
        20,
        config,
    )
    .await
    {
        Err(error) if !releases && error.contains("no repositories configured") => Vec::new(),
        result => result?,
    };
    scope.verify_tool_config(identity)?;
    let rows: Option<Vec<Value>> = if data.is_empty() {
        None
    } else {
        serde_json::from_slice(&data).map_err(|_| "Helm 返回了无效的列表。".to_string())?
    };
    let rows = rows.unwrap_or_default();
    let items = rows
        .iter()
        .take(maximum)
        .map(|item| {
            let name = text(&item["name"]);
            let namespace = text(&item["namespace"]);
            let status = text(&item["status"]);
            let updated = text(&item["updated"]);
            let app_version = text(&item["app_version"]);
            let revision = item["revision"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| item["revision"].as_u64().map(|v| v.to_string()))
                .unwrap_or_default();
            let (columns, mut details) = if releases {
                (
                    [status.into(), text(&item["chart"]).into(), revision],
                    vec![
                        ("应用版本", app_version.into()),
                        ("更新时间", updated.into()),
                        ("命名空间", namespace.into()),
                    ],
                )
            } else {
                (
                    [
                        text(&item["version"]).into(),
                        app_version.into(),
                        text(&item["description"]).into(),
                    ],
                    Vec::new(),
                )
            };
            details.retain(|(_, value): &(&str, String)| !value.is_empty());
            Row {
                node: None,
                related: None,
                references: Vec::new(),
                ephemeral_claim_owner: None,
                argo_tracking: None,
                argo_label_hint: None,
                flux_state: None,
                flux_owners: Vec::new(),
                resource_version: None,
                uid: format!("{namespace}/{name}"),
                name: name.into(),
                namespace: namespace.into(),
                columns,
                details,
                attention: releases && status == "failed",
            }
        })
        .collect();
    Ok(Page {
        items,
        limited: rows.len() > maximum,
        cursor: None,
        resource_version: None,
    })
}
