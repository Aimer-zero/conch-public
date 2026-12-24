//! Open remote SFTP/SCP text files in a local external editor (VS Code, Cursor, or OS default)
//! with live save auto-sync back to the remote host.
//!
//! Security & reliability properties:
//! - Reuses `sftp_editor::{read_remote_text, save_remote_text}` so all downloads/uploads keep
//!   1 MiB UTF-8 bounds, symlink rejection, optimistic conflict detection, permission/UID/GID
//!   preservation, backup creation, and atomic `posix-rename@openssh.com` replacement.
//! - Temp workspace uses private `0700` directory + `0600` file permissions on Unix.
//! - Content change detection uses SHA-256 hashing (polling every 700ms with 300ms settle
//!   debounce), making it 100% resilient to atomic-rename saves performed by VS Code / Cursor / Vim.
//! - Automatically cleans up temp files when stopped or when the SSH session closes.

use crate::{pty::SessionManager, sftp_editor, store::Store};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;

const MAX_CONCURRENT_WATCHES: usize = 16;
const POLL_INTERVAL: Duration = Duration::from_millis(700);
const SETTLE_DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalEditSession {
    pub edit_id: String,
    pub sid: String,
    pub remote_path: String,
    pub local_path: String,
    pub editor_command: String,
    pub sync_count: u32,
    pub last_synced_at: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalEditSyncEvent {
    pub edit_id: String,
    pub sid: String,
    pub remote_path: String,
    pub status: String,
    pub message: String,
    pub sync_count: u32,
    pub timestamp: String,
}

struct WatchEntry {
    session: ExternalEditSession,
    local_dir: PathBuf,
    cancel: CancellationToken,
}

#[derive(Default)]
pub struct ExternalEditManager {
    watches: Arc<Mutex<HashMap<String, WatchEntry>>>,
}

impl ExternalEditManager {
    pub fn list(&self, sid_filter: Option<&str>) -> Vec<ExternalEditSession> {
        let Ok(guard) = self.watches.lock() else {
            return Vec::new();
        };
        guard
            .values()
            .filter(|w| sid_filter.is_none_or(|s| w.session.sid == s))
            .map(|w| w.session.clone())
            .collect()
    }

    pub fn stop(&self, edit_id: &str) -> Option<ExternalEditSession> {
        let removed = self.watches.lock().ok()?.remove(edit_id)?;
        removed.cancel.cancel();
        let _ = std::fs::remove_dir_all(&removed.local_dir);
        Some(removed.session)
    }

    #[allow(dead_code)]
    pub fn stop_for_session(&self, sid: &str) {
        let ids: Vec<String> = self
            .watches
            .lock()
            .ok()
            .map(|g| {
                g.iter()
                    .filter(|(_, w)| w.session.sid == sid)
                    .map(|(k, _)| k.clone())
                    .collect()
            })
            .unwrap_or_default();
        for id in ids {
            let _ = self.stop(&id);
        }
    }

    pub fn stop_all(&self) {
        let entries: Vec<WatchEntry> = self
            .watches
            .lock()
            .ok()
            .map(|mut g| g.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        for entry in entries {
            entry.cancel.cancel();
            let _ = std::fs::remove_dir_all(&entry.local_dir);
        }
    }
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

pub(crate) fn sanitize_filename(remote_path: &str) -> String {
    let base = remote_path
        .rsplit('/')
        .next()
        .unwrap_or("remote.txt")
        .trim();
    let cleaned: String = base
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | '\0') && !c.is_control())
        .take(120)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "remote.txt".to_string()
    } else {
        cleaned
    }
}

#[allow(dead_code)]
pub(crate) fn resolve_windows_editor_from_candidates(
    kind: &str,
    cursor_candidates: &[PathBuf],
    vscode_candidates: &[PathBuf],
) -> (String, Vec<String>, String) {
    let normalized = kind.trim().to_ascii_lowercase();
    let find_first = |list: &[PathBuf]| -> Option<String> {
        list.iter()
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().to_string())
    };
    match normalized.as_str() {
        "cursor" => (
            find_first(cursor_candidates).unwrap_or_else(|| "cursor.cmd".into()),
            vec!["--reuse-window".into()],
            "Cursor".into(),
        ),
        "vscode" | "code" => (
            find_first(vscode_candidates).unwrap_or_else(|| "code.cmd".into()),
            vec!["--reuse-window".into()],
            "VS Code".into(),
        ),
        "auto" => {
            if let Some(p) = find_first(cursor_candidates) {
                (p, vec!["--reuse-window".into()], "Cursor".into())
            } else if let Some(p) = find_first(vscode_candidates) {
                (p, vec!["--reuse-window".into()], "VS Code".into())
            } else {
                (
                    "cmd".into(),
                    vec!["/C".into(), "start".into(), String::new()],
                    "Windows Default".into(),
                )
            }
        }
        _ => (
            "cmd".into(),
            vec!["/C".into(), "start".into(), String::new()],
            "Windows Default".into(),
        ),
    }
}

#[allow(dead_code)]
pub(crate) fn resolve_linux_editor_from_candidates(
    kind: &str,
    cursor_candidates: &[PathBuf],
    vscode_candidates: &[PathBuf],
) -> (String, Vec<String>, String) {
    let normalized = kind.trim().to_ascii_lowercase();
    let find_first = |list: &[PathBuf]| -> Option<String> {
        list.iter()
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().to_string())
    };
    match normalized.as_str() {
        "cursor" => (
            find_first(cursor_candidates).unwrap_or_else(|| "cursor".into()),
            vec!["--reuse-window".into()],
            "Cursor".into(),
        ),
        "vscode" | "code" => (
            find_first(vscode_candidates).unwrap_or_else(|| "code".into()),
            vec!["--reuse-window".into()],
            "VS Code".into(),
        ),
        "auto" => {
            if let Some(p) = find_first(cursor_candidates) {
                (p, vec!["--reuse-window".into()], "Cursor".into())
            } else if let Some(p) = find_first(vscode_candidates) {
                (p, vec!["--reuse-window".into()], "VS Code".into())
            } else {
                ("xdg-open".into(), vec![], "System Default".into())
            }
        }
        _ => ("xdg-open".into(), vec![], "System Default".into()),
    }
}

pub(crate) fn resolve_editor_command(kind: &str) -> (String, Vec<String>, String) {
    let normalized = kind.trim().to_ascii_lowercase();
    #[cfg(target_os = "macos")]
    {
        let cursor_cli = Path::new("/Applications/Cursor.app/Contents/Resources/app/bin/cursor");
        let vscode_cli = Path::new("/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code");
        match normalized.as_str() {
            "cursor" => {
                if cursor_cli.is_file() {
                    (
                        cursor_cli.to_string_lossy().to_string(),
                        vec!["--reuse-window".into()],
                        "Cursor".into(),
                    )
                } else {
                    ("open".into(), vec!["-a".into(), "Cursor".into()], "Cursor".into())
                }
            }
            "vscode" | "code" => {
                if vscode_cli.is_file() {
                    (
                        vscode_cli.to_string_lossy().to_string(),
                        vec!["--reuse-window".into()],
                        "VS Code".into(),
                    )
                } else {
                    (
                        "open".into(),
                        vec!["-a".into(), "Visual Studio Code".into()],
                        "VS Code".into(),
                    )
                }
            }
            "auto" => {
                if cursor_cli.is_file() {
                    (
                        cursor_cli.to_string_lossy().to_string(),
                        vec!["--reuse-window".into()],
                        "Cursor".into(),
                    )
                } else if vscode_cli.is_file() {
                    (
                        vscode_cli.to_string_lossy().to_string(),
                        vec!["--reuse-window".into()],
                        "VS Code".into(),
                    )
                } else {
                    ("open".into(), vec![], "macOS Default".into())
                }
            }
            _ => ("open".into(), vec![], "macOS Default".into()),
        }
    }
    #[cfg(target_os = "windows")]
    {
        let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
        let mut cursor_paths = Vec::new();
        let mut vscode_paths = Vec::new();
        if let Some(ref lad) = local_app_data {
            cursor_paths.push(lad.join(r"Programs\cursor\resources\app\bin\cursor.cmd"));
            cursor_paths.push(lad.join(r"Programs\cursor\Cursor.exe"));
            vscode_paths.push(lad.join(r"Programs\Microsoft VS Code\bin\code.cmd"));
            vscode_paths.push(lad.join(r"Programs\Microsoft VS Code\Code.exe"));
        }
        if let Some(ref pf) = program_files {
            vscode_paths.push(pf.join(r"Microsoft VS Code\bin\code.cmd"));
            vscode_paths.push(pf.join(r"Microsoft VS Code\Code.exe"));
        }
        return resolve_windows_editor_from_candidates(&normalized, &cursor_paths, &vscode_paths);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut cursor_paths = vec![
            PathBuf::from("/usr/bin/cursor"),
            PathBuf::from("/usr/local/bin/cursor"),
        ];
        let mut vscode_paths = vec![
            PathBuf::from("/usr/bin/code"),
            PathBuf::from("/usr/share/code/bin/code"),
            PathBuf::from("/snap/bin/code"),
            PathBuf::from("/var/lib/flatpak/exports/bin/com.visualstudio.code"),
        ];
        if let Some(ref h) = home {
            cursor_paths.push(h.join(".local/bin/cursor"));
            vscode_paths.push(h.join(".local/bin/code"));
        }
        resolve_linux_editor_from_candidates(&normalized, &cursor_paths, &vscode_paths)
    }
}

fn create_private_temp_file(edit_id: &str, filename: &str, content: &str) -> Result<(PathBuf, PathBuf), String> {
    let base_dir = std::env::temp_dir().join("conch-ext-edit");
    std::fs::create_dir_all(&base_dir).map_err(|e| format!("创建临时编辑目录失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&base_dir, std::fs::Permissions::from_mode(0o700));
    }
    let dir = base_dir.join(edit_id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建会话临时目录失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let local_file = dir.join(filename);
    std::fs::write(&local_file, content.as_bytes()).map_err(|e| format!("写入本地临时文件失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&local_file, std::fs::Permissions::from_mode(0o600));
    }
    Ok((dir, local_file))
}

fn launch_editor(program: &str, args: &[String], file_path: &Path) -> Result<(), String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args).arg(file_path);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("启动外部编辑器「{program}」失败：{e}"))
}

#[tauri::command]
pub async fn sftp_open_external_editor(
    app: AppHandle,
    mgr: State<'_, SessionManager>,
    ext_mgr: State<'_, ExternalEditManager>,
    sid: String,
    path: String,
    editor: Option<String>,
) -> Result<ExternalEditSession, String> {
    // Reuse existing watch if the same `(sid, remote_path)` is already open
    let existing = {
        let guard = ext_mgr.watches.lock().map_err(|e| e.to_string())?;
        if guard.len() >= MAX_CONCURRENT_WATCHES {
            return Err(format!(
                "同时外部编辑的文件不能超过 {MAX_CONCURRENT_WATCHES} 个，请先停止不需要的同步。"
            ));
        }
        guard
            .values()
            .find(|w| w.session.sid == sid && w.session.remote_path == path)
            .map(|w| w.session.clone())
    };

    let (program, args, editor_label) =
        resolve_editor_command(editor.as_deref().unwrap_or("auto"));

    if let Some(session) = existing {
        launch_editor(&program, &args, Path::new(&session.local_path))?;
        return Ok(session);
    }

    let initial_doc = sftp_editor::read_remote_text(&mgr, &sid, &path).await?;
    let mut rnd = [0u8; 8];
    getrandom::fill(&mut rnd).map_err(|e| e.to_string())?;
    let edit_id = format!("ext-{:016x}", u64::from_be_bytes(rnd));
    let filename = sanitize_filename(&path);
    let (local_dir, local_file) = create_private_temp_file(&edit_id, &filename, &initial_doc.text)?;

    if let Err(e) = launch_editor(&program, &args, &local_file) {
        let _ = std::fs::remove_dir_all(&local_dir);
        return Err(e);
    }

    let session = ExternalEditSession {
        edit_id: edit_id.clone(),
        sid: sid.clone(),
        remote_path: path.clone(),
        local_path: local_file.to_string_lossy().to_string(),
        editor_command: editor_label,
        sync_count: 0,
        last_synced_at: None,
        last_error: None,
    };

    let cancel = CancellationToken::new();
    {
        let mut guard = ext_mgr.watches.lock().map_err(|e| e.to_string())?;
        guard.insert(
            edit_id.clone(),
            WatchEntry {
                session: session.clone(),
                local_dir: local_dir.clone(),
                cancel: cancel.clone(),
            },
        );
    }

    let watches = ext_mgr.watches.clone();
    let app_handle = app.clone();
    let initial_hash = sha256_bytes(initial_doc.text.as_bytes());
    let initial_stat = tokio::fs::metadata(&local_file)
        .await
        .ok()
        .and_then(|m| Some((m.modified().ok()?, m.len())));
    let mut expected_doc = initial_doc;

    tokio::spawn(async move {
        let mut last_hash = initial_hash;
        let mut last_stat = initial_stat;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(POLL_INTERVAL) => {}
            }
            // Fast stat check skips idle file reads & SHA-256 hashing when unmodified.
            let cur_stat = tokio::fs::metadata(&local_file)
                .await
                .ok()
                .and_then(|m| Some((m.modified().ok()?, m.len())));
            if cur_stat.is_some() && cur_stat == last_stat {
                continue;
            }
            let Ok(bytes) = tokio::fs::read(&local_file).await else {
                continue;
            };
            let hash = sha256_bytes(&bytes);
            if hash == last_hash {
                last_stat = cur_stat;
                continue;
            }
            // Brief settle debounce so editors that truncate+write or atomic-rename finish writing
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(SETTLE_DEBOUNCE) => {}
            }
            let settled_stat = tokio::fs::metadata(&local_file)
                .await
                .ok()
                .and_then(|m| Some((m.modified().ok()?, m.len())));
            let Ok(settled_bytes) = tokio::fs::read(&local_file).await else {
                continue;
            };
            let settled_hash = sha256_bytes(&settled_bytes);
            last_stat = settled_stat;
            if settled_hash == last_hash {
                continue;
            }
            let Ok(new_text) = String::from_utf8(settled_bytes) else {
                let err_msg = "本地保存内容不是有效 UTF-8，已跳过回传。".to_string();
                if let Ok(mut g) = watches.lock() {
                    if let Some(entry) = g.get_mut(&edit_id) {
                        entry.session.last_error = Some(err_msg.clone());
                    }
                }
                let _ = app_handle.emit(
                    "sftp-external-sync",
                    ExternalEditSyncEvent {
                        edit_id: edit_id.clone(),
                        sid: sid.clone(),
                        remote_path: path.clone(),
                        status: "error".into(),
                        message: err_msg,
                        sync_count: 0,
                        timestamp: Utc::now().to_rfc3339(),
                    },
                );
                last_hash = settled_hash;
                continue;
            };

            let mgr_state = app_handle.state::<SessionManager>();
            match sftp_editor::save_remote_text(&mgr_state, &sid, expected_doc.clone(), new_text).await {
                Ok(saved) => {
                    expected_doc = saved.document;
                    last_hash = settled_hash;
                    let now = Utc::now().to_rfc3339();
                    let mut count = 0u32;
                    if let Ok(mut g) = watches.lock() {
                        if let Some(entry) = g.get_mut(&edit_id) {
                            entry.session.sync_count += 1;
                            entry.session.last_synced_at = Some(now.clone());
                            entry.session.last_error = None;
                            count = entry.session.sync_count;
                        }
                    }
                    if let Ok(s) = app_handle.state::<Mutex<Store>>().lock() {
                        let _ = s.audit_add(
                            0,
                            &format!("sftp external-edit sync {path}"),
                            "safe",
                            &format!("sftp_external_edit:{edit_id}"),
                            "auto_sync",
                        );
                    }
                    let _ = app_handle.emit(
                        "sftp-external-sync",
                        ExternalEditSyncEvent {
                            edit_id: edit_id.clone(),
                            sid: sid.clone(),
                            remote_path: path.clone(),
                            status: "synced".into(),
                            message: format!("Synced {path}"),
                            sync_count: count,
                            timestamp: now,
                        },
                    );
                }
                Err(err) => {
                    last_hash = settled_hash;
                    let disconnected = err.contains("连接已断开") || err.contains("会话不存在");
                    if let Ok(mut g) = watches.lock() {
                        if let Some(entry) = g.get_mut(&edit_id) {
                            entry.session.last_error = Some(err.clone());
                        }
                    }
                    let _ = app_handle.emit(
                        "sftp-external-sync",
                        ExternalEditSyncEvent {
                            edit_id: edit_id.clone(),
                            sid: sid.clone(),
                            remote_path: path.clone(),
                            status: if disconnected { "stopped" } else { "error" }.into(),
                            message: err,
                            sync_count: 0,
                            timestamp: Utc::now().to_rfc3339(),
                        },
                    );
                    if disconnected {
                        if let Ok(mut g) = watches.lock() {
                            g.remove(&edit_id);
                        }
                        let _ = std::fs::remove_dir_all(&local_dir);
                        break;
                    }
                }
            }
        }
    });

    Ok(session)
}

#[tauri::command]
pub fn sftp_external_edits_list(
    ext_mgr: State<'_, ExternalEditManager>,
    sid: Option<String>,
) -> Vec<ExternalEditSession> {
    ext_mgr.list(sid.as_deref())
}

#[tauri::command]
pub fn sftp_external_edit_stop(
    app: AppHandle,
    ext_mgr: State<'_, ExternalEditManager>,
    edit_id: String,
) -> bool {
    if let Some(stopped) = ext_mgr.stop(&edit_id) {
        let _ = app.emit(
            "sftp-external-sync",
            ExternalEditSyncEvent {
                edit_id: stopped.edit_id,
                sid: stopped.sid,
                remote_path: stopped.remote_path,
                status: "stopped".into(),
                message: "Stopped external editor sync".into(),
                sync_count: stopped.sync_count,
                timestamp: Utc::now().to_rfc3339(),
            },
        );
        true
    } else {
        false
    }
}
