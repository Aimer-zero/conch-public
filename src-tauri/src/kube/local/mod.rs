mod k3s;
pub mod watcher;

use super::{aks::Profiles, contexts, Context};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    fs,
    hash::{Hash, Hasher},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{State, WebviewWindow};

const MAX_LINKS: usize = 16;
const MAX_FOLDERS: usize = 8;
const MAX_FOLDER_FILES: usize = 32;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const FOLDER_PREFIX: &str = "local@dir@";
const HOME_FOLDER_ID: &str = "local@dir@home";
// Only tunnels created by this importer may be replaced during reconnect.
#[derive(Clone)]
struct K3sForward {
    id: String,
    connection: std::sync::Weak<russh::client::Handle<crate::ssh::SshHandler>>,
}
static K3S_FORWARDS: std::sync::LazyLock<tokio::sync::Mutex<HashMap<PathBuf, K3sForward>>> =
    std::sync::LazyLock::new(Default::default);
static LINK_EDIT: Mutex<()> = Mutex::new(());

#[derive(Clone, Deserialize, Serialize)]
struct Link {
    id: String,
    path: PathBuf,
}

#[derive(Serialize)]
pub struct Inventory {
    pub(crate) contexts: Vec<Context>,
    files: Vec<LinkedFile>,
    folders: Vec<LinkedFile>,
    #[serde(rename = "homeDiscovery")]
    home_discovery: bool,
    errors: Vec<String>,
}

#[derive(Serialize)]
struct LinkedFile {
    id: String,
    name: String,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkResult {
    accepted: usize,
    errors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tunnel_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_id: Option<String>,
}

fn load_links(path: &Path) -> Result<Vec<Link>, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| "无法读取已接入的 kubeconfig 文件列表。".into()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("无法读取已接入的 kubeconfig 文件列表：{error}")),
    }
}

fn write_links(destination: &Path, links: &[Link]) -> Result<(), String> {
    let directory = destination.parent().ok_or("应用数据目录不可用。")?;
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut file, links).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    file.persist(destination).map_err(|e| e.to_string())?;
    Ok(())
}

fn registry(profiles: &Profiles) -> PathBuf {
    profiles.0.with_file_name("local-kubeconfigs.json")
}

fn folder_registry(profiles: &Profiles) -> PathBuf {
    profiles.0.with_file_name("local-kubeconfig-folders.json")
}

fn home_discovery_marker(profiles: &Profiles) -> PathBuf {
    profiles.0.with_file_name("local-kubeconfig-home-disabled")
}

fn home_kube_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".kube"))
}

fn home_discovery(profiles: &Profiles) -> Result<bool, String> {
    home_discovery_marker(profiles).try_exists()
        .map(|disabled| !disabled)
        .map_err(|error| format!("无法读取本机 kubeconfig 自动发现设置：{error}"))
}

fn set_home_discovery(profiles: &Profiles, enabled: bool) -> Result<(), String> {
    let _guard = LINK_EDIT.lock().map_err(|error| error.to_string())?;
    let marker = home_discovery_marker(profiles);
    if enabled {
        match fs::remove_file(marker) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    } else {
        fs::create_dir_all(marker.parent().ok_or("应用数据目录不可用。")?)
            .and_then(|()| fs::OpenOptions::new().write(true).create(true).truncate(false).open(marker))
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

fn home_folder() -> Option<Link> {
    let path = home_kube_dir()?;
    let path = fs::canonicalize(path.parent()?).ok()?.join(".kube");
    folder_exists(&path).then(|| Link { id: HOME_FOLDER_ID.into(), path })
}

fn active_folders(mut folders: Vec<Link>, home: Option<Link>) -> Vec<Link> {
    folders.truncate(MAX_FOLDERS);
    if let Some(home) = home.filter(|home| !folders.iter().any(|folder| folder.path == home.path)) {
        folders.push(home);
    }
    folders
}

fn links(profiles: &Profiles) -> Result<Vec<Link>, String> {
    load_links(&registry(profiles))
}

fn save(profiles: &Profiles, links: &[Link]) -> Result<(), String> {
    write_links(&registry(profiles), links)
}

fn source_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn same_source(left: &Path, right: &Path) -> bool {
    if left == right { return true; }
    // Relative certificates and exec paths use the selected config's directory.
    let canonical = |path: &Path| Some((fs::canonicalize(path).ok()?, fs::canonicalize(path.parent()?).ok()?));
    canonical(left).is_some_and(|left| canonical(right).is_some_and(|right| left == right))
}

fn source_labels(saved: &[Link]) -> Vec<String> {
    saved
        .iter()
        .map(|link| {
            let path = &link.path;
            let mut suffix = PathBuf::from(path.file_name().unwrap_or_default());
            for parent in path.ancestors().skip(1) {
                if !saved
                    .iter()
                    .any(|other| other.id != link.id && other.path.ends_with(&suffix))
                {
                    break;
                }
                let Some(part) = parent.file_name() else {
                    return path.display().to_string();
                };
                suffix = Path::new(part).join(suffix);
            }
            suffix.display().to_string()
        })
        .collect()
}

fn validate_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || !std::env::split_paths(path.as_os_str()).eq([path.to_path_buf()]) {
        return Err("请选择有效的 kubeconfig 文件路径。".into());
    }
    let meta = fs::metadata(path).map_err(|_| "所选 kubeconfig 文件无法访问。")?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return Err("请选择不超过 4 MiB 的 kubeconfig 文件。".into());
    }
    Ok(())
}

fn metadata_stamp(path: &Path) -> Option<(u64, Option<std::time::SystemTime>)> {
    fs::metadata(path).ok().map(|meta| (meta.len(), meta.modified().ok()))
}

fn config_filename(name: &str) -> bool {
    !name.starts_with('.') && (name == "config" || name == "kubeconfig"
        || Path::new(name).extension().and_then(|value| value.to_str())
            .is_some_and(|extension| ["yaml", "yml", "json", "kubeconfig"].iter()
                .any(|kind| extension.eq_ignore_ascii_case(kind))))
}

fn folder_exists(path: &Path) -> bool {
    path.is_dir() && fs::canonicalize(path).is_ok_and(|actual| actual == path)
}

fn folder_members(folder: &Link) -> Result<(Vec<Link>, bool), String> {
    if !folder_exists(&folder.path) {
        return Err("无法读取已同步的 kubeconfig 目录。".into());
    }
    let entries = fs::read_dir(&folder.path).map_err(|_| "无法读取已同步的 kubeconfig 目录。")?;
    let mut members = std::collections::BTreeSet::new();
    let mut limited = false;
    let defaults = if folder.id == HOME_FOLDER_ID { default_paths() } else { Vec::new() };
    for entry in entries {
        let entry = entry.map_err(|_| "无法列出已同步目录中的文件。")?;
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) { continue; }
        let filename = entry.file_name();
        if !filename.to_str().is_some_and(config_filename) { continue; }
        if defaults.iter().any(|path| same_source(path, &entry.path())) { continue; }
        members.insert(filename);
        if members.len() > MAX_FOLDER_FILES {
            limited = true;
            members.pop_last();
        }
    }
    let members = members.into_iter().map(|name| Link {
        id: format!("{}@{}", folder.id, URL_SAFE_NO_PAD.encode(name.as_encoded_bytes())),
        path: folder.path.join(name),
    }).collect();
    Ok((members, limited))
}

fn directory_links(folders: &[Link], explicit: &[Link], errors: &mut Vec<String>) -> Vec<Link> {
    let names = source_labels(folders);
    let mut discovered = Vec::new();
    for (folder, name) in folders.iter().zip(names) {
        match folder_members(folder) {
            Ok((members, limited)) => {
                if limited { errors.push(format!("{name} · 只同步名称排序后的前 {MAX_FOLDER_FILES} 个配置文件。")); }
                discovered.extend(members.into_iter().filter(|link| !explicit.iter().any(|item| same_source(&item.path, &link.path))));
            }
            Err(reason) => errors.push(format!("{name} · {reason}")),
        }
    }
    discovered
}

fn new_link(path: PathBuf, prefix: &str) -> Result<Link, String> {
    let file = tempfile::Builder::new().rand_bytes(16).tempfile().map_err(|error| error.to_string())?;
    Ok(Link { id: format!("{prefix}{}", source_name(file.path())), path })
}

pub(super) fn watched_source(id: &str) -> bool {
    id.starts_with(FOLDER_PREFIX)
}

pub(crate) fn config(profiles: &Profiles, id: &str) -> Result<PathBuf, String> {
    let explicit = links(profiles)?;
    let mut link = explicit.iter().find(|link| link.id == id).cloned();
    if link.is_none() && watched_source(id) {
        if let Some((parent, _)) = id.rsplit_once('@') {
            let home = (parent == HOME_FOLDER_ID && home_discovery(profiles)?).then(home_folder).flatten();
            let folders = active_folders(load_links(&folder_registry(profiles))?, home);
            if let Some(folder) = folders.into_iter().find(|folder| folder.id == parent) {
                let (members, _) = folder_members(&folder)?;
                link = members.into_iter().find(|link| link.id == id
                    && !explicit.iter().any(|item| same_source(&item.path, &link.path)));
            }
        }
    }
    let link = link.ok_or("本机 kubeconfig 连接已移除，请重新接入。")?;
    validate_path(&link.path)?;
    if watched_source(id) && !fs::symlink_metadata(&link.path).is_ok_and(|meta| meta.is_file()) {
        return Err("目录中的 kubeconfig 已移除或变为链接。".into());
    }
    Ok(link.path)
}

pub(super) fn default_paths() -> Vec<PathBuf> {
    std::env::var_os("KUBECONFIG")
        .filter(|value| !value.is_empty())
        .map(|value| std::env::split_paths(&value).collect())
        .unwrap_or_else(|| home_kube_dir().into_iter().map(|dir| dir.join("config")).collect())
}

#[tauri::command(async)]
pub fn kube_config_stamp(profiles: State<'_, Profiles>) -> String {
    let mut state = DefaultHasher::new();
    let mut paths = default_paths();
    let registry = registry(&profiles);
    metadata_stamp(&registry).hash(&mut state);
    paths.extend(
        links(&profiles)
            .unwrap_or_default()
            .into_iter()
            .take(MAX_LINKS)
            .map(|link| link.path),
    );
    paths.truncate(128 + MAX_LINKS);
    let discovered = folder_registry(&profiles);
    metadata_stamp(&discovered).hash(&mut state);
    let enabled = home_discovery(&profiles).unwrap_or(false);
    enabled.hash(&mut state);
    let home = enabled.then(home_folder).flatten();
    for folder in active_folders(load_links(&discovered).unwrap_or_default(), home) {
        folder.path.hash(&mut state);
        // A folder with no files can still be removed or become unreadable.
        let members = folder_members(&folder).ok();
        members.as_ref().map(|(_, limited)| limited).hash(&mut state);
        if let Some((members, _)) = members {
            paths.extend(members.into_iter().map(|link| link.path));
        }
    }
    for directory in [profiles.0.clone(), super::cloud::directory(&profiles)] {
        if let Ok(entries) = fs::read_dir(&directory) {
            let mut saved_configs: Vec<_> = entries.flatten().map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|extension| extension == "yaml")).collect();
            saved_configs.sort();
            paths.extend(saved_configs);
        }
    }
    for path in &paths {
        path.hash(&mut state);
        metadata_stamp(path).hash(&mut state);
    }
    // Each saved source can define an independent CA for the same cluster name.
    // shortcut: postpone automatic inspection beyond 64 sources; operations still verify the selected CA.
    for path in paths.into_iter().take(64) {
        super::config_state(&[path], true).ok().map(|(fingerprint, authorities)| {
            let mut authorities: Vec<_> = authorities.into_iter().collect();
            authorities.sort_unstable();
            (fingerprint, authorities)
        }).hash(&mut state);
    }
    format!("{:016x}", state.finish())
}

async fn read_link(link: Link, name: String) -> Result<Vec<Context>, String> {
    validate_path(&link.path).map_err(|error| format!("{name} · {error}"))?;
    if watched_source(&link.id) {
        let candidate = || -> Result<bool, String> {
            let file = fs::File::open(&link.path).map_err(|_| "无法读取文件。")?;
            let mut bytes = Vec::new();
            file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(|_| "无法读取文件。")?;
            if bytes.len() as u64 > MAX_FILE_BYTES { return Err("请选择不超过 4 MiB 的 kubeconfig 文件。".into()); }
            let data: serde_json::Value = serde_saphyr::from_slice(&bytes).map_err(|_| "无法解析配置文件。")?;
            Ok(data["kind"] == "Config" || data["contexts"].is_array() && data["clusters"].is_array())
        };
        if !candidate().map_err(|error| format!("{name} · {error}"))? { return Ok(Vec::new()); }
    }
    let mut rows = contexts(Some(link.path.as_os_str()))
        .await
        .map_err(|_| format!("{name} · 无法读取上下文，请核对 kubeconfig 格式。"))?;
    if rows.is_empty() {
        return Err(format!("{name} · 文件中没有可用的上下文。"));
    }
    for row in &mut rows {
        row.source = Some(name.clone());
        row.source_id = Some(link.id.clone());
    }
    Ok(rows)
}

async fn merge_owners(paths: &[PathBuf]) -> Option<[HashMap<String, &Path>; 3]> {
    let mut owners = std::array::from_fn(|_| HashMap::new());
    let mut fallback_indices = Vec::new();
    for (idx, path) in paths.iter().enumerate() {
        if let Ok(groups) = super::parse_kubeconfig_entry_names(path) {
            for (index, names) in owners.iter_mut().zip(groups) {
                for name in names {
                    index.entry(name).or_insert(path.as_path());
                }
            }
        } else {
            fallback_indices.push(idx);
        }
    }
    if fallback_indices.is_empty() {
        return Some(owners);
    }
    let outputs = futures_util::future::join_all(paths.iter().map(|path| async move {
        super::run_cli("kubectl", &[
            "config", "view", "-o=jsonpath-as-json={.contexts[*].name}{.clusters[*].name}{.users[*].name}",
        ], 1024 * 1024, 5, Some(path.as_os_str())).await
    })).await;
    let mut fallback_owners = std::array::from_fn(|_| HashMap::new());
    for (path, output) in paths.iter().zip(outputs) {
        let output = output.ok()?;
        let mut names = serde_json::Deserializer::from_slice(&output).into_iter::<Vec<String>>();
        for index in &mut fallback_owners {
            for name in names.next()?.ok()? {
                index.entry(name).or_insert(path.as_path());
            }
        }
    }
    Some(fallback_owners)
}

#[tauri::command]
pub async fn kube_contexts(profiles: State<'_, Profiles>, forwards: State<'_, super::pod_tools::Forwards>) -> Result<Inventory, String> {
    let mut inventory = read_inventory(&profiles).await;
    if let Err(error) = forwards.stop_changed_targets(&profiles).await {
        inventory.errors.push(format!("关闭已变更集群的端口转发失败：{error}"));
    }
    Ok(inventory)
}

#[tauri::command]
pub async fn kube_set_home_config_discovery(enabled: bool, profiles: State<'_, Profiles>, forwards: State<'_, super::pod_tools::Forwards>) -> Result<Inventory, String> {
    set_home_discovery(&profiles, enabled)?;
    kube_contexts(profiles, forwards).await
}

pub(crate) async fn read_inventory(profiles: &Profiles) -> Inventory {
    let mut inventory = Inventory {
        contexts: Vec::new(),
        files: Vec::new(),
        folders: Vec::new(),
        home_discovery: false,
        errors: Vec::new(),
    };
    let mut saved = match links(profiles) {
        Ok(saved) => saved,
        Err(error) => {
            inventory.errors.push(error);
            Vec::new()
        }
    };
    saved.truncate(MAX_LINKS);
    let explicit_labels = source_labels(&saved);
    inventory.files = saved.iter().zip(explicit_labels).map(|(link, name)| LinkedFile { id: link.id.clone(), name }).collect();
    let folders = load_links(&folder_registry(profiles)).unwrap_or_else(|reason| {
        inventory.errors.push(reason);
        Vec::new()
    });
    inventory.folders = folders.iter().zip(source_labels(&folders))
        .map(|(folder, name)| LinkedFile { id: folder.id.clone(), name }).collect();
    inventory.home_discovery = home_discovery(profiles).unwrap_or_else(|error| {
        inventory.errors.push(error);
        false
    });
    let home = inventory.home_discovery.then(home_folder).flatten();
    let discovered = directory_links(&active_folders(folders, home), &saved, &mut inventory.errors);
    saved.extend(discovered);
    let labels = source_labels(&saved);
    let mut paths = default_paths();
    let mut seen = HashSet::new();
    paths.retain(|path| !path.as_os_str().is_empty() && seen.insert(path.clone()));
    let shared: HashMap<_, _> = paths.iter().filter_map(|path| {
        saved.iter().find(|link| same_source(path, &link.path))
            .map(|link| (path.clone(), link.id.clone()))
    }).collect();
    let (default, linked, owners) = tokio::join!(contexts(None), async {
        stream::iter(saved.into_iter().zip(labels).map(|(link, name)| read_link(link, name)))
            .buffered(8).collect::<Vec<_>>().await
    }, async {
        // shortcut: keep both entries for unusually large merges to bound subprocess fan-out.
        if shared.is_empty() || paths.len() <= 1 || paths.len() > MAX_LINKS {
            return None;
        }
        merge_owners(&paths).await
    });
    for result in std::iter::once(default).chain(linked) {
        match result {
            Ok(rows) => inventory.contexts.extend(rows),
            Err(error) => inventory.errors.push(error),
        }
    }
    let linked: HashSet<_> = inventory.contexts.iter()
        .filter_map(|row| row.source_id.as_ref()
            .map(|id| (id.clone(), row.name.clone(), row.namespace.clone(), row.connection_id.clone())))
        .collect();
    for row in inventory.contexts.iter_mut().filter(|row| row.source_id.is_none()) {
        let source = if let [path] = paths.as_slice() {
            Some(path.as_path())
        } else {
            owners.as_ref().and_then(|[contexts, clusters, users]| {
                let path = contexts.get(&row.name)?;
                (clusters.get(&row.cluster_name) == Some(path)
                    && (row.user_name.is_empty() || users.get(&row.user_name) == Some(path)))
                    .then_some(*path)
            })
        };
        if let Some(id) = source.and_then(|path| shared.get(path)) {
            if linked.contains(&(id.clone(), row.name.clone(), row.namespace.clone(), row.connection_id.clone())) {
                row.duplicate_of = Some(id.clone());
            }
        }
    }
    inventory
        .contexts
        .sort_by(|a, b| a.name.cmp(&b.name).then(a.source.cmp(&b.source)));
    inventory
}

#[tauri::command]
pub async fn kube_link_config(
    window: WebviewWindow,
    profiles: State<'_, Profiles>,
) -> Result<LinkResult, String> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .set_title("选择可信的 kubeconfig 文件（可多选）");
    if let Some(directory) = default_paths()
        .first()
        .and_then(|path| path.parent())
        .filter(|path| path.is_dir())
    {
        dialog = dialog.set_directory(directory);
    }
    let Some(files) = dialog.pick_files().await else {
        return Ok(LinkResult::default());
    };
    let paths = files.into_iter().map(|file| file.path().to_path_buf()).collect();
    link_paths(&profiles, paths).await
}

fn sanitize_k3s_slug(input: &str) -> String {
    let slug: String = input
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() { "cluster".into() } else { slug.chars().take(48).collect() }
}

#[allow(non_snake_case)]
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_import_ssh_k3s(
    mgr: State<'_, crate::pty::SessionManager>,
    tunnels: State<'_, crate::tunnels::TunnelManager>,
    profiles: State<'_, Profiles>,
    sid: String,
    host: String,
    label: Option<String>,
    useSudo: Option<bool>,
    useTunnel: Option<bool>,
    expectedSourceId: Option<String>,
) -> Result<LinkResult, String> {
    let use_sudo = useSudo.unwrap_or(false);
    let use_tunnel = useTunnel.unwrap_or(false);
    let slug = sanitize_k3s_slug(
        label
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&host),
    );
    let cluster_name = format!("k3s-{slug}");
    let dir = profiles.0.with_file_name("k3s-kubeconfigs");
    let dest = dir.join(format!("{cluster_name}.yaml"));
    let validate_source = || -> Result<(), String> {
        let Some(id) = expectedSourceId.as_deref() else {
            return Ok(());
        };
        if !links(&profiles)?
            .iter()
            .any(|link| link.id == id && link.path == dest)
        {
            return Err(
                "k3s 配置来源已变更，请重新导入 / The k3s source has changed. Import it again."
                    .into(),
            );
        }
        Ok(())
    };
    validate_source()?;
    let cmd = if use_sudo {
        "sudo -n cat /etc/rancher/k3s/k3s.yaml"
    } else {
        "if [ -r /etc/rancher/k3s/k3s.yaml ]; then cat /etc/rancher/k3s/k3s.yaml; elif [ -r \"$HOME/.kube/config\" ]; then cat \"$HOME/.kube/config\"; else echo '__K3S_NO_READABLE_CONFIG__' >&2; exit 2; fi"
    };
    static NEXT_IMPORT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let exec_id = format!(
        "k3s-import-{}",
        NEXT_IMPORT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let connection = use_tunnel
        .then(|| mgr.ssh_binding(&sid).map(|(handle, _)| handle))
        .transpose()?;
    let res = mgr.exec(&sid, cmd, 15, &exec_id).await?;
    if res.code != Some(0) {
        let err = res.output.trim();
        if err.contains("__K3S_NO_READABLE_CONFIG__")
            || err.to_lowercase().contains("permission denied")
        {
            return Err("无法直接读取 /etc/rancher/k3s/k3s.yaml（权限不足或文件不存在）。如该账号支持免密 sudo，请勾选「使用 sudo」后重试。".into());
        }
        return Err(format!(
            "读取远端 k3s 配置失败：{}",
            err.chars().take(240).collect::<String>()
        ));
    }
    let config = k3s::K3sConfig::parse(&res.output, &cluster_name)?;
    let mut forwards = K3S_FORWARDS.lock().await;
    validate_source()?;
    let live = tunnels.list()?;
    forwards.retain(|_, entry| live.iter().any(|t| t.id == entry.id));
    let previous = forwards.get(&dest).cloned();
    let mut created = false;
    let (rewritten, tunnel_port, tunnel_id) = if let Some(handle) = &connection {
        if handle.is_closed() || !std::sync::Arc::ptr_eq(handle, &mgr.ssh_binding(&sid)?.0) {
            return Err(
                "SSH 会话已变化，请重试 / The SSH connection changed. Retry the operation.".into(),
            );
        }
        let remote_port = config.remote_port();
        let preferred = if expectedSourceId.is_some() && validate_path(&dest).is_ok() {
            fs::read_to_string(&dest)
                .ok()
                .and_then(|raw| k3s::K3sConfig::parse(&raw, &cluster_name).ok())
                .and_then(|saved| saved.local_forward_port())
                .unwrap_or(0)
        } else {
            0
        };
        let label = format!("k3s · {cluster_name}");
        let tun = if let Some(active) = live.iter().find(|t| {
            previous.as_ref().is_some_and(|old| {
                t.id == old.id && old.connection.ptr_eq(&std::sync::Arc::downgrade(handle))
            }) && t.sid == sid
                && t.remote_port == remote_port
        }) {
            active.clone()
        } else {
            let result = tunnels
                .start_local_forward_with_handle(
                    &sid,
                    &label,
                    handle.clone(),
                    preferred,
                    "127.0.0.1",
                    remote_port,
                )
                .await;
            let tun = match result {
                Err(_) if preferred != 0 => {
                    tunnels
                        .start_local_forward_with_handle(
                            &sid,
                            &label,
                            handle.clone(),
                            0,
                            "127.0.0.1",
                            remote_port,
                        )
                        .await?
                }
                other => other?,
            };
            created = true;
            tun
        };
        match config.for_target("127.0.0.1", Some(tun.local_port)) {
            Ok(yaml) => (yaml, Some(tun.local_port), Some(tun.id)),
            Err(e) => {
                if created {
                    let _ = tunnels.stop(&tun.id);
                }
                return Err(e);
            }
        }
    } else {
        (config.for_target(&host, None)?, None, None)
    };
    if let Err(e) = fs::create_dir_all(&dir) {
        if let Some(tid) = tunnel_id.as_deref().filter(|_| created) {
            let _ = tunnels.stop(tid);
        }
        return Err(e.to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    let write_res = (|| -> Result<(), String> {
        let _guard = LINK_EDIT.lock().map_err(|e| e.to_string())?;
        validate_source()?;
        let mut file = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
        file.write_all(rewritten.as_bytes())
            .and_then(|_| file.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        file.persist(&dest).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = write_res {
        if let Some(tid) = tunnel_id.as_deref().filter(|_| created) {
            let _ = tunnels.stop(tid);
        }
        return Err(format!("保存 k3s kubeconfig 失败：{e}"));
    }
    // Reconnect only to the registered source. An unlink racing this request must win.
    let registration = if let Some(id) = expectedSourceId {
        Ok(LinkResult {
            accepted: 1,
            source_id: Some(id),
            ..Default::default()
        })
    } else {
        link_paths(&profiles, vec![dest.clone()]).await
    };
    let mut linked = match registration {
        Ok(linked) => linked,
        Err(e) => {
            if let Some(id) = tunnel_id.as_deref().filter(|_| created) {
                let _ = tunnels.stop(id);
            }
            return Err(e);
        }
    };
    if linked.accepted > 0 {
        linked.tunnel_port = tunnel_port;
        if let Some(old) = previous
            .as_ref()
            .map(|old| old.id.as_str())
            .filter(|old| Some(*old) != tunnel_id.as_deref())
        {
            let _ = tunnels.stop(old);
        }
        if let (Some(id), Some(handle)) = (tunnel_id, connection) {
            forwards.insert(
                dest,
                K3sForward {
                    id,
                    connection: std::sync::Arc::downgrade(&handle),
                },
            );
        } else {
            forwards.remove(&dest);
        }
    } else if let Some(id) = tunnel_id.as_deref().filter(|_| created) {
        let _ = tunnels.stop(id);
    }
    Ok(linked)
}

/// Persists a validated kubeconfig YAML into a Conch-managed app-data subdirectory
/// with restrictive permissions (`0700` dir / `0600` file) and registers it in the local catalog.
pub(crate) async fn save_and_link_managed_kubeconfig(
    profiles: &Profiles,
    subdir: &str,
    filename: &str,
    yaml: &str,
) -> Result<LinkResult, String> {
    if subdir.is_empty()
        || filename.is_empty()
        || !subdir
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        || !filename
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        || filename.contains("..")
    {
        return Err("无效的托管 kubeconfig 文件名。".into());
    }
    let dir = profiles.0.with_file_name(subdir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    let dest = dir.join(filename);
    {
        let _guard = LINK_EDIT.lock().map_err(|e| e.to_string())?;
        let mut file = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.as_file().set_permissions(fs::Permissions::from_mode(0o600));
        }
        file.write_all(yaml.as_bytes())
            .and_then(|_| file.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        file.persist(&dest).map_err(|e| e.to_string())?;
    }
    link_paths(profiles, vec![dest]).await
}

#[tauri::command]
pub async fn kube_link_config_folder(window: WebviewWindow, profiles: State<'_, Profiles>) -> Result<LinkResult, String> {
    let mut dialog = rfd::AsyncFileDialog::new().set_parent(&window)
        .set_title("选择可信的 kubeconfig 同步目录");
    if let Some(directory) = default_paths().first().and_then(|path| path.parent()).filter(|path| path.is_dir()) {
        dialog = dialog.set_directory(directory);
    }
    let Some(folder) = dialog.pick_folder().await else { return Ok(LinkResult::default()); };
    link_folder(&profiles, folder.path())
}

pub(crate) fn link_folder(profiles: &Profiles, path: &Path) -> Result<LinkResult, String> {
    let path = fs::canonicalize(path).map_err(|_| "无法读取所选目录。")?;
    if !folder_exists(&path) || !std::env::split_paths(path.as_os_str()).eq([path.clone()]) {
        return Err("请选择可读取的 kubeconfig 目录。".into());
    }
    let folder = new_link(path, FOLDER_PREFIX)?;
    folder_members(&folder)?;
    let _guard = LINK_EDIT.lock().map_err(|error| error.to_string())?;
    let registry = folder_registry(profiles);
    let mut saved = load_links(&registry)?;
    if home_discovery(profiles).unwrap_or(false) && home_folder().is_some_and(|home| folder.path == home.path) {
        return Ok(LinkResult { accepted: 1, ..LinkResult::default() });
    }
    if !saved.iter().any(|item| item.path == folder.path) {
        if saved.len() >= MAX_FOLDERS { return Err(format!("最多同步 {MAX_FOLDERS} 个目录，请先移除一个。")); }
        saved.push(folder);
        write_links(&registry, &saved)?;
    }
    Ok(LinkResult { accepted: 1, ..LinkResult::default() })
}

#[tauri::command]
pub async fn kube_unlink_config_folder(profile: String, profiles: State<'_, Profiles>, forwards: State<'_, super::pod_tools::Forwards>) -> Result<(), String> {
    unlink_folder(&profiles, &profile)?;
    forwards.stop_changed_targets(&profiles).await
}

fn unlink_folder(profiles: &Profiles, id: &str) -> Result<(), String> {
    let _guard = LINK_EDIT.lock().map_err(|error| error.to_string())?;
    let registry = folder_registry(profiles);
    let mut saved = load_links(&registry)?;
    let previous = saved.len();
    saved.retain(|folder| folder.id != id);
    if saved.len() != previous { write_links(&registry, &saved)?; }
    Ok(())
}

async fn link_paths(profiles: &Profiles, mut paths: Vec<PathBuf>) -> Result<LinkResult, String> {
    if paths.len() > MAX_LINKS {
        return Err(format!("每次最多选择 {MAX_LINKS} 个 kubeconfig 文件。"));
    }
    paths.sort();
    paths.dedup();
    let mut result = LinkResult::default();
    let mut candidates = Vec::new();
    for path in paths {
        let name = source_name(&path);
        match new_link(path, "local@") {
            Ok(link) => candidates.push(link),
            Err(error) => {
                result.errors.push(format!(
                    "{name} · 无法创建连接标识：{error}",
                ));
            }
        }
    }
    let names = source_labels(&candidates);
    let validated = futures_util::future::join_all(
        candidates.into_iter().zip(names).map(|(link, name)| async move {
            let check = read_link(link.clone(), name.clone()).await;
            (link, name, check)
        }),
    ).await;
    let _guard = LINK_EDIT.lock().map_err(|e| e.to_string())?;
    let mut saved = links(profiles)?;
    let initial_count = saved.len();
    let single_file = validated.len() == 1;
    for (link, name, check) in validated {
        if let Err(error) = check {
            result.errors.push(error);
        } else if let Some(existing) = saved.iter().find(|item| same_source(&item.path, &link.path)) {
            if single_file { result.source_id = Some(existing.id.clone()); }
            result.accepted += 1;
        } else if saved.len() >= MAX_LINKS {
            result.errors.push(format!(
                "{name} · 已接入 {MAX_LINKS} 个文件，请先移除一个。"
            ));
        } else {
            if single_file { result.source_id = Some(link.id.clone()); }
            saved.push(link);
            result.accepted += 1;
        }
    }
    if saved.len() != initial_count {
        // Preserve the selected path so relative certificate and key references still resolve.
        save(profiles, &saved)?;
    }
    Ok(result)
}

#[tauri::command]
pub async fn kube_unlink_config(
    profile: String,
    profiles: State<'_, Profiles>,
    forwards: State<'_, super::pod_tools::Forwards>,
) -> Result<(), String> {
    forwards
        .remove_source(&profile, || {
            let _guard = LINK_EDIT.lock().map_err(|e| e.to_string())?;
            let mut saved = links(&profiles)?;
            saved.retain(|link| link.id != profile);
            save(&profiles, &saved)
        })
        .await
}
