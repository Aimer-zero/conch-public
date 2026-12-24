//! Automatic downstream dependency discovery for Kubernetes Pods & Deployments.
//!
//! Parses container `env`, `envFrom` (ConfigMaps only — never reads Secrets), and args
//! to surface Databases (Postgres/MySQL/Redis/Mongo), Message Queues (Kafka/RabbitMQ/NATS),
//! HTTP/gRPC endpoints, Observability, and Config Registries (Nacos/Etcd/Consul) with
//! automatic credential stripping and K8s Service DNS resolution so users can jump straight
//! into Conch's Database / Infra workbenches over K8s Service Port-Forward.

use super::{aks, json, label, text, PodRef, Scope};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use tauri::State;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredEndpoint {
    pub id: String,
    /// `"database" | "mq" | "http" | "obs" | "registry"`
    pub category: String,
    pub protocol: String,
    pub source_key: String,
    pub host: String,
    pub port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_cluster_service: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_cluster_namespace: Option<String>,
    pub sanitized_target: String,
    /// `"database" | "infra"`
    pub destination: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub infra_tab: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodEndpointsReport {
    pub target_kind: String,
    pub target_name: String,
    pub namespace: String,
    pub endpoints: Vec<DiscoveredEndpoint>,
    pub inspected_configmaps: Vec<String>,
}

fn is_secret_like_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    // Allow *_URL / *_URI / *_DSN / *_ADDR / *_HOST / *_BROKERS / *_ENDPOINTS (we strip userinfo)
    if upper.ends_with("_URL")
        || upper.ends_with("_URI")
        || upper.ends_with("_DSN")
        || upper.ends_with("_ADDR")
        || upper.ends_with("_ADDRESS")
        || upper.ends_with("_HOST")
        || upper.ends_with("_HOSTS")
        || upper.ends_with("_BROKERS")
        || upper.ends_with("_ENDPOINTS")
        || upper.ends_with("_SERVERS")
    {
        return false;
    }
    ["PASS", "SECRET", "TOKEN", "PRIVATE", "API_KEY", "APIKEY", "CREDENTIAL", "CERT", "KEY"]
        .iter()
        .any(|needle| upper.contains(needle))
}

fn resolve_k8s_service(host: &str, default_ns: &str) -> (Option<String>, Option<String>) {
    let clean = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if clean.is_empty()
        || clean == "localhost"
        || clean.parse::<std::net::IpAddr>().is_ok()
    {
        return (None, None);
    }
    let parts: Vec<&str> = clean.split('.').collect();
    // <svc>.<ns>.svc.cluster.local or <svc>.<ns>.svc
    if parts.len() >= 3 && parts[2] == "svc" && label(parts[0]) && label(parts[1]) {
        return (Some(parts[0].to_string()), Some(parts[1].to_string()));
    }
    // <svc>.<ns> (2 labels, not a public TLD like .com/.io/.org/.net/.cn/.dev/.app)
    if parts.len() == 2
        && label(parts[0])
        && label(parts[1])
        && !matches!(
            parts[1],
            "com" | "net" | "org" | "io" | "cn" | "dev" | "app" | "cloud" | "ai" | "co" | "gov" | "edu"
        )
    {
        return (Some(parts[0].to_string()), Some(parts[1].to_string()));
    }
    // Single DNS label like `redis-master` or `postgres` -> same namespace K8s Service
    if parts.len() == 1 && label(parts[0]) && !default_ns.is_empty() {
        return (Some(parts[0].to_string()), Some(default_ns.to_string()));
    }
    (None, None)
}

fn classify_scheme(scheme: &str) -> Option<(&'static str, &'static str, u16, &'static str, Option<&'static str>)> {
    match scheme.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => Some(("database", "postgres", 5432, "database", None)),
        "mysql" | "mariadb" => Some(("database", "mysql", 3306, "database", None)),
        "redis" | "rediss" => Some(("database", "redis", 6379, "database", None)),
        "mongodb" | "mongodb+srv" => Some(("database", "mongodb", 27017, "database", None)),
        "clickhouse" => Some(("database", "clickhouse", 8123, "database", None)),
        "amqp" | "amqps" => Some(("mq", "rabbitmq", 5672, "infra", Some("mq"))),
        "kafka" => Some(("mq", "kafka", 9092, "infra", Some("mq"))),
        "nats" => Some(("mq", "nats", 4222, "infra", Some("mq"))),
        "grpc" | "grpcs" => Some(("http", "grpc", 9090, "infra", Some("http"))),
        "http" => Some(("http", "http", 80, "infra", Some("http"))),
        "https" => Some(("http", "https", 443, "infra", Some("http"))),
        _ => None,
    }
}

fn parse_host_port_token(raw: &str, default_port: u16) -> Option<(String, u16)> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    if trimmed.is_empty() || trimmed.contains(' ') || trimmed.contains('/') {
        return None;
    }
    // Strip optional userinfo if someone passed user:pass@host:port
    let after_at = trimmed.rsplit_once('@').map(|(_, r)| r).unwrap_or(trimmed);
    if let Some((h, p_str)) = after_at.rsplit_once(':') {
        let port = p_str.parse::<u16>().ok()?;
        let host = h.trim_matches(['[', ']']);
        if host.is_empty() || port == 0 {
            return None;
        }
        return Some((host.to_string(), port));
    }
    if after_at.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)) && default_port > 0 {
        return Some((after_at.to_string(), default_port));
    }
    None
}

fn parse_url_endpoint(source_key: &str, raw_val: &str, default_ns: &str) -> Option<DiscoveredEndpoint> {
    let trimmed = raw_val.trim();
    if !trimmed.contains("://") {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    let host = parsed.host_str()?.trim();
    if host.is_empty() {
        return None;
    }
    let (mut category, mut protocol, default_port, mut destination, mut infra_tab) =
        classify_scheme(parsed.scheme())?;
    let port = parsed.port().unwrap_or(default_port);

    // Refine HTTP endpoints that point to known observability/registry tools
    let key_upper = source_key.to_ascii_uppercase();
    if category == "http" {
        if key_upper.contains("PROMETHEUS") || key_upper.contains("VICTORIA") || key_upper.contains("LOKI") || key_upper.contains("ELASTIC") || port == 9200 {
            category = "obs";
            protocol = if key_upper.contains("ELASTIC") || port == 9200 {
                "elasticsearch"
            } else if key_upper.contains("LOKI") || port == 3100 {
                "loki"
            } else {
                "prometheus"
            };
            destination = "infra";
            infra_tab = Some("obs");
        } else if key_upper.contains("NACOS") || key_upper.contains("CONSUL") || key_upper.contains("ETCD") || port == 8848 || port == 8500 || port == 2379 {
            category = "registry";
            protocol = if key_upper.contains("NACOS") || port == 8848 {
                "nacos"
            } else if key_upper.contains("ETCD") || port == 2379 {
                "etcd"
            } else {
                "consul"
            };
            destination = "infra";
            infra_tab = Some("registry");
        }
    }

    let safe_path = parsed.path();
    let sanitized_target = if safe_path.is_empty() || safe_path == "/" {
        format!("{}://{host}:{port}", parsed.scheme())
    } else {
        format!("{}://{host}:{port}{safe_path}", parsed.scheme())
    };
    let (svc, ns) = resolve_k8s_service(host, default_ns);

    Some(DiscoveredEndpoint {
        id: format!("{category}:{protocol}:{host}:{port}"),
        category: category.into(),
        protocol: protocol.into(),
        source_key: source_key.to_string(),
        host: host.to_string(),
        port,
        in_cluster_service: svc,
        in_cluster_namespace: ns,
        sanitized_target,
        destination: destination.into(),
        infra_tab: infra_tab.map(ToOwned::to_owned),
    })
}

fn classify_key_hint(key: &str) -> Option<(&'static str, &'static str, u16, &'static str, Option<&'static str>)> {
    let u = key.to_ascii_uppercase();
    if u == "PGHOST" || u.contains("POSTGRES_HOST") || u.contains("POSTGRES_ADDR") || u.contains("PG_HOST") {
        return Some(("database", "postgres", 5432, "database", None));
    }
    if u.contains("MYSQL_HOST") || u.contains("MYSQL_ADDR") || u.contains("MARIADB_HOST") || u == "DB_HOST" {
        return Some(("database", "mysql", 3306, "database", None));
    }
    if u.contains("REDIS_HOST") || u.contains("REDIS_ADDR") || u.contains("REDIS_ENDPOINT") {
        return Some(("database", "redis", 6379, "database", None));
    }
    if u.contains("MONGO_HOST") || u.contains("MONGODB_HOST") {
        return Some(("database", "mongodb", 27017, "database", None));
    }
    if u.contains("KAFKA_BROKER") || u.contains("KAFKA_BOOTSTRAP") || u.contains("KAFKA_ADDR") || u.contains("KAFKA_HOST") {
        return Some(("mq", "kafka", 9092, "infra", Some("mq")));
    }
    if u.contains("RABBITMQ_HOST") || u.contains("RABBIT_HOST") || u.contains("AMQP_HOST") {
        return Some(("mq", "rabbitmq", 5672, "infra", Some("mq")));
    }
    if u.contains("NATS_HOST") || u.contains("NATS_SERVER") {
        return Some(("mq", "nats", 4222, "infra", Some("mq")));
    }
    if u.contains("NACOS_SERVER") || u.contains("NACOS_ADDR") || u.contains("NACOS_HOST") {
        return Some(("registry", "nacos", 8848, "infra", Some("registry")));
    }
    if u.contains("ETCD_ENDPOINT") || u.contains("ETCD_HOST") {
        return Some(("registry", "etcd", 2379, "infra", Some("registry")));
    }
    if u.contains("CONSUL_HTTP_ADDR") || u.contains("CONSUL_HOST") {
        return Some(("registry", "consul", 8500, "infra", Some("registry")));
    }
    if u.contains("GRPC_ADDR") || u.contains("GRPC_ENDPOINT") || u.contains("GRPC_HOST") {
        return Some(("http", "grpc", 9090, "infra", Some("http")));
    }
    None
}

fn companion_port(env_map: &BTreeMap<String, String>, key: &str) -> Option<u16> {
    let u = key.to_ascii_uppercase();
    let candidate = if u == "PGHOST" {
        "PGPORT".to_string()
    } else if let Some(prefix) = u.strip_suffix("_HOST") {
        format!("{prefix}_PORT")
    } else {
        return None;
    };
    env_map
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&candidate))
        .and_then(|(_, v)| v.trim().parse::<u16>().ok())
        .filter(|p| *p > 0)
}

pub fn discover_endpoints_from_pod_spec(
    spec: &Value,
    default_ns: &str,
    configmaps: &HashMap<String, Value>,
) -> Vec<DiscoveredEndpoint> {
    let mut env_pairs: Vec<(String, String, String)> = Vec::new(); // (source_label, key, value)
    let mut flat_env: BTreeMap<String, String> = BTreeMap::new();

    for container_field in ["containers", "initContainers"] {
        let Some(containers) = spec[container_field].as_array() else {
            continue;
        };
        for c in containers {
            if let Some(env_from) = c["envFrom"].as_array() {
                for src in env_from {
                    let cm_name = text(&src["configMapRef"]["name"]);
                    if cm_name.is_empty() {
                        continue;
                    }
                    if let Some(cm) = configmaps.get(cm_name) {
                        if let Some(data) = cm["data"].as_object() {
                            for (k, v) in data {
                                if let Some(val) = v.as_str() {
                                    env_pairs.push((format!("cm:{cm_name}/{k}"), k.clone(), val.to_string()));
                                    flat_env.insert(k.clone(), val.to_string());
                                }
                            }
                        }
                    }
                }
            }
            if let Some(envs) = c["env"].as_array() {
                for entry in envs {
                    let k = text(&entry["name"]);
                    if k.is_empty() {
                        continue;
                    }
                    if let Some(direct) = entry["value"].as_str() {
                        env_pairs.push((format!("env:{k}"), k.to_string(), direct.to_string()));
                        flat_env.insert(k.to_string(), direct.to_string());
                    } else if entry["valueFrom"]["configMapKeyRef"].is_object() {
                        let cm_name = text(&entry["valueFrom"]["configMapKeyRef"]["name"]);
                        let cm_key = text(&entry["valueFrom"]["configMapKeyRef"]["key"]);
                        if let Some(val) = configmaps
                            .get(cm_name)
                            .and_then(|cm| cm["data"][cm_key].as_str())
                        {
                            env_pairs.push((
                                format!("cm:{cm_name}/{cm_key}"),
                                k.to_string(),
                                val.to_string(),
                            ));
                            flat_env.insert(k.to_string(), val.to_string());
                        }
                    }
                }
            }
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut results: Vec<DiscoveredEndpoint> = Vec::new();

    for (source_label, key, raw_value) in env_pairs {
        if is_secret_like_key(&key) {
            continue;
        }
        // Support comma-separated endpoints (e.g. KAFKA_BROKERS=b1:9092,b2:9092 or ETCD_ENDPOINTS=...)
        for token in raw_value.split(',').map(str::trim).filter(|s| !s.is_empty()).take(4) {
            if let Some(ep) = parse_url_endpoint(&source_label, token, default_ns) {
                if seen.insert(ep.id.clone()) {
                    results.push(ep);
                }
                continue;
            }
            if let Some((category, protocol, default_port, destination, infra_tab)) = classify_key_hint(&key) {
                let effective_default = companion_port(&flat_env, &key).unwrap_or(default_port);
                if let Some((host, port)) = parse_host_port_token(token, effective_default) {
                    let (svc, ns) = resolve_k8s_service(&host, default_ns);
                    let id = format!("{category}:{protocol}:{host}:{port}");
                    if seen.insert(id.clone()) {
                        results.push(DiscoveredEndpoint {
                            id,
                            category: category.into(),
                            protocol: protocol.into(),
                            source_key: source_label.clone(),
                            host: host.clone(),
                            port,
                            in_cluster_service: svc,
                            in_cluster_namespace: ns,
                            sanitized_target: format!("{protocol}://{host}:{port}"),
                            destination: destination.into(),
                            infra_tab: infra_tab.map(ToOwned::to_owned),
                        });
                    }
                }
            }
        }
        if results.len() >= 24 {
            break;
        }
    }

    results.sort_by(|a, b| a.category.cmp(&b.category).then_with(|| a.host.cmp(&b.host)));
    results
}

fn referenced_configmap_names(spec: &Value) -> Vec<String> {
    let mut names = HashSet::new();
    for container_field in ["containers", "initContainers"] {
        if let Some(containers) = spec[container_field].as_array() {
            for c in containers {
                if let Some(env_from) = c["envFrom"].as_array() {
                    for src in env_from {
                        let n = text(&src["configMapRef"]["name"]);
                        if !n.is_empty() && label(n) {
                            names.insert(n.to_string());
                        }
                    }
                }
                if let Some(envs) = c["env"].as_array() {
                    for e in envs {
                        let n = text(&e["valueFrom"]["configMapKeyRef"]["name"]);
                        if !n.is_empty() && label(n) {
                            names.insert(n.to_string());
                        }
                    }
                }
            }
        }
    }
    let mut list: Vec<String> = names.into_iter().collect();
    list.sort();
    list.truncate(8);
    list
}

#[tauri::command]
pub async fn kube_pod_discover_endpoints(
    scope: Scope,
    kind: String,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
) -> Result<PodEndpointsReport, String> {
    target.validate()?;
    let scope = scope.bind(&profiles)?;
    let kind_lower = kind.trim().to_ascii_lowercase();
    let (target_kind, obj) = if kind_lower == "deployment" || kind_lower == "deployments" {
        let path = scope.path(&format!("apps/deployments/{}", target.name))?;
        let raw = scope.get_api(&path, 4 * 1024 * 1024).await?;
        ("Deployment".to_string(), json(&raw)?)
    } else {
        ("Pod".to_string(), target.current_raw(&scope).await?)
    };

    let ns = {
        let m_ns = text(&obj["metadata"]["namespace"]);
        if m_ns.is_empty() {
            scope.namespace.clone()
        } else {
            m_ns.to_string()
        }
    };
    let pod_spec = if target_kind == "Deployment" {
        &obj["spec"]["template"]["spec"]
    } else {
        &obj["spec"]
    };

    let cm_names = referenced_configmap_names(pod_spec);
    let mut configmaps: HashMap<String, Value> = HashMap::new();
    let mut inspected = Vec::new();
    for cm_name in cm_names {
        let cm_path = format!("/api/v1/namespaces/{ns}/configmaps/{cm_name}");
        if let Ok(bytes) = scope.get_api(&cm_path, 512 * 1024).await {
            if let Ok(parsed) = json(&bytes) {
                configmaps.insert(cm_name.clone(), parsed);
                inspected.push(cm_name);
            }
        }
    }

    let endpoints = discover_endpoints_from_pod_spec(pod_spec, &ns, &configmaps);
    Ok(PodEndpointsReport {
        target_kind,
        target_name: target.name,
        namespace: ns,
        endpoints,
        inspected_configmaps: inspected,
    })
}
