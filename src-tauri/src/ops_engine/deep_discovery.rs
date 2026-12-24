//! Project-agnostic deep runtime & middleware auto-discovery across authorized hosts.
//!
//! Collects strictly non-secret runtime metadata via a single read-only SSH command per host:
//!   - Docker containers: compose project/service, image tag, RepoDigest, state, ports, networks,
//!     log mounts, and sanitized connection host:port hints (stripping any credentials on-host).
//!   - Active/failed non-OS systemd services.
//!   - Listening TCP middleware ports (`ss -tlnp`).
//!   - Nginx / gateway `upstream` and `proxy_pass` targets (endpoints only, never auth headers).
//!
//! Then automatically matches every discovered middleware (MySQL, PostgreSQL, MongoDB, Redis,
//! ClickHouse, RabbitMQ, Kafka, Elasticsearch, Nacos, Consul, Nginx) against Conch's saved
//! `db_connections` and `infra_connections`, explicitly flagging:
//!   - `matched_authorized`  (ready to query via MCP)
//!   - `permission_denied`   (configured in Conch, blocked by env/mcpAccess policy)
//!   - `missing_connection`  (running in cluster/host, not yet configured in Conch)

use super::{
    auth::{resolve_host_targets, CallerAuthContext, HostTargetFilter},
    runner::{OpsRuntime, DEFAULT_CONCURRENCY},
};
use crate::{redact::redact_sensitive, store::Store};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredAppService {
    pub host_id: i64,
    pub host_label: String,
    pub name: String,
    /// `"docker" | "systemd" | "kubernetes"`
    pub runtime: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose_project: Option<String>,
    pub log_source: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub networks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredMiddlewareLink {
    pub kind: String,
    pub endpoint: String,
    #[serde(default)]
    pub discovered_on: Vec<String>,
    #[serde(default)]
    pub evidence: Vec<String>,
    /// `"matched_authorized" | "permission_denied" | "missing_connection" | "gateway_observed"`
    pub match_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_connection_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_connection_name: Option<String>,
    pub authorized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepDiscoveryReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub hosts_scanned: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts_failed: Vec<String>,
    #[serde(default)]
    pub services: Vec<DiscoveredAppService>,
    #[serde(default)]
    pub middlewares: Vec<DiscoveredMiddlewareLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nginx_upstreams: Vec<String>,
    pub matched_authorized_count: usize,
    pub unmatched_middlewares: usize,
    pub permission_denied_middlewares: usize,
    pub elapsed_ms: u64,
}

/// Strictly read-only, secret-free runtime discovery script.
/// Note: Any `user:pass@` inside connection URLs is scrubbed ON THE REMOTE HOST before printing,
/// and only known endpoint/host env var names are inspected (never passwords/tokens/keys).
pub(crate) const DEEP_DISCOVERY_SCRIPT: &str = r#"echo '__CONCH_DD_DOCKER_BEGIN__'
if command -v docker >/dev/null 2>&1; then
  cids=$(docker ps -aq 2>/dev/null | head -n 40)
  if [ -n "$cids" ]; then
    printf '%s\n' "$cids" | xargs docker inspect --format '{{.Name}}	{{.Config.Image}}	{{.Image}}	{{.State.Status}}	{{index .Config.Labels "com.docker.compose.project"}}	{{range $p,$v := .NetworkSettings.Ports}}{{$p}},{{end}}	{{range $n,$v := .NetworkSettings.Networks}}{{$n}},{{end}}	{{range .Mounts}}{{.Source}}=>{{.Destination}},{{end}}' 2>/dev/null || true
    echo '__CONCH_DD_ENV_BEGIN__'
    printf '%s\n' "$cids" | xargs docker inspect --format '{{.Name}}{{range .Config.Env}}	{{.}}{{end}}' 2>/dev/null | awk -F'\t' '{
      cname=$1; sub(/^\//,"",cname);
      for(i=2;i<=NF;i++){
        eq=index($i,"="); if(eq<=1) continue;
        k=toupper(substr($i,1,eq-1));
        v=substr($i,eq+1);
        if(k ~ /(PASS|PWD|SECRET|TOKEN|KEY|AUTH|CRED|VERSION|MAJOR|HOME|DIR|PATH|PACKAGE|REPO|DOWNLOAD|SHA|USER|LOGS|DATABASE|SCHEMA)/) continue;
        if(k ~ /(URL|URI|HOST|ADDR|SERVER|ENDPOINT|BROKER|NODE|DSN|JDBC|UPSTREAM)/ && k ~ /(MYSQL|MARIADB|POSTGRES|PGHOST|MONGO|REDIS|RABBIT|AMQP|KAFKA|NACOS|CONSUL|ELASTIC|DATASOURCE|JDBC|DB_|UPSTREAM)/){
          gsub(/:\/\/[^@\/]+@/,"***@",v);
          gsub(/[?&].*$/,"",v);
          printf "%s\t%s\t%s\n", cname, k, substr(v,1,160);
        }
      }
    }' 2>/dev/null || true
    echo '__CONCH_DD_ENV_END__'
  fi
fi
echo '__CONCH_DD_DOCKER_END__'
echo '__CONCH_DD_SYSTEMD_BEGIN__'
if command -v systemctl >/dev/null 2>&1; then
  systemctl list-units --type=service --state=running,failed --no-pager --no-legend 2>/dev/null | head -n 40 || true
fi
echo '__CONCH_DD_SYSTEMD_END__'
echo '__CONCH_DD_PORTS_BEGIN__'
if command -v ss >/dev/null 2>&1; then
  ss -tlnp 2>/dev/null | awk 'NR>1{print $4 "\t" $6}' | head -n 60 || true
elif command -v netstat >/dev/null 2>&1; then
  netstat -tlnp 2>/dev/null | awk 'NR>2{print $4 "\t" $7}' | head -n 60 || true
fi
echo '__CONCH_DD_PORTS_END__'
echo '__CONCH_DD_NGINX_BEGIN__'
for d in /etc/nginx/conf.d /etc/nginx/sites-enabled /usr/local/openresty/nginx/conf/conf.d; do
  if [ -d "$d" ]; then
    grep -RhoE '(proxy_pass[[:space:]]+https?://[^;[:space:]]+|server[[:space:]]+[0-9A-Za-z._-]+:[0-9]+)' "$d" 2>/dev/null | head -n 30 || true
  fi
done
echo '__CONCH_DD_NGINX_END__'"#;

#[derive(Debug, Clone)]
pub(crate) struct RawMiddlewareObservation {
    pub kind: String,
    pub host: String,
    pub ports: BTreeSet<u16>,
    pub endpoint: String,
    pub discovered_on: BTreeSet<String>,
    pub evidence: BTreeSet<String>,
}

#[derive(Debug, Default)]
pub(crate) struct ParsedHostDiscovery {
    pub services: Vec<DiscoveredAppService>,
    pub middlewares: Vec<(String, String, Option<u16>, String, String)>, // (kind, host, port, discovered_on, evidence)
    pub nginx_upstreams: Vec<String>,
}

fn classify_middleware_from_name(image: &str, name: &str) -> Option<(&'static str, u16)> {
    let hay = format!("{} {}", image.to_ascii_lowercase(), name.to_ascii_lowercase());
    if hay.contains("exporter") || hay.contains("metricbeat") {
        return None;
    }
    if hay.contains("mysql") || hay.contains("mariadb") {
        Some(("mysql", 3306))
    } else if hay.contains("postgres") {
        Some(("postgres", 5432))
    } else if hay.contains("mongo") {
        Some(("mongodb", 27017))
    } else if hay.contains("redis") && !hay.contains("sentinel") {
        Some(("redis", 6379))
    } else if hay.contains("rabbitmq") {
        Some(("rabbitmq", 5672))
    } else if hay.contains("kafka") || hay.contains("redpanda") {
        Some(("kafka", 9092))
    } else if hay.contains("elasticsearch") || hay.contains("opensearch") {
        Some(("elasticsearch", 9200))
    } else if hay.contains("clickhouse") {
        Some(("clickhouse", 8123))
    } else if hay.contains("nacos") {
        Some(("nacos", 8848))
    } else if hay.contains("consul") {
        Some(("consul", 8500))
    } else if hay.contains("nginx") || hay.contains("openresty") || hay.contains("haproxy") || hay.contains("apisix") || hay.contains("traefik") {
        Some(("nginx", 80))
    } else {
        None
    }
}

fn classify_middleware_from_port(port: u16, proc_hint: &str) -> Option<&'static str> {
    let p = proc_hint.to_ascii_lowercase();
    match port {
        3306 | 3307 => Some("mysql"),
        5432 => Some("postgres"),
        27017 | 27018 => Some("mongodb"),
        6379 | 6380 => Some("redis"),
        5672 | 15672 => Some("rabbitmq"),
        9092 => Some("kafka"),
        9200 => Some("elasticsearch"),
        8123 | 9000 if p.contains("clickhouse") => Some("clickhouse"),
        8848 => Some("nacos"),
        8500 => Some("consul"),
        80 | 443 if p.contains("nginx") || p.contains("openresty") || p.contains("haproxy") || p.contains("caddy") => {
            Some("nginx")
        }
        _ => None,
    }
}

fn classify_middleware_from_env(key: &str, val: &str) -> Option<(String, String, Option<u16>)> {
    let ku = key.to_ascii_uppercase();
    // Ignore non-endpoint Docker image metadata variables (e.g. REDIS_VERSION, MYSQL_MAJOR, REDIS_DOWNLOAD_URL)
    if [
        "VERSION",
        "MAJOR",
        "HOME",
        "_DIR",
        "PATH",
        "PACKAGE",
        "REPO",
        "DOWNLOAD",
        "_SHA",
        "USER",
        "LOGS",
        "DATABASE",
        "SCHEMA",
    ]
    .iter()
    .any(|bad| ku.contains(bad))
    {
        return None;
    }
    let vl = val.to_ascii_lowercase();
    let has_endpoint_key = [
        "URL",
        "URI",
        "HOST",
        "ADDR",
        "SERVER",
        "ENDPOINT",
        "BROKER",
        "NODE",
        "DSN",
        "JDBC",
        "UPSTREAM",
    ]
    .iter()
    .any(|k| ku.contains(k));
    if !has_endpoint_key && !vl.contains("://") {
        return None;
    }
    let kind = if vl.contains("jdbc:mysql") || vl.contains("mariadb") || ku.contains("MYSQL") {
        "mysql"
    } else if vl.contains("jdbc:postgres") || vl.starts_with("postgres") || ku.contains("POSTGRES") || ku.contains("PGHOST") {
        "postgres"
    } else if vl.contains("mongodb") || ku.contains("MONGO") {
        "mongodb"
    } else if vl.starts_with("redis://") || vl.starts_with("rediss://") || ku.contains("REDIS") {
        "redis"
    } else if vl.starts_with("amqp://") || vl.starts_with("amqps://") || ku.contains("RABBIT") || ku.contains("AMQP") {
        "rabbitmq"
    } else if ku.contains("KAFKA") {
        "kafka"
    } else if ku.contains("ELASTIC") {
        "elasticsearch"
    } else if ku.contains("NACOS") {
        "nacos"
    } else if ku.contains("CONSUL") {
        "consul"
    } else if ku.contains("DATASOURCE") || ku.contains("DB_HOST") || ku.contains("DB_URL") {
        "mysql"
    } else {
        return None;
    };

    let (host, port) = extract_host_port_from_value(val)?;
    // Reject bare numeric version strings like "8.4" or "7.4.12"
    if host.chars().all(|c| c.is_ascii_digit() || c == '.') && host.split('.').count() != 4 {
        return None;
    }
    if host.is_empty() || host == "localhost" || host == "127.0.0.1" {
        return Some((kind.into(), "127.0.0.1".into(), port));
    }
    Some((kind.into(), host, port))
}

fn extract_host_port_from_value(raw: &str) -> Option<(String, Option<u16>)> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Strip jdbc: prefix and scheme://
    if let Some(rest) = s.strip_prefix("jdbc:") {
        s = rest;
    }
    if let Some((_, after)) = s.split_once("://") {
        s = after;
    }
    // Strip user:pass@ if any remained
    if let Some((_, after)) = s.rsplit_once('@') {
        s = after;
    }
    // Take first host in comma-separated lists (e.g., Kafka/Mongo seeds) and drop /path?query
    let first = s.split([',', '/', '?']).next().unwrap_or("").trim();
    if first.is_empty() || first.contains(' ') || first.len() > 120 {
        return None;
    }
    if let Some((h, p)) = first.rsplit_once(':') {
        if let Ok(port) = p.parse::<u16>() {
            return Some((h.trim_matches(['[', ']']).to_string(), Some(port)));
        }
    }
    // Plain hostname or IP
    if first
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Some((first.to_string(), None));
    }
    None
}

fn is_os_systemd_noise(unit: &str) -> bool {
    let low = unit.to_ascii_lowercase();
    [
        "systemd-",
        "dbus",
        "getty@",
        "user@",
        "cron",
        "ssh",
        "snapd",
        "polkit",
        "rsyslog",
        "network",
        "docker",
        "containerd",
        "chrony",
        "auditd",
        "irqbalance",
        "multipath",
        "aliyun",
        "aegis",
        "cloud-",
    ]
    .iter()
    .any(|p| low.starts_with(p))
}

pub(crate) fn parse_host_deep_discovery(
    host_id: i64,
    host_alias: &str,
    host_ip: &str,
    raw: &str,
) -> ParsedHostDiscovery {
    let mut out = ParsedHostDiscovery::default();
    let host_label = format!("{host_alias} ({host_ip})");
    let mut section = "";
    let mut service_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        match trimmed {
            "__CONCH_DD_DOCKER_BEGIN__" => {
                section = "docker";
                continue;
            }
            "__CONCH_DD_ENV_BEGIN__" => {
                section = "env";
                continue;
            }
            "__CONCH_DD_ENV_END__" => {
                section = "docker";
                continue;
            }
            "__CONCH_DD_SYSTEMD_BEGIN__" => {
                section = "systemd";
                continue;
            }
            "__CONCH_DD_PORTS_BEGIN__" => {
                section = "ports";
                continue;
            }
            "__CONCH_DD_NGINX_BEGIN__" => {
                section = "nginx";
                continue;
            }
            "__CONCH_DD_DOCKER_END__"
            | "__CONCH_DD_SYSTEMD_END__"
            | "__CONCH_DD_PORTS_END__"
            | "__CONCH_DD_NGINX_END__" => {
                section = "";
                continue;
            }
            _ => {}
        }
        if trimmed.is_empty() {
            continue;
        }

        match section {
            "docker" => {
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() >= 4 {
                    let cname = cols[0].trim().trim_start_matches('/').to_string();
                    let image = cols[1].trim().to_string();
                    let digest_raw = cols[2].trim();
                    let state = cols[3].trim().to_string();
                    let compose_proj = cols
                        .get(4)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty() && s != "<no value>");
                    let ports: Vec<String> = cols
                        .get(5)
                        .map(|s| {
                            s.split(',')
                                .map(str::trim)
                                .filter(|x| !x.is_empty())
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    let networks: Vec<String> = cols
                        .get(6)
                        .map(|s| {
                            s.split(',')
                                .map(str::trim)
                                .filter(|x| !x.is_empty())
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    let log_mount = cols.get(7).and_then(|m| {
                        m.split(',').find_map(|pair| {
                            let (src, dst) = pair.split_once("=>")?;
                            if dst.to_ascii_lowercase().contains("log")
                                || src.to_ascii_lowercase().contains("log")
                            {
                                Some(format!("file:{}", src.trim()))
                            } else {
                                None
                            }
                        })
                    });

                    let short_digest = if digest_raw.starts_with("sha256:") && digest_raw.len() > 19 {
                        Some(digest_raw[..19].to_string())
                    } else if !digest_raw.is_empty() {
                        Some(digest_raw.chars().take(24).collect())
                    } else {
                        None
                    };

                    if let Some((mw_kind, default_port)) =
                        classify_middleware_from_name(&image, &cname)
                    {
                        out.middlewares.push((
                            mw_kind.into(),
                            host_ip.to_string(),
                            Some(default_port),
                            host_label.clone(),
                            format!("docker_container:{cname} ({image}, {state})"),
                        ));
                    }

                    let log_source = match log_mount {
                        Some(f) => format!("docker:{cname} + {f}"),
                        None => format!("docker:{cname}"),
                    };
                    out.services.push(DiscoveredAppService {
                        host_id,
                        host_label: host_label.clone(),
                        name: cname,
                        runtime: "docker".into(),
                        version: image,
                        image_digest: short_digest,
                        compose_project: compose_proj,
                        log_source,
                        state,
                        ports,
                        networks,
                        dependencies: Vec::new(),
                    });
                }
            }
            "env" => {
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() >= 3 {
                    let cname = cols[0].trim();
                    let key = cols[1].trim();
                    let val = cols[2].trim();
                    if let Some((mw_kind, raw_host, port)) = classify_middleware_from_env(key, val) {
                        let resolved_host = if raw_host == "127.0.0.1" {
                            host_ip.to_string()
                        } else {
                            raw_host
                        };
                        let ep = match port {
                            Some(p) => format!("{resolved_host}:{p}"),
                            None => resolved_host.clone(),
                        };
                        let dep_str = format!("{mw_kind}:{ep}");
                        let deps = service_deps.entry(cname.to_string()).or_default();
                        if !deps.contains(&dep_str) {
                            deps.push(dep_str);
                        }
                        out.middlewares.push((
                            mw_kind,
                            resolved_host,
                            port,
                            format!("{host_label}/{cname}"),
                            format!("env_ref:{cname}.{key}"),
                        ));
                    }
                }
            }
            "systemd" => {
                let unit = trimmed
                    .trim_start_matches('●')
                    .split_whitespace()
                    .next()
                    .unwrap_or("");
                if unit.ends_with(".service") && !is_os_systemd_noise(unit) {
                    let state = trimmed
                        .split_whitespace()
                        .nth(2)
                        .unwrap_or("active")
                        .to_string();
                    out.services.push(DiscoveredAppService {
                        host_id,
                        host_label: host_label.clone(),
                        name: unit.to_string(),
                        runtime: "systemd".into(),
                        version: format!("systemd ({state})"),
                        image_digest: None,
                        compose_project: None,
                        log_source: format!("journalctl:{unit}"),
                        state,
                        ports: Vec::new(),
                        networks: Vec::new(),
                        dependencies: Vec::new(),
                    });
                }
            }
            "ports" => {
                let cols: Vec<&str> = line.split('\t').collect();
                let addr = cols.first().copied().unwrap_or("").trim();
                let proc_info = cols.get(1).copied().unwrap_or("").trim();
                if let Some((_, port_str)) = addr.rsplit_once(':') {
                    if let Ok(port) = port_str.parse::<u16>() {
                        if let Some(mw_kind) = classify_middleware_from_port(port, proc_info) {
                            out.middlewares.push((
                                mw_kind.into(),
                                host_ip.to_string(),
                                Some(port),
                                host_label.clone(),
                                format!("listening_port:{port}"),
                            ));
                        }
                    }
                }
            }
            "nginx" => {
                let clean = redact_sensitive(trimmed);
                if !out.nginx_upstreams.contains(&clean) {
                    out.nginx_upstreams.push(clean);
                }
            }
            _ => {}
        }
    }

    for svc in &mut out.services {
        if let Some(deps) = service_deps.remove(&svc.name) {
            svc.dependencies = deps;
        }
    }
    out
}

fn canonical_mw_kind(kind: &str) -> &'static str {
    match kind.trim().to_ascii_lowercase().as_str() {
        "mysql" | "mariadb" => "mysql",
        "postgres" | "postgresql" | "pg" => "postgres",
        "mongo" | "mongodb" => "mongodb",
        "redis" => "redis",
        "clickhouse" => "clickhouse",
        "rabbitmq" | "amqp" => "rabbitmq",
        "kafka" | "redpanda" => "kafka",
        "elasticsearch" | "opensearch" | "es" => "elasticsearch",
        "nacos" => "nacos",
        "consul" => "consul",
        "nginx" | "openresty" | "gateway" => "nginx",
        _ => "other",
    }
}

/// Match raw discovered middleware observations against Conch's saved `db_connections`
/// and `infra_connections`, enforcing `CallerAuthContext` and producing explicit remediation
/// when a connection is missing or denied.
pub(crate) fn match_discovered_middlewares(
    store: &Mutex<Store>,
    auth: &CallerAuthContext,
    raw_obs: Vec<(String, String, Option<u16>, String, String)>,
    group_host_ids: &BTreeSet<i64>,
) -> Vec<DiscoveredMiddlewareLink> {
    // 1. Coalesce observations by (canonical_kind, endpoint_host, port_or_default)
    let mut grouped: BTreeMap<(String, String), RawMiddlewareObservation> = BTreeMap::new();
    for (kind_raw, host, port, discovered_on, evidence) in raw_obs {
        let kind = canonical_mw_kind(&kind_raw).to_string();
        let norm_host = host.trim().to_ascii_lowercase();
        if norm_host.is_empty() {
            continue;
        }
        let ep = match port {
            Some(p) => format!("{norm_host}:{p}"),
            None => norm_host.clone(),
        };
        let entry = grouped
            .entry((kind.clone(), norm_host.clone()))
            .or_insert_with(|| RawMiddlewareObservation {
                kind,
                host: norm_host,
                ports: BTreeSet::new(),
                endpoint: ep,
                discovered_on: BTreeSet::new(),
                evidence: BTreeSet::new(),
            });
        if let Some(p) = port {
            entry.ports.insert(p);
            if !entry.endpoint.contains(':') {
                entry.endpoint = format!("{}:{p}", entry.host);
            }
        }
        entry.discovered_on.insert(discovered_on);
        entry.evidence.insert(evidence);
    }

    let (dbs, infras) = match store.lock() {
        Ok(s) => {
            let db_list = s
                .db_connection_list()
                .unwrap_or_default()
                .into_iter()
                .map(|c| {
                    let info = crate::mcp::db::build_db_connection_info(&s, &c);
                    (c, info)
                })
                .collect::<Vec<_>>();
            let infra_list = s.infra_connection_list(None).unwrap_or_default();
            (db_list, infra_list)
        }
        Err(_) => (Vec::new(), Vec::new()),
    };

    let mut links = Vec::with_capacity(grouped.len());
    for obs in grouped.into_values() {
        if obs.kind == "nginx" {
            links.push(DiscoveredMiddlewareLink {
                kind: obs.kind,
                endpoint: obs.endpoint,
                discovered_on: obs.discovered_on.into_iter().collect(),
                evidence: obs.evidence.into_iter().collect(),
                match_status: "gateway_observed".into(),
                matched_connection_id: None,
                matched_connection_name: None,
                authorized: true,
                remediation: None,
            });
            continue;
        }

        let is_db_kind = matches!(
            obs.kind.as_str(),
            "mysql" | "postgres" | "mongodb" | "redis" | "clickhouse"
        );
        if is_db_kind {
            let candidates: Vec<_> = dbs
                .iter()
                .filter(|(c, _)| {
                    if canonical_mw_kind(&c.db_type) != obs.kind {
                        return false;
                    }
                    let via_group_ssh =
                        c.ssh_host_id.is_some_and(|hid| group_host_ids.contains(&hid));
                    let host_match = c.host.trim().eq_ignore_ascii_case(&obs.host)
                        || ((c.host.trim() == "127.0.0.1" || c.host.trim() == "localhost")
                            && via_group_ssh);
                    let port_match = obs.ports.is_empty()
                        || c.port == 0
                        || obs.ports.contains(&c.port)
                        || via_group_ssh;
                    host_match && port_match
                })
                .collect();

            if let Some((c, info)) = candidates
                .iter()
                .find(|(_, info)| auth.is_db_allowed(&info.env, &info.mcp_access))
            {
                links.push(DiscoveredMiddlewareLink {
                    kind: obs.kind,
                    endpoint: obs.endpoint,
                    discovered_on: obs.discovered_on.into_iter().collect(),
                    evidence: obs.evidence.into_iter().collect(),
                    match_status: "matched_authorized".into(),
                    matched_connection_id: Some(c.id.clone()),
                    matched_connection_name: Some(info.name.clone()),
                    authorized: true,
                    remediation: None,
                });
            } else if let Some((c, info)) = candidates.first() {
                links.push(DiscoveredMiddlewareLink {
                    kind: obs.kind.clone(),
                    endpoint: obs.endpoint.clone(),
                    discovered_on: obs.discovered_on.into_iter().collect(),
                    evidence: obs.evidence.into_iter().collect(),
                    match_status: "permission_denied".into(),
                    matched_connection_id: Some(c.id.clone()),
                    matched_connection_name: Some(info.name.clone()),
                    authorized: false,
                    remediation: Some(format!(
                        "发现 {} 实例 {} 且已匹配 Conch 连接「{}」（env={}，mcpAccess={}），但当前 MCP 策略未授权访问；请在「数据库」开启该连接只读 MCP 权限或在「设置 → MCP」开放对应环境。",
                        obs.kind, obs.endpoint, info.name, info.env, info.mcp_access
                    )),
                });
            } else {
                links.push(DiscoveredMiddlewareLink {
                    kind: obs.kind.clone(),
                    endpoint: obs.endpoint.clone(),
                    discovered_on: obs.discovered_on.into_iter().collect(),
                    evidence: obs.evidence.into_iter().collect(),
                    match_status: "missing_connection".into(),
                    matched_connection_id: None,
                    matched_connection_name: None,
                    authorized: false,
                    remediation: Some(format!(
                        "发现 {} 实例 {}，但 Conch 尚未配置对应只读连接；在「数据库」工作台添加连接并开启只读 MCP 后即可自动关联排障。",
                        obs.kind, obs.endpoint
                    )),
                });
            }
        } else {
            // Infra connections (RabbitMQ / Kafka / Elasticsearch / Nacos / Consul)
            let candidates: Vec<_> = infras
                .iter()
                .filter(|inf| {
                    let kind_match = canonical_mw_kind(&inf.kind) == obs.kind;
                    let ep_low = inf.endpoint.to_ascii_lowercase();
                    let host_match = ep_low.contains(&obs.host)
                        || inf.ssh_host_id.is_some_and(|hid| group_host_ids.contains(&hid));
                    kind_match && host_match
                })
                .collect();

            if let Some(inf) = candidates
                .iter()
                .find(|inf| auth.is_infra_allowed(&inf.env_tag))
            {
                links.push(DiscoveredMiddlewareLink {
                    kind: obs.kind,
                    endpoint: obs.endpoint,
                    discovered_on: obs.discovered_on.into_iter().collect(),
                    evidence: obs.evidence.into_iter().collect(),
                    match_status: "matched_authorized".into(),
                    matched_connection_id: Some(inf.id.clone()),
                    matched_connection_name: Some(inf.name.clone()),
                    authorized: true,
                    remediation: None,
                });
            } else if let Some(inf) = candidates.first() {
                links.push(DiscoveredMiddlewareLink {
                    kind: obs.kind.clone(),
                    endpoint: obs.endpoint.clone(),
                    discovered_on: obs.discovered_on.into_iter().collect(),
                    evidence: obs.evidence.into_iter().collect(),
                    match_status: "permission_denied".into(),
                    matched_connection_id: Some(inf.id.clone()),
                    matched_connection_name: Some(inf.name.clone()),
                    authorized: false,
                    remediation: Some(format!(
                        "发现 {} 实例 {} 且已匹配基础设施连接「{}」（env={}），但被当前 MCP 环境策略过滤。",
                        obs.kind, obs.endpoint, inf.name, inf.env_tag
                    )),
                });
            } else {
                links.push(DiscoveredMiddlewareLink {
                    kind: obs.kind.clone(),
                    endpoint: obs.endpoint.clone(),
                    discovered_on: obs.discovered_on.into_iter().collect(),
                    evidence: obs.evidence.into_iter().collect(),
                    match_status: "missing_connection".into(),
                    matched_connection_id: None,
                    matched_connection_name: None,
                    authorized: false,
                    remediation: Some(format!(
                        "发现 {} 实例 {}，但 Conch「基础设施中心」尚未配置对应只读连接，暂无法深入拉取积压/配置数据。",
                        obs.kind, obs.endpoint
                    )),
                });
            }
        }
    }
    links
}

/// Run concurrent read-only deep discovery across authorized hosts in a filter scope.
pub async fn run_deep_discovery<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    filter: &HostTargetFilter,
    timeout_secs: u64,
    cancel: CancellationToken,
) -> Result<DeepDiscoveryReport, String> {
    let started = Instant::now();
    let all_hosts = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.host_list()?
    };
    let resolution = resolve_host_targets(&all_hosts, auth, filter);
    let group_host_ids: BTreeSet<i64> = resolution.authorized.iter().map(|h| h.id).collect();
    let per_host_timeout = timeout_secs.clamp(8, 30);

    let sem = Arc::new(Semaphore::new(DEFAULT_CONCURRENCY));
    let mut futs = Vec::with_capacity(resolution.authorized.len());
    for host in resolution.authorized {
        let permit_sem = Arc::clone(&sem);
        let tok = cancel.clone();
        futs.push(async move {
            let _p = permit_sem.acquire_owned().await;
            let res = runtime
                .exec_host_readonly(&host, DEEP_DISCOVERY_SCRIPT, per_host_timeout, tok)
                .await;
            (host, res)
        });
    }
    let results = futures_util::future::join_all(futs).await;

    let mut hosts_scanned = 0usize;
    let mut hosts_failed = Vec::new();
    let mut services = Vec::new();
    let mut raw_mws = Vec::new();
    let mut nginx_upstreams = Vec::new();

    for (host, res) in results {
        match res {
            Ok(exec) => {
                hosts_scanned += 1;
                let parsed =
                    parse_host_deep_discovery(host.id, &host.alias, &host.host, &exec.output);
                services.extend(parsed.services);
                raw_mws.extend(parsed.middlewares);
                for u in parsed.nginx_upstreams {
                    if !nginx_upstreams.contains(&u) {
                        nginx_upstreams.push(u);
                    }
                }
            }
            Err(e) => {
                hosts_failed.push(format!("{} ({}): {}", host.alias, host.host, redact_sensitive(&e)));
            }
        }
    }

    let middlewares = match_discovered_middlewares(store, auth, raw_mws, &group_host_ids);
    let matched_authorized_count = middlewares
        .iter()
        .filter(|m| m.match_status == "matched_authorized")
        .count();
    let unmatched_middlewares = middlewares
        .iter()
        .filter(|m| m.match_status == "missing_connection")
        .count();
    let permission_denied_middlewares = middlewares
        .iter()
        .filter(|m| m.match_status == "permission_denied")
        .count();

    Ok(DeepDiscoveryReport {
        group: filter.group.clone(),
        hosts_scanned,
        hosts_failed,
        services,
        middlewares,
        nginx_upstreams,
        matched_authorized_count,
        unmatched_middlewares,
        permission_denied_middlewares,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
