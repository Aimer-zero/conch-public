use super::{
    aks, continuation, label, list,
    object_actions::read_object,
    resources::{Kind, GATEWAY_GROUP},
    text, PodRef, Scope, PAGE,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

fn objects(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn mirror_backends(value: &Value) -> impl Iterator<Item = &Value> {
    objects(&value["filters"])
        .filter(|filter| filter["type"] == "RequestMirror")
        .filter_map(|filter| filter["requestMirror"].get("backendRef"))
}

pub(super) fn route_backends(spec: &Value) -> impl Iterator<Item = &Value> {
    objects(&spec["rules"]).flat_map(|rule| {
        let backends = || objects(&rule["backendRefs"]);
        backends()
            .chain(mirror_backends(rule))
            .chain(backends().flat_map(mirror_backends))
    })
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Backend {
    namespace: String,
    group: String,
    kind: String,
    name: String,
}

fn permits(grant: &Value, source_namespace: &str, source_kind: &str, backend: &Backend) -> bool {
    grant["metadata"]["namespace"] == backend.namespace
        && objects(&grant["spec"]["from"]).any(|from| {
            from["group"] == GATEWAY_GROUP
                && from["kind"] == source_kind
                && from["namespace"] == source_namespace
        })
        && objects(&grant["spec"]["to"]).any(|to| {
            to["group"] == backend.group
                && to["kind"] == backend.kind
                && (to["name"].is_null() || to["name"] == backend.name)
        })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BackendGrants {
    backend: Backend,
    grants: Vec<PodRef>,
    complete: bool,
    error: Option<String>,
    api_version: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteGrants {
    backends: Vec<BackendGrants>,
    limited: bool,
}

#[tauri::command]
pub async fn kube_route_grants(
    scope: Scope,
    kind: Kind,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<RouteGrants, String> {
    const MAX_BACKENDS: usize = 128;
    const MAX_NAMESPACES: usize = 32;

    target.validate()?;
    let source_kind = kind
        .gateway_route_type()
        .ok_or("请选择 HTTPRoute 或 GRPCRoute。")?;
    let scope = scope.bind(&profiles)?;
    if !label(&scope.namespace) {
        return Err(format!("请选择 {source_kind} 所在的命名空间。"));
    }
    let path = format!("{}/{}", kind.route(&scope)?, target.name);
    let route = read_object(
        &scope,
        &path,
        &target.name,
        Some(&target.uid),
        &scope.namespace,
    )
    .await?;
    let mut backends = BTreeSet::new();
    let mut limited = false;
    for reference in route_backends(&route["spec"]) {
        let Some(namespace) = reference["namespace"]
            .as_str()
            .filter(|namespace| *namespace != scope.namespace)
        else {
            continue;
        };
        if !label(namespace) {
            continue;
        }
        backends.insert(Backend {
            namespace: namespace.into(),
            group: text(&reference["group"]).into(),
            kind: reference["kind"].as_str().unwrap_or("Service").into(),
            name: text(&reference["name"]).into(),
        });
        if backends.len() > MAX_BACKENDS {
            backends.pop_last();
            limited = true;
            break;
        }
    }
    let namespaces: BTreeSet<_> = backends
        .iter()
        .map(|backend| backend.namespace.clone())
        .collect();
    limited |= namespaces.len() > MAX_NAMESPACES;
    let mut results = BTreeMap::new();
    if !namespaces.is_empty() {
        let discovery_scope = Scope {
            namespace: String::new(),
            ..scope.clone()
        };
        let discovery = Kind::ReferenceGrants.resolved_route(&discovery_scope).await;
        let requests = namespaces
            .into_iter()
            .take(MAX_NAMESPACES)
            .map(|namespace| {
                let namespace_scope = Scope {
                    namespace: namespace.clone(),
                    ..scope.clone()
                };
                let discovery = &discovery;
                async move {
                    let result = async {
                        let path = discovery.as_ref().map_err(Clone::clone)?;
                        let (api, resource) = path
                            .rsplit_once('/')
                            .ok_or("ReferenceGrant API 路径无效。")?;
                        let collection = namespace_scope.collection_path(api, resource)?;
                        let grants = namespace_scope
                            .list_pages(&format!("{collection}?limit={PAGE}"))
                            .await?;
                        let version = api.trim_start_matches("/apis/").to_owned();
                        Ok::<_, String>((grants, version))
                    }
                    .await;
                    (namespace, result)
                }
            });
        use futures_util::StreamExt;
        results = futures_util::stream::iter(requests)
            .buffered(4)
            .collect()
            .await;
    }
    let mut rows = Vec::new();
    for backend in backends {
        let Some(result) = results.get(&backend.namespace) else {
            continue;
        };
        let mut row = BackendGrants {
            backend,
            grants: Vec::new(),
            complete: false,
            error: None,
            api_version: None,
        };
        match result {
            Ok((value, version)) => {
                row.complete = continuation(value).is_none();
                row.api_version = Some(version.clone());
                for grant in list(value)?
                    .iter()
                    .filter(|grant| permits(grant, &scope.namespace, source_kind, &row.backend))
                {
                    let identity = PodRef {
                        name: text(&grant["metadata"]["name"]).into(),
                        uid: text(&grant["metadata"]["uid"]).into(),
                    };
                    if identity.validate().is_ok() {
                        row.grants.push(identity);
                    } else {
                        row.complete = false;
                    }
                }
                row.grants.sort_by(|a, b| a.name.cmp(&b.name));
            }
            Err(error) => row.error = Some(error.clone()),
        }
        rows.push(row);
    }
    Ok(RouteGrants {
        backends: rows,
        limited,
    })
}
