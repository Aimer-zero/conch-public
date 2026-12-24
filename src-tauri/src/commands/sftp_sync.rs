//! Dual-pane local file operations, recursive bidirectional SFTP directory diffing,
//! and atomic SFTP file download/upload helpers for incremental sync.

use crate::pty::SessionManager;
use crate::sftp;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};
use tauri::State;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const MAX_SYNC_ENTRIES: usize = 2_000;
const DEFAULT_MAX_DEPTH: u32 = 6;
const MTIME_TOLERANCE_SECS: u64 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncEntry {
    pub rel_path: String,
    pub kind: String,
    pub local_size: Option<u64>,
    pub remote_size: Option<u64>,
    pub local_modified: Option<u64>,
    pub remote_modified: Option<u64>,
    pub status: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecursiveSyncPlan {
    pub local_dir: String,
    pub remote_dir: String,
    pub entries: Vec<SyncEntry>,
    pub local_only: Vec<SyncEntry>,
    pub remote_only: Vec<SyncEntry>,
    pub changed: Vec<SyncEntry>,
    pub same: Vec<SyncEntry>,
    pub truncated: bool,
    pub total_scanned: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScannedItem {
    pub kind: String,
    pub size: Option<u64>,
    pub modified: Option<u64>,
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn validate_local_path_input(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 4096
        || trimmed.contains('\0')
        || trimmed.contains('\n')
        || trimmed.contains('\r')
    {
        return Err("本机路径无效".into());
    }
    Ok(PathBuf::from(crate::ssh::expand_tilde(trimmed)))
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Fail-closed root / `$HOME` / critical OS directory deletion guard.
pub fn validate_local_delete_target(target: &Path, home: Option<&Path>) -> Result<(), String> {
    let normalized = normalize_lexical(target);
    if normalized.as_os_str().is_empty() || normalized.parent().is_none() {
        return Err("安全限制：禁止删除文件系统根目录".into());
    }
    let check_critical = |p: &Path| -> Result<(), String> {
        if p.parent().is_none() {
            return Err("安全限制：禁止删除文件系统根目录".into());
        }
        let s = p.to_string_lossy();
        let trimmed = s.trim_end_matches(['/', '\\']);
        if trimmed.is_empty()
            || matches!(
                trimmed,
                "/System"
                    | "/usr"
                    | "/bin"
                    | "/sbin"
                    | "/etc"
                    | "/var"
                    | "/Users"
                    | "/home"
                    | "/Applications"
                    | "/Library"
                    | "/opt"
                    | "C:\\Windows"
                    | "C:\\Users"
            )
        {
            return Err("安全限制：禁止删除系统关键目录".into());
        }
        if let Some(h) = home {
            let norm_h = normalize_lexical(h);
            if p == norm_h {
                return Err("安全限制：禁止删除用户主目录（$HOME）".into());
            }
            if let Ok(canon_h) = std::fs::canonicalize(h) {
                if p == canon_h {
                    return Err("安全限制：禁止删除用户主目录（$HOME）".into());
                }
            }
        }
        Ok(())
    };

    check_critical(&normalized)?;
    // If target is not a symlink and exists, also verify its canonical path.
    if let Ok(meta) = std::fs::symlink_metadata(target) {
        if !meta.file_type().is_symlink() {
            if let Ok(canon) = std::fs::canonicalize(target) {
                check_critical(&canon)?;
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn local_mkdir(path: String) -> Result<(), String> {
    let target = validate_local_path_input(&path)?;
    tokio::task::spawn_blocking(move || {
        if target.exists() {
            return Err("目标目录或文件已存在".into());
        }
        std::fs::create_dir_all(&target).map_err(|e| format!("创建本机目录失败：{e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn local_rename(from: String, to: String) -> Result<(), String> {
    let src = validate_local_path_input(&from)?;
    let dst = validate_local_path_input(&to)?;
    let home = dirs_home();
    tokio::task::spawn_blocking(move || {
        validate_local_delete_target(&src, home.as_deref())?;
        if !src.exists() && std::fs::symlink_metadata(&src).is_err() {
            return Err("源路径不存在".into());
        }
        if dst.exists() || std::fs::symlink_metadata(&dst).is_ok() {
            return Err("目标名称已存在，拒绝覆盖".into());
        }
        std::fs::rename(&src, &dst).map_err(|e| format!("重命名本机文件失败：{e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn local_delete(path: String) -> Result<(), String> {
    let target = validate_local_path_input(&path)?;
    let home = dirs_home();
    tokio::task::spawn_blocking(move || {
        validate_local_delete_target(&target, home.as_deref())?;
        let meta = std::fs::symlink_metadata(&target)
            .map_err(|e| format!("读取待删除目标失败：{e}"))?;
        if meta.file_type().is_symlink() || meta.is_file() {
            std::fs::remove_file(&target).map_err(|e| format!("删除本机文件失败：{e}"))
        } else if meta.is_dir() {
            std::fs::remove_dir_all(&target).map_err(|e| format!("删除本机目录失败：{e}"))
        } else {
            Err("不支持删除此类型的文件系统对象".into())
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Simple glob matcher supporting `*`, `?`, and `**` against a relative POSIX path or path segment.
fn glob_match(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None::<usize>, 0usize);
    while ti < txt.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == txt[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

pub fn is_excluded(rel_path: &str, name: &str, excludes: &[String]) -> bool {
    for raw in excludes {
        let pat = raw.trim().trim_matches('/');
        if pat.is_empty() {
            continue;
        }
        if pat.contains('/') {
            let norm = pat.strip_prefix("**/").unwrap_or(pat);
            if glob_match(pat, rel_path)
                || glob_match(norm, rel_path)
                || rel_path.starts_with(&format!("{norm}/"))
            {
                return true;
            }
        } else if glob_match(pat, name)
            || rel_path.split('/').any(|seg| glob_match(pat, seg))
        {
            return true;
        }
    }
    false
}

fn scan_local_recursive(
    root: &Path,
    excludes: &[String],
    max_depth: u32,
) -> Result<(BTreeMap<String, ScannedItem>, bool), String> {
    if !root.is_dir() {
        return Err(format!("本机目录不存在：{}", root.display()));
    }
    let mut map = BTreeMap::new();
    let mut truncated = false;
    let mut queue: VecDeque<(PathBuf, String, u32)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new(), 0));

    while let Some((dir, prefix, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.is_empty() || name == "." || name == ".." {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if is_excluded(&rel, &name, excludes) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if map.len() >= MAX_SYNC_ENTRIES {
                truncated = true;
                return Ok((map, truncated));
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            if meta.is_dir() {
                map.insert(
                    rel.clone(),
                    ScannedItem {
                        kind: "dir".into(),
                        size: None,
                        modified,
                    },
                );
                if depth + 1 < max_depth {
                    queue.push_back((entry.path(), rel, depth + 1));
                }
            } else if meta.is_file() {
                map.insert(
                    rel,
                    ScannedItem {
                        kind: "file".into(),
                        size: Some(meta.len()),
                        modified,
                    },
                );
            }
        }
    }
    Ok((map, truncated))
}

async fn scan_remote_recursive(
    session: &SftpSession,
    remote_dir: &str,
    excludes: &[String],
    max_depth: u32,
) -> Result<(String, BTreeMap<String, ScannedItem>, bool), String> {
    let base = if remote_dir == "~" || remote_dir.starts_with("~/") {
        let home = sftp::bounded(session.canonicalize(".")).await?;
        format!("{}{}", home.trim_end_matches('/'), &remote_dir[1..])
    } else {
        remote_dir.to_string()
    };
    let root = sftp::bounded(session.canonicalize(&base)).await?;
    let mut map = BTreeMap::new();
    let mut truncated = false;
    let mut queue: VecDeque<(String, String, u32)> = VecDeque::new();
    queue.push_back((root.clone(), String::new(), 0));

    while let Some((dir, prefix, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        let Ok(entries_iter) = sftp::bounded(session.read_dir(&dir)).await else {
            continue;
        };
        let mut entries: Vec<_> = entries_iter.collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name();
            if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if is_excluded(&rel, &name, excludes) {
                continue;
            }
            let meta = entry.metadata();
            if meta.file_type().is_symlink() {
                continue;
            }
            if map.len() >= MAX_SYNC_ENTRIES {
                truncated = true;
                return Ok((root, map, truncated));
            }
            let modified = meta.mtime.map(u64::from);
            if meta.file_type().is_dir() {
                map.insert(
                    rel.clone(),
                    ScannedItem {
                        kind: "dir".into(),
                        size: None,
                        modified,
                    },
                );
                if depth + 1 < max_depth {
                    let child = if dir == "/" {
                        format!("/{name}")
                    } else {
                        format!("{}/{}", dir.trim_end_matches('/'), name)
                    };
                    queue.push_back((child, rel, depth + 1));
                }
            } else if meta.file_type().is_file() {
                map.insert(
                    rel,
                    ScannedItem {
                        kind: "file".into(),
                        size: meta.size,
                        modified,
                    },
                );
            }
        }
    }
    Ok((root, map, truncated))
}

pub(crate) fn compute_recursive_sync_plan(
    local_dir: String,
    remote_dir: String,
    local_map: BTreeMap<String, ScannedItem>,
    remote_map: BTreeMap<String, ScannedItem>,
    truncated: bool,
) -> RecursiveSyncPlan {
    let mut local_only = Vec::new();
    let mut remote_only = Vec::new();
    let mut changed = Vec::new();
    let mut same = Vec::new();
    let total_scanned = local_map.len() + remote_map.len();

    for (rel, l) in &local_map {
        match remote_map.get(rel) {
            None => local_only.push(SyncEntry {
                rel_path: rel.clone(),
                kind: l.kind.clone(),
                local_size: l.size,
                remote_size: None,
                local_modified: l.modified,
                remote_modified: None,
                status: "local_only".into(),
                reason: None,
            }),
            Some(r) => {
                if l.kind != r.kind {
                    changed.push(SyncEntry {
                        rel_path: rel.clone(),
                        kind: l.kind.clone(),
                        local_size: l.size,
                        remote_size: r.size,
                        local_modified: l.modified,
                        remote_modified: r.modified,
                        status: "changed".into(),
                        reason: Some("type_mismatch".into()),
                    });
                } else if l.kind == "dir" {
                    same.push(SyncEntry {
                        rel_path: rel.clone(),
                        kind: "dir".into(),
                        local_size: None,
                        remote_size: None,
                        local_modified: l.modified,
                        remote_modified: r.modified,
                        status: "same".into(),
                        reason: None,
                    });
                } else if l.size != r.size {
                    changed.push(SyncEntry {
                        rel_path: rel.clone(),
                        kind: "file".into(),
                        local_size: l.size,
                        remote_size: r.size,
                        local_modified: l.modified,
                        remote_modified: r.modified,
                        status: "changed".into(),
                        reason: Some("size_diff".into()),
                    });
                } else if let (Some(lm), Some(rm)) = (l.modified, r.modified) {
                    if lm.abs_diff(rm) > MTIME_TOLERANCE_SECS {
                        let reason = if lm > rm { "local_newer" } else { "remote_newer" };
                        changed.push(SyncEntry {
                            rel_path: rel.clone(),
                            kind: "file".into(),
                            local_size: l.size,
                            remote_size: r.size,
                            local_modified: l.modified,
                            remote_modified: r.modified,
                            status: "changed".into(),
                            reason: Some(reason.into()),
                        });
                    } else {
                        same.push(SyncEntry {
                            rel_path: rel.clone(),
                            kind: "file".into(),
                            local_size: l.size,
                            remote_size: r.size,
                            local_modified: l.modified,
                            remote_modified: r.modified,
                            status: "same".into(),
                            reason: None,
                        });
                    }
                } else {
                    same.push(SyncEntry {
                        rel_path: rel.clone(),
                        kind: "file".into(),
                        local_size: l.size,
                        remote_size: r.size,
                        local_modified: l.modified,
                        remote_modified: r.modified,
                        status: "same".into(),
                        reason: None,
                    });
                }
            }
        }
    }

    for (rel, r) in &remote_map {
        if !local_map.contains_key(rel) {
            remote_only.push(SyncEntry {
                rel_path: rel.clone(),
                kind: r.kind.clone(),
                local_size: None,
                remote_size: r.size,
                local_modified: None,
                remote_modified: r.modified,
                status: "remote_only".into(),
                reason: None,
            });
        }
    }

    let mut entries = Vec::with_capacity(
        local_only.len() + remote_only.len() + changed.len() + same.len(),
    );
    entries.extend(local_only.iter().cloned());
    entries.extend(remote_only.iter().cloned());
    entries.extend(changed.iter().cloned());
    entries.extend(same.iter().cloned());
    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

    RecursiveSyncPlan {
        local_dir,
        remote_dir,
        entries,
        local_only,
        remote_only,
        changed,
        same,
        truncated,
        total_scanned,
    }
}

async fn scan_remote_recursive_scp(
    binding: &sftp::Binding,
    remote_dir: &str,
    excludes: &[String],
    max_depth: u32,
) -> Result<(String, BTreeMap<String, ScannedItem>, bool), String> {
    let user = binding.user.as_deref();
    let root = sftp::scp::canonicalize(&binding.handle, remote_dir, user).await?;
    let mut map = BTreeMap::new();
    let mut truncated = false;
    let mut queue: VecDeque<(String, String, u32)> = VecDeque::new();
    queue.push_back((root.clone(), String::new(), 0));

    while let Some((dir, prefix, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        let Ok((_, mut entries)) = sftp::scp::list_dir_entries(&binding.handle, &dir, user).await else {
            continue;
        };
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        for entry in entries {
            let name = entry.name;
            if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if is_excluded(&rel, &name, excludes) {
                continue;
            }
            if entry.kind == "link" {
                continue;
            }
            if map.len() >= MAX_SYNC_ENTRIES {
                truncated = true;
                return Ok((root, map, truncated));
            }
            let modified = entry.modified.map(u64::from);
            if entry.kind == "directory" {
                map.insert(
                    rel.clone(),
                    ScannedItem {
                        kind: "dir".into(),
                        size: None,
                        modified,
                    },
                );
                if depth + 1 < max_depth {
                    let child = if dir == "/" {
                        format!("/{name}")
                    } else {
                        format!("{}/{}", dir.trim_end_matches('/'), name)
                    };
                    queue.push_back((child, rel, depth + 1));
                }
            } else if entry.kind == "file" {
                map.insert(
                    rel,
                    ScannedItem {
                        kind: "file".into(),
                        size: entry.size,
                        modified,
                    },
                );
            }
        }
    }
    Ok((root, map, truncated))
}

#[tauri::command]
pub async fn sftp_sync_compare_recursive(
    mgr: State<'_, SessionManager>,
    sid: String,
    local_dir: String,
    remote_dir: String,
    excludes: Vec<String>,
    max_depth: Option<u32>,
) -> Result<RecursiveSyncPlan, String> {
    let local_root = validate_local_path_input(&local_dir)?;
    let clean_remote = remote_dir.trim().to_string();
    if clean_remote.is_empty() || clean_remote.contains('\0') {
        return Err("远端目录路径无效".into());
    }
    let depth = max_depth.unwrap_or(DEFAULT_MAX_DEPTH).clamp(1, 16);

    let local_root_clone = local_root.clone();
    let excludes_clone = excludes.clone();
    let local_task = tokio::task::spawn_blocking(move || {
        scan_local_recursive(&local_root_clone, &excludes_clone, depth)
    });

    let binding = mgr.sftp_binding(&sid)?;
    let (resolved_remote, remote_map, remote_trunc) =
        match sftp::resolve_session(&mgr, &sid, &binding).await? {
            sftp::FileSession::Sftp(session) => {
                let remote_res =
                    scan_remote_recursive(&session, &clean_remote, &excludes, depth).await;
                let _ = session.close().await;
                remote_res?
            }
            sftp::FileSession::Scp => {
                scan_remote_recursive_scp(&binding, &clean_remote, &excludes, depth).await?
            }
        };
    let (local_map, local_trunc) = local_task.await.map_err(|e| e.to_string())??;

    Ok(compute_recursive_sync_plan(
        local_root.to_string_lossy().to_string(),
        resolved_remote,
        local_map,
        remote_map,
        local_trunc || remote_trunc,
    ))
}

static SYNC_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Download a single remote file via SFTP (or transparent SCP fallback) to `local_path`
/// using parent dir creation + atomic temp replace.
#[tauri::command]
pub async fn sftp_sync_download_file(
    mgr: State<'_, SessionManager>,
    sid: String,
    remote_path: String,
    local_path: String,
) -> Result<(), String> {
    let clean_remote = remote_path.trim().to_string();
    if clean_remote.is_empty() || clean_remote.contains('\0') {
        return Err("远端文件路径无效".into());
    }
    let local_target = validate_local_path_input(&local_path)?;
    let parent = local_target
        .parent()
        .ok_or("本机目标路径缺少父目录")?
        .to_path_buf();
    let file_name = local_target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("本机目标文件名无效")?;
    tokio::fs::create_dir_all(&parent)
        .await
        .map_err(|e| format!("创建本机父目录失败：{e}"))?;

    let seq = SYNC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(
        ".{file_name}.conch-sync.{}.{seq}.tmp",
        std::process::id()
    ));

    let binding = mgr.sftp_binding(&sid)?;
    let transfer_res: Result<Option<u32>, String> =
        match sftp::resolve_session(&mgr, &sid, &binding).await? {
            sftp::FileSession::Sftp(session) => {
                let res = async {
                    let meta = sftp::bounded(session.symlink_metadata(&clean_remote)).await?;
                    if !meta.file_type().is_file() {
                        return Err("远端目标不是普通文件，拒绝下载".into());
                    }
                    let mut remote_file =
                        sftp::bounded(session.open_with_flags(&clean_remote, OpenFlags::READ))
                            .await?;
                    let mut tmp_file = tokio::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&tmp_path)
                        .await
                        .map_err(|e| format!("创建临时下载文件失败：{e}"))?;
                    let mut buf = vec![0u8; 256 * 1024];
                    loop {
                        let n = sftp::bounded(remote_file.read(&mut buf)).await?;
                        if n == 0 {
                            break;
                        }
                        tmp_file
                            .write_all(&buf[..n])
                            .await
                            .map_err(|e| format!("写入本地临时文件失败：{e}"))?;
                    }
                    tmp_file
                        .flush()
                        .await
                        .map_err(|e| format!("刷新本地文件失败：{e}"))?;
                    tmp_file
                        .sync_all()
                        .await
                        .map_err(|e| format!("同步本地文件落盘失败：{e}"))?;
                    Ok(meta.mtime)
                }
                .await;
                let _ = session.close().await;
                res
            }
            sftp::FileSession::Scp => {
                let user = binding.user.as_deref();
                let meta = sftp::scp::stat(&binding.handle, &clean_remote, user)
                    .await?
                    .ok_or("远端目标不存在")?;
                if !meta.is_file() {
                    return Err("远端目标不是普通文件，拒绝下载".into());
                }
                let cancel = tokio_util::sync::CancellationToken::new();
                sftp::scp::download_file_to_path_with_limiter(
                    &binding.handle,
                    &clean_remote,
                    &tmp_path,
                    Some(meta.size),
                    &|_, _| {},
                    None,
                    &cancel,
                    user,
                )
                .await?;
                Ok(meta.modified)
            }
        };

    match transfer_res {
        Ok(remote_mtime) => {
            if let Some(mtime) = remote_mtime {
                let p = tmp_path.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&p) {
                        let times = std::fs::FileTimes::new()
                            .set_modified(UNIX_EPOCH + Duration::from_secs(u64::from(mtime)));
                        let _ = f.set_times(times);
                    }
                })
                .await;
            }
            if let Err(err) = tokio::fs::rename(&tmp_path, &local_target).await {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(format!("替换目标文件失败：{err}"));
            }
            Ok(())
        }
        Err(err) => {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            Err(err)
        }
    }
}
