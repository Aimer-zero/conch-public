//! Service Topology Graph (资产关系图):
//! Maps applications/services to host groups, hosts, Docker containers, Kubernetes clusters/workloads,
//! databases, Redis, message queues, HTTP health probes, and observability backends.
//! Supports both auto-discovery (marked `confirmed: false`) and human-confirmed overrides.

use super::{
    auth::{CallerAuthContext, DeniedTarget, HostTargetFilter},
    deep_discovery::{run_deep_discovery, DeepDiscoveryReport},
    runner::OpsRuntime,
};
use crate::store::Store;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyEdge {
    pub id: String,
    pub service_id: String,
    pub source_kind: String,
    pub source_id: String,
    pub source_label: String,
    pub target_kind: String,
    pub target_id: String,
    pub target_label: String,
    pub relation: String,
    /// `"manual"` or `"discovered"`
    pub source_origin: String,
    pub confirmed: bool,
    #[serde(default)]
    pub metadata: serde_json::Value,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceTopology {
    pub id: String,
    pub name: String,
    pub env: String,
    pub description: String,
    pub owner: String,
    pub entry_url: String,
    pub tags: Vec<String>,
    pub confirmed: bool,
    pub updated_at: i64,
    pub edges: Vec<TopologyEdge>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceTopologyInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub env: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub entry_url: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub edges: Vec<TopologyEdgeInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyEdgeInput {
    #[serde(default)]
    pub id: Option<String>,
    pub source_kind: String,
    pub source_id: String,
    pub source_label: String,
    pub target_kind: String,
    pub target_id: String,
    pub target_label: String,
    #[serde(default = "default_relation")]
    pub relation: String,
    #[serde(default = "default_manual")]
    pub source_origin: String,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub metadata: serde_json::Value,
}

fn default_relation() -> String {
    "depends_on".into()
}

fn default_manual() -> String {
    "manual".into()
}

pub fn list_saved_topologies(store: &Store) -> Result<Vec<ServiceTopology>, String> {
    let mut stmt = store
        .conn
        .prepare(
            "SELECT id, name, env, description, owner, entry_url, tags_json, confirmed, updated_at
             FROM service_topologies ORDER BY confirmed DESC, updated_at DESC, name ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            let tags_raw: String = r.get(6)?;
            let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();
            Ok(ServiceTopology {
                id: r.get(0)?,
                name: r.get(1)?,
                env: r.get(2)?,
                description: r.get(3)?,
                owner: r.get(4)?,
                entry_url: r.get(5)?,
                tags,
                confirmed: r.get::<_, i64>(7)? != 0,
                updated_at: r.get(8)?,
                edges: Vec::new(),
            })
        })
        .map_err(|e| e.to_string())?;

    let mut services = Vec::new();
    for r in rows {
        services.push(r.map_err(|e| e.to_string())?);
    }

    let mut edge_stmt = store
        .conn
        .prepare(
            "SELECT id, service_id, source_kind, source_id, source_label,
                    target_kind, target_id, target_label, relation,
                    source_origin, confirmed, metadata_json, updated_at
             FROM topology_edges ORDER BY confirmed DESC, updated_at DESC",
        )
        .map_err(|e| e.to_string())?;
    let edge_rows = edge_stmt
        .query_map([], |r| {
            let meta_raw: String = r.get(11)?;
            let metadata = serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
            Ok(TopologyEdge {
                id: r.get(0)?,
                service_id: r.get(1)?,
                source_kind: r.get(2)?,
                source_id: r.get(3)?,
                source_label: r.get(4)?,
                target_kind: r.get(5)?,
                target_id: r.get(6)?,
                target_label: r.get(7)?,
                relation: r.get(8)?,
                source_origin: r.get(9)?,
                confirmed: r.get::<_, i64>(10)? != 0,
                metadata,
                updated_at: r.get(12)?,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut by_service: BTreeMap<String, Vec<TopologyEdge>> = BTreeMap::new();
    for er in edge_rows {
        let edge = er.map_err(|e| e.to_string())?;
        by_service
            .entry(edge.service_id.clone())
            .or_default()
            .push(edge);
    }
    for svc in &mut services {
        if let Some(edges) = by_service.remove(&svc.id) {
            svc.edges = edges;
        }
    }
    Ok(services)
}

pub fn save_topology(store: &Store, input: &ServiceTopologyInput) -> Result<ServiceTopology, String> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err("服务/应用名称不能为空".into());
    }
    let now = now_unix_secs();
    let id = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("svc-{}-{:x}", now, rand_suffix()));
    let env = CallerAuthContext::normalize_env(&input.env).to_string();
    let tags_json = serde_json::to_string(&input.tags).unwrap_or_else(|_| "[]".into());

    store
        .conn
        .execute(
            "INSERT INTO service_topologies(id, name, env, description, owner, entry_url, tags_json, confirmed, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
               name=excluded.name,
               env=excluded.env,
               description=excluded.description,
               owner=excluded.owner,
               entry_url=excluded.entry_url,
               tags_json=excluded.tags_json,
               confirmed=excluded.confirmed,
               updated_at=excluded.updated_at",
            params![
                id,
                name,
                env,
                input.description.trim(),
                input.owner.trim(),
                input.entry_url.trim(),
                tags_json,
                if input.confirmed { 1i64 } else { 0i64 },
                now
            ],
        )
        .map_err(|e| e.to_string())?;

    store
        .conn
        .execute("DELETE FROM topology_edges WHERE service_id=?1", params![id])
        .map_err(|e| e.to_string())?;

    let mut saved_edges = Vec::new();
    for (idx, e) in input.edges.iter().enumerate() {
        let eid = e
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("edge-{id}-{idx}-{:x}", rand_suffix()));
        let meta_json = serde_json::to_string(&e.metadata).unwrap_or_else(|_| "{}".into());
        let rel = if e.relation.trim().is_empty() {
            "depends_on"
        } else {
            e.relation.trim()
        };
        let origin = if e.source_origin.trim() == "discovered" {
            "discovered"
        } else {
            "manual"
        };
        store
            .conn
            .execute(
                "INSERT INTO topology_edges(id, service_id, source_kind, source_id, source_label, target_kind, target_id, target_label, relation, source_origin, confirmed, metadata_json, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    eid,
                    id,
                    e.source_kind.trim(),
                    e.source_id.trim(),
                    e.source_label.trim(),
                    e.target_kind.trim(),
                    e.target_id.trim(),
                    e.target_label.trim(),
                    rel,
                    origin,
                    if e.confirmed { 1i64 } else { 0i64 },
                    meta_json,
                    now
                ],
            )
            .map_err(|err| err.to_string())?;
        saved_edges.push(TopologyEdge {
            id: eid,
            service_id: id.clone(),
            source_kind: e.source_kind.trim().into(),
            source_id: e.source_id.trim().into(),
            source_label: e.source_label.trim().into(),
            target_kind: e.target_kind.trim().into(),
            target_id: e.target_id.trim().into(),
            target_label: e.target_label.trim().into(),
            relation: rel.into(),
            source_origin: origin.into(),
            confirmed: e.confirmed,
            metadata: e.metadata.clone(),
            updated_at: now,
        });
    }

    Ok(ServiceTopology {
        id,
        name: name.into(),
        env,
        description: input.description.trim().into(),
        owner: input.owner.trim().into(),
        entry_url: input.entry_url.trim().into(),
        tags: input.tags.clone(),
        confirmed: input.confirmed,
        updated_at: now,
        edges: saved_edges,
    })
}

pub fn delete_topology(store: &Store, id: &str) -> Result<bool, String> {
    let clean = id.trim();
    store
        .conn
        .execute("DELETE FROM topology_edges WHERE service_id=?1", params![clean])
        .map_err(|e| e.to_string())?;
    let changed = store
        .conn
        .execute("DELETE FROM service_topologies WHERE id=?1", params![clean])
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

pub fn confirm_topology_edge(
    store: &Store,
    edge_id: &str,
    confirmed: bool,
) -> Result<bool, String> {
    let now = now_unix_secs();
    let changed = store
        .conn
        .execute(
            "UPDATE topology_edges SET confirmed=?1, updated_at=?2 WHERE id=?3",
            params![if confirmed { 1i64 } else { 0i64 }, now, edge_id.trim()],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn rand_suffix() -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(1);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

/// Auto-discover candidate service topologies from existing Conch assets:
fn percent_decode_scope(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Ok(s), Some(v)) = (
                std::str::from_utf8(&bytes[i + 1..i + 3]),
                std::str::from_utf8(&bytes[i + 1..i + 3])
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok()),
            ) {
                let _ = s;
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyProjectMemory {
    id: String,
    name: String,
    #[serde(default)]
    directory: String,
    #[serde(default)]
    deployment: String,
    #[serde(default)]
    service: String,
}

/// Auto-discover candidate service topologies (never silently marked `confirmed=true`) from
/// host groups, DB/Redis SSH/K8s tunnel links, MQ/Observability/Registry bindings,
/// saved HTTP probes, K8s cluster env alignment, and legacy `projects.v1:*` ProjectMemory records.
pub async fn discover_candidate_topologies<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
) -> Result<Vec<ServiceTopology>, String> {
    let kube_contexts = runtime.list_kube_contexts().await;
    let (hosts, dbs, infras, https, saved_names, legacy_projects) = {
        let s = store.lock().map_err(|e| e.to_string())?;
        let hosts = s.host_list().unwrap_or_default();
        let dbs: Vec<_> = s
            .db_connection_list()
            .unwrap_or_default()
            .into_iter()
            .map(|c| {
                let info = crate::mcp::db::build_db_connection_info(&s, &c);
                (c, info)
            })
            .collect();
        let infras = s.infra_connection_list(None).unwrap_or_default();
        let https = s.http_saved_request_list().unwrap_or_default();
        let saved_names: HashSet<String> = list_saved_topologies(&s)
            .unwrap_or_default()
            .into_iter()
            .map(|t| t.name.to_ascii_lowercase())
            .collect();
        let mut proj_rows: Vec<(String, LegacyProjectMemory)> = Vec::new();
        if let Ok(mut stmt) = s
            .conn
            .prepare("SELECT key, value FROM settings WHERE key LIKE 'projects.v1:%'")
        {
            if let Ok(iter) = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }) {
                for row in iter.flatten() {
                    let scope = percent_decode_scope(
                        row.0.strip_prefix("projects.v1:").unwrap_or(&row.0),
                    );
                    if let Ok(list) = serde_json::from_str::<Vec<LegacyProjectMemory>>(&row.1) {
                        for p in list {
                            if !p.name.trim().is_empty() {
                                proj_rows.push((scope.clone(), p));
                            }
                        }
                    }
                }
            }
        }
        (hosts, dbs, infras, https, saved_names, proj_rows)
    };

    let now = now_unix_secs();
    let authorized_hosts: Vec<_> = hosts.iter().filter(|h| auth.is_host_allowed(h)).cloned().collect();
    let mut by_group: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for h in &authorized_hosts {
        let grp = if h.group_name.trim().is_empty() {
            "默认分组".to_string()
        } else {
            h.group_name.trim().to_string()
        };
        by_group.entry(grp).or_default().push(h.clone());
    }

    let mut discovered = Vec::new();
    let mut seen_names = saved_names;

    // 1. Promote existing ProjectMemory (`projects.v1:*`) into cross-resource candidate topologies.
    for (scope, proj) in legacy_projects {
        let clean_name = proj.name.trim().to_string();
        if clean_name.is_empty() || !seen_names.insert(clean_name.to_ascii_lowercase()) {
            continue;
        }
        let scope_low = scope.to_ascii_lowercase();
        let matched_hosts: Vec<_> = authorized_hosts
            .iter()
            .filter(|h| {
                let id_tag = format!("host:{}", h.id);
                let ssh_tag = format!("ssh:{}", h.id);
                let user_host = format!("{}@{}", h.username, h.host).to_ascii_lowercase();
                scope_low.contains(&id_tag)
                    || scope_low.contains(&ssh_tag)
                    || scope_low.contains(&user_host)
                    || (!h.host.is_empty() && scope_low.contains(&h.host.to_ascii_lowercase()))
                    || (!h.alias.is_empty() && scope_low.contains(&h.alias.to_ascii_lowercase()))
            })
            .cloned()
            .collect();
        let env = matched_hosts
            .first()
            .map(|h| CallerAuthContext::normalize_env(&h.env).to_string())
            .unwrap_or_else(|| "untagged".into());
        let svc_id = format!(
            "auto-proj-{}",
            sanitize_slug(&format!("{}-{}", proj.id, clean_name))
        );
        let mut edges = Vec::new();
        let mut linked_host_ids: HashSet<i64> = HashSet::new();

        for h in &matched_hosts {
            linked_host_ids.insert(h.id);
            edges.push(TopologyEdge {
                id: format!("auto-e-{svc_id}-h{}", h.id),
                service_id: svc_id.clone(),
                source_kind: "service".into(),
                source_id: svc_id.clone(),
                source_label: clean_name.clone(),
                target_kind: "host".into(),
                target_id: h.id.to_string(),
                target_label: format!("{} ({})", h.alias, h.host),
                relation: "runs_on".into(),
                source_origin: "discovered".into(),
                confirmed: false,
                metadata: serde_json::json!({
                    "host": h.host,
                    "env": h.env,
                    "directory": proj.directory,
                    "fromProjectMemory": true
                }),
                updated_at: now,
            });
            let gname = h.group_name.trim();
            if !gname.is_empty() {
                if let Some(peers) = by_group.get(gname) {
                    for peer in peers {
                        if linked_host_ids.insert(peer.id) {
                            edges.push(TopologyEdge {
                                id: format!("auto-e-{svc_id}-peer-h{}", peer.id),
                                service_id: svc_id.clone(),
                                source_kind: "service".into(),
                                source_id: svc_id.clone(),
                                source_label: clean_name.clone(),
                                target_kind: "host".into(),
                                target_id: peer.id.to_string(),
                                target_label: format!("{} ({})", peer.alias, peer.host),
                                relation: if peer.alias.contains("备") {
                                    "backup_of".into()
                                } else {
                                    "runs_on".into()
                                },
                                source_origin: "discovered".into(),
                                confirmed: false,
                                metadata: serde_json::json!({
                                    "host": peer.host,
                                    "group": gname,
                                    "peerHost": true
                                }),
                                updated_at: now,
                            });
                        }
                    }
                }
            }
        }
        if !proj.service.trim().is_empty() || !proj.deployment.trim().is_empty() {
            let workload_label = if !proj.service.trim().is_empty() {
                proj.service.trim().to_string()
            } else {
                proj.deployment.trim().to_string()
            };
            edges.push(TopologyEdge {
                id: format!("auto-e-{svc_id}-workload"),
                service_id: svc_id.clone(),
                source_kind: "service".into(),
                source_id: svc_id.clone(),
                source_label: clean_name.clone(),
                target_kind: "container".into(),
                target_id: workload_label.clone(),
                target_label: workload_label,
                relation: "deploys".into(),
                source_origin: "discovered".into(),
                confirmed: false,
                metadata: serde_json::json!({
                    "directory": proj.directory,
                    "deployment": proj.deployment,
                    "service": proj.service,
                }),
                updated_at: now,
            });
        }
        for (db, info) in &dbs {
            let db_env = CallerAuthContext::normalize_env(&info.env);
            if !auth.is_db_allowed(db_env, &info.mcp_access) {
                continue;
            }
            let linked = db
                .ssh_host_id
                .is_some_and(|hid| linked_host_ids.contains(&hid))
                || (db_env == env && env != "untagged");
            if linked {
                let kind = if db.db_type.eq_ignore_ascii_case("redis") {
                    "redis"
                } else {
                    "database"
                };
                edges.push(TopologyEdge {
                    id: format!("auto-e-{svc_id}-db-{}", db.id),
                    service_id: svc_id.clone(),
                    source_kind: "service".into(),
                    source_id: svc_id.clone(),
                    source_label: clean_name.clone(),
                    target_kind: kind.into(),
                    target_id: db.id.clone(),
                    target_label: format!("{} ({})", db.name, db.db_type),
                    relation: "depends_on".into(),
                    source_origin: "discovered".into(),
                    confirmed: false,
                    metadata: serde_json::json!({ "env": db_env }),
                    updated_at: now,
                });
            }
        }
        for inf in &infras {
            let inf_env = CallerAuthContext::normalize_env(&inf.env_tag);
            if !auth.is_infra_allowed(inf_env) {
                continue;
            }
            let linked = inf
                .ssh_host_id
                .is_some_and(|hid| linked_host_ids.contains(&hid))
                || (inf_env == env && env != "untagged");
            if linked {
                let relation = match inf.category.as_str() {
                    "observability" => "monitored_by",
                    "mq" => "publishes_to",
                    _ => "depends_on",
                };
                edges.push(TopologyEdge {
                    id: format!("auto-e-{svc_id}-inf-{}", inf.id),
                    service_id: svc_id.clone(),
                    source_kind: "service".into(),
                    source_id: svc_id.clone(),
                    source_label: clean_name.clone(),
                    target_kind: inf.category.clone(),
                    target_id: inf.id.clone(),
                    target_label: format!("{} ({})", inf.name, inf.kind),
                    relation: relation.into(),
                    source_origin: "discovered".into(),
                    confirmed: false,
                    metadata: serde_json::json!({ "endpoint": inf.endpoint, "env": inf_env }),
                    updated_at: now,
                });
            }
        }
        let mut desc_parts = vec![format!("从项目记忆自动发现（目录：{}）", proj.directory)];
        if !proj.deployment.trim().is_empty() {
            desc_parts.push(format!("部署：{}", proj.deployment.trim()));
        }
        if !proj.service.trim().is_empty() {
            desc_parts.push(format!("服务：{}", proj.service.trim()));
        }
        discovered.push(ServiceTopology {
            id: svc_id,
            name: clean_name,
            env,
            description: desc_parts.join(" · "),
            owner: String::new(),
            entry_url: String::new(),
            tags: vec!["auto-discovered".into(), "project-memory".into()],
            confirmed: false,
            updated_at: now,
            edges,
        });
    }

    // 2. Discover candidate topologies grouped by host groups.
    for (group_name, group_hosts) in by_group {
        if !seen_names.insert(group_name.to_ascii_lowercase()) {
            continue;
        }
        let env = group_hosts
            .first()
            .map(|h| CallerAuthContext::normalize_env(&h.env).to_string())
            .unwrap_or_else(|| "untagged".into());
        let svc_id = format!("auto-group-{}", sanitize_slug(&group_name));
        let host_ids: HashSet<i64> = group_hosts.iter().map(|h| h.id).collect();
        let mut edges = Vec::new();

        edges.push(TopologyEdge {
            id: format!("auto-e-{svc_id}-grp"),
            service_id: svc_id.clone(),
            source_kind: "service".into(),
            source_id: svc_id.clone(),
            source_label: group_name.clone(),
            target_kind: "host_group".into(),
            target_id: group_name.clone(),
            target_label: format!("{group_name} ({} 台主机)", group_hosts.len()),
            relation: "runs_on".into(),
            source_origin: "discovered".into(),
            confirmed: false,
            metadata: serde_json::json!({ "hostCount": group_hosts.len() }),
            updated_at: now,
        });

        for (idx, h) in group_hosts.iter().enumerate() {
            edges.push(TopologyEdge {
                id: format!("auto-e-{svc_id}-h{}", h.id),
                service_id: svc_id.clone(),
                source_kind: "host_group".into(),
                source_id: group_name.clone(),
                source_label: group_name.clone(),
                target_kind: "host".into(),
                target_id: h.id.to_string(),
                target_label: format!("{} ({})", h.alias, h.host),
                relation: if idx > 0 && h.alias.contains("备") {
                    "backup_of".into()
                } else {
                    "runs_on".into()
                },
                source_origin: "discovered".into(),
                confirmed: false,
                metadata: serde_json::json!({ "host": h.host, "env": h.env }),
                updated_at: now,
            });
        }

        // Link authorized K8s clusters matching the same environment tag.
        for k in &kube_contexts {
            let k_env = CallerAuthContext::normalize_env(&k.env);
            if auth.is_kube_allowed(k_env) && k_env == env && env != "untagged" {
                edges.push(TopologyEdge {
                    id: format!("auto-e-{svc_id}-k-{}", sanitize_slug(&k.name)),
                    service_id: svc_id.clone(),
                    source_kind: "service".into(),
                    source_id: svc_id.clone(),
                    source_label: group_name.clone(),
                    target_kind: "kube_cluster".into(),
                    target_id: k.name.clone(),
                    target_label: format!("K8s: {}", k.name),
                    relation: "runs_on".into(),
                    source_origin: "discovered".into(),
                    confirmed: false,
                    metadata: serde_json::json!({ "namespace": k.namespace, "env": k_env }),
                    updated_at: now,
                });
            }
        }

        // Link authorized DBs / Redis via SSH host tunnel OR matching environment.
        for (db, info) in &dbs {
            let db_env = CallerAuthContext::normalize_env(&info.env);
            if !auth.is_db_allowed(db_env, &info.mcp_access) {
                continue;
            }
            let linked_host = db.ssh_host_id.is_some_and(|hid| host_ids.contains(&hid));
            let same_env = db_env == env && env != "untagged";
            if linked_host || same_env {
                let kind = if db.db_type.eq_ignore_ascii_case("redis") {
                    "redis"
                } else {
                    "database"
                };
                edges.push(TopologyEdge {
                    id: format!("auto-e-{svc_id}-db-{}", db.id),
                    service_id: svc_id.clone(),
                    source_kind: "service".into(),
                    source_id: svc_id.clone(),
                    source_label: group_name.clone(),
                    target_kind: kind.into(),
                    target_id: db.id.clone(),
                    target_label: format!("{} ({})", db.name, db.db_type),
                    relation: "depends_on".into(),
                    source_origin: "discovered".into(),
                    confirmed: false,
                    metadata: serde_json::json!({ "viaSshTunnel": linked_host, "env": db_env }),
                    updated_at: now,
                });
            }
        }

        // Link authorized Infra (MQ / Observability / Registry) via SSH host or matching env.
        for inf in &infras {
            let inf_env = CallerAuthContext::normalize_env(&inf.env_tag);
            if !auth.is_infra_allowed(inf_env) {
                continue;
            }
            let linked_host = inf.ssh_host_id.is_some_and(|hid| host_ids.contains(&hid));
            let same_env = inf_env == env && env != "untagged";
            if linked_host || same_env {
                let relation = match inf.category.as_str() {
                    "observability" => "monitored_by",
                    "mq" => "publishes_to",
                    _ => "depends_on",
                };
                edges.push(TopologyEdge {
                    id: format!("auto-e-{svc_id}-inf-{}", inf.id),
                    service_id: svc_id.clone(),
                    source_kind: "service".into(),
                    source_id: svc_id.clone(),
                    source_label: group_name.clone(),
                    target_kind: inf.category.clone(),
                    target_id: inf.id.clone(),
                    target_label: format!("{} ({})", inf.name, inf.kind),
                    relation: relation.into(),
                    source_origin: "discovered".into(),
                    confirmed: false,
                    metadata: serde_json::json!({ "endpoint": inf.endpoint, "env": inf_env }),
                    updated_at: now,
                });
            }
        }

        // Link saved HTTP probes via SSH host, group name, or matching env.
        let mut entry_url = String::new();
        for req in &https {
            let req_env = CallerAuthContext::normalize_env(&req.env_tag);
            if !auth.is_infra_allowed(req_env) {
                continue;
            }
            let linked_host = req.ssh_host_id.is_some_and(|hid| host_ids.contains(&hid));
            let same_group = req.group_name.eq_ignore_ascii_case(&group_name);
            let same_env = req_env == env && env != "untagged";
            if linked_host || same_group || same_env {
                if entry_url.is_empty() {
                    entry_url = req.url.clone();
                }
                edges.push(TopologyEdge {
                    id: format!("auto-e-{svc_id}-http-{}", req.id),
                    service_id: svc_id.clone(),
                    source_kind: "service".into(),
                    source_id: svc_id.clone(),
                    source_label: group_name.clone(),
                    target_kind: "http_probe".into(),
                    target_id: req.id.clone(),
                    target_label: format!("{} ({} {})", req.name, req.method, req.url),
                    relation: "probed_by".into(),
                    source_origin: "discovered".into(),
                    confirmed: false,
                    metadata: serde_json::json!({ "url": req.url, "method": req.method }),
                    updated_at: now,
                });
            }
        }

        discovered.push(ServiceTopology {
            id: svc_id,
            name: group_name.clone(),
            env,
            description: format!("自动从主机分组「{group_name}」与关联连接发现的候选拓扑（待人工确认）"),
            owner: String::new(),
            entry_url,
            tags: vec!["auto-discovered".into()],
            confirmed: false,
            updated_at: now,
            edges,
        });
    }

    Ok(discovered)
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        format!("g{:x}", rand_suffix())
    } else {
        trimmed.chars().take(32).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedTopologyTargets {
    pub service_id: String,
    pub service_name: String,
    pub confirmed: bool,
    pub host_ids: Vec<i64>,
    pub host_groups: Vec<String>,
    pub kube_contexts: Vec<String>,
    pub db_ids: Vec<String>,
    pub mq_ids: Vec<String>,
    pub obs_ids: Vec<String>,
    pub http_urls: Vec<String>,
    pub unconfirmed_edge_count: usize,
    pub denied: Vec<DeniedTarget>,
}

/// Resolve a service name/id from confirmed + discovered topologies into concrete authorized targets.
pub async fn resolve_service_targets<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    service_query: &str,
    include_unconfirmed: bool,
) -> Result<Option<ResolvedTopologyTargets>, String> {
    let q = service_query.trim();
    if q.is_empty() {
        return Ok(None);
    }
    let saved = {
        let s = store.lock().map_err(|e| e.to_string())?;
        list_saved_topologies(&s)?
    };
    let mut all = saved;
    if include_unconfirmed {
        let auto = discover_candidate_topologies(store, runtime, auth).await?;
        all.extend(auto);
    }

    let q_low = q.to_ascii_lowercase();
    let matched = all
        .into_iter()
        .find(|t| {
            t.id.eq_ignore_ascii_case(q)
                || t.name.eq_ignore_ascii_case(q)
                || t.name.to_ascii_lowercase().contains(&q_low)
                || t.tags.iter().any(|tag| tag.eq_ignore_ascii_case(q))
        });

    let Some(svc) = matched else {
        return Ok(None);
    };

    let mut out = ResolvedTopologyTargets {
        service_id: svc.id.clone(),
        service_name: svc.name.clone(),
        confirmed: svc.confirmed,
        host_ids: Vec::new(),
        host_groups: Vec::new(),
        kube_contexts: Vec::new(),
        db_ids: Vec::new(),
        mq_ids: Vec::new(),
        obs_ids: Vec::new(),
        http_urls: Vec::new(),
        unconfirmed_edge_count: 0,
        denied: Vec::new(),
    };

    if !svc.entry_url.trim().is_empty() {
        out.http_urls.push(svc.entry_url.trim().to_string());
    }

    for edge in &svc.edges {
        if !edge.confirmed {
            out.unconfirmed_edge_count += 1;
            if !include_unconfirmed {
                continue;
            }
        }
        match edge.target_kind.as_str() {
            "host" => {
                if let Ok(hid) = edge.target_id.parse::<i64>() {
                    if !out.host_ids.contains(&hid) {
                        out.host_ids.push(hid);
                    }
                }
            }
            "host_group" => {
                if !out.host_groups.contains(&edge.target_id) {
                    out.host_groups.push(edge.target_id.clone());
                }
            }
            "kube_cluster" => {
                if !out.kube_contexts.contains(&edge.target_id) {
                    out.kube_contexts.push(edge.target_id.clone());
                }
            }
            "database" | "redis" => {
                if !out.db_ids.contains(&edge.target_id) {
                    out.db_ids.push(edge.target_id.clone());
                }
            }
            "mq" => {
                if !out.mq_ids.contains(&edge.target_id) {
                    out.mq_ids.push(edge.target_id.clone());
                }
            }
            "observability" => {
                if !out.obs_ids.contains(&edge.target_id) {
                    out.obs_ids.push(edge.target_id.clone());
                }
            }
            "http_probe" => {
                if let Some(url) = edge
                    .metadata
                    .get("url")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    if !out.http_urls.iter().any(|u| u == url) {
                        out.http_urls.push(url.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    Ok(Some(out))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyQueryReport {
    pub services: Vec<ServiceTopology>,
    pub confirmed_count: usize,
    pub discovered_count: usize,
    pub denied_count: usize,
    pub gaps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep_discovery: Option<DeepDiscoveryReport>,
}

pub async fn query_service_topology<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    service_query: Option<&str>,
    env_filter: Option<&str>,
    include_discovered: bool,
) -> Result<TopologyQueryReport, String> {
    query_service_topology_ext(
        store,
        runtime,
        auth,
        service_query,
        None,
        env_filter,
        include_discovered,
        false,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn query_service_topology_ext<R: OpsRuntime>(
    store: &Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    service_query: Option<&str>,
    group_filter: Option<&str>,
    env_filter: Option<&str>,
    include_discovered: bool,
    deep_discover: bool,
) -> Result<TopologyQueryReport, String> {
    let saved = {
        let s = store.lock().map_err(|e| e.to_string())?;
        list_saved_topologies(&s)?
    };
    let mut combined = saved;
    if include_discovered {
        let auto = discover_candidate_topologies(store, runtime, auth).await?;
        combined.extend(auto);
    }

    let effective_query = service_query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| group_filter.map(str::trim).filter(|s| !s.is_empty()));
    let q_low = effective_query.map(str::to_ascii_lowercase);
    let env_q = env_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(CallerAuthContext::normalize_env);

    let mut services = Vec::new();
    let mut denied_count = 0usize;
    for svc in combined {
        let norm_env = CallerAuthContext::normalize_env(&svc.env);
        if let Some(eq) = env_q {
            if norm_env != eq {
                continue;
            }
        }
        if let Some(ref q) = q_low {
            let matches = svc.id.to_ascii_lowercase().contains(q)
                || svc.name.to_ascii_lowercase().contains(q)
                || svc.description.to_ascii_lowercase().contains(q)
                || svc.tags.iter().any(|t| t.to_ascii_lowercase().contains(q))
                || svc
                    .edges
                    .iter()
                    .any(|e| e.target_label.to_ascii_lowercase().contains(q));
            if !matches {
                continue;
            }
        }
        if !auth.is_env_allowed(norm_env) {
            denied_count += 1;
            continue;
        }
        services.push(svc);
    }

    let confirmed_count = services.iter().filter(|s| s.confirmed).count();
    let discovered_count = services.len().saturating_sub(confirmed_count);
    let mut gaps = Vec::new();
    if denied_count > 0 {
        gaps.push(format!(
            "有 {denied_count} 个服务拓扑因所属环境不在当前允许策略内被过滤。"
        ));
    }
    if discovered_count > 0 {
        gaps.push(format!(
            "其中 {discovered_count} 个拓扑为自动发现的候选关系（confirmed=false），建议在「AI 运维 → 资产关系图」中人工确认。"
        ));
    }
    if services.is_empty() {
        gaps.push("当前未找到匹配的服务拓扑记录，可先添加应用依赖关系或按主机分组直接排查。".into());
    }

    let mut deep_discovery = None;
    if deep_discover {
        let mut target_host_ids: Vec<i64> = Vec::new();
        for svc in &services {
            for e in &svc.edges {
                if e.target_kind == "host" {
                    if let Ok(hid) = e.target_id.parse::<i64>() {
                        if !target_host_ids.contains(&hid) {
                            target_host_ids.push(hid);
                        }
                    }
                }
            }
        }
        let dd_filter = HostTargetFilter {
            group: group_filter
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    if target_host_ids.is_empty() {
                        service_query
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    } else {
                        None
                    }
                }),
            host_ids: target_host_ids,
            host_aliases: Vec::new(),
            env: env_filter.map(str::to_string),
            max_hosts: 12,
        };
        if let Ok(dd) = run_deep_discovery(
            store,
            runtime,
            auth,
            &dd_filter,
            15,
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        {
            for mw in &dd.middlewares {
                if let Some(rem) = &mw.remediation {
                    gaps.push(rem.clone());
                }
            }
            // Enrich first matching service topology (if any) with live discovered app/middleware edges
            if let Some(primary) = services.first_mut() {
                let now = now_unix_secs();
                for app in dd.services.iter().take(24) {
                    primary.edges.push(TopologyEdge {
                        id: format!("dd-app-{}-{}", app.host_id, sanitize_slug(&app.name)),
                        service_id: primary.id.clone(),
                        source_kind: "host".into(),
                        source_id: app.host_id.to_string(),
                        source_label: app.host_label.clone(),
                        target_kind: format!("{}_service", app.runtime),
                        target_id: format!("{}:{}", app.host_id, app.name),
                        target_label: format!("{} ({})", app.name, app.version),
                        relation: "hosts".into(),
                        source_origin: "discovered".into(),
                        confirmed: false,
                        metadata: serde_json::json!({
                            "runtime": app.runtime,
                            "version": app.version,
                            "imageDigest": app.image_digest,
                            "logSource": app.log_source,
                            "dependencies": app.dependencies,
                        }),
                        updated_at: now,
                    });
                }
                for mw in &dd.middlewares {
                    let target_id = mw
                        .matched_connection_id
                        .clone()
                        .unwrap_or_else(|| format!("unmatched:{}:{}", mw.kind, mw.endpoint));
                    let target_label = match &mw.matched_connection_name {
                        Some(name) => format!("{name} ({} @ {})", mw.kind, mw.endpoint),
                        None => format!("{} @ {} [{}]", mw.kind, mw.endpoint, mw.match_status),
                    };
                    if !primary
                        .edges
                        .iter()
                        .any(|e| e.target_id == target_id && e.relation == "depends_on")
                    {
                        primary.edges.push(TopologyEdge {
                            id: format!("dd-mw-{}-{}", mw.kind, sanitize_slug(&mw.endpoint)),
                            service_id: primary.id.clone(),
                            source_kind: "service".into(),
                            source_id: primary.id.clone(),
                            source_label: primary.name.clone(),
                            target_kind: mw.kind.clone(),
                            target_id,
                            target_label,
                            relation: "depends_on".into(),
                            source_origin: "discovered".into(),
                            confirmed: false,
                            metadata: serde_json::json!({
                                "endpoint": mw.endpoint,
                                "matchStatus": mw.match_status,
                                "authorized": mw.authorized,
                                "evidence": mw.evidence,
                            }),
                            updated_at: now,
                        });
                    }
                }
            }
            deep_discovery = Some(dd);
        }
    }

    Ok(TopologyQueryReport {
        services,
        confirmed_count,
        discovered_count,
        denied_count,
        gaps,
        deep_discovery,
    })
}
