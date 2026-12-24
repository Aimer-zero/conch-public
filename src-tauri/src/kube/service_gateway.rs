use super::{
    aks, continuation, label, list,
    object_actions::read_object,
    resources::{objects, Kind},
    route_grants::route_backends,
    text, PodRef, Scope, PAGE,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;

fn reference_ports(
    spec: &Value,
    route_namespace: &str,
    service: &PodRef,
    service_namespace: &str,
) -> BTreeSet<u64> {
    route_backends(spec)
        .filter(|backend| {
            text(&backend["group"]).is_empty()
                && backend["kind"].as_str().unwrap_or("Service") == "Service"
                && backend["namespace"].as_str().unwrap_or(route_namespace) == service_namespace
                && backend["name"] == service.name
        })
        .filter_map(|backend| backend["port"].as_u64())
        .collect()
}

fn policy_sections<'a>(spec: &'a Value, service: &PodRef) -> BTreeSet<&'a str> {
    objects(&spec["targetRefs"])
        .filter(|target| {
            target["group"] == "" && target["kind"] == "Service" && target["name"] == service.name
        })
        .map(|target| text(&target["sectionName"]))
        .collect()
}

#[derive(Serialize)]
struct ServiceRef {
    #[serde(flatten)]
    target: PodRef,
    namespace: String,
    description: Vec<String>,
}

#[derive(Serialize)]
pub struct ServiceGatewayRefs {
    kind: &'static str,
    items: Vec<ServiceRef>,
    limited: bool,
    error: Option<String>,
}

async fn references(
    scope: &Scope,
    kind: Kind,
    service: &PodRef,
) -> Result<(Vec<ServiceRef>, bool), String> {
    const MAX_REFERENCES: usize = 128;
    let tls = matches!(kind, Kind::BackendTlsPolicies);
    let query_scope = Scope {
        namespace: if tls {
            scope.namespace.clone()
        } else {
            String::new()
        },
        ..scope.clone()
    };
    let path = kind.resolved_route(&query_scope).await?;
    let page = query_scope
        .list_pages(&format!("{path}?limit={PAGE}"))
        .await?;
    let mut result = Vec::new();
    for object in list(&page)? {
        let meta = &object["metadata"];
        let spec = &object["spec"];
        let namespace = text(&meta["namespace"]);
        let mut description = Vec::new();
        if tls {
            let sections = policy_sections(spec, service);
            if namespace != scope.namespace || sections.is_empty() {
                continue;
            }
            let port_names = sections
                .into_iter()
                .map(|value| {
                    if value.is_empty() {
                        "全部端口"
                    } else {
                        value
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            description.push(format!("端口 {port_names}"));
            let hostname = text(&spec["validation"]["hostname"]);
            if !hostname.is_empty() {
                description.push(format!("SNI {hostname}"));
            }
        } else {
            let ports = reference_ports(spec, namespace, service, &scope.namespace);
            if ports.is_empty() {
                continue;
            }
            description.push(format!(
                "端口 {}",
                ports
                    .into_iter()
                    .map(|port| port.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            let hosts = objects(&spec["hostnames"])
                .filter_map(Value::as_str)
                .collect::<Vec<_>>();
            if !hosts.is_empty() {
                description.push(hosts.join(", "));
            }
        }
        let identity = PodRef {
            name: text(&meta["name"]).into(),
            uid: text(&meta["uid"]).into(),
        };
        if !label(namespace) || identity.validate().is_err() {
            return Err("Kubernetes 返回了缺少标识的关联资源。".into());
        }
        if result.len() == MAX_REFERENCES {
            return Ok((result, true));
        }
        result.push(ServiceRef {
            target: identity,
            namespace: namespace.into(),
            description,
        });
    }
    Ok((result, continuation(&page).is_some()))
}

#[tauri::command]
pub async fn kube_service_gateway_refs(
    scope: Scope,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Vec<ServiceGatewayRefs>, String> {
    target.validate()?;
    let scope = scope.bind(&profiles)?;
    if !label(&scope.namespace) {
        return Err("请选择 Service 所在的命名空间。".into());
    }
    let path = format!("{}/{}", Kind::Services.route(&scope)?, target.name);
    read_object(
        &scope,
        &path,
        &target.name,
        Some(&target.uid),
        &scope.namespace,
    )
    .await?;
    let (http, grpc, tcp, udp, tls_route, tls_policy) = tokio::join!(
        references(&scope, Kind::HttpRoutes, &target),
        references(&scope, Kind::GrpcRoutes, &target),
        references(&scope, Kind::TcpRoutes, &target),
        references(&scope, Kind::UdpRoutes, &target),
        references(&scope, Kind::TlsRoutes, &target),
        references(&scope, Kind::BackendTlsPolicies, &target),
    );
    let mut groups: Vec<ServiceGatewayRefs> = Vec::new();
    for (kind, result, optional) in [
        ("HTTPRoute", http, false),
        ("GRPCRoute", grpc, false),
        ("TCPRoute", tcp, true),
        ("UDPRoute", udp, true),
        ("TLSRoute", tls_route, true),
        ("BackendTLSPolicy", tls_policy, false),
    ] {
        let (items, limited, error) = match result {
            Ok((items, limited)) => (items, limited, None),
            Err(error) => {
                // Hide experimental L4 route groups cleanly when cluster lacks their CRD.
                if optional
                    && (error.contains("NotFound")
                        || error.contains("404")
                        || error.contains("could not find"))
                {
                    continue;
                }
                (Vec::new(), false, Some(error))
            }
        };
        if optional && items.is_empty() && error.is_none() {
            continue;
        }
        groups.push(ServiceGatewayRefs {
            kind,
            items,
            limited,
            error,
        });
    }
    Ok(groups)
}
