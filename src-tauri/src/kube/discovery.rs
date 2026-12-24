use super::{aks, cloud};
use crate::store::Store;
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use std::{sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Mutex}, time::Duration};
use tauri::{AppHandle, Manager, State};

pub(crate) const SETTINGS_KEY: &str = "kube.cloudDiscovery.v1";
const REFRESH_PERIOD: Duration = Duration::from_secs(300);
const MAX_SOURCES: usize = 16;

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "provider", rename_all = "lowercase", deny_unknown_fields)]
pub enum Source {
    Aks { subscription: String, #[serde(skip_serializing_if = "Option::is_none")] tenant: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")] cloud: Option<aks::Cloud>,
        #[serde(skip_serializing_if = "Option::is_none")] principal: Option<String> },
    Eks { account: String, #[serde(skip_serializing_if = "Option::is_none")] region: Option<String>,
        #[serde(rename = "bootstrapRegion", skip_serializing_if = "Option::is_none")] bootstrap_region: Option<String> },
    Gke { project: String, #[serde(rename = "googleAccount", default, skip_serializing_if = "Option::is_none")] google_account: Option<String> },
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
enum Cluster {
    Aks(aks::Cluster),
    Cloud(cloud::Cluster),
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    #[serde(skip)]
    generation: u64,
    source: Source,
    clusters: Vec<Cluster>,
    checked_at: Option<i64>,
    refreshing: bool,
    error: Option<String>,
    failed_regions: Vec<String>,
}

type ScanResult = (Vec<Cluster>, Vec<String>);

impl Discovery {
    fn new(source: Source, generation: u64) -> Self {
        Self { source, generation, clusters: Vec::new(), checked_at: None, refreshing: false, error: None, failed_regions: Vec::new() }
    }

    fn finish(&mut self, result: Result<ScanResult, String>) {
        self.refreshing = false;
        match result {
            Ok((mut clusters, failed_regions)) => {
                if failed_regions.is_empty() {
                    self.checked_at = Some(chrono::Utc::now().timestamp());
                } else {
                    clusters.extend(self.clusters.drain(..).filter(|row| {
                        matches!(row, Cluster::Cloud(cluster) if failed_regions.contains(&cluster.location))
                    }));
                    clusters.sort_by(|left, right| match (left, right) {
                        (Cluster::Cloud(a), Cluster::Cloud(b)) => (&a.name, &a.location).cmp(&(&b.name, &b.location)),
                        _ => std::cmp::Ordering::Equal,
                    });
                }
                self.clusters = clusters;
                self.error = None;
                self.failed_regions = failed_regions;
            }
            Err(error) => {
                self.error = Some(error);
                self.failed_regions.clear();
            }
        }
    }
}

pub(crate) struct Catalog {
    started: AtomicBool,
    next: AtomicU64,
    entries: Mutex<Vec<Discovery>>,
    slots: tokio::sync::Semaphore,
}

impl Default for Catalog {
    fn default() -> Self {
        Self { started: AtomicBool::new(false), next: AtomicU64::new(0), entries: Mutex::new(Vec::new()), slots: tokio::sync::Semaphore::new(4) }
    }
}

fn read_sources(store: &Store) -> Result<Vec<Source>, String> {
    let Some(raw) = store.setting_get(SETTINGS_KEY)? else { return Ok(Vec::new()); };
    let sources: Vec<Source> = serde_json::from_str(&raw).map_err(|_| "无法读取云集群发现设置。")?;
    if sources.len() > MAX_SOURCES || !sources.iter().all(Source::valid) {
        return Err("云集群发现设置无效。".into());
    }
    Ok(sources)
}

impl Source {
    fn valid(&self) -> bool {
        match self {
            Self::Aks { subscription, tenant, cloud, principal } => aks::subscription_id(subscription)
                && tenant.as_deref().is_none_or(aks::tenant_ref)
                && principal.as_deref().is_none_or(|id| cloud.is_some() && aks::principal_id(id)),
            Self::Eks { account, region, bootstrap_region } => cloud::atom(account) && region.as_deref().is_none_or(cloud::atom)
                && bootstrap_region.as_deref().is_none_or(cloud::atom),
            Self::Gke { project, google_account } => cloud::atom(project) && google_account.as_deref().is_none_or(cloud::google_account),
        }
    }

    async fn discover(&self, profiles: &aks::Profiles) -> Result<ScanResult, String> {
        match self {
            Self::Aks { subscription, tenant, cloud, principal } => Ok((aks::clusters(profiles, subscription.clone(), tenant.clone(), *cloud, principal.clone()).await?
                .into_iter().map(Cluster::Aks).collect(), Vec::new())),
            Self::Eks { account, region: Some(region), .. } => Ok((cloud::kube_cloud_discover(cloud::Provider::Eks, account.clone(), region.clone(), None)
                .await?.into_iter().map(Cluster::Cloud).collect(), Vec::new())),
            Self::Eks { account, region: None, bootstrap_region } => {
                let scan = cloud::kube_eks_scan(account.clone(), bootstrap_region.clone()).await?;
                Ok((scan.clusters.into_iter().map(Cluster::Cloud).collect(), scan.failed_regions))
            }
            Self::Gke { project, google_account } => Ok((cloud::kube_cloud_discover(cloud::Provider::Gke, project.clone(), String::new(), google_account.clone())
                .await?.into_iter().map(Cluster::Cloud).collect(), Vec::new())),
        }
    }
}

async fn refresh(app: &AppHandle, only: Option<&Source>) -> Result<(), String> {
    let state = app.state::<Catalog>();
    let profiles = app.state::<aks::Profiles>();
    let candidates = {
        let mut entries = state.entries.lock().map_err(|e| e.to_string())?;
        entries.iter_mut().filter_map(|entry| {
            if entry.refreshing || only.is_some_and(|source| source != &entry.source) { return None; }
            entry.refreshing = true;
            Some((entry.source.clone(), entry.generation))
        }).collect::<Vec<_>>()
    };
    stream::iter(candidates).for_each_concurrent(4, |(source, generation)| {
        let state = &state;
        let profiles = &profiles;
        async move {
            let Ok(_permit) = state.slots.acquire().await else { return; };
            if !state.entries.lock().is_ok_and(|entries| entries.iter().any(|entry| entry.generation == generation)) { return; }
            let result = source.discover(profiles).await;
            if let Ok(mut entries) = state.entries.lock() {
                if let Some(entry) = entries.iter_mut().find(|entry| entry.generation == generation) {
                    entry.finish(result);
                }
            }
        }
    }).await;
    Ok(())
}

pub(crate) fn start(app: &AppHandle) -> Result<(), String> {
    let catalog = app.state::<Catalog>();
    let mut entries = catalog.entries.lock().map_err(|e| e.to_string())?;
    if catalog.started.load(Ordering::Acquire) { return Ok(()); }
    let store = app.state::<Mutex<Store>>();
    let saved = read_sources(&*store.lock().map_err(|e| e.to_string())?)?;
    *entries = saved.into_iter().map(|source| Discovery::new(source, catalog.next.fetch_add(1, Ordering::Relaxed))).collect();
    catalog.started.store(true, Ordering::Release);
    drop(entries);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            if let Err(error) = refresh(&app, None).await {
                eprintln!("[conch] Kubernetes cloud discovery: {error}");
            }
            tokio::time::sleep(REFRESH_PERIOD).await;
        }
    });
    Ok(())
}

#[tauri::command]
pub fn kube_discovery_list(catalog: State<'_, Catalog>) -> Result<Vec<Discovery>, String> {
    Ok(catalog.entries.lock().map_err(|e| e.to_string())?.clone())
}

#[tauri::command]
pub async fn kube_discovery_track(app: AppHandle, source: Source, enabled: bool) -> Result<(), String> {
    save_source(&app, source, enabled)
}

fn save_source(app: &AppHandle, source: Source, enabled: bool) -> Result<(), String> {
    if !source.valid() { return Err("请选择有效的云账号、区域或订阅。".into()); }
    start(app)?;
    let catalog = app.state::<Catalog>();
    let mut entries = catalog.entries.lock().map_err(|e| e.to_string())?;
    let exists = entries.iter().any(|entry| entry.source == source);
    if enabled == exists { return Ok(()); }
    if enabled && entries.len() >= MAX_SOURCES {
        return Err(format!("最多持续发现 {MAX_SOURCES} 个云范围，请先停止一个。"));
    }
    let mut sources = entries.iter().filter(|entry| entry.source != source).map(|entry| entry.source.clone()).collect::<Vec<_>>();
    if enabled { sources.push(source.clone()); }
    let store = app.state::<Mutex<Store>>();
    store.lock().map_err(|e| e.to_string())?.setting_set(SETTINGS_KEY, &serde_json::to_string(&sources).map_err(|e| e.to_string())?)?;
    if enabled {
        entries.push(Discovery::new(source.clone(), catalog.next.fetch_add(1, Ordering::Relaxed)));
        drop(entries);
        let app = app.clone();
        tauri::async_runtime::spawn(async move { let _ = refresh(&app, Some(&source)).await; });
    } else {
        entries.retain(|entry| entry.source != source);
    }
    Ok(())
}

#[tauri::command]
pub async fn kube_discovery_refresh(app: AppHandle, source: Source) -> Result<(), String> {
    start(&app)?;
    refresh(&app, Some(&source)).await
}
