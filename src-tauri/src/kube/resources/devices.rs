use super::*;
use crate::kube::{aks, text, PodRef, Scope};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NodeCondition {
    pub(super) r#type: String,
    pub(super) status: String,
    pub(super) reason: String,
    pub(super) message: String,
    pub(super) last_heartbeat_time: String,
    pub(super) last_transition_time: String,
    pub(super) health: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NodeDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) karpenter_pool: Option<String>,
    pub(super) disruption_protected: bool,
    pub(super) created_at: String,
    pub(super) conditions: Vec<NodeCondition>,
    pub(super) addresses: Vec<[String; 2]>,
    pub(super) taints: Vec<[String; 4]>,
    // Resource name, raw capacity/allocatable, and their readable values.
    pub(super) capacity: Vec<[String; 5]>,
}

pub(super) fn node_condition_health(kind: &str, status: &str) -> &'static str {
    match (kind, status) {
        (_, "" | "Unknown") => "unknown",
        ("Ready", "True") | ("MemoryPressure" | "DiskPressure" | "PIDPressure" | "NetworkUnavailable", "False") => "healthy",
        ("Ready", "False") | ("MemoryPressure" | "DiskPressure" | "PIDPressure" | "NetworkUnavailable", "True") => "warning",
        ("Ready" | "MemoryPressure" | "DiskPressure" | "PIDPressure" | "NetworkUnavailable", _) => "unknown",
        _ => "reported",
    }
}

pub(super) fn node_capacity_text(name: &str, raw: &str) -> String {
    let Some(value) = quantity(raw) else { return raw.into(); };
    if name == "cpu" { return format!("{value} 核"); }
    if name == "memory" || name == "ephemeral-storage" || name.starts_with("hugepages-") {
        for (unit, size) in [("TiB", 1024_f64.powi(4)), ("GiB", 1024_f64.powi(3)), ("MiB", 1024_f64.powi(2)), ("KiB", 1024_f64)] {
            if value >= size { return format!("{:.2} {unit}", value / size); }
        }
        return format!("{value} B");
    }
    raw.into()
}

pub(super) fn node_details(value: &Value) -> NodeDetails {
    let status = &value["status"];
    let mut names: Vec<_> = [&status["capacity"], &status["allocatable"]].into_iter()
        .filter_map(Value::as_object).flat_map(|map| map.keys()).collect();
    names.sort(); names.dedup();
    NodeDetails {
        karpenter_pool: value["metadata"]["labels"]["karpenter.sh/nodepool"].as_str().filter(|pool| !pool.is_empty()).map(str::to_owned),
        disruption_protected: value["metadata"]["annotations"]["karpenter.sh/do-not-disrupt"] == "true",
        created_at: text(&value["metadata"]["creationTimestamp"]).into(),
        conditions: objects(&status["conditions"]).map(|condition| NodeCondition {
            r#type: text(&condition["type"]).into(), status: text(&condition["status"]).into(),
            reason: text(&condition["reason"]).into(), message: text(&condition["message"]).into(),
            last_heartbeat_time: text(&condition["lastHeartbeatTime"]).into(),
            last_transition_time: text(&condition["lastTransitionTime"]).into(),
            health: node_condition_health(text(&condition["type"]), text(&condition["status"])),
        }).collect(),
        addresses: objects(&status["addresses"]).map(|address| [text(&address["type"]).into(), text(&address["address"]).into()]).collect(),
        taints: objects(&value["spec"]["taints"]).map(|taint| ["key", "value", "effect", "timeAdded"].map(|key| text(&taint[key]).into())).collect(),
        capacity: names.into_iter().map(|name| {
            let capacity = text(&status["capacity"][name]); let allocatable = text(&status["allocatable"][name]);
            [name.clone(), capacity.into(), allocatable.into(), node_capacity_text(name, capacity), node_capacity_text(name, allocatable)]
        }).collect(),
    }
}


pub(super) fn device_requests(spec: &Value) -> impl Iterator<Item = (&str, &Value)> {
    objects(&spec["devices"]["requests"]).flat_map(|request| {
        let name = text(&request["name"]);
        request.get("exactly").into_iter().chain(objects(&request["firstAvailable"]))
            .map(move |option| (name, option))
    }).take(128)
}

pub(super) fn device_description(device: &Value) -> String {
    let describe = |field: &str, options: &[&str]| device[field].as_object().into_iter().flatten().take(32).filter_map(|(key, value)| {
        let entry = options.iter().find_map(|field| value.get(field))?;
        Some(format!("{key}={}", entry.as_str().map_or_else(|| entry.to_string(), str::to_owned).chars().take(250).collect::<String>()))
    }).collect::<Vec<_>>().join(" · ");
    [describe("attributes", &["string", "int", "bool", "version", "strings", "ints", "bools", "versions"]),
        describe("capacity", &["value"])].into_iter().filter(|value| !value.is_empty()).collect::<Vec<_>>().join(" · ")
}

pub(super) type ProjectedDevices = ([String; 3], Vec<(&'static str, String)>, bool, Vec<Related>);

pub(super) fn project_devices(kind: Kind, spec: &Value, status: &Value, namespace: &str) -> ProjectedDevices {
    let mut links = Vec::new();
    let link = |links: &mut Vec<Related>, kind: &str, name: &str, namespace: &str, uid: &str| {
        if name.len() <= 253 && name.split('.').all(|part| part.len() <= 63 && crate::kube::dns_fragment(part)) {
            let target = Related { kind: kind.into(), name: name.into(), namespace: namespace.into(), uid: uid.into() };
            if links.len() < 128 && !links.contains(&target) { links.push(target); }
        }
    };
    let lines = |values: Vec<String>| values.join("\n");
    let bounded = |value: &Value| text(value).chars().take(500).collect::<String>();
    let (columns, details, attention) = match kind {
        Kind::ResourceClaims | Kind::ResourceClaimTemplates => {
            let template = matches!(kind, Kind::ResourceClaimTemplates);
            let spec = if template { &spec["spec"] } else { spec };
            let reservations = objects(&status["reservedFor"]).count();
            let requests: Vec<_> = device_requests(spec).map(|(request, option)| {
                let class = text(&option["deviceClassName"]);
                link(&mut links, "DeviceClass", class, "", "");
                let count = option["count"].as_u64().unwrap_or(1);
                let name = text(&option["name"]);
                let mode = text(&option["allocationMode"]);
                let size = if mode == "All" { "全部设备".into() } else { format!("{count} 个") };
                let request = if name.is_empty() { request.to_owned() } else { format!("{request}/{name}") };
                format!("{request} · {class} · {size}")
            }).collect();
            let classes = links.iter().map(|item| item.name.as_str()).collect::<Vec<_>>().join(", ");
            let allocations = lines(objects(&status["allocation"]["devices"]["results"]).take(128).map(|result| {
                ["request", "driver", "pool", "device"].map(|key| bounded(&result[key])).join(" · ")
            }).collect());
            for holder in objects(&status["reservedFor"]).take(128) {
                let uid = text(&holder["uid"]);
                if holder["resource"] == "pods" && text(&holder["apiGroup"]).is_empty() && !uid.is_empty() {
                    link(&mut links, "Pod", text(&holder["name"]), namespace, uid);
                }
            }
            let warnings: Vec<_> = objects(&status["devices"]).take(128).flat_map(|device| {
                objects(&device["conditions"]).filter(|item| item["type"] == "Healthy" && item["status"] == "False")
                    .map(|item| format!("{} · {} · {}", bounded(&device["driver"]), bounded(&device["device"]), bounded(&item["message"])))
            }).take(128).collect();
            let attention = !warnings.is_empty();
            let state = if !status["allocation"].is_object() { "待分配".into() }
                else if reservations == 0 { "已分配".into() } else { format!("已分配 · {reservations} 个预留") };
            let columns = if template { [classes, requests.len().to_string(), String::new()] }
                else { [state, classes, reservations.to_string()] };
            (columns, vec![("设备请求", lines(requests)), ("已分配设备", allocations), ("设备健康告警", lines(warnings))], attention)
        }
        Kind::DeviceClasses => {
            let drivers = lines(objects(&spec["config"]).take(128).map(|config| bounded(&config["opaque"]["driver"])).filter(|name| !name.is_empty()).collect());
            let selectors = lines(objects(&spec["selectors"]).take(128).map(|item| bounded(&item["cel"]["expression"])).collect());
            ([drivers, objects(&spec["selectors"]).count().to_string(), bounded(&spec["extendedResourceName"])], vec![("CEL 选择器", selectors)], false)
        }
        Kind::ResourceSlices => {
            let node = text(&spec["nodeName"]);
            link(&mut links, "Node", node, "", "");
            let target = if spec["allNodes"] == true { "所有节点" } else if spec["nodeSelector"].is_object() { "节点选择器" }
                else if spec["perDeviceNodeSelection"] == true { "按设备选择节点" } else { node };
            let pool = &spec["pool"];
            let devices = lines(objects(&spec["devices"]).take(128).map(|device| {
                [bounded(&device["name"]), device_description(device)].into_iter().filter(|value| !value.is_empty()).collect::<Vec<_>>().join(" · ")
            }).collect());
            ([bounded(&spec["driver"]), bounded(&pool["name"]), objects(&spec["devices"]).count().to_string()],
                vec![("适用节点", target.into()), ("池代数", pool["generation"].as_i64().map(|n| n.to_string()).unwrap_or_default()), ("设备属性与容量", devices)], false)
        }
        _ => unreachable!(),
    };
    (columns, details, attention, links)
}

pub(super) fn node_selector_matches(selector: &Value, meta: &Value) -> bool {
    let matches = |rule: &Value, actual: Option<&str>| {
        let options = &rule["values"];
        let includes = actual.is_some_and(|current| objects(options).any(|item| item == current));
        match text(&rule["operator"]) {
            "In" => includes,
            "NotIn" => !includes,
            "Exists" => actual.is_some(),
            "DoesNotExist" => actual.is_none(),
            op @ ("Gt" | "Lt") => actual.and_then(|value| value.parse::<i64>().ok())
                .zip(options.get(0).and_then(Value::as_str).and_then(|value| value.parse::<i64>().ok()))
                .is_some_and(|(value, bound)| if op == "Gt" { value > bound } else { value < bound }),
            _ => false,
        }
    };
    objects(&selector["nodeSelectorTerms"]).any(|term| {
        let labels = &term["matchExpressions"];
        let fields = &term["matchFields"];
        (objects(labels).count() + objects(fields).count() > 0)
            && objects(labels).all(|rule| matches(rule, meta["labels"][text(&rule["key"])].as_str()))
            && objects(fields).all(|rule| rule["key"] == "metadata.name" && matches(rule, meta["name"].as_str()))
    })
}

pub(super) fn device_available_on(target: &Value, node: &Value) -> bool {
    target["allNodes"] == true || target["nodeName"].as_str().is_some_and(|name| Some(name) == node["name"].as_str())
        || node_selector_matches(&target["nodeSelector"], node)
}

#[derive(Serialize)]
pub struct NodeDevice {
    pub(super) name: String,
    pub(super) driver: String,
    pub(super) pool: String,
    pub(super) description: String,
    pub(super) slice: Related,
    pub(super) claims: Vec<Related>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDevices {
    pub(super) items: Vec<NodeDevice>,
    pub(super) slices_limited: bool,
    pub(super) pools_updating: bool,
    pub(super) claims_limited: bool,
    pub(super) claims_error: Option<String>,
}

pub(super) fn node_device_inventory(node: &Value, slices: &Value, claims: Result<Value, String>) -> Result<NodeDevices, String> {
    let slices_limited = crate::kube::continuation(slices).is_some();
    let slices = list(slices)?;
    let pool_key = |spec: &Value| (text(&spec["driver"]).to_owned(), text(&spec["pool"]["name"]).to_owned());
    let mut pools = HashMap::<_, (i64, usize, u64)>::new();
    for slice in slices {
        let spec = &slice["spec"];
        let pool = &spec["pool"];
        let generation = pool["generation"].as_i64().unwrap_or_default();
        let expected = pool["resourceSliceCount"].as_u64().unwrap_or(1);
        let entry = pools.entry(pool_key(spec)).or_insert((generation, 0, expected));
        if generation > entry.0 { *entry = (generation, 0, expected); }
        if generation == entry.0 { entry.1 += 1; entry.2 = entry.2.max(expected); }
    }
    let mut inventory = NodeDevices { items: Vec::new(), slices_limited, pools_updating: false,
        claims_limited: false, claims_error: None };
    let mut allocated = HashMap::<_, Vec<Related>>::new();
    match claims {
        Ok(claims) => {
            inventory.claims_limited = crate::kube::continuation(&claims).is_some();
            for claim in list(&claims)? {
                let meta = &claim["metadata"];
                for result in objects(&claim["status"]["allocation"]["devices"]["results"]) {
                    let key = ["driver", "pool", "device"].map(|field| text(&result[field]).to_owned());
                    if key.iter().any(String::is_empty) { continue; }
                    let link = Related { kind: "ResourceClaim".into(), name: text(&meta["name"]).into(),
                        namespace: text(&meta["namespace"]).into(), uid: text(&meta["uid"]).into() };
                    let refs = allocated.entry(key).or_default();
                    if refs.len() == 64 { inventory.claims_limited = true; }
                    else if !refs.contains(&link) { refs.push(link); }
                }
            }
        }
        Err(error) => inventory.claims_error = Some(error),
    }
    let mut seen = HashSet::new();
    for slice in slices {
        let spec = &slice["spec"];
        let (driver, pool) = pool_key(spec);
        let (generation, count, expected) = pools[&(driver.clone(), pool.clone())];
        let per_device = spec["perDeviceNodeSelection"] == true;
        if !per_device && !device_available_on(spec, node) { continue; }
        if count as u64 != expected { inventory.pools_updating = true; continue; }
        if spec["pool"]["generation"].as_i64() != Some(generation) { continue; }
        for device in objects(&spec["devices"]).filter(|device| !per_device || device_available_on(device, node)) {
            let name = text(&device["name"]);
            let key = [driver.clone(), pool.clone(), name.into()];
            if !seen.insert(key.clone()) { inventory.pools_updating = true; continue; }
            if inventory.items.len() == 256 { inventory.slices_limited = true; break; }
            let meta = &slice["metadata"];
            let mut claims = allocated.remove(&key).unwrap_or_default();
            claims.sort_by(|a,b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
            inventory.items.push(NodeDevice { name: name.into(), driver: driver.clone(), pool: pool.clone(), description: device_description(device), claims,
                slice: Related { kind: "ResourceSlice".into(), name: text(&meta["name"]).into(), uid: text(&meta["uid"]).into(), namespace: String::new() } });
        }
    }
    inventory.items.sort_by(|a,b| (&a.driver, &a.pool, &a.name).cmp(&(&b.driver, &b.pool, &b.name)));
    Ok(inventory)
}

#[tauri::command]
pub async fn kube_node_devices(scope: Scope, target: PodRef, profiles: tauri::State<'_, aks::Profiles>) -> Result<NodeDevices, String> {
    target.validate()?;
    let mut scope = scope.bind(&profiles)?;
    scope.namespace.clear();
    let node_path = format!("/api/v1/nodes/{}", target.name);
    let slices_path = format!("{}?limit={PAGE}", Kind::ResourceSlices.route(&scope)?);
    let slices = scope.list_pages(&slices_path).await.map_err(|error| {
        if error.to_ascii_lowercase().contains("could not find the requested resource") {
            "此集群未提供 DRA resource.k8s.io/v1 API。".into()
        } else { error }
    })?;
    let path = format!("{}?limit={PAGE}", Kind::ResourceClaims.route(&scope)?);
    let (node, claims) = tokio::join!(
        crate::kube::object_actions::read_object(&scope, &node_path, &target.name, Some(&target.uid), ""),
        async { if list(&slices)?.is_empty() { Ok(serde_json::json!({"items":[]})) } else { scope.list_pages(&path).await } },
    );
    node_device_inventory(&node?["metadata"], &slices, claims)
}
