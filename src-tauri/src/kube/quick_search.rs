//! Cluster-wide instant resource search (`Cmd+P` / Quick Jump) powered by lightweight
//! `PartialObjectMetadataList` requests over Conch's pooled `kube-rs` HTTP/2 client.
//!
//! Security & performance properties:
//! - Uses `application/json;as=PartialObjectMetadataList;v=v1;g=meta.k8s.io` so `Secret.data`
//!   and large specs/annotations are never transferred over the wire.
//! - Fetches up to 13 core K8s resource collections concurrently with a per-kind timeout and
//!   RBAC-tolerant fallback (403/404 kinds are skipped cleanly instead of failing the search).
//! - Caches each `(context, connection_id, namespace)` snapshot for 15 seconds (max 8 clusters)
//!   so subsequent keystrokes filter in <1 ms.

use super::{aks, Scope, PARTIAL_OBJECT_METADATA_LIST_ACCEPT};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const CACHE_TTL: Duration = Duration::from_secs(15);
const MAX_CACHE_CLUSTERS: usize = 8;
const PER_KIND_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_BYTES_PER_KIND: usize = 6 * 1024 * 1024;
const LIMIT_PER_KIND: usize = 400;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KubeQuickSearchHit {
    pub uid: String,
    pub name: String,
    pub namespace: String,
    /// Frontend `Resource` view key (e.g. `"pods"`, `"deployments"`, `"services"`, `"customDefinitions"`).
    pub resource_key: String,
    /// Display Kind (e.g. `"Pod"`, `"Deployment"`, `"Service"`).
    pub kind_label: String,
    /// Category for quick filtering: `"workloads" | "network" | "config" | "cluster"`.
    pub category: String,
    /// Compact label summary (top 3 non-noise labels).
    pub labels: Vec<String>,
    pub created_at: String,
    pub score: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubeQuickSearchResponse {
    pub hits: Vec<KubeQuickSearchHit>,
    pub total_indexed: usize,
    pub total_matched: usize,
    pub cached: bool,
    pub elapsed_ms: u64,
    pub skipped_kinds: Vec<String>,
}

#[derive(Clone, Debug)]
struct IndexedObject {
    uid: String,
    name: String,
    name_lower: String,
    namespace: String,
    namespace_lower: String,
    resource_key: &'static str,
    kind_label: &'static str,
    kind_aliases: &'static [&'static str],
    category: &'static str,
    labels: Vec<String>,
    labels_lower: String,
    created_at: String,
}

struct CachedSnapshot {
    fetched_at: Instant,
    objects: Vec<IndexedObject>,
    skipped_kinds: Vec<String>,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct CacheKey {
    context: String,
    connection_id: Option<String>,
    profile: Option<String>,
    namespace: String,
}

static SEARCH_CACHE: OnceLock<Mutex<HashMap<CacheKey, Arc<CachedSnapshot>>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<CacheKey, Arc<CachedSnapshot>>> {
    SEARCH_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

struct SearchCollectionSpec {
    api: &'static str,
    plural: &'static str,
    namespaced: bool,
    resource_key: &'static str,
    kind_label: &'static str,
    kind_aliases: &'static [&'static str],
    category: &'static str,
}

const SEARCH_COLLECTIONS: &[SearchCollectionSpec] = &[
    SearchCollectionSpec {
        api: "/api/v1",
        plural: "pods",
        namespaced: true,
        resource_key: "pods",
        kind_label: "Pod",
        kind_aliases: &["po", "pod", "pods"],
        category: "workloads",
    },
    SearchCollectionSpec {
        api: "/apis/apps/v1",
        plural: "deployments",
        namespaced: true,
        resource_key: "deployments",
        kind_label: "Deployment",
        kind_aliases: &["deploy", "deployment", "deployments"],
        category: "workloads",
    },
    SearchCollectionSpec {
        api: "/apis/apps/v1",
        plural: "statefulsets",
        namespaced: true,
        resource_key: "statefulSets",
        kind_label: "StatefulSet",
        kind_aliases: &["sts", "statefulset", "statefulsets"],
        category: "workloads",
    },
    SearchCollectionSpec {
        api: "/apis/apps/v1",
        plural: "daemonsets",
        namespaced: true,
        resource_key: "daemonSets",
        kind_label: "DaemonSet",
        kind_aliases: &["ds", "daemonset", "daemonsets"],
        category: "workloads",
    },
    SearchCollectionSpec {
        api: "/apis/batch/v1",
        plural: "cronjobs",
        namespaced: true,
        resource_key: "cronJobs",
        kind_label: "CronJob",
        kind_aliases: &["cj", "cronjob", "cronjobs"],
        category: "workloads",
    },
    SearchCollectionSpec {
        api: "/apis/batch/v1",
        plural: "jobs",
        namespaced: true,
        resource_key: "jobs",
        kind_label: "Job",
        kind_aliases: &["job", "jobs"],
        category: "workloads",
    },
    SearchCollectionSpec {
        api: "/api/v1",
        plural: "services",
        namespaced: true,
        resource_key: "services",
        kind_label: "Service",
        kind_aliases: &["svc", "service", "services"],
        category: "network",
    },
    SearchCollectionSpec {
        api: "/apis/networking.k8s.io/v1",
        plural: "ingresses",
        namespaced: true,
        resource_key: "ingresses",
        kind_label: "Ingress",
        kind_aliases: &["ing", "ingress", "ingresses"],
        category: "network",
    },
    SearchCollectionSpec {
        api: "/api/v1",
        plural: "configmaps",
        namespaced: true,
        resource_key: "configMaps",
        kind_label: "ConfigMap",
        kind_aliases: &["cm", "configmap", "configmaps"],
        category: "config",
    },
    SearchCollectionSpec {
        api: "/api/v1",
        plural: "secrets",
        namespaced: true,
        resource_key: "secrets",
        kind_label: "Secret",
        kind_aliases: &["sec", "secret", "secrets"],
        category: "config",
    },
    SearchCollectionSpec {
        api: "/api/v1",
        plural: "persistentvolumeclaims",
        namespaced: true,
        resource_key: "persistentVolumeClaims",
        kind_label: "PVC",
        kind_aliases: &["pvc", "persistentvolumeclaim", "persistentvolumeclaims"],
        category: "config",
    },
    SearchCollectionSpec {
        api: "/api/v1",
        plural: "nodes",
        namespaced: false,
        resource_key: "nodes",
        kind_label: "Node",
        kind_aliases: &["no", "node", "nodes"],
        category: "cluster",
    },
    SearchCollectionSpec {
        api: "/apis/apiextensions.k8s.io/v1",
        plural: "customresourcedefinitions",
        namespaced: false,
        resource_key: "customDefinitions",
        kind_label: "CRD",
        kind_aliases: &["crd", "crds", "customresourcedefinition"],
        category: "cluster",
    },
];

#[derive(Deserialize)]
struct MetaListWire {
    #[serde(default)]
    items: Vec<MetaItemWire>,
}

#[derive(Deserialize)]
struct MetaItemWire {
    #[serde(default)]
    metadata: MetaObjWire,
}

#[derive(Default, Deserialize)]
struct MetaObjWire {
    #[serde(default)]
    uid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    namespace: String,
    #[serde(default, rename = "creationTimestamp")]
    creation_timestamp: String,
    #[serde(default)]
    labels: BTreeMap<String, String>,
}

fn parse_metadata_list(bytes: &[u8], spec: &SearchCollectionSpec) -> Result<Vec<IndexedObject>, String> {
    let parsed: MetaListWire =
        serde_json::from_slice(bytes).map_err(|e| format!("解析 {} 元数据失败：{e}", spec.kind_label))?;
    let mut out = Vec::with_capacity(parsed.items.len());
    for item in parsed.items {
        let name = item.metadata.name;
        if name.is_empty() {
            continue;
        }
        let uid = if item.metadata.uid.is_empty() {
            format!("{}:{}:{}", spec.resource_key, item.metadata.namespace, name)
        } else {
            item.metadata.uid
        };
        let labels: Vec<String> = item
            .metadata
            .labels
            .into_iter()
            .filter(|(k, _)| !k.starts_with("pod-template-hash") && !k.starts_with("controller-revision-hash"))
            .take(4)
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        let labels_lower = labels.join(" ").to_ascii_lowercase();
        let name_lower = name.to_ascii_lowercase();
        let namespace_lower = item.metadata.namespace.to_ascii_lowercase();
        out.push(IndexedObject {
            uid,
            name,
            name_lower,
            namespace: item.metadata.namespace,
            namespace_lower,
            resource_key: spec.resource_key,
            kind_label: spec.kind_label,
            kind_aliases: spec.kind_aliases,
            category: spec.category,
            labels,
            labels_lower,
            created_at: item.metadata.creation_timestamp,
        });
    }
    Ok(out)
}

async fn fetch_cluster_snapshot(scope: &Scope) -> CachedSnapshot {
    let mut join_set = tokio::task::JoinSet::new();
    for spec in SEARCH_COLLECTIONS {
        let sc = scope.clone();
        join_set.spawn(async move {
            let resource = format!("{}?limit={LIMIT_PER_KIND}&resourceVersion=0", spec.plural);
            let path = if spec.namespaced {
                match sc.collection_path(spec.api, &resource) {
                    Ok(p) => p,
                    Err(_) => return (spec.kind_label, Err("invalid namespace".to_string())),
                }
            } else {
                format!("{}/{resource}", spec.api)
            };
            let res = tokio::time::timeout(
                PER_KIND_TIMEOUT,
                sc.get_api_with_accept(&path, PARTIAL_OBJECT_METADATA_LIST_ACCEPT, MAX_BYTES_PER_KIND),
            )
            .await;
            match res {
                Ok(Ok(bytes)) => (spec.kind_label, parse_metadata_list(&bytes, spec)),
                Ok(Err(e)) => (spec.kind_label, Err(e)),
                Err(_) => (spec.kind_label, Err("timeout".to_string())),
            }
        });
    }

    let mut objects = Vec::new();
    let mut skipped_kinds = Vec::new();
    while let Some(joined) = join_set.join_next().await {
        if let Ok((label, result)) = joined {
            match result {
                Ok(mut list) => objects.append(&mut list),
                Err(_) => skipped_kinds.push(label.to_string()),
            }
        }
    }
    skipped_kinds.sort();
    CachedSnapshot {
        fetched_at: Instant::now(),
        objects,
        skipped_kinds,
    }
}

/// Check if `needle` is an ordered subsequence of `haystack` (both lowercase ASCII/UTF-8).
fn fuzzy_subsequence_score(haystack: &str, needle: &str) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    let mut h_chars = haystack.chars().enumerate();
    let mut first_pos: Option<usize> = None;
    let mut prev_pos: usize = 0;
    let mut gaps: i32 = 0;
    for nc in needle.chars() {
        let mut matched = None;
        for (idx, hc) in h_chars.by_ref() {
            if hc == nc {
                matched = Some(idx);
                break;
            }
        }
        let pos = matched?;
        if first_pos.is_some() {
            gaps += (pos.saturating_sub(prev_pos + 1)) as i32;
        } else {
            first_pos = Some(pos);
        }
        prev_pos = pos;
    }
    let lead_penalty = (first_pos.unwrap_or(0) as i32).min(40);
    let gap_penalty = (gaps * 3).min(120);
    Some((260 - lead_penalty - gap_penalty).max(50))
}

fn score_object(
    obj: &IndexedObject,
    ns_filter: Option<&str>,
    kind_filter: Option<&str>,
    terms: &[&str],
) -> Option<i32> {
    if let Some(ns) = ns_filter {
        if !obj.namespace_lower.contains(ns) {
            return None;
        }
    }
    if let Some(kf) = kind_filter {
        let matches_alias = obj.kind_aliases.iter().any(|a| a.starts_with(kf))
            || obj.kind_label.to_ascii_lowercase().contains(kf);
        if !matches_alias {
            return None;
        }
    }
    if terms.is_empty() {
        // Default ranking when browsing without query: prefer workloads & cluster nodes
        let base = match obj.resource_key {
            "deployments" => 120,
            "pods" => 110,
            "services" => 100,
            "ingresses" => 95,
            "nodes" => 90,
            _ => 80,
        };
        return Some(base);
    }

    let mut total = 0i32;
    for term in terms {
        let mut term_best: Option<i32> = None;
        if obj.name_lower == *term {
            term_best = Some(1000);
        } else if obj.name_lower.starts_with(term) {
            term_best = Some(720 - (obj.name_lower.len() as i32 - term.len() as i32).min(120));
        } else if obj.name_lower.contains(term) {
            term_best = Some(520 - (obj.name_lower.find(term).unwrap_or(0) as i32).min(80));
        } else if !obj.namespace_lower.is_empty() && obj.namespace_lower.contains(term) {
            term_best = Some(400);
        } else if obj.kind_aliases.iter().any(|a| a.starts_with(term)) {
            term_best = Some(340);
        } else if obj.labels_lower.contains(term) {
            term_best = Some(280);
        } else if let Some(fuzzy) = fuzzy_subsequence_score(&obj.name_lower, term) {
            term_best = Some(fuzzy);
        }
        total += term_best?;
    }
    Some(total)
}

fn filter_and_rank(
    snapshot: &CachedSnapshot,
    query: &str,
    category: Option<&str>,
    limit: usize,
) -> (Vec<KubeQuickSearchHit>, usize) {
    let mut ns_filter: Option<String> = None;
    let mut kind_filter: Option<String> = None;
    let mut raw_terms: Vec<String> = Vec::new();

    for token in query.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("ns:").or_else(|| lower.strip_prefix("namespace:")) {
            if !rest.is_empty() {
                ns_filter = Some(rest.to_string());
            }
        } else if let Some(rest) = lower.strip_prefix("kind:").or_else(|| lower.strip_prefix("type:")) {
            if !rest.is_empty() {
                kind_filter = Some(rest.to_string());
            }
        } else if !lower.is_empty() {
            raw_terms.push(lower);
        }
    }
    let terms: Vec<&str> = raw_terms.iter().map(String::as_str).collect();
    let cat_filter = category
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));

    let mut scored: Vec<(&IndexedObject, i32)> = snapshot
        .objects
        .iter()
        .filter(|obj| cat_filter.is_none_or(|c| obj.category.eq_ignore_ascii_case(c)))
        .filter_map(|obj| {
            score_object(obj, ns_filter.as_deref(), kind_filter.as_deref(), &terms)
                .map(|score| (obj, score))
        })
        .collect();

    let total_matched = scored.len();
    scored.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.name.cmp(&b.0.name))
            .then_with(|| a.0.namespace.cmp(&b.0.namespace))
    });
    scored.truncate(limit.clamp(1, 200));

    let hits = scored
        .into_iter()
        .map(|(obj, score)| KubeQuickSearchHit {
            uid: obj.uid.clone(),
            name: obj.name.clone(),
            namespace: obj.namespace.clone(),
            resource_key: obj.resource_key.to_string(),
            kind_label: obj.kind_label.to_string(),
            category: obj.category.to_string(),
            labels: obj.labels.clone(),
            created_at: obj.created_at.clone(),
            score,
        })
        .collect();
    (hits, total_matched)
}

#[tauri::command]
pub async fn kube_quick_search(
    scope: Scope,
    query: Option<String>,
    category: Option<String>,
    limit: Option<usize>,
    refresh: Option<bool>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<KubeQuickSearchResponse, String> {
    let started = Instant::now();
    let bound = scope.bind(&profiles)?;
    let key = CacheKey {
        context: bound.context.clone(),
        connection_id: bound.connection_id.clone(),
        profile: bound.profile.clone(),
        namespace: bound.namespace.clone(),
    };

    let force_refresh = refresh.unwrap_or(false);
    let cached_hit = if !force_refresh {
        cache()
            .lock()
            .ok()
            .and_then(|g| g.get(&key).map(Arc::clone))
            .filter(|snap| snap.fetched_at.elapsed() < CACHE_TTL)
    } else {
        None
    };

    let (snapshot, cached) = match cached_hit {
        Some(snap) => (snap, true),
        None => {
            let snap = Arc::new(fetch_cluster_snapshot(&bound).await);
            if let Ok(mut guard) = cache().lock() {
                if guard.len() >= MAX_CACHE_CLUSTERS {
                    if let Some(oldest_key) = guard
                        .iter()
                        .min_by_key(|(_, v)| v.fetched_at)
                        .map(|(k, _)| k.clone())
                    {
                        guard.remove(&oldest_key);
                    }
                }
                guard.insert(key, Arc::clone(&snap));
            }
            (snap, false)
        }
    };

    let q = query.unwrap_or_default();
    let max_hits = limit.unwrap_or(60).clamp(1, 200);
    let (hits, total_matched) = filter_and_rank(&snapshot, &q, category.as_deref(), max_hits);

    Ok(KubeQuickSearchResponse {
        hits,
        total_indexed: snapshot.objects.len(),
        total_matched,
        cached,
        elapsed_ms: started.elapsed().as_millis() as u64,
        skipped_kinds: snapshot.skipped_kinds.clone(),
    })
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiClusterSearchScope {
    pub cluster_key: String,
    pub cluster_label: String,
    pub scope: Scope,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MultiClusterSearchHit {
    pub cluster_key: String,
    pub cluster_label: String,
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub resource_key: String,
    pub kind_label: String,
    pub category: String,
    pub labels: Vec<String>,
    pub created_at: String,
    pub score: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiClusterSearchResponse {
    pub hits: Vec<MultiClusterSearchHit>,
    pub total_clusters: usize,
    pub succeeded_clusters: usize,
    pub failed_clusters: Vec<String>,
    pub total_indexed: usize,
    pub total_matched: usize,
    pub elapsed_ms: u64,
}

pub fn merge_multi_cluster_hits(
    per_cluster: Vec<(String, String, Vec<KubeQuickSearchHit>)>,
    limit: usize,
) -> Vec<MultiClusterSearchHit> {
    let mut all: Vec<MultiClusterSearchHit> = Vec::new();
    for (cluster_key, cluster_label, hits) in per_cluster {
        for h in hits {
            all.push(MultiClusterSearchHit {
                cluster_key: cluster_key.clone(),
                cluster_label: cluster_label.clone(),
                uid: h.uid,
                name: h.name,
                namespace: h.namespace,
                resource_key: h.resource_key,
                kind_label: h.kind_label,
                category: h.category,
                labels: h.labels,
                created_at: h.created_at,
                score: h.score,
            });
        }
    }
    all.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.cluster_label.cmp(&b.cluster_label))
    });
    all.truncate(limit.clamp(1, 200));
    all
}

#[tauri::command]
pub async fn kube_multi_cluster_search(
    clusters: Vec<MultiClusterSearchScope>,
    query: Option<String>,
    category: Option<String>,
    limit: Option<usize>,
    refresh: Option<bool>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<MultiClusterSearchResponse, String> {
    let started = Instant::now();
    let capped: Vec<MultiClusterSearchScope> = clusters.into_iter().take(8).collect();
    let total_clusters = capped.len();
    let q = query.unwrap_or_default();
    let cat = category.clone();
    let max_hits = limit.unwrap_or(80).clamp(1, 200);
    let force_refresh = refresh.unwrap_or(false);

    let mut bound_entries: Vec<(String, String, Result<Scope, String>)> = Vec::with_capacity(total_clusters);
    for entry in capped {
        let bound = entry.scope.bind(&profiles);
        bound_entries.push((entry.cluster_key, entry.cluster_label, bound));
    }

    type ClusterSearchStats = (Vec<KubeQuickSearchHit>, usize, usize);
    type ClusterSearchOutcome = (String, String, Result<ClusterSearchStats, String>);
    let mut join_set: tokio::task::JoinSet<ClusterSearchOutcome> = tokio::task::JoinSet::new();

    for (ckey, clabel, bound_res) in bound_entries {
        let q_clone = q.clone();
        let cat_clone = cat.clone();
        join_set.spawn(async move {
            let bound = match bound_res {
                Ok(b) => b,
                Err(e) => return (ckey, clabel, Err(e)),
            };
            let key = CacheKey {
                context: bound.context.clone(),
                connection_id: bound.connection_id.clone(),
                profile: bound.profile.clone(),
                namespace: bound.namespace.clone(),
            };
            let cached_hit = if !force_refresh {
                cache()
                    .lock()
                    .ok()
                    .and_then(|g| g.get(&key).map(Arc::clone))
                    .filter(|snap| snap.fetched_at.elapsed() < CACHE_TTL)
            } else {
                None
            };
            let snapshot = match cached_hit {
                Some(snap) => snap,
                None => {
                    let fetched = tokio::time::timeout(
                        Duration::from_secs(8),
                        fetch_cluster_snapshot(&bound),
                    )
                    .await;
                    let Ok(snap_raw) = fetched else {
                        return (ckey, clabel, Err("timeout".into()));
                    };
                    let snap = Arc::new(snap_raw);
                    if let Ok(mut guard) = cache().lock() {
                        if guard.len() >= MAX_CACHE_CLUSTERS {
                            if let Some(oldest_key) = guard
                                .iter()
                                .min_by_key(|(_, v)| v.fetched_at)
                                .map(|(k, _)| k.clone())
                            {
                                guard.remove(&oldest_key);
                            }
                        }
                        guard.insert(key, Arc::clone(&snap));
                    }
                    snap
                }
            };
            let (hits, matched) = filter_and_rank(&snapshot, &q_clone, cat_clone.as_deref(), max_hits);
            (ckey, clabel, Ok((hits, snapshot.objects.len(), matched)))
        });
    }

    let mut succeeded_clusters = 0usize;
    let mut failed_clusters = Vec::new();
    let mut total_indexed = 0usize;
    let mut total_matched = 0usize;
    let mut per_cluster_hits = Vec::new();

    while let Some(joined) = join_set.join_next().await {
        if let Ok((ckey, clabel, res)) = joined {
            match res {
                Ok((hits, indexed, matched)) => {
                    succeeded_clusters += 1;
                    total_indexed += indexed;
                    total_matched += matched;
                    per_cluster_hits.push((ckey, clabel, hits));
                }
                Err(_) => {
                    failed_clusters.push(clabel);
                }
            }
        }
    }

    let hits = merge_multi_cluster_hits(per_cluster_hits, max_hits);
    Ok(MultiClusterSearchResponse {
        hits,
        total_clusters,
        succeeded_clusters,
        failed_clusters,
        total_indexed,
        total_matched,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
