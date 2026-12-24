use super::{
    cloud, context_name, label, local, run_cli, text, Context,
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::OsStr,
    hash::{Hash, Hasher},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

pub(super) const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;
pub(super) const MAX_CA_BYTES: u64 = 1024 * 1024;
// Read the actual CA and selected identity fields, keeping credential values out of the output.
pub(super) const CONFIG_CONTEXT_JSON: &str = concat!("-o=jsonpath-as-json={.clusters}{.contexts}{range .users[*]}{.name}",
    "{.user.as}{.user.as-uid}{.user.as-groups}{.user.as-user-extra}{.user.username}{end}");
// Cache successful checks for exact config contents and connection identity within this process.
pub(super) static VERIFIED_CONFIGS: Mutex<VecDeque<(u64, String, String)>> = Mutex::new(VecDeque::new());
pub(super) type ConfigUserFields = HashMap<String, [Value; 5]>;

pub(super) async fn contexts(config: Option<&OsStr>) -> Result<Vec<Context>, String> {
    let paths = config.map_or_else(local::default_paths, |path| vec![PathBuf::from(path)]);
    let (_, authorities) = config_state(&paths, config.is_none())?;
    let (cfg, identities) = match parse_kubeconfig_files_pure_rust(&paths, config.is_none(), None) {
        Ok(parsed) => parsed,
        Err(_) => context_config(&run_cli(
            "kubectl",
            &["config", "view", "--raw", CONFIG_CONTEXT_JSON],
            4 * 1024 * 1024,
            15,
            config,
        ).await?)?,
    };
    Ok(config_contexts(&cfg, &authorities, &identities))
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
    #[cfg(unix)]
    ino: u64,
}

fn stamp_from_meta(meta: &std::fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileStamp {
            len: meta.len(),
            modified: meta.modified().ok(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
            ino: meta.ino(),
        }
    }
    #[cfg(not(unix))]
    {
        FileStamp {
            len: meta.len(),
            modified: meta.modified().ok(),
        }
    }
}

fn read_file_stamp(path: &Path, allow_missing: bool) -> Result<Option<FileStamp>, String> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(stamp_from_meta(&meta))),
        Ok(_) => Err("kubeconfig 无法读取或超过变更预检的大小上限。".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound && allow_missing => Ok(None),
        Err(_) => Err("无法重新读取 kubeconfig。".into()),
    }
}

fn read_optional_ca_stamp(path: &Path) -> Option<FileStamp> {
    std::fs::metadata(path)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|meta| stamp_from_meta(&meta))
}

struct CachedConfigState {
    file_stamps: Vec<(PathBuf, Option<FileStamp>)>,
    ca_stamps: Vec<(PathBuf, Option<FileStamp>)>,
    fingerprint: u64,
    authorities: HashMap<String, u64>,
}

type ConfigStateCacheKey = (Vec<PathBuf>, bool);
type ConfigStateCacheMap = HashMap<ConfigStateCacheKey, CachedConfigState>;

static CONFIG_STATE_CACHE: OnceLock<Mutex<ConfigStateCacheMap>> = OnceLock::new();

fn config_state_cache() -> &'static Mutex<ConfigStateCacheMap> {
    CONFIG_STATE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn parse_kubeconfig_files_pure_rust(
    paths: &[PathBuf],
    allow_missing: bool,
    filter_context: Option<&str>,
) -> Result<(Value, ConfigUserFields), String> {
    let mut clusters: Vec<Value> = Vec::new();
    let mut contexts_list: Vec<Value> = Vec::new();
    let mut identities: ConfigUserFields = HashMap::new();
    let mut seen_clusters: HashSet<String> = HashSet::new();
    let mut seen_contexts: HashSet<String> = HashSet::new();
    let mut seen_users: HashSet<String> = HashSet::new();
    let mut total: u64 = 0;

    for path in paths.iter().filter(|p| !p.as_os_str().is_empty()) {
        let meta = match std::fs::metadata(path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound && allow_missing => continue,
            Err(err) => return Err(format!("无法读取 kubeconfig：{err}")),
        };
        if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES.saturating_sub(total) {
            return Err("kubeconfig 超过大小上限。".into());
        }
        let file = std::fs::File::open(path).map_err(|e| format!("无法打开 kubeconfig：{e}"))?;
        let mut bytes = Vec::new();
        file.take(MAX_CONFIG_BYTES - total + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("无法读取 kubeconfig：{e}"))?;
        total += bytes.len() as u64;
        if total > MAX_CONFIG_BYTES {
            return Err("kubeconfig 超过大小上限。".into());
        }
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let parsed: Value = serde_saphyr::from_slice(&bytes)
            .map_err(|e| format!("纯 Rust 解析 kubeconfig 失败：{e}"))?;
        if parsed.is_null() {
            continue;
        }
        if !parsed.is_object() {
            return Err("kubeconfig 根节点不是对象。".into());
        }
        if let Some(arr) = parsed.get("clusters").and_then(Value::as_array) {
            for row in arr {
                let name = text(&row["name"]);
                if !name.is_empty() && seen_clusters.insert(name.to_owned()) {
                    clusters.push(row.clone());
                }
            }
        }
        if let Some(arr) = parsed.get("contexts").and_then(Value::as_array) {
            for row in arr {
                let name = text(&row["name"]);
                if !name.is_empty() && seen_contexts.insert(name.to_owned()) {
                    contexts_list.push(row.clone());
                }
            }
        }
        if let Some(arr) = parsed.get("users").and_then(Value::as_array) {
            for row in arr {
                let name = text(&row["name"]);
                if !name.is_empty() && seen_users.insert(name.to_owned()) {
                    let user = &row["user"];
                    let fields: [Value; 5] = [
                        user.get("as").cloned().unwrap_or(Value::Null),
                        user.get("as-uid").cloned().unwrap_or(Value::Null),
                        user.get("as-groups").cloned().unwrap_or(Value::Null),
                        user.get("as-user-extra").cloned().unwrap_or(Value::Null),
                        user.get("username").cloned().unwrap_or(Value::Null),
                    ];
                    if fields.iter().any(|field| !field.is_null()) {
                        identities.insert(name.to_owned(), fields);
                    }
                }
            }
        }
    }

    if let Some(target_ctx) = filter_context {
        let matched = contexts_list
            .into_iter()
            .find(|row| text(&row["name"]) == target_ctx);
        match matched {
            Some(ctx_row) => {
                let cluster_name = text(&ctx_row["context"]["cluster"]).to_owned();
                let user_name = text(&ctx_row["context"]["user"]).to_owned();
                clusters.retain(|row| text(&row["name"]) == cluster_name);
                identities.retain(|name, _| name == &user_name);
                contexts_list = vec![ctx_row];
            }
            None => {
                clusters.clear();
                contexts_list = Vec::new();
                identities.clear();
            }
        }
    }

    Ok((
        serde_json::json!({ "clusters": clusters, "contexts": contexts_list }),
        identities,
    ))
}

pub(super) fn parse_kubeconfig_entry_names(path: &Path) -> Result<[Vec<String>; 3], String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
        return Err("kubeconfig 文件无效或超过上限。".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let parsed: Value = serde_saphyr::from_slice(&bytes).map_err(|e| e.to_string())?;
    if !parsed.is_object() {
        return Err("kubeconfig 格式无效。".into());
    }
    let collect = |key: &str| -> Vec<String> {
        parsed
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|row| row["name"].as_str().filter(|s| !s.is_empty()).map(str::to_owned))
            .collect()
    };
    Ok([collect("contexts"), collect("clusters"), collect("users")])
}

pub(super) fn parse_single_kubeconfig_minified(path: &Path) -> Result<Value, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
        return Err("kubeconfig 文件无效或超过上限。".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut value: Value = serde_saphyr::from_slice(&bytes).map_err(|e| e.to_string())?;
    if !value.is_object() {
        return Err("kubeconfig 格式无效。".into());
    }
    let current = text(&value["current-context"]).to_owned();
    if !current.is_empty() {
        if let Some(ctx_row) = value["contexts"]
            .as_array()
            .and_then(|arr| arr.iter().find(|r| text(&r["name"]) == current))
            .cloned()
        {
            let cluster_name = text(&ctx_row["context"]["cluster"]).to_owned();
            let user_name = text(&ctx_row["context"]["user"]).to_owned();
            let clusters: Vec<Value> = value["clusters"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| text(&r["name"]) == cluster_name)
                .cloned()
                .collect();
            let users: Vec<Value> = value["users"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| text(&r["name"]) == user_name)
                .cloned()
                .collect();
            value["contexts"] = Value::Array(vec![ctx_row]);
            value["clusters"] = Value::Array(clusters);
            value["users"] = Value::Array(users);
        }
    }
    Ok(value)
}

pub(super) fn context_config(bytes: &[u8]) -> Result<(Value, ConfigUserFields), String> {
    let error = || "kubectl 返回了无效的 kubeconfig 身份数据。".to_string();
    // Each selected JSONPath expression returns one array. Missing user fields are empty arrays.
    let mut values = serde_json::Deserializer::from_slice(bytes).into_iter::<Vec<Value>>();
    let mut next = || {
        values.next().transpose()
            .map(|items| items.map(|items| items.into_iter().next().unwrap_or_default()))
            .map_err(|_| error())
    };
    let clusters = next()?.ok_or_else(error)?;
    let contexts = next()?.ok_or_else(error)?;
    let mut identities = HashMap::new();
    while let Some(name) = next()? {
        let name = name.as_str().ok_or_else(error)?.to_owned();
        let mut fields = std::array::from_fn(|_| Value::Null);
        for field in &mut fields { *field = next()?.ok_or_else(error)?; }
        if fields.iter().any(|field| !field.is_null()) { identities.insert(name, fields); }
    }
    Ok((serde_json::json!({"clusters": clusters, "contexts": contexts}), identities))
}

pub(super) async fn saved_connection_id(config: &std::path::Path, id: &str) -> Option<String> {
    contexts(Some(config.as_os_str())).await.ok()?.into_iter()
        .find(|row| row.name == id).map(|row| row.connection_id)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ClusterFiles {
    clusters: Option<Vec<ClusterFile>>,
}

#[derive(Deserialize)]
struct ClusterFile {
    #[serde(default)]
    name: String,
    #[serde(default)]
    cluster: Option<CertificateFile>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct CertificateFile {
    certificate_authority: Option<PathBuf>,
    certificate_authority_data: Option<String>,
}

pub(super) struct ConfigSnapshot {
    pub(super) directory: tempfile::TempDir,
    pub(super) paths: std::ffi::OsString,
}

pub(super) struct SnapshotRoot {
    pub(super) path: PathBuf,
    lease: std::fs::File,
}

static SNAPSHOT_ROOT: OnceLock<Result<SnapshotRoot, String>> = OnceLock::new();
const SNAPSHOT_PREFIX: &str = "command-";

impl SnapshotRoot {
    pub(super) fn acquire(cache: &Path) -> Result<Self, String> {
        let path = cache.join("kube-command-config-v1");
        if std::fs::symlink_metadata(&path).is_ok_and(|entry| !entry.is_dir()) {
            return Err("Kubernetes 快照目录无效。".into());
        }
        crate::updater::private_dir(&path).map_err(|_| "无法建立私有 Kubernetes 快照目录。")?;
        let lease = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .open(path.join("lease")).map_err(|_| "无法打开 Kubernetes 快照锁。")?;
        let since = std::time::Instant::now();
        loop {
            match lease.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if since.elapsed() < Duration::from_millis(500) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(std::fs::TryLockError::Error(error)) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err("Kubernetes 快照目录正在使用。".into()),
            }
        }
        for entry in std::fs::read_dir(&path).map_err(|_| "无法检查残留的 Kubernetes 快照。")? {
            let entry = entry.map_err(|_| "无法检查残留的 Kubernetes 快照。")?;
            if entry.file_name().to_string_lossy().starts_with(SNAPSHOT_PREFIX)
                && entry.file_type().is_ok_and(|entry| entry.is_dir()) {
                std::fs::remove_dir_all(entry.path()).map_err(|_| "无法清理残留的 Kubernetes 快照。")?;
            }
        }
        Ok(Self { path, lease })
    }
}

impl Drop for SnapshotRoot {
    fn drop(&mut self) {
        let _ = self.lease.unlock();
    }
}

pub(crate) fn prepare_snapshot_root(cache: Result<PathBuf, String>) -> Result<(), String> {
    SNAPSHOT_ROOT.get_or_init(|| cache.and_then(|path| SnapshotRoot::acquire(&path)))
        .as_ref().map(|_| ()).map_err(Clone::clone)
}

pub(super) fn snapshot_dir(root: Option<&SnapshotRoot>) -> Result<tempfile::TempDir, String> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(SNAPSHOT_PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    root.map_or_else(|| builder.tempdir(), |root| builder.tempdir_in(&root.path))
        .map_err(|_| "无法建立 Kubernetes 配置快照。".into())
}

pub(super) struct ConfigContents {
    pub(super) files: Vec<(PathBuf, Vec<u8>)>,
    pub(super) certificates: HashMap<PathBuf, Vec<u8>>,
}

impl ConfigContents {
    pub(super) fn materialize(self, profile: Option<&str>) -> Result<ConfigSnapshot, String> {
        let root = SNAPSHOT_ROOT.get().map(|root| root.as_ref()).transpose().map_err(Clone::clone)?;
        let directory = snapshot_dir(root)?;
        let mut paths = Vec::new();
        let mut certificates = HashMap::new();
        for (index, (source, bytes)) in self.files.into_iter().enumerate() {
            let parent = source.parent().unwrap_or_else(|| Path::new(""));
            let parent = std::path::absolute(if parent.as_os_str().is_empty() { Path::new(".") } else { parent })
                .map_err(|_| "无法解析 kubeconfig 目录。")?;
            let mut config: Value = serde_saphyr::from_slice(&bytes).map_err(|_| "无法解析 kubeconfig 快照。")?;
            if let Some(id) = profile.filter(|id| id.starts_with("cloud@eks@")) {
                // Existing AWS CLI configs only store AWS_PROFILE in the exec environment.
                cloud::pin_eks_auth(&mut config, id)?;
            }
            if let Some(clusters) = config.get_mut("clusters").and_then(Value::as_array_mut) {
                for cluster in clusters {
                    let value = &mut cluster["cluster"];
                    if let Some(ca) = external_certificate(value) {
                        let path = parent.join(ca);
                        if let (std::collections::hash_map::Entry::Vacant(entry), Some(contents)) =
                            (certificates.entry(path.clone()), self.certificates.get(&path))
                        {
                            let mut file = tempfile::NamedTempFile::new_in(directory.path())
                                .map_err(|_| "无法建立 Kubernetes 证书快照。")?;
                            file.write_all(contents).map_err(|_| "无法写入 Kubernetes 证书快照。")?;
                            let (_, name) = file.keep().map_err(|_| "无法保存 Kubernetes 证书快照。")?;
                            entry.insert(name);
                        }
                        let pinned = certificates.get(&path).unwrap_or(&path);
                        value["certificate-authority"] = pinned.to_str().ok_or("证书路径不是有效的 UTF-8。")?.into();
                    }
                }
            }
            if let Some(users) = config.get_mut("users").and_then(Value::as_array_mut) {
                for row in users {
                    let user = &mut row["user"];
                    for field in ["client-certificate", "client-key", "tokenFile"] {
                        if let Some(value) = user.get_mut(field) { resolve_config_path(value, &parent)?; }
                    }
                    if let Some(exec) = user.get_mut("exec").filter(|exec| exec.is_object()) {
                        if exec["command"].as_str().is_some_and(|command| command.contains('/') || cfg!(windows) && command.contains('\\')) {
                            resolve_config_path(&mut exec["command"], &parent)?;
                        }
                    }
                }
            }
            let file = directory.path().join(format!("{index}.json"));
            let mut output = tempfile::NamedTempFile::new_in(directory.path())
                .map_err(|_| "无法建立 Kubernetes 配置快照。")?;
            serde_json::to_writer(&mut output, &config).map_err(|_| "无法写入 Kubernetes 配置快照。")?;
            output.persist(&file).map_err(|_| "无法保存 Kubernetes 配置快照。")?;
            paths.push(file);
        }
        let paths = std::env::join_paths(paths).map_err(|_| "无法组合 Kubernetes 配置快照。")?;
        if paths.is_empty() { return Err("无法读取 kubeconfig 来建立配置快照。".into()); }
        Ok(ConfigSnapshot { directory, paths })
    }
}

fn resolve_config_path(value: &mut Value, parent: &Path) -> Result<(), String> {
    if let Some(path) = value.as_str().filter(|path| !path.is_empty()) {
        *value = parent.join(path).to_str().ok_or("认证路径不是有效的 UTF-8。")?.into();
    }
    Ok(())
}

pub(super) fn config_state(paths: &[PathBuf], allow_missing: bool) -> Result<(u64, HashMap<String, u64>), String> {
    let clean_paths: Vec<PathBuf> = paths
        .iter()
        .filter(|path| !path.as_os_str().is_empty())
        .cloned()
        .collect();
    let mut current_stamps = Vec::with_capacity(clean_paths.len());
    for path in &clean_paths {
        current_stamps.push((path.clone(), read_file_stamp(path, allow_missing)?));
    }
    let cache_key = (clean_paths.clone(), allow_missing);
    if let Ok(guard) = config_state_cache().lock() {
        if let Some(entry) = guard.get(&cache_key) {
            if entry.file_stamps == current_stamps
                && entry
                    .ca_stamps
                    .iter()
                    .all(|(ca_path, expected)| read_optional_ca_stamp(ca_path) == *expected)
            {
                return Ok((entry.fingerprint, entry.authorities.clone()));
            }
        }
    }
    let mut ca_paths = Vec::new();
    let (fingerprint, authorities) =
        inspect_config_inner(&clean_paths, allow_missing, None, Some(&mut ca_paths))?;
    let ca_stamps = ca_paths
        .into_iter()
        .map(|ca_path| {
            let stamp = read_optional_ca_stamp(&ca_path);
            (ca_path, stamp)
        })
        .collect();
    if let Ok(mut guard) = config_state_cache().lock() {
        if guard.len() >= 64 {
            guard.clear();
        }
        guard.insert(
            cache_key,
            CachedConfigState {
                file_stamps: current_stamps,
                ca_stamps,
                fingerprint,
                authorities: authorities.clone(),
            },
        );
    }
    Ok((fingerprint, authorities))
}

pub(super) fn inspect_config(
    paths: &[PathBuf],
    allow_missing: bool,
    snapshot: Option<&mut ConfigContents>,
) -> Result<(u64, HashMap<String, u64>), String> {
    inspect_config_inner(paths, allow_missing, snapshot, None)
}

fn inspect_config_inner(
    paths: &[PathBuf],
    allow_missing: bool,
    mut snapshot: Option<&mut ConfigContents>,
    mut observed_ca_paths: Option<&mut Vec<PathBuf>>,
) -> Result<(u64, HashMap<String, u64>), String> {
    let mut digest = std::collections::hash_map::DefaultHasher::new();
    let mut authorities = HashMap::new();
    let mut certificates = HashMap::new();
    let mut cluster_names = HashSet::new();
    let mut total = 0;
    let mut remaining_ca_bytes = MAX_CONFIG_BYTES;
    for path in paths.iter().filter(|path| !path.as_os_str().is_empty()) {
        path.hash(&mut digest);
        let meta = match std::fs::metadata(path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound && allow_missing => {
                false.hash(&mut digest);
                continue;
            }
            Err(_) => return Err("无法重新读取 kubeconfig。".into()),
        };
        if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES.saturating_sub(total) {
            return Err("kubeconfig 无法读取或超过变更预检的大小上限。".into());
        }
        let file = std::fs::File::open(path).map_err(|_| "无法重新读取 kubeconfig。")?;
        true.hash(&mut digest);
        let mut bytes = Vec::new();
        file.take(MAX_CONFIG_BYTES - total + 1).read_to_end(&mut bytes)
            .map_err(|_| "无法读取 kubeconfig。")?;
        total += bytes.len() as u64;
        if total > MAX_CONFIG_BYTES {
            return Err("kubeconfig 超过变更预检的大小上限。".into());
        }
        bytes.hash(&mut digest);
        if let Ok(config) = serde_saphyr::from_slice::<ClusterFiles>(&bytes) {
            for entry in config.clusters.into_iter().flatten() {
                if !cluster_names.insert(entry.name.clone()) { continue; }
                let ca = entry.cluster.and_then(|cluster| {
                    cluster.certificate_authority.filter(|ca| !ca.as_os_str().is_empty()
                        && cluster.certificate_authority_data.as_deref().unwrap_or("").is_empty())
                });
                let authority = ca.and_then(|ca| {
                    let resolved = std::path::absolute(path.parent().unwrap_or_else(|| Path::new("")).join(ca)).ok()?;
                    if let Some(list) = observed_ca_paths.as_mut() {
                        if !list.contains(&resolved) {
                            list.push(resolved.clone());
                        }
                    }
                    *certificates.entry(resolved).or_insert_with_key(|resolved| {
                        certificate_digest(resolved, &mut remaining_ca_bytes, snapshot.as_deref_mut())
                    })
                });
                if let Some(authority) = authority {
                    entry.name.hash(&mut digest);
                    authority.hash(&mut digest);
                    authorities.insert(entry.name, authority);
                }
            }
        }
        if let Some(snapshot) = snapshot.as_mut() { snapshot.files.push((path.clone(), bytes)); }
    }
    Ok((digest.finish(), authorities))
}

fn certificate_digest(path: &Path, remaining: &mut u64, snapshot: Option<&mut ConfigContents>) -> Option<u64> {
    let limit = (*remaining).min(MAX_CA_BYTES);
    if limit == 0 || !std::fs::metadata(path).ok().is_some_and(|meta| meta.is_file() && meta.len() <= limit) {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(limit + 1).read_to_end(&mut bytes).ok()?;
    *remaining = remaining.saturating_sub(bytes.len() as u64);
    if bytes.is_empty() || bytes.len() as u64 > limit { return None; }
    let mut digest = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut digest);
    if let Some(snapshot) = snapshot { snapshot.certificates.insert(path.to_owned(), bytes); }
    Some(digest.finish())
}

pub(super) fn external_certificate(cluster: &Value) -> Option<&str> {
    cluster["certificate-authority"].as_str().filter(|path| !path.is_empty()
        && text(&cluster["certificate-authority-data"]).is_empty())
}

pub(super) fn kube_api_endpoint(raw: &str) -> Option<String> {
    let (scheme, authority) = raw.split_once("://")?;
    if !matches!(scheme, "http" | "https") || authority.starts_with('/') || raw.len() > 2048
        || raw.chars().any(|c| c.is_control() || c.is_whitespace()) || raw.contains('\\') {
        return None;
    }
    let url = reqwest::Url::parse(raw).ok()?;
    (url.host().is_some() && url.username().is_empty() && url.password().is_none()
        && url.query().is_none() && url.fragment().is_none())
        .then(|| url.as_str().trim_end_matches('/').to_owned())
}

pub(super) fn config_contexts(config: &Value, authorities: &HashMap<String, u64>, identities: &ConfigUserFields) -> Vec<Context> {
    let clusters: HashMap<_, _> = config["clusters"].as_array().into_iter().flatten()
        .map(|row| (text(&row["name"]), &row["cluster"]))
        .collect();
    let mut contexts: Vec<_> = config["contexts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let name = text(&row["name"]);
            let context = &row["context"];
            let namespace = text(&context["namespace"]);
            context_name(name).then(|| {
                let mut identity = std::collections::hash_map::DefaultHasher::new();
                let cluster = text(&context["cluster"]);
                let user = text(&context["user"]);
                cluster.hash(&mut identity);
                user.hash(&mut identity);
                clusters.get(cluster).hash(&mut identity);
                if clusters.get(cluster).and_then(|value| external_certificate(value)).is_some() {
                    authorities.get(cluster).hash(&mut identity);
                }
                if let Some(fields) = identities.get(user) { fields.hash(&mut identity); }
                Context {
                    name: name.into(),
                    source: None,
                    source_id: None,
                    duplicate_of: None,
                    cluster_name: cluster.into(),
                    user_name: user.into(),
                    namespace: if label(namespace) { namespace } else { "default" }.into(),
                    connection_id: format!("{:016x}", identity.finish()),
                    server: clusters.get(cluster).and_then(|entry| kube_api_endpoint(text(&entry["server"]))),
                }
            })
        })
        .collect();
    contexts.sort_by(|a, b| a.name.cmp(&b.name));
    contexts
}
