//! Pure-Rust background watcher for `~/.kube`, `KUBECONFIG` paths, and linked
//! kubeconfig files/directories. Detects additions, modifications, atomic renames,
//! and deletions with a 350ms settle debounce and emits `"kube-catalog-updated"`.

use super::{
    active_folders, config_filename, default_paths, folder_registry, home_discovery, home_folder,
    links, metadata_stamp, registry,
};
use crate::kube::aks::Profiles;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter};
use tokio_util::sync::CancellationToken;

const POLL_INTERVAL: Duration = Duration::from_millis(1500);
const SETTLE_DEBOUNCE: Duration = Duration::from_millis(350);

type FileStamp = (u64, u128);
pub(crate) type CatalogSnapshot = BTreeMap<PathBuf, FileStamp>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogUpdatedEvent {
    pub reason: String,
    pub changed_paths: Vec<String>,
}

fn stamp_to_key(path: &Path) -> Option<FileStamp> {
    let (len, modified) = metadata_stamp(path)?;
    let nanos = modified
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some((len, nanos))
}

fn scan_dir_entries(dir: &Path, out: &mut CatalogSnapshot) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !config_filename(&name) {
            continue;
        }
        if let Some(stamp) = stamp_to_key(&path) {
            out.insert(path, stamp);
        }
    }
}

pub(crate) fn snapshot_for_paths(files: &[PathBuf], dirs: &[PathBuf]) -> CatalogSnapshot {
    let mut snap = CatalogSnapshot::new();
    for file in files {
        if let Some(stamp) = stamp_to_key(file) {
            snap.insert(file.clone(), stamp);
        }
    }
    for dir in dirs {
        scan_dir_entries(dir, &mut snap);
    }
    snap
}

pub(crate) fn snapshot_catalog(profiles: &Profiles) -> CatalogSnapshot {
    let mut files = default_paths();
    if let Ok(saved) = links(profiles) {
        files.extend(saved.into_iter().map(|link| link.path));
    }
    let reg_files = [
        registry(profiles),
        folder_registry(profiles),
    ];
    files.extend(reg_files);

    let saved_folders = super::load_links(&folder_registry(profiles)).unwrap_or_default();
    let home = home_discovery(profiles)
        .ok()
        .filter(|enabled| *enabled)
        .and_then(|_| home_folder());
    let dirs: Vec<PathBuf> = active_folders(saved_folders, home)
        .into_iter()
        .map(|f| f.path)
        .collect();
    snapshot_for_paths(&files, &dirs)
}

pub(crate) fn diff_snapshots(prev: &CatalogSnapshot, next: &CatalogSnapshot) -> Vec<String> {
    let mut changed = Vec::new();
    for (path, stamp) in next {
        if prev.get(path) != Some(stamp) {
            changed.push(path.display().to_string());
        }
    }
    for path in prev.keys() {
        if !next.contains_key(path) {
            changed.push(path.display().to_string());
        }
    }
    changed.sort();
    changed.dedup();
    changed
}

#[derive(Default)]
pub struct CatalogWatcher {
    cancel: Mutex<Option<CancellationToken>>,
}

impl CatalogWatcher {
    pub fn start(&self, app: AppHandle, profiles: Profiles) {
        let token = CancellationToken::new();
        {
            let mut guard = self.cancel.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(old) = guard.replace(token.clone()) {
                old.cancel();
            }
        }
        tauri::async_runtime::spawn(async move {
            let mut last = snapshot_catalog(&profiles);
            let mut interval = tokio::time::interval(POLL_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    _ = token.cancelled() => break,
                    _ = interval.tick() => {
                        let profiles_scan = profiles.clone();
                        let Ok(current) = tokio::task::spawn_blocking(move || snapshot_catalog(&profiles_scan)).await else {
                            continue;
                        };
                        let initial_diff = diff_snapshots(&last, &current);
                        if initial_diff.is_empty() {
                            continue;
                        }
                        // 350ms settle debounce so multi-step atomic kubeconfig rewrites complete.
                        tokio::select! {
                            biased;
                            _ = token.cancelled() => break,
                            _ = tokio::time::sleep(SETTLE_DEBOUNCE) => {}
                        }
                        let profiles_settle = profiles.clone();
                        let settled = tokio::task::spawn_blocking(move || snapshot_catalog(&profiles_settle))
                            .await
                            .unwrap_or(current);
                        let changed_paths = diff_snapshots(&last, &settled);
                        last = settled;
                        if !changed_paths.is_empty() {
                            let _ = app.emit(
                                "kube-catalog-updated",
                                CatalogUpdatedEvent {
                                    reason: "fs_change".into(),
                                    changed_paths,
                                },
                            );
                        }
                    }
                }
            }
        });
    }

    pub async fn shutdown(&self) {
        if let Ok(mut guard) = self.cancel.lock() {
            if let Some(token) = guard.take() {
                token.cancel();
            }
        }
    }
}
