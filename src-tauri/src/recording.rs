//! Explicit opt-in, output-only asciicast v2 recordings. Input keystrokes are never recorded.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tauri::State;
const LIMIT: u64 = 20 * 1024 * 1024;
const MAX_NOTICES: usize = 64;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingInfo {
    pub id: String,
    pub title: String,
    pub timestamp: u64,
    pub bytes: u64,
}
#[derive(Clone, Default, Serialize)]
pub struct RecordingStatus {
    pub id: Option<String>,
    pub message: String,
}
#[derive(Serialize, Deserialize)]
pub struct Cast {
    pub width: u16,
    pub height: u16,
    pub events: Vec<(f64, String, String)>,
}
struct Writer {
    file: File,
    id: String,
    start: Instant,
    bytes: u64,
    events: usize,
    pending: Vec<u8>,
    redact: bool,
}
pub struct Recordings {
    dir: PathBuf,
    writers: Mutex<HashMap<String, Writer>>,
    active_count: AtomicUsize,
    notices: Mutex<HashMap<String, RecordingStatus>>,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn dims(cols: u16, rows: u16) -> Result<(), String> {
    if !(2..=500).contains(&cols) || !(1..=300).contains(&rows) {
        Err("录制终端尺寸超出范围".into())
    } else {
        Ok(())
    }
}
fn secure_file(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}
impl Writer {
    fn event(&mut self, kind: &str, data: &str) -> Result<(), String> {
        let line = serde_json::to_string(&(self.start.elapsed().as_secs_f64(), kind, data))
            .map_err(|e| e.to_string())?
            + "\n";
        if self.events >= 200000
            || self.start.elapsed().as_secs() > 604800
            || self.bytes + line.len() as u64 > LIMIT
        {
            return Err("已达到录制上限（20 MB / 20 万事件 / 7 天），录制已自动停止".into());
        }
        self.file
            .write_all(line.as_bytes())
            .map_err(|e| format!("录制写入失败：{e}"))?;
        self.bytes += line.len() as u64;
        self.events += 1;
        Ok(())
    }
    fn output(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.pending.extend_from_slice(bytes);
        let mut text = String::new();
        let mut offset = 0;
        while offset < self.pending.len() {
            match std::str::from_utf8(&self.pending[offset..]) {
                Ok(s) => {
                    text.push_str(s);
                    offset = self.pending.len();
                }
                Err(e) => {
                    let end = offset + e.valid_up_to();
                    if let Ok(valid) = std::str::from_utf8(&self.pending[offset..end]) {
                        text.push_str(valid);
                    }
                    offset = end;
                    match e.error_len() {
                        Some(n) => {
                            text.push('\u{fffd}');
                            offset += n;
                        }
                        None => break,
                    }
                }
            }
        }
        self.pending.drain(..offset);
        if !text.is_empty() {
            let final_text = if self.redact {
                crate::redact::redact_text(&text)
            } else {
                text
            };
            self.event("o", &final_text)?;
        }
        Ok(())
    }
}
impl Recordings {
    pub fn new(dir: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        Ok(Self {
            dir,
            writers: Mutex::new(HashMap::new()),
            active_count: AtomicUsize::new(0),
            notices: Mutex::new(HashMap::new()),
        })
    }
    fn record_notice(&self, sid: String, status: RecordingStatus) {
        let mut notices = self.notices.lock().unwrap_or_else(|e| e.into_inner());
        if notices.len() >= MAX_NOTICES && !notices.contains_key(&sid) {
            if let Some(evict_key) = notices
                .iter()
                .find(|(_, v)| v.id.is_none())
                .map(|(k, _)| k.clone())
                .or_else(|| notices.keys().next().cloned())
            {
                notices.remove(&evict_key);
            }
        }
        notices.insert(sid, status);
    }
    fn path(&self, id: &str) -> Result<PathBuf, String> {
        if id.is_empty() || id.len() > 80 || !id.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            return Err("无效的录制 ID".into());
        }
        let path = self.dir.join(format!("{id}.cast"));
        if path.is_symlink() {
            return Err("不读取符号链接录制".into());
        }
        Ok(path)
    }
    pub fn start(
        &self,
        sid: &str,
        title: &str,
        cols: u16,
        rows: u16,
    ) -> Result<RecordingStatus, String> {
        self.start_with_options(sid, title, cols, rows, false)
    }
    pub fn start_with_options(
        &self,
        sid: &str,
        title: &str,
        cols: u16,
        rows: u16,
        redact: bool,
    ) -> Result<RecordingStatus, String> {
        dims(cols, rows)?;
        if title.len() > 512 {
            return Err("录制标题过长".into());
        }
        let mut writers = self.writers.lock().map_err(|e| e.to_string())?;
        if writers.contains_key(sid) {
            return Err("该会话已在录制".into());
        }
        if writers.len() >= 8 {
            return Err("最多同时录制 8 个会话".into());
        }
        let id = format!(
            "{}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            std::process::id()
        );
        let mut file = secure_file(&self.path(&id)?).map_err(|e| e.to_string())?;
        let header = json!({"version":2,"width":cols,"height":rows,"timestamp":now(),"title":title,"redacted":redact,"env":{"TERM":"xterm-256color"}}).to_string() + "\n";
        file.write_all(header.as_bytes())
            .map_err(|e| e.to_string())?;
        writers.insert(
            sid.into(),
            Writer {
                file,
                id: id.clone(),
                start: Instant::now(),
                bytes: header.len() as u64,
                events: 0,
                pending: vec![],
                redact,
            },
        );
        self.active_count.store(writers.len(), Ordering::Release);
        drop(writers);
        let status = RecordingStatus {
            id: Some(id),
            message: if redact {
                "正在录制终端输出（已开启敏感信息脱敏，不记录输入按键）".into()
            } else {
                "正在录制终端输出（不记录输入按键）".into()
            },
        };
        self.record_notice(sid.into(), status.clone());
        Ok(status)
    }
    pub fn status(&self, sid: &str) -> RecordingStatus {
        self.notices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(sid)
            .cloned()
            .unwrap_or_default()
    }
    fn capture(&self, sid: &str, action: impl FnOnce(&mut Writer) -> Result<(), String>) {
        // Fast path: skip locking the writer map on every PTY/SSH chunk when no session is recording.
        if self.active_count.load(Ordering::Acquire) == 0 {
            return;
        }
        let mut writers = self.writers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(w) = writers.get_mut(sid) {
            if let Err(e) = action(w) {
                writers.remove(sid);
                self.active_count.store(writers.len(), Ordering::Release);
                drop(writers);
                self.record_notice(
                    sid.into(),
                    RecordingStatus {
                        id: None,
                        message: e,
                    },
                );
            }
        }
    }
    pub fn output(&self, sid: &str, bytes: &[u8]) {
        self.capture(sid, |w| w.output(bytes));
    }
    pub fn resize(&self, sid: &str, cols: u16, rows: u16) {
        if dims(cols, rows).is_ok() {
            self.capture(sid, |w| w.event("r", &format!("{cols}x{rows}")));
        }
    }
    pub fn stop(&self, sid: &str) -> Result<RecordingStatus, String> {
        let removed = {
            let mut writers = self.writers.lock().map_err(|e| e.to_string())?;
            let w = writers.remove(sid);
            self.active_count.store(writers.len(), Ordering::Release);
            w
        };
        if let Some(mut w) = removed {
            let result = (|| {
                if !w.pending.is_empty() {
                    let pending = std::mem::take(&mut w.pending);
                    let text = String::from_utf8_lossy(&pending);
                    let final_text = if w.redact {
                        crate::redact::redact_text(&text)
                    } else {
                        text.into_owned()
                    };
                    w.event("o", &final_text)?;
                }
                w.file.flush().map_err(|e| e.to_string())?;
                w.file.sync_all().map_err(|e| e.to_string())
            })();
            let status = RecordingStatus {
                id: None,
                message: match result {
                    Ok(()) => "录制已保存到本机，可在录制列表回放或导出".into(),
                    Err(e) => format!("录制停止，但保存失败：{e}"),
                },
            };
            self.record_notice(sid.into(), status.clone());
            Ok(status)
        } else {
            Ok(self.status(sid))
        }
    }
    pub fn close_all(&self) {
        let drained: Vec<(String, Writer)> = {
            let mut writers = self.writers.lock().unwrap_or_else(|e| e.into_inner());
            self.active_count.store(0, Ordering::Release);
            writers.drain().collect()
        };
        for (sid, mut w) in drained {
            if !w.pending.is_empty() {
                let pending = std::mem::take(&mut w.pending);
                let text = String::from_utf8_lossy(&pending);
                let final_text = if w.redact {
                    crate::redact::redact_text(&text)
                } else {
                    text.into_owned()
                };
                let _ = w.event("o", &final_text);
            }
            let _ = w.file.flush();
            let _ = w.file.sync_all();
            self.record_notice(
                sid,
                RecordingStatus {
                    id: None,
                    message: "录制已保存到本机，可在录制列表回放或导出".into(),
                },
            );
        }
    }
    pub fn list(&self) -> Result<Vec<RecordingInfo>, String> {
        let active: Vec<_> = self
            .writers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|w| w.id.clone())
            .collect();
        let mut result = vec![];
        for entry in std::fs::read_dir(&self.dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("cast") || path.is_symlink() {
                continue;
            }
            let Some(stem) = path.file_stem() else {
                continue;
            };
            let id = stem.to_string_lossy().to_string();
            if active.contains(&id) {
                continue;
            }
            let mut header = String::new();
            BufReader::new(File::open(&path).map_err(|e| e.to_string())?)
                .take(4096)
                .read_line(&mut header)
                .map_err(|e| e.to_string())?;
            if let Ok(h) = serde_json::from_str::<Value>(&header) {
                result.push(RecordingInfo {
                    id,
                    title: h["title"].as_str().unwrap_or("终端录制").into(),
                    timestamp: h["timestamp"].as_u64().unwrap_or(0),
                    bytes: entry.metadata().map_err(|e| e.to_string())?.len(),
                });
            }
        }
        result.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(result)
    }
    fn content(&self, id: &str) -> Result<String, String> {
        let mut s = String::new();
        File::open(self.path(id)?)
            .map_err(|e| e.to_string())?
            .take(LIMIT + 1)
            .read_to_string(&mut s)
            .map_err(|e| e.to_string())?;
        if s.len() as u64 > LIMIT {
            return Err("录制文件超过 20 MB".into());
        }
        Ok(s)
    }
    pub fn read(&self, id: &str) -> Result<Cast, String> {
        parse(&self.content(id)?)
    }
    pub fn delete(&self, id: &str) -> Result<(), String> {
        if self
            .writers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .any(|w| w.id == id)
        {
            return Err("请先停止录制".into());
        }
        std::fs::remove_file(self.path(id)?).map_err(|e| e.to_string())
    }
}
pub fn parse(text: &str) -> Result<Cast, String> {
    let mut lines = text.lines();
    let h: Value =
        serde_json::from_str(lines.next().ok_or("录制为空")?).map_err(|e| e.to_string())?;
    if h["version"] != 2 {
        return Err("仅支持 asciicast v2".into());
    }
    let width = h["width"]
        .as_u64()
        .filter(|v| *v <= 500)
        .ok_or("无效的宽度")? as u16;
    let height = h["height"]
        .as_u64()
        .filter(|v| *v <= 300)
        .ok_or("无效的高度")? as u16;
    dims(width, height)?;
    let mut events = vec![];
    let mut last = 0.;
    for line in lines {
        // A crash may leave one partial final event; retain all complete preceding events.
        let (time, kind, data): (f64, String, String) = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) if !text.ends_with('\n') && line == text.lines().last().unwrap_or("") => break,
            Err(e) => return Err(format!("录制事件损坏：{e}")),
        };
        if !time.is_finite() || time < last || time > 604800. || events.len() >= 200000 {
            return Err("录制时序或事件数量超出范围".into());
        }
        if kind != "o" && kind != "r" {
            return Err("不支持的录制事件".into());
        }
        if kind == "r" {
            let (c, r) = data.split_once('x').ok_or("无效尺寸事件")?;
            dims(
                c.parse().map_err(|_| "无效宽度")?,
                r.parse().map_err(|_| "无效高度")?,
            )?;
        }
        last = time;
        events.push((time, kind, data));
    }
    Ok(Cast {
        width,
        height,
        events,
    })
}
/// Redact every output (`"o"`) frame inside an asciicast v2 text payload while preserving header & resize events.
pub fn redact_cast_content(text: &str) -> Result<String, String> {
    let cast = parse(text)?;
    let first_line = text.lines().next().ok_or("录制为空")?;
    let mut header: Value = serde_json::from_str(first_line).map_err(|e| e.to_string())?;
    if let Some(obj) = header.as_object_mut() {
        obj.insert("redacted".into(), Value::Bool(true));
    }
    let mut out = serde_json::to_string(&header).map_err(|e| e.to_string())?;
    out.push('\n');
    for (time, kind, data) in cast.events {
        let final_data = if kind == "o" {
            crate::redact::redact_text(&data)
        } else {
            data
        };
        let line = serde_json::to_string(&(time, kind, final_data)).map_err(|e| e.to_string())?;
        out.push_str(&line);
        out.push('\n');
    }
    Ok(out)
}

#[tauri::command]
pub fn recording_start(
    mgr: State<'_, crate::pty::SessionManager>,
    recordings: State<'_, Recordings>,
    sid: String,
    title: String,
    cols: u16,
    rows: u16,
    redact: Option<bool>,
) -> Result<RecordingStatus, String> {
    mgr.ensure_session(&sid)?;
    recordings.start_with_options(&sid, &title, cols, rows, redact.unwrap_or(false))
}
#[tauri::command]
pub fn recording_status(recordings: State<'_, Recordings>, sid: String) -> RecordingStatus {
    recordings.status(&sid)
}
#[tauri::command]
pub fn recording_stop(
    recordings: State<'_, Recordings>,
    sid: String,
) -> Result<RecordingStatus, String> {
    recordings.stop(&sid)
}
#[tauri::command(async)]
pub fn recording_list(recordings: State<'_, Recordings>) -> Result<Vec<RecordingInfo>, String> {
    recordings.list()
}
#[tauri::command(async)]
pub fn recording_read(recordings: State<'_, Recordings>, id: String) -> Result<Cast, String> {
    recordings.read(&id)
}
#[tauri::command(async)]
pub fn recording_delete(recordings: State<'_, Recordings>, id: String) -> Result<(), String> {
    recordings.delete(&id)
}
#[tauri::command]
pub async fn recording_export(
    recordings: State<'_, Recordings>,
    id: String,
) -> Result<Option<String>, String> {
    let content = recordings.content(&id)?;
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_file_name(format!("conch-{id}.cast"))
        .add_filter("asciicast", &["cast"])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    // Native save dialog confirms overwrite; exports retain sensitive output as plain text.
    tokio::fs::write(file.path(), content)
        .await
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    Ok(Some(file.path().display().to_string()))
}
#[tauri::command]
pub async fn recording_export_redacted(
    recordings: State<'_, Recordings>,
    id: String,
) -> Result<Option<String>, String> {
    let raw = recordings.content(&id)?;
    let redacted = redact_cast_content(&raw)?;
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_file_name(format!("conch-{id}-redacted.cast"))
        .add_filter("asciicast", &["cast"])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    tokio::fs::write(file.path(), redacted)
        .await
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    Ok(Some(file.path().display().to_string()))
}

/// Convert an asciicast v2 `.cast` or `.json` recording into normalized asciicast v2 text.
pub fn normalize_imported_recording(raw: &str, fallback_title: &str) -> Result<String, String> {
    if parse(raw).is_ok() {
        return Ok(raw.to_string());
    }
    // JSON recording format: `{ meta: { width, height, timestamp, title }, events: [{ time, type, data }] }`
    let val: Value =
        serde_json::from_str(raw).map_err(|_| "文件不是有效的 asciicast v2 (.cast) 或录制 JSON 格式".to_string())?;
    let meta = val.get("meta").and_then(Value::as_object).ok_or("录制 JSON 缺少 meta 字段")?;
    let width = meta.get("width").and_then(Value::as_u64).unwrap_or(80).clamp(2, 500) as u16;
    let height = meta.get("height").and_then(Value::as_u64).unwrap_or(24).clamp(1, 300) as u16;
    let ts = meta.get("timestamp").and_then(Value::as_u64).unwrap_or_else(now);
    let title = meta
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback_title);
    let mut out = serde_json::to_string(&json!({
        "version": 2,
        "width": width,
        "height": height,
        "timestamp": ts,
        "title": title,
    }))
    .map_err(|e| e.to_string())?;
    out.push('\n');
    if let Some(events) = val.get("events").and_then(Value::as_array) {
        for ev in events {
            let time = ev.get("time").and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
            let kind = ev.get("type").and_then(Value::as_str).unwrap_or("o");
            if kind != "o" && kind != "r" {
                continue;
            }
            let data = ev.get("data").and_then(Value::as_str).unwrap_or("");
            let line = serde_json::to_string(&(time, kind, data)).map_err(|e| e.to_string())?;
            out.push_str(&line);
            out.push('\n');
        }
    }
    parse(&out)?;
    Ok(out)
}

#[tauri::command]
pub async fn recording_import(
    recordings: State<'_, Recordings>,
    source_path: Option<String>,
) -> Result<Option<RecordingInfo>, String> {
    let picked = if let Some(p) = source_path.filter(|s| !s.trim().is_empty()) {
        PathBuf::from(p.trim())
    } else {
        let Some(file) = rfd::AsyncFileDialog::new()
            .add_filter("Terminal Recording", &["cast", "json"])
            .pick_file()
            .await
        else {
            return Ok(None);
        };
        file.path().to_path_buf()
    };
    let meta = tokio::fs::metadata(&picked)
        .await
        .map_err(|e| format!("无法读取录制文件：{e}"))?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err("录制文件无效或超过 20 MiB 大小限制".into());
    }
    let raw = tokio::fs::read_to_string(&picked)
        .await
        .map_err(|e| format!("读取录制文件失败：{e}"))?;
    let fallback_title = picked
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Imported Recording");
    let normalized = normalize_imported_recording(&raw, fallback_title)?;
    let mut rnd = [0u8; 4];
    getrandom::fill(&mut rnd).map_err(|e| e.to_string())?;
    let hex: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let id = format!("imp-{}-{hex}", now());
    let dest = recordings.dir.join(format!("{id}.cast"));
    tokio::fs::write(&dest, normalized.as_bytes())
        .await
        .map_err(|e| format!("保存导入录制失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600));
    }
    Ok(Some(RecordingInfo {
        id,
        title: fallback_title.to_string(),
        timestamp: now(),
        bytes: normalized.len() as u64,
    }))
}

#[tauri::command]
pub async fn recording_export_text(
    recordings: State<'_, Recordings>,
    id: String,
) -> Result<Option<String>, String> {
    let raw = recordings.content(&id)?;
    let cast = parse(&raw)?;
    let mut joined = String::new();
    for (_, kind, data) in cast.events {
        if kind == "o" {
            joined.push_str(&data);
        }
    }
    let plain = crate::session_diagnostics::strip_ansi_for_printable_log(&joined);
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_file_name(format!("conch-{id}.txt"))
        .add_filter("Plain Text Log", &["txt", "log"])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    tokio::fs::write(file.path(), plain)
        .await
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o600));
    }
    Ok(Some(file.path().display().to_string()))
}

#[tauri::command]
pub async fn recording_export_gif_bytes(
    id: String,
    bytes: Vec<u8>,
) -> Result<Option<String>, String> {
    if bytes.len() < 6 || (&bytes[..6] != b"GIF89a" && &bytes[..6] != b"GIF87a") {
        return Err("无效的 GIF 数据".into());
    }
    if bytes.len() > 64 * 1024 * 1024 {
        return Err("导出的 GIF 超过 64 MiB 限制".into());
    }
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_file_name(format!("conch-{id}.gif"))
        .add_filter("Animated GIF", &["gif"])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    tokio::fs::write(file.path(), &bytes)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some(file.path().display().to_string()))
}
