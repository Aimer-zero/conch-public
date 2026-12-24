//! Bounded UTF-8 editing over verified SFTP or SCP/POSIX connections.
use crate::{pty::SessionManager, sftp::{bounded, child_path}};
use russh_sftp::{client::RawSftpSession, protocol::{FileAttributes, OpenFlags, Packet, StatusCode}};
use serde::{Deserialize, Serialize};
use tauri::{State, Manager, Emitter};
use std::{collections::HashSet, sync::Mutex};

/// Only documents actually opened over a verified transport can create offline drafts.
#[derive(Default)]
pub struct DraftDocuments(Mutex<HashSet<(String, String)>>);
impl DraftDocuments {
    fn remember(&self, document: &RemoteText) -> Result<(), String> {
        self.0.lock().map_err(|e| e.to_string())?.insert((document.scope.clone(), document.path.clone()));
        Ok(())
    }
    fn require(&self, scope: &str, path: &str) -> Result<(), String> {
        if self.0.lock().map_err(|e| e.to_string())?.contains(&(scope.into(), path.into())) { Ok(()) }
        else { Err("请先在已验证的连接中打开该文件".into()) }
    }
}

#[derive(Default)]
pub struct DirtyEditors(Mutex<HashSet<String>>);
pub(crate) const KUBE_YAML_EDITOR_PREFIX: &str = "kube-yaml-";
impl DirtyEditors {
    pub fn sessions(&self) -> Result<Vec<String>, String> { Ok(self.0.lock().map_err(|e|e.to_string())?.iter().cloned().collect()) }
    pub fn any(&self) -> bool { self.0.lock().map(|s|!s.is_empty()).unwrap_or(true) }
    pub fn contains(&self, sid: &str) -> bool { self.0.lock().map(|g| g.contains(sid)).unwrap_or(true) }
    pub fn block_exit<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>) -> bool {
        let ids: Vec<String> = self.0.lock().map(|g| g.iter().cloned().collect()).unwrap_or_else(|_| vec![String::new()]);
        if ids.is_empty() { return false; }
        let _ = app.emit("editor-close-blocked", &ids);
        let window = app.webview_windows().into_iter().find_map(|(label, window)| {
            let token = crate::kube::windows::window_token(&label)?;
            ids.iter().any(|id| id.starts_with(&format!("{KUBE_YAML_EDITOR_PREFIX}{token}-"))).then_some(window)
        }).or_else(|| app.get_webview_window("main"));
        if let Some(w) = window { let _ = w.show(); let _ = w.set_focus(); }
        true
    }

    pub(crate) fn block_kube_window(&self, app: &tauri::AppHandle, label: &str) -> bool {
        let Some(token) = crate::kube::windows::window_token(label) else { return false; };
        let prefix = format!("{KUBE_YAML_EDITOR_PREFIX}{token}-");
        let ids = self.sessions().unwrap_or_else(|_| vec![prefix.clone()]);
        let ids: Vec<_> = ids.into_iter().filter(|id| id.starts_with(&prefix)).collect();
        if ids.is_empty() { return false; }
        let _ = app.emit_to(label, "editor-close-blocked", ids);
        true
    }
}
#[tauri::command]
pub fn editor_set_dirty(updates: State<'_, crate::updater::Updates>, state: State<'_, DirtyEditors>, sid: String, dirty: bool) -> Result<(), String> {
    let _gate = if dirty {
        Some(updates.connections.try_read().map_err(|_| "正在安装更新，请稍后编辑")?)
    } else { None };
    let mut set = state.0.lock().map_err(|e| e.to_string())?;
    if dirty { set.insert(sid); } else { set.remove(&sid); }
    Ok(())
}


const MAX_TEXT: usize = 1024 * 1024;
static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteText {
    pub(crate) path: String,
    pub(crate) text: String,
    pub(crate) modified: Option<u32>,
    pub(crate) permissions: Option<u32>,
    pub(crate) uid: Option<u32>,
    pub(crate) gid: Option<u32>,
    pub(crate) scope: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedText {
    pub(crate) document: RemoteText,
    pub(crate) backup_path: String,
}

#[derive(Serialize, Deserialize)]
pub struct EditorDraft { pub original: RemoteText, pub text: String, pub updated_at: u64 }

fn save_draft(store: &crate::store::Store, scope: &str, original: &RemoteText, text: &str) -> Result<(), String> {
    if original.scope != scope || !original.path.starts_with('/') || original.path.len() > 4096 || original.path.contains('\0') {
        return Err("草稿与当前服务器不匹配".into());
    }
    validate_text(&original.text)?;
    validate_text(text)?;
    if text == original.text { return delete_draft(store, scope, &original.path); }
    let count: i64 = store.conn.query_row("SELECT COUNT(*) FROM editor_drafts WHERE scope=?1 AND path<>?2", rusqlite::params![scope, original.path], |r| r.get(0)).map_err(|e| e.to_string())?;
    if count >= 20 { return Err("此服务器已有 20 份草稿，请先处理旧草稿".into()); }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
    store.conn.execute("INSERT OR REPLACE INTO editor_drafts(scope,path,original_json,text,updated_at) VALUES (?1,?2,?3,?4,?5)",
        rusqlite::params![scope, original.path, serde_json::to_string(original).map_err(|e| e.to_string())?, text, now]).map_err(|e| e.to_string())?;
    Ok(())
}
fn delete_draft(store: &crate::store::Store, scope: &str, path: &str) -> Result<(), String> {
    store.conn.execute("DELETE FROM editor_drafts WHERE scope=?1 AND path=?2", rusqlite::params![scope, path]).map_err(|e| e.to_string())?;
    Ok(())
}
fn load_draft(store: &crate::store::Store, scope: &str, path: &str) -> Result<Option<EditorDraft>, String> {
    use rusqlite::OptionalExtension;
    let row: Option<(String, String, u64)> = store.conn.query_row("SELECT original_json,text,updated_at FROM editor_drafts WHERE scope=?1 AND path=?2",
        rusqlite::params![scope, path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional().map_err(|e| e.to_string())?;
    row.map(|(original, text, updated_at)| Ok(EditorDraft { original: serde_json::from_str(&original).map_err(|e| format!("草稿读取失败：{e}"))?, text, updated_at })).transpose()
}
#[tauri::command(async)]
pub fn editor_draft_save(documents: State<'_, DraftDocuments>, store: State<'_, Mutex<crate::store::Store>>, original: RemoteText, text: String) -> Result<(), String> {
    documents.require(&original.scope, &original.path)?;
    save_draft(&*store.lock().map_err(|e| e.to_string())?, &original.scope, &original, &text)
}
#[tauri::command(async)]
pub fn editor_draft_load(mgr: State<'_, SessionManager>, documents: State<'_, DraftDocuments>, store: State<'_, Mutex<crate::store::Store>>, sid: String, path: String, scope: Option<String>) -> Result<Option<EditorDraft>, String> {
    let scope = match scope { Some(scope) => { documents.require(&scope, &path)?; scope }, None => mgr.sftp_binding(&sid)?.scope };
    load_draft(&*store.lock().map_err(|e| e.to_string())?, &scope, &path)
}
#[tauri::command(async)]
pub fn editor_draft_delete(mgr: State<'_, SessionManager>, documents: State<'_, DraftDocuments>, store: State<'_, Mutex<crate::store::Store>>, sid: String, path: String, scope: Option<String>) -> Result<(), String> {
    let scope = match scope { Some(scope) => { documents.require(&scope, &path)?; scope }, None => mgr.sftp_binding(&sid)?.scope };
    delete_draft(&*store.lock().map_err(|e| e.to_string())?, &scope, &path)
}
#[tauri::command(async)]
pub fn editor_draft_list(mgr: State<'_, SessionManager>, store: State<'_, Mutex<crate::store::Store>>, sid: String) -> Result<Vec<String>, String> {
    let scope = mgr.sftp_binding(&sid)?.scope;
    let store = store.lock().map_err(|e| e.to_string())?;
    let mut stmt = store.conn.prepare("SELECT path FROM editor_drafts WHERE scope=?1 ORDER BY updated_at DESC LIMIT 20").map_err(|e| e.to_string())?;
    let rows = stmt.query_map([scope], |r| r.get(0)).map_err(|e| e.to_string())?;
    rows.collect::<Result<_,_>>().map_err(|e| e.to_string())
}

fn validate_text(text: &str) -> Result<(), String> {
    if text.len() > MAX_TEXT { return Err("在线编辑最多支持 1 MiB，请下载后编辑".into()); }
    if text.chars().any(|c| c.is_control() && !['\r', '\n', '\t'].contains(&c)) {
        return Err("文件包含二进制或控制字符，请下载后编辑".into());
    }
    Ok(())
}

enum EditorTransport {
    Sftp {
        session: RawSftpSession,
        atomic_rename: bool,
        scope: String,
    },
    Scp(crate::sftp::Binding),
}

async fn open_transport(mgr: &SessionManager, sid: &str) -> Result<EditorTransport, String> {
    let binding = mgr.sftp_binding(sid)?;
    if crate::sftp::should_use_scp(&binding) {
        return Ok(EditorTransport::Scp(binding));
    }
    let channel = match crate::sftp::open_channel_classified(&binding).await {
        Ok(ch) => ch,
        Err(crate::sftp::ConnectError::FallbackEligible(reason))
            if binding.file_transfer_mode == "auto" =>
        {
            crate::sftp::latch_scp_fallback(mgr, sid, reason);
            return Ok(EditorTransport::Scp(binding));
        }
        Err(err) => return Err(err.into_message()),
    };
    let s = RawSftpSession::new(channel.into_stream());
    match bounded(s.init()).await {
        Ok(version) => {
            let rename = version
                .extensions
                .get("posix-rename@openssh.com")
                .is_some_and(|v| v == "1");
            Ok(EditorTransport::Sftp {
                session: s,
                atomic_rename: rename,
                scope: binding.scope,
            })
        }
        Err(err)
            if binding.file_transfer_mode == "auto"
                && crate::sftp::is_sftp_fallback_eligible(binding.handle.is_closed(), &err) =>
        {
            let _ = s.close_session();
            crate::sftp::latch_scp_fallback(mgr, sid, err);
            Ok(EditorTransport::Scp(binding))
        }
        Err(err) => {
            let _ = s.close_session();
            Err(err)
        }
    }
}

async fn read_scp(binding: &crate::sftp::Binding, path: &str) -> Result<RemoteText, String> {
    if !path.starts_with('/') || path.len() > 4096 || path.contains('\0') {
        return Err("无效的远端绝对路径".into());
    }
    let user = binding.user.as_deref();
    let meta = crate::sftp::scp::stat(&binding.handle, path, user)
        .await?
        .ok_or("远端文件不存在")?;
    if !meta.is_file() {
        return Err("仅可编辑普通文件，不跟随符号链接".into());
    }
    if meta.size > MAX_TEXT as u64 {
        return Err("在线编辑最多支持 1 MiB，请下载后编辑".into());
    }
    let data = crate::sftp::scp::read_bytes(&binding.handle, path, MAX_TEXT, user).await?;
    let text = String::from_utf8(data).map_err(|_| "在线编辑仅支持 UTF-8 文本，请下载后编辑")?;
    validate_text(&text)?;
    Ok(RemoteText {
        path: path.into(),
        text,
        modified: meta.modified,
        permissions: meta.permissions,
        uid: meta.uid,
        gid: meta.gid,
        scope: binding.scope.clone(),
    })
}

async fn save_scp(
    binding: &crate::sftp::Binding,
    expected: RemoteText,
    text: String,
) -> Result<SavedText, String> {
    if expected.scope != binding.scope {
        return Err("连接目标已改变，请重新打开文件".into());
    }
    validate_text(&text)?;
    validate_text(&expected.text)?;
    if read_scp(binding, &expected.path).await? != expected {
        return Err("远端文件已被修改，未覆盖。请重新读取并合并修改；你的草稿仍保留。".into());
    }
    let permissions = expected.permissions.ok_or("无法确定原文件权限，已取消保存")?;
    let uid = expected.uid.ok_or("EDITOR_OWNERSHIP_UNKNOWN")?;
    let gid = expected.gid.ok_or("EDITOR_OWNERSHIP_UNKNOWN")?;
    if permissions & 0o7000 != 0 {
        return Err("特殊权限文件不支持在线保存，请使用 Shell".into());
    }
    let (parent, _) = expected.path.rsplit_once('/').ok_or("文件路径无效")?;
    let parent_dir = if parent.is_empty() { "/" } else { parent };
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| e.to_string())?;
    let directory = child_path(parent_dir, &format!(".conch-edit-{:032x}", u128::from_be_bytes(random)))?;
    let temp = child_path(&directory, "replacement.tmp")?;
    let backup = child_path(&directory, "original.bak")?;
    let user = binding.user.as_deref();
    crate::sftp::scp::mkdir_private(&binding.handle, &directory, user).await?;
    crate::sftp::scp::write_new_private_bytes(&binding.handle, &backup, expected.text.as_bytes(), user)
        .await
        .map_err(|e| format!("备份失败，原文件未改动：{e}；备份路径：{backup}"))?;
    let backup_meta = crate::sftp::scp::stat(&binding.handle, &backup, user).await?;
    if !backup_meta.is_some_and(|m| m.is_file() && m.permissions.map(|p| p & 0o7777) == Some(0o600)) {
        return Err(format!("EDITOR_BACKUP_PERMISSIONS: {backup}"));
    }

    let prepared = async {
        crate::sftp::scp::write_new_private_bytes(&binding.handle, &temp, text.as_bytes(), user).await?;
        let meta = crate::sftp::scp::stat(&binding.handle, &temp, user).await?.ok_or("EDITOR_METADATA_MISMATCH")?;
        if meta.uid != Some(uid) || meta.gid != Some(gid) {
            crate::sftp::scp::chown(&binding.handle, &temp, uid, gid, user).await?;
        }
        crate::sftp::scp::chmod(&binding.handle, &temp, permissions & 0o777, user).await?;
        let staged = read_scp(binding, &temp).await?;
        if staged.text != text || !same_metadata(&expected, &staged) {
            return Err("EDITOR_METADATA_MISMATCH".into());
        }
        if read_scp(binding, &expected.path).await? != expected {
            return Err("远端文件已被修改，未覆盖；请重新读取并合并修改".into());
        }
        Ok::<_, String>(())
    }
    .await;
    if let Err(e) = prepared {
        let _ = crate::sftp::scp::remove(&binding.handle, &temp, false, user).await;
        return Err(format!("{e}；备份：{backup}"));
    }

    if let Err(e) = crate::sftp::scp::rename(&binding.handle, &temp, &expected.path, user).await {
        return Err(format!(
            "保存未获确认（{e}），请重新读取文件核实。草稿已保留；备份：{backup}；临时文件：{temp}"
        ));
    }
    let document = read_scp(binding, &expected.path)
        .await
        .map_err(|e| format!("文件已替换，但回读验证失败：{e}；请重新读取核实。备份：{backup}"))?;
    if document.text != text {
        return Err(format!("保存后文件再次变化，请重新读取；备份：{backup}"));
    }
    if !same_metadata(&expected, &document) {
        return Err(format!("EDITOR_METADATA_MISMATCH: {backup}"));
    }
    Ok(SavedText {
        document,
        backup_path: backup,
    })
}

fn same_metadata(expected: &RemoteText, actual: &RemoteText) -> bool {
    expected.permissions.map(|p| p & 0o7777) == actual.permissions.map(|p| p & 0o7777)
        && expected.uid == actual.uid && expected.gid == actual.gid
}

async fn read(s: &RawSftpSession, path: &str, scope: &str) -> Result<RemoteText, String> {
    if !path.starts_with('/') || path.len() > 4096 || path.contains('\0') { return Err("无效的远端绝对路径".into()); }
    let meta = bounded(s.lstat(path)).await?.attrs;
    if !meta.file_type().is_file() { return Err("仅可编辑普通文件，不跟随符号链接".into()); }
    let size = meta.size.ok_or("无法读取文件大小")?;
    if size > MAX_TEXT as u64 { return Err("在线编辑最多支持 1 MiB，请下载后编辑".into()); }
    let handle = bounded(s.open(path, OpenFlags::READ, FileAttributes::default())).await?.handle;
    let result = async {
        let mut data = Vec::new();
        loop {
            let chunk = tokio::time::timeout(std::time::Duration::from_secs(30), s.read(&handle, data.len() as u64, 32768)).await.map_err(|_| "读取文件超时")?;
            match chunk {
                Ok(chunk) if !chunk.data.is_empty() => data.extend_from_slice(&chunk.data),
                Ok(_) => return Err("服务器返回空数据，读取未完成".into()),
                Err(russh_sftp::client::error::Error::Status(status)) if status.status_code == StatusCode::Eof => break,
                Err(e) => return Err(e.to_string()),
            }
            if data.len() > MAX_TEXT { return Err("读取期间文件变大，已停止".into()); }
        }
        let after = bounded(s.fstat(&handle)).await?.attrs;
        if data.len() as u64 != size || after.size != meta.size || after.mtime != meta.mtime
            || after.permissions != meta.permissions || after.uid != meta.uid || after.gid != meta.gid {
            return Err("文件在读取期间发生变化，请重新打开".into());
        }
        let text = String::from_utf8(data).map_err(|_| "在线编辑仅支持 UTF-8 文本，请下载后编辑")?;
        validate_text(&text)?;
        Ok(RemoteText { path: path.into(), text, modified: meta.mtime, permissions: meta.permissions, uid: meta.uid, gid: meta.gid, scope: scope.into() })
    }.await;
    let _ = s.close(handle).await;
    result
}

async fn write_new(s: &RawSftpSession, path: &str, text: &str, attrs: FileAttributes) -> Result<(), String> {
    let handle = bounded(s.open(path, OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
        FileAttributes { permissions: Some(0o600), ..Default::default() })).await?.handle;
    let result = async {
        for (index, chunk) in text.as_bytes().chunks(32768).enumerate() {
            bounded(s.write(&handle, (index * 32768) as u64, chunk.to_vec())).await?;
        }
        bounded(s.fsetstat(&handle, attrs)).await?;
        Ok(())
    }.await;
    let closed = bounded(s.close(handle)).await.map(|_| ());
    result.and(closed)
}

async fn save(s: &RawSftpSession, expected: RemoteText, text: String) -> Result<SavedText, String> {
    validate_text(&text)?;
    validate_text(&expected.text)?;
    if read(s, &expected.path, &expected.scope).await? != expected {
        return Err("远端文件已被修改，未覆盖。请重新读取并合并修改；你的草稿仍保留。".into());
    }
    let permissions = expected.permissions.ok_or("无法确定原文件权限，已取消保存")?;
    if permissions & 0o7000 != 0 { return Err("特殊权限文件不支持在线保存，请使用 Shell".into()); }
    let (parent, _) = expected.path.rsplit_once('/').ok_or("文件路径无效")?;
    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
    let temp = child_path(if parent.is_empty() { "/" } else { parent }, &format!(".conch-edit-{id:x}.tmp"))?;
    let backup = child_path(if parent.is_empty() { "/" } else { parent }, &format!(".conch-edit-{id:x}.bak"))?;
    let attrs = FileAttributes { permissions: Some(permissions & 0o777), uid: expected.uid, gid: expected.gid, ..Default::default() };
    // The backup is private to the current login, never sent to a model.
    write_new(s, &backup, &expected.text, FileAttributes { permissions: Some(0o600), ..Default::default() }).await
        .map_err(|e| format!("备份失败，原文件未改动：{e}；备份路径：{backup}"))?;
    let prepared = async {
        write_new(s, &temp, &text, attrs).await?;
        // SFTP has no compare-and-swap. Check again immediately before the atomic rename.
        if read(s, &expected.path, &expected.scope).await? != expected { return Err("远端文件已被修改，未覆盖；请重新读取并合并修改".into()); }
        Ok::<_, String>(())
    }.await;
    if let Err(e) = prepared {
        let _ = s.remove(&temp).await;
        return Err(format!("{e}；备份：{backup}"));
    }
    let mut data = Vec::new();
    for path in [&temp, &expected.path] { data.extend_from_slice(&(path.len() as u32).to_be_bytes()); data.extend_from_slice(path.as_bytes()); }
    match bounded(s.extended("posix-rename@openssh.com", data)).await {
        Ok(Packet::Status(status)) if status.status_code == StatusCode::Ok => {},
        _ => return Err(format!("保存未获确认，请重新读取文件核实。草稿已保留；备份：{backup}；临时文件：{temp}")),
    }
    let document = read(s, &expected.path, &expected.scope).await
        .map_err(|e| format!("文件已替换，但回读验证失败：{e}；请重新读取核实。备份：{backup}"))?;
    if document.text != text { return Err(format!("保存后文件再次变化，请重新读取；备份：{backup}")); }
    Ok(SavedText { document, backup_path: backup })
}

pub(crate) async fn read_remote_text(
    mgr: &SessionManager,
    sid: &str,
    path: &str,
) -> Result<RemoteText, String> {
    match open_transport(mgr, sid).await? {
        EditorTransport::Sftp { session, scope, .. } => {
            let result = read(&session, path, &scope).await;
            let _ = session.close_session();
            result
        }
        EditorTransport::Scp(binding) => read_scp(&binding, path).await,
    }
}

pub(crate) async fn save_remote_text(
    mgr: &SessionManager,
    sid: &str,
    expected: RemoteText,
    text: String,
) -> Result<SavedText, String> {
    let _lock = SAVING.lock().await;
    match open_transport(mgr, sid).await? {
        EditorTransport::Sftp {
            session,
            atomic_rename,
            scope,
        } => {
            let result = if expected.scope != scope {
                Err("连接目标已改变，请重新打开文件".into())
            } else if atomic_rename {
                save(&session, expected, text).await
            } else {
                Err("服务器不支持安全替换（posix-rename），请下载后编辑；原文件未改动".into())
            };
            let _ = session.close_session();
            result
        }
        EditorTransport::Scp(binding) => save_scp(&binding, expected, text).await,
    }
}

#[tauri::command]
pub async fn sftp_read_text(mgr: State<'_, SessionManager>, documents: State<'_, DraftDocuments>, sid: String, path: String) -> Result<RemoteText, String> {
    let document = read_remote_text(&mgr, &sid, &path).await?;
    documents.remember(&document)?;
    Ok(document)
}
#[tauri::command]
pub async fn sftp_save_text(mgr: State<'_, SessionManager>, sid: String, expected: RemoteText, text: String) -> Result<SavedText, String> {
    save_remote_text(&mgr, &sid, expected, text).await
}
