use super::{
    aks, continuation, label, list,
    object_actions::read_object,
    resources::{objects, Kind, GATEWAY_GROUP},
    text, PodRef, Scope, PAGE,
};
use serde::Serialize;
use serde_json::Value;

fn refers_to_gateway(parent: &Value, route_ns: &str, gateway: &PodRef, gateway_ns: &str) -> bool {
    parent["group"].as_str().unwrap_or(GATEWAY_GROUP) == GATEWAY_GROUP
        && parent["kind"].as_str().unwrap_or("Gateway") == "Gateway"
        && parent["namespace"].as_str().unwrap_or(route_ns) == gateway_ns
        && parent["name"] == gateway.name
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ParentStatus {
    controller: String,
    accepted: String,
    resolved_refs: String,
    reason: String,
    message: String,
}

fn parent_statuses(
    route: &Value,
    parent: &Value,
    gateway: &PodRef,
    gateway_ns: &str,
) -> Vec<ParentStatus> {
    let ns = text(&route["metadata"]["namespace"]);
    let generation = route["metadata"]["generation"].as_u64();
    objects(&route["status"]["parents"])
        .filter_map(|status| {
            let reference = &status["parentRef"];
            if !refers_to_gateway(reference, ns, gateway, gateway_ns)
                || reference["sectionName"] != parent["sectionName"]
                || reference["port"] != parent["port"]
            {
                return None;
            }
            let condition = |name| {
                objects(&status["conditions"]).find(|condition| {
                    generation.is_some()
                        && condition["observedGeneration"].as_u64() == generation
                        && condition["type"] == name
                })
            };
            let accepted = condition("Accepted");
            let resolved = condition("ResolvedRefs");
            if accepted.is_none() && resolved.is_none() {
                return None;
            }
            let failure = [accepted, resolved]
                .into_iter()
                .flatten()
                .find(|condition| condition["status"] == "False");
            Some(ParentStatus {
                controller: text(&status["controllerName"]).into(),
                accepted: accepted.map_or("", |value| text(&value["status"])).into(),
                resolved_refs: resolved.map_or("", |value| text(&value["status"])).into(),
                reason: failure.map_or("", |value| text(&value["reason"])).into(),
                message: failure.map_or("", |value| text(&value["message"])).into(),
            })
        })
        .collect()
}

#[derive(Serialize)]
struct Binding {
    #[serde(flatten)]
    route: PodRef,
    namespace: String,
    section: String,
    port: Option<u64>,
    statuses: Vec<ParentStatus>,
}

#[derive(Serialize)]
pub struct GatewayRoutes {
    kind: &'static str,
    items: Vec<Binding>,
    limited: bool,
    error: Option<String>,
}

async fn route_list(
    scope: &Scope,
    kind: Kind,
    gateway: &PodRef,
) -> Result<(Vec<Binding>, bool), String> {
    const MAX_BINDINGS: usize = 128;
    let all_namespaces = Scope {
        namespace: String::new(),
        ..scope.clone()
    };
    let path = kind.route(&all_namespaces)?;
    let page = all_namespaces
        .list_pages(&format!("{path}?limit={PAGE}"))
        .await?;
    let mut items = Vec::new();
    for route in list(&page)? {
        let meta = &route["metadata"];
        let ns = text(&meta["namespace"]);
        let identity = PodRef {
            name: text(&meta["name"]).into(),
            uid: text(&meta["uid"]).into(),
        };
        if !label(ns) || identity.validate().is_err() {
            return Err("Kubernetes 返回了缺少标识的路由。".into());
        }
        for parent in objects(&route["spec"]["parentRefs"])
            .filter(|parent| refers_to_gateway(parent, ns, gateway, &scope.namespace))
        {
            if items.len() == MAX_BINDINGS {
                return Ok((items, true));
            }
            items.push(Binding {
                route: identity.clone(),
                namespace: ns.into(),
                section: text(&parent["sectionName"]).into(),
                port: parent["port"].as_u64(),
                statuses: parent_statuses(route, parent, gateway, &scope.namespace),
            });
        }
    }
    Ok((items, continuation(&page).is_some()))
}

#[tauri::command]
pub async fn kube_gateway_routes(
    scope: Scope,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<[GatewayRoutes; 2], String> {
    target.validate()?;
    let scope = scope.bind(&profiles)?;
    if !label(&scope.namespace) {
        return Err("请选择 Gateway 所在的命名空间。".into());
    }
    let path = format!("{}/{}", Kind::Gateways.route(&scope)?, target.name);
    read_object(
        &scope,
        &path,
        &target.name,
        Some(&target.uid),
        &scope.namespace,
    )
    .await?;
    let (http, grpc) = tokio::join!(
        route_list(&scope, Kind::HttpRoutes, &target),
        route_list(&scope, Kind::GrpcRoutes, &target)
    );
    Ok(
        [("HTTPRoute", http), ("GRPCRoute", grpc)].map(|(kind, result)| {
            let (items, limited, error) = match result {
                Ok((items, limited)) => (items, limited, None),
                Err(error) => (Vec::new(), false, Some(error)),
            };
            GatewayRoutes {
                kind,
                items,
                limited,
                error,
            }
        }),
    )
}
