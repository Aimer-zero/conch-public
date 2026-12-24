use super::{
    aks, continuation, label, list,
    object_actions::read_object,
    resources::{objects, Kind},
    text, PodRef, Scope, PAGE,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

fn duration_seconds(mut input: &str) -> Option<f64> {
    if input == "0" {
        return Some(0.);
    }
    let mut seconds = 0.;
    while !input.is_empty() {
        let end = input.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let n: f64 = input[..end].parse().ok()?;
        let remainder = &input[end..];
        let (unit, factor) = [
            ("ms", 1e-3),
            ("us", 1e-6),
            ("µs", 1e-6),
            ("μs", 1e-6),
            ("ns", 1e-9),
            ("s", 1.),
            ("m", 60.),
            ("h", 3600.),
        ]
        .into_iter()
        .find(|(unit, _)| remainder.starts_with(unit))?;
        seconds += n * factor;
        input = &remainder[unit.len()..];
    }
    seconds.is_finite().then_some(seconds)
}

fn target_name(es: &Value) -> &str {
    es["spec"]["target"]["name"]
        .as_str()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| text(&es["metadata"]["name"]))
}

pub(super) fn projection(
    es: &Value,
    now: DateTime<Utc>,
) -> ([String; 3], Vec<(&'static str, String)>, bool) {
    let spec = &es["spec"];
    let status = &es["status"];
    let ready = objects(&status["conditions"]).find(|c| c["type"] == "Ready");
    let policy = spec["refreshPolicy"].as_str().unwrap_or("Periodic");
    let interval = spec["refreshInterval"].as_str().unwrap_or("1h");
    let last = text(&status["refreshTime"]);
    let stale = policy == "Periodic"
        && duration_seconds(interval)
            .filter(|v| *v > 0.)
            .zip(DateTime::parse_from_rfc3339(last).ok())
            .is_some_and(|(period, t)| {
                (now - t.with_timezone(&Utc)).num_milliseconds() as f64 > 2000. * period
            });
    let state = match ready.map(|c| text(&c["status"])) {
        Some("False") => "Failed",
        _ if stale => "Stale",
        Some("True") => "Synced",
        _ => "Unknown",
    };
    let store = &spec["secretStoreRef"];
    let store_name = text(&store["name"]);
    let store = if store_name.is_empty() {
        String::new()
    } else {
        format!(
            "{}/{}",
            store["kind"].as_str().unwrap_or("SecretStore"),
            store_name
        )
    };
    let details = vec![
        ("刷新策略", policy.into()),
        ("刷新间隔", interval.into()),
        ("最近同步", last.into()),
        (
            "同步原因",
            ready.map(|c| text(&c["reason"])).unwrap_or_default().into(),
        ),
    ];
    (
        [state.into(), store, target_name(es).into()],
        details,
        matches!(state, "Failed" | "Stale"),
    )
}

fn references_secret(pod: &Value, name: &str) -> bool {
    let spec = &pod["spec"];
    objects(&spec["imagePullSecrets"]).any(|v| v["name"] == name)
        || objects(&spec["volumes"]).any(|v| {
            v["secret"]["secretName"] == name
                || objects(&v["projected"]["sources"]).any(|p| p["secret"]["name"] == name)
        })
        || ["containers", "initContainers", "ephemeralContainers"]
            .iter()
            .any(|k| {
                objects(&spec[k]).any(|c| {
                    objects(&c["env"]).any(|e| e["valueFrom"]["secretKeyRef"]["name"] == name)
                        || objects(&c["envFrom"]).any(|e| e["secretRef"]["name"] == name)
                })
            })
}

#[derive(Serialize)]
struct StoreStatus {
    kind: String,
    name: String,
    ready: Option<bool>,
    detail: String,
}

async fn stores(scope: &Scope, es: &Value) -> Vec<StoreStatus> {
    let spec = &es["spec"];
    let mut refs = std::collections::BTreeSet::new();
    let overrides = ["data", "dataFrom"]
        .into_iter()
        .flat_map(|key| objects(&spec[key]))
        .map(|entry| &entry["sourceRef"]["storeRef"]);
    for store in std::iter::once(&spec["secretStoreRef"]).chain(overrides) {
        let name = text(&store["name"]);
        if !name.is_empty() {
            refs.insert((
                store["kind"].as_str().unwrap_or("SecretStore").to_owned(),
                name.to_owned(),
            ));
        }
    }
    let version = if es["apiVersion"] == "external-secrets.io/v1beta1" {
        "v1beta1"
    } else {
        "v1"
    };
    let mut result = Vec::new();
    for (kind, name) in refs.into_iter().take(33) {
        if result.len() == 32 {
            result.push(StoreStatus {
                kind: String::new(),
                name: "…".into(),
                ready: None,
                detail: "Only the first 32 stores were read".into(),
            });
            break;
        }
        let mut item = StoreStatus {
            kind,
            name,
            ready: None,
            detail: String::new(),
        };
        let (prefix, ns) = match item.kind.as_str() {
            "SecretStore" => (
                format!("namespaces/{}/secretstores", scope.namespace),
                scope.namespace.as_str(),
            ),
            "ClusterSecretStore" => ("clustersecretstores".into(), ""),
            _ => {
                item.detail = "Unknown store kind".into();
                result.push(item);
                continue;
            }
        };
        if item.name.len() <= 253 && item.name.split('.').all(label) {
            let path = format!("/apis/external-secrets.io/{version}/{prefix}/{}", item.name);
            match read_object(scope, &path, &item.name, None, ns).await {
                Ok(store) => {
                    if let Some(c) =
                        objects(&store["status"]["conditions"]).find(|c| c["type"] == "Ready")
                    {
                        item.ready = match text(&c["status"]) {
                            "True" => Some(true),
                            "False" => Some(false),
                            _ => None,
                        };
                        item.detail = text(&c["reason"]).into();
                    }
                }
                Err(error) => item.detail = error,
            }
        } else {
            item.detail = "Invalid store name".into();
        }
        result.push(item);
    }
    result
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Impact {
    stores: Vec<StoreStatus>,
    target: String,
    exists: Option<bool>,
    target_error: Option<String>,
    pods: Vec<PodRef>,
    pods_error: Option<String>,
    limited: bool,
}

#[tauri::command]
pub async fn kube_external_secret_impact(
    scope: Scope,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<Impact, String> {
    target.validate()?;
    let scope = scope.bind(&profiles)?;
    if !label(&scope.namespace) {
        return Err("请选择 ExternalSecret 所在的命名空间。".into());
    }
    let stamp = scope.tool_config().await?;
    let path = format!(
        "{}/{}",
        Kind::ExternalSecrets.resolved_route(&scope).await?,
        target.name
    );
    let es = read_object(
        &scope,
        &path,
        &target.name,
        Some(&target.uid),
        &scope.namespace,
    )
    .await?;
    let secret = target_name(&es);
    if secret.len() > 253 || !secret.split('.').all(label) {
        return Err("目标 Secret 名称无效。".into());
    }
    let namespace = &scope.namespace;
    let secret_path = format!("/api/v1/namespaces/{namespace}/secrets/{secret}");
    let pods_path = format!("/api/v1/namespaces/{namespace}/pods?limit={PAGE}");
    let (secret_result, pods_result, stores) = tokio::join!(
        scope.get_api_with_accept(
            &secret_path,
            "application/json;as=PartialObjectMetadata;v=v1;g=meta.k8s.io",
            2 * 1024 * 1024
        ),
        scope.list_pages(&pods_path),
        stores(&scope, &es)
    );
    let (exists, target_error) = match secret_result {
        Ok(bytes) => {
            let value = super::json(&bytes)?;
            if value["metadata"]["name"] != secret || value["metadata"]["namespace"] != *namespace {
                return Err("目标 Secret 身份发生变化。".into());
            }
            (Some(true), None)
        }
        Err(err)
            if err.contains("(NotFound)") || err.contains(" not found") && err.contains(secret) =>
        {
            (Some(false), None)
        }
        Err(err) => (None, Some(err)),
    };
    let (pods, pods_error, limited) = match pods_result {
        Ok(page) => {
            let refs = list(&page)?
                .iter()
                .filter(|pod| references_secret(pod, secret))
                .map(|pod| PodRef {
                    name: text(&pod["metadata"]["name"]).into(),
                    uid: text(&pod["metadata"]["uid"]).into(),
                })
                .collect::<Vec<_>>();
            (refs, None, continuation(&page).is_some())
        }
        Err(err) => (Vec::new(), Some(err), false),
    };
    scope.verify_source(&profiles)?;
    scope.verify_tool_config(stamp)?;
    Ok(Impact {
        stores,
        target: secret.into(),
        exists,
        target_error,
        pods,
        pods_error,
        limited,
    })
}
