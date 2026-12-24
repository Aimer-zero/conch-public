//! M4-2：ZModem rz/sz —— SSH 终端内直接收发文件。
//!
//! 分层（事件走回调不依赖 AppHandle，可集成测试——同 llm::run_chat 模式）：
//! - [`ZmodemDetector`]：终端输出流里的启动特征检测（纯状态机，跨 chunk 缓冲）；
//! - [`run_download`] / [`run_upload`]：zmodem2 `Receiver`/`Sender` 的驱动循环，
//!   wire 字节 ↔ [`ZmodemWire`]（生产 = SSH `ChannelWriteHalf`），file 字节 ↔ 本地文件；
//! - [`ZmodemSessions`]：sid → 取消句柄注册表（判重入/取消/session_close 清理，
//!   同 sftp::Transfers 模式）。
//!
//! ZRQINIT (00) 来自远端发送方；ZRINIT (01) 来自远端接收方。

use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use zmodem2::{Action, Event, FileInfo, Position, Receiver, Sender};

// CAN 是 ZDLE (0x18)，不是 Ctrl-C。
const CAN_ABORT: [u8; 8] = [0x18; 8];
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const RESPONSE_TIMEOUT_MESSAGE: &str =
    "远端传输响应超时，已停止传输；请确认连接正常后重新执行 rz / sz";

// Protocol retries must not keep the terminal locked indefinitely after the peer exits.
async fn write_wire<W: ZmodemWire>(
    writer: &W,
    bytes: &[u8],
    cancel: &CancellationToken,
) -> Result<(), String> {
    tokio::select! {
        result = tokio::time::timeout(RESPONSE_TIMEOUT, writer.write_wire(bytes)) =>
            result.map_err(|_| RESPONSE_TIMEOUT_MESSAGE.to_string())?,
        _ = cancel.cancelled() => Err("已取消".into()),
    }
}

/// SSH 场景的 Receiver 流控：buffer_len=0（nonstop）+ CANOVIO——zmodem2 文档明示
/// TCP/SSH 管道应如此，否则每 1KB 一次往返，长延迟链路会被拖死。
fn ssh_receiver() -> Result<Receiver, zmodem2::Error> {
    Receiver::with_flow_control(0, true)
}

fn es(e: zmodem2::Error) -> String {
    format!("zmodem: {e:?}")
}

// ── 检测器 ───────────────────────────────────────────────────────────────────

/// 触发方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// 远端 sz 发 ZRQINIT → 本地下载
    Download,
    /// 远端 rz 发 ZRINIT → 本地上传
    Upload,
}

const PAT_DOWNLOAD: &[u8] = b"**\x18B00";
const PAT_UPLOAD: &[u8] = b"**\x18B01";

/// 终端输出流检测器：喂入 PTY/SSH 输出 chunk，未触发部分原样吐回（应继续 emit 到
/// term://），命中启动特征时返回触发方向——命中帧起点之后的字节归 ZModem 会话。
#[derive(Debug, Default)]
pub struct ZmodemDetector {
    pending: Vec<u8>,
    fired: bool,
}

impl ZmodemDetector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Zero-copy fast path for normal terminal traffic (99.9%+ chunks have no pending prefix and no `*` byte).
    pub fn feed_cow<'a>(&mut self, chunk: &'a [u8]) -> (std::borrow::Cow<'a, [u8]>, Option<Trigger>) {
        if self.fired {
            return (std::borrow::Cow::Borrowed(chunk), None);
        }
        if self.pending.is_empty() && !chunk.contains(&b'*') {
            return (std::borrow::Cow::Borrowed(chunk), None);
        }
        let (owned, trigger) = self.feed(chunk);
        (std::borrow::Cow::Owned(owned), trigger)
    }

    /// 返回（应 emit 到 term:// 的字节, 触发结果）。触发后检测器停止工作，
    /// 调用方把后续字节交给会话任务，会话结束后 [`Self::reset`] 复位。
    pub fn feed(&mut self, chunk: &[u8]) -> (Vec<u8>, Option<Trigger>) {
        if self.fired {
            // 防御：触发后不应再喂（调用方走会话分支）；原样透传避免丢字节
            return (chunk.to_vec(), None);
        }
        if self.pending.is_empty() && !chunk.contains(&b'*') {
            return (chunk.to_vec(), None);
        }
        self.pending.extend_from_slice(chunk);
        // 下载模式是上传模式的超集（多了 "rz\r" 前缀）：同一位置同时命中按下载
        let dl = find(&self.pending, PAT_DOWNLOAD);
        let ul = find(&self.pending, PAT_UPLOAD);
        let hit = match (dl, ul) {
            (Some(d), Some(u)) => Some((
                d.min(u),
                if d <= u {
                    Trigger::Download
                } else {
                    Trigger::Upload
                },
            )),
            (Some(d), None) => Some((d, Trigger::Download)),
            (None, Some(u)) => Some((u, Trigger::Upload)),
            (None, None) => None,
        };
        if let Some((idx, trigger)) = hit {
            let out = self.pending[..idx].to_vec();
            self.pending.drain(..idx);
            self.fired = true;
            return (out, Some(trigger));
        }
        // 只保留真正匹配启动前缀的后缀，否则短 prompt / 键盘回显会一直滞留。
        let keep = (1..PAT_DOWNLOAD.len())
            .rev()
            .find(|&n| {
                n <= self.pending.len()
                    && [PAT_DOWNLOAD, PAT_UPLOAD]
                        .iter()
                        .any(|pat| n < pat.len() && self.pending.ends_with(&pat[..n]))
            })
            .unwrap_or(0);
        let cut = self.pending.len() - keep;
        (self.pending.drain(..cut).collect(), None)
    }

    /// 包含启动帧和同一 SSH 包的后续数据，不能丢弃。
    pub fn take_wire(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }

    pub fn finish_output(&mut self) -> Vec<u8> {
        if self.fired {
            Vec::new()
        } else {
            std::mem::take(&mut self.pending)
        }
    }

    /// 会话结束后复位（残余字节由调用方按普通输出处理）。
    pub fn reset(&mut self) {
        self.pending.clear();
        self.fired = false;
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ── 会话注册表 ───────────────────────────────────────────────────────────────

/// 一个进行中的 ZModem 会话句柄：取消令牌 + 存活标志（读循环据此恢复 term 流）。
pub struct ZmodemHandle {
    pub cancel: CancellationToken,
    pub active: Arc<AtomicBool>,
}

/// sid → 会话句柄（同 sftp::Transfers 的 managed state 模式）。
pub struct ZmodemSessions(pub Mutex<HashMap<String, Arc<ZmodemHandle>>>);

/// 读循环持有的会话管道：字节转发端 + 存活标志（active=false 后读循环恢复 term 流）。
pub struct ZmodemPipe {
    pub tx: mpsc::Sender<Vec<u8>>,
    pub active: Arc<AtomicBool>,
}

impl Default for ZmodemSessions {
    fn default() -> Self {
        Self::new()
    }
}

impl ZmodemSessions {
    pub fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }

    /// 注册新会话；同 sid 已有活跃会话时返回 None（读循环不会重复触发，双保险）。
    pub fn register(&self, sid: &str) -> Option<Arc<ZmodemHandle>> {
        let mut map = self.0.lock().ok()?;
        if map.contains_key(sid) {
            return None;
        }
        let handle = Arc::new(ZmodemHandle {
            cancel: CancellationToken::new(),
            active: Arc::new(AtomicBool::new(true)),
        });
        map.insert(sid.to_string(), handle.clone());
        Some(handle)
    }

    /// 会话任务尾部按 sid 移除（session_close 亦调用，幂等）。
    pub fn remove(&self, sid: &str, handle: &Arc<ZmodemHandle>) {
        if let Ok(mut map) = self.0.lock() {
            if map.get(sid).is_some_and(|h| Arc::ptr_eq(h, handle)) {
                map.remove(sid);
            }
        }
    }

    /// 该 sid 是否有进行中的 ZModem 会话（pty_write 据此丢弃键盘输入防污染协议）。
    pub fn is_active(&self, sid: &str) -> bool {
        self.0.lock().map(|m| m.contains_key(sid)).unwrap_or(false)
    }

    /// 触发取消（zmodem_cancel 命令）；无会话返回 false（幂等）。
    pub fn cancel(&self, sid: &str) -> bool {
        match self.0.lock() {
            Ok(map) => match map.get(sid) {
                Some(h) => {
                    h.cancel.cancel();
                    true
                }
                None => false,
            },
            Err(_) => false,
        }
    }

    /// session_close 清理：移除注册并取消进行中的传输（通道断开任务也会自终，双保险）。
    pub fn shutdown(&self, sid: &str) {
        if let Ok(mut map) = self.0.lock() {
            if let Some(h) = map.remove(sid) {
                h.cancel.cancel();
            }
        }
    }
}

// ── 进度事件 ─────────────────────────────────────────────────────────────────

/// `zmodem://<sid>` 事件载荷（字段形状对齐 sftp::BatchProgress 惯例）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZmodemProgress {
    /// "download" | "upload"
    pub direction: &'static str,
    /// "waiting" | "transferring" | "complete" | "aborted" | "error"
    pub phase: &'static str,
    pub current_path: String,
    pub transferred: u64,
    pub total: u64,
    pub items_done: usize,
    pub items_total: usize,
    /// error phase 的详情，其余为空
    pub message: String,
}

// Limit WebView IPC to 10 updates/s, preserving every phase/file boundary and final count.
fn progress_reporter(mut emit: impl FnMut(ZmodemProgress)) -> impl FnMut(ZmodemProgress) {
    let mut last = Instant::now();
    let mut identity: Option<(String, usize, &'static str)> = None;
    move |p| {
        let next = (p.current_path.clone(), p.items_done, p.phase);
        if identity.as_ref() != Some(&next)
            || p.phase != "transferring"
            || p.transferred == p.total
            || last.elapsed() >= Duration::from_millis(100)
        {
            identity = Some(next);
            last = Instant::now();
            emit(p);
        }
    }
}

impl ZmodemProgress {
    fn done(direction: &'static str, items_done: usize, items_total: usize) -> Self {
        Self {
            direction,
            phase: "complete",
            current_path: String::new(),
            transferred: 0,
            total: 0,
            items_done,
            items_total,
            message: String::new(),
        }
    }

    fn terminal(direction: &'static str, phase: &'static str, message: String) -> Self {
        Self {
            direction,
            phase,
            current_path: String::new(),
            transferred: 0,
            total: 0,
            items_done: 0,
            items_total: 0,
            message,
        }
    }
}

// ── 文件源/汇（生产 rfd 对话框；测试注入路径）──────────────────────────────

/// 下载目标决策：FileStarted 时逐个消费。
pub enum DownloadSink {
    /// rfd 保存对话框（预填远端文件名）；用户取消 = skip 该文件
    Dialog,
    /// 测试注入：按顺序取（None = skip）
    Paths(Vec<Option<PathBuf>>),
}

/// 上传文件来源。
pub enum UploadSource {
    /// rfd 多选对话框；用户取消 = 发 CAN 结束远端 rz
    Dialog,
    /// 测试注入
    Files(Vec<PathBuf>),
}

// ── 下载驱动（远端 sz → 本地落盘）──────────────────────────────────────────

/// 下载会话的可变状态（驱动循环与 FileStarted 决策共用）。
struct DownloadState {
    /// (路径, 已写字节, 总量)；None = 当前无活动文件
    cur: Option<(PathBuf, u64, u64)>,
    items_total: usize,
    items_done: usize,
}

/// 驱动 Receiver 直到会话终止。`rx` 为读循环转发的 channel 输出字节；
/// `on_event` 每次状态变化上抛（含最终 complete/aborted/error）。
pub async fn run_download<W, F>(
    writer: &W,
    mut rx: mpsc::Receiver<Vec<u8>>,
    cancel: CancellationToken,
    mut sink: DownloadSink,
    on_event: F,
) -> Result<(), String>
where
    W: ZmodemWire,
    F: FnMut(ZmodemProgress),
{
    let mut on_event = progress_reporter(on_event);
    on_event(ZmodemProgress::terminal(
        "download",
        "waiting",
        "等待选择保存位置".into(),
    ));
    let mut rc = ssh_receiver().map_err(es)?;
    rc.set_manual_file_accept(true);
    let mut st = DownloadState {
        cur: None,
        items_total: 0,
        items_done: 0,
    };
    let mut leftover: Vec<u8> = Vec::new();
    let mut cur_file: Option<tokio::io::BufWriter<tokio::fs::File>> = None;
    let mut partial: Option<PathBuf> = None;
    let mut last_response = tokio::time::Instant::now();

    let result: Result<(), String> = 'outer: loop {
        if cancel.is_cancelled() {
            break Err("已取消".into());
        }
        match rc.poll() {
            Action::WriteWire(bytes) => {
                let n = bytes.len();
                if let Err(e) = write_wire(writer, bytes, &cancel).await {
                    break 'outer Err(e);
                }
                rc.wire_written(n);
            }
            Action::WriteFile(bytes) => {
                let Some((_, _, _)) = &st.cur else {
                    break 'outer Err("zmodem: 收到文件数据但无活动文件".into());
                };
                let Some(file) = cur_file.as_mut() else {
                    break 'outer Err("zmodem: 文件句柄缺失".into());
                };
                if let Err(e) = tokio::io::AsyncWriteExt::write_all(file, bytes).await {
                    break 'outer Err(format!("写入本地文件失败：{e}"));
                }
                let n = bytes.len();
                if let Err(e) = rc.file_written(n) {
                    break 'outer Err(es(e));
                }
                last_response = tokio::time::Instant::now();
                let entry = st.cur.as_mut().expect("checked above");
                entry.1 += n as u64;
                let (path, transferred, total) = (entry.0.clone(), entry.1, entry.2);
                on_event(ZmodemProgress {
                    direction: "download",
                    phase: "transferring",
                    current_path: path.display().to_string(),
                    transferred,
                    total,
                    items_done: st.items_done,
                    items_total: st.items_total,
                    message: String::new(),
                });
            }
            Action::Event(ev) => match ev {
                Event::FileStarted(info) => {
                    st.items_total += 1;
                    let raw_name = String::from_utf8_lossy(info.name);
                    let name = raw_name.trim_end_matches('\0').trim().to_string();
                    let size = info.size.map(|p| p.get() as u64).unwrap_or(0);
                    let target = match &mut sink {
                        DownloadSink::Dialog => {
                            let dialog = rfd::AsyncFileDialog::new()
                                .set_title("ZModem 下载（另存为）")
                                .set_file_name(if name.is_empty() {
                                    "zmodem-file"
                                } else {
                                    &name
                                })
                                .save_file();
                            let picked = tokio::select! {
                                p = dialog => p,
                                _ = cancel.cancelled() => break 'outer Err("已取消".into()),
                            };
                            picked.map(|f| f.path().to_path_buf())
                        }
                        DownloadSink::Paths(v) => {
                            if v.is_empty() {
                                None
                            } else {
                                v.remove(0)
                            }
                        }
                    };
                    last_response = tokio::time::Instant::now(); // Time spent in a file picker is user time.
                    match target {
                        Some(path) => {
                            if tokio::fs::symlink_metadata(&path).await.is_ok() {
                                break 'outer Err(format!(
                                    "目标已存在，不覆盖：{}",
                                    path.display()
                                ));
                            }
                            let id = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_nanos();
                            let temp = path.with_file_name(format!(".conch-zmodem-{id:x}.part"));
                            let file = match tokio::fs::OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(&temp)
                                .await
                            {
                                Ok(f) => f,
                                Err(e) => break 'outer Err(format!("创建下载文件失败：{e}")),
                            };
                            partial = Some(temp);
                            cur_file = Some(tokio::io::BufWriter::with_capacity(256 * 1024, file));
                            st.cur = Some((path.clone(), 0, size));
                            if let Err(e) = rc.accept_file_at(0) {
                                break 'outer Err(es(e));
                            }
                            on_event(ZmodemProgress {
                                direction: "download",
                                phase: "transferring",
                                current_path: path.display().to_string(),
                                transferred: 0,
                                total: size,
                                items_done: st.items_done,
                                items_total: st.items_total,
                                message: String::new(),
                            });
                        }
                        None => {
                            if let Err(e) = rc.skip_file() {
                                break 'outer Err(es(e));
                            }
                        }
                    }
                }
                Event::FileCompleted => {
                    let Some((path, _, _)) = st.cur.take() else {
                        break 'outer Err("文件状态缺失".into());
                    };
                    if let Some(mut file) = cur_file.take() {
                        if let Err(e) = tokio::io::AsyncWriteExt::flush(&mut file).await {
                            break 'outer Err(e.to_string());
                        }
                    }
                    let Some(temp) = partial.as_ref() else {
                        break 'outer Err("临时文件缺失".into());
                    };
                    // hard_link 在已有目标时原子失败，绝不覆盖原文件。
                    if let Err(e) = tokio::fs::hard_link(temp, &path).await {
                        break 'outer Err(format!("保存文件失败：{e}"));
                    }
                    let _ = tokio::fs::remove_file(temp).await;
                    partial = None;
                    st.items_done += 1;
                    on_event(ZmodemProgress {
                        direction: "download",
                        phase: "transferring",
                        current_path: String::new(),
                        transferred: 0,
                        total: 0,
                        items_done: st.items_done,
                        items_total: st.items_total,
                        message: String::new(),
                    });
                }
                Event::SessionCompleted => {
                    while let Action::WriteWire(bytes) = rc.poll() {
                        let n = bytes.len();
                        if let Err(e) = write_wire(writer, bytes, &cancel).await {
                            break 'outer Err(e);
                        }
                        rc.wire_written(n);
                    }
                    break 'outer Ok(());
                }
                Event::Aborted => {
                    break 'outer Err("已取消".into());
                }
                _ => {}
            },
            Action::Idle => {
                if !leftover.is_empty() {
                    match rc.submit_wire(&leftover) {
                        Ok(n) => {
                            leftover.drain(..n);
                            continue 'outer;
                        }
                        Err(e) => break 'outer Err(es(e)),
                    }
                }
                tokio::select! {
                    maybe = rx.recv() => match maybe {
                        Some(bytes) => { last_response = tokio::time::Instant::now(); match rc.submit_wire(&bytes) {
                            Ok(0) => leftover.extend_from_slice(&bytes),
                            Ok(n) => {
                                if n < bytes.len() {
                                    leftover.extend_from_slice(&bytes[n..]);
                                }
                            }
                            Err(e) => break 'outer Err(es(e)),
                        }},
                        None => break 'outer Err("连接已断开".into()),
                    },
                    _ = cancel.cancelled() => {
                        break 'outer Err("已取消".into());
                    }
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        if last_response.elapsed() >= RESPONSE_TIMEOUT {
                            break 'outer Err(RESPONSE_TIMEOUT_MESSAGE.into());
                        }
                        if let Err(e) = rc.timeout() {
                            break 'outer Err(es(e));
                        }
                    }
                }
            }
            // non_exhaustive 兜底（Receiver 不产生 ReadFile 之外的未知动作）
            _ => {}
        }
    };

    drop(cur_file);
    if let Some(temp) = partial {
        let _ = tokio::fs::remove_file(temp).await;
    }
    if result.is_err() {
        abort_wire(writer).await;
    }
    match &result {
        Err(msg) if msg == "已取消" => on_event(ZmodemProgress::terminal(
            "download",
            "aborted",
            String::new(),
        )),
        Ok(()) => on_event(ZmodemProgress::done(
            "download",
            st.items_done,
            st.items_total,
        )),
        Err(msg) => on_event(ZmodemProgress::terminal("download", "error", msg.clone())),
    }
    result
}

// ── 上传驱动（本地文件 → 远端 rz）──────────────────────────────────────────

/// 驱动 Sender 逐文件发送到会话终止。
pub async fn run_upload<W, F>(
    writer: &W,
    mut rx: mpsc::Receiver<Vec<u8>>,
    cancel: CancellationToken,
    source: UploadSource,
    on_event: F,
) -> Result<(), String>
where
    W: ZmodemWire,
    F: FnMut(ZmodemProgress),
{
    let mut on_event = progress_reporter(on_event);
    on_event(ZmodemProgress::terminal(
        "upload",
        "waiting",
        "等待选择上传文件".into(),
    ));
    let files = match source {
        UploadSource::Dialog => {
            let dialog = rfd::AsyncFileDialog::new()
                .set_title("ZModem 上传（可多选）")
                .pick_files();
            let picked = tokio::select! {
                p = dialog => p,
                _ = cancel.cancelled() => None,
            };
            picked.map(|fs| {
                fs.into_iter()
                    .map(|f| f.path().to_path_buf())
                    .collect::<Vec<_>>()
            })
        }
        UploadSource::Files(v) => Some(v),
    };
    let Some(files) = files else {
        // 用户取消：CAN 结束远端 rz
        abort_wire(writer).await;
        on_event(ZmodemProgress::terminal("upload", "aborted", String::new()));
        return Ok(());
    };
    if files.is_empty() {
        abort_wire(writer).await;
        on_event(ZmodemProgress::terminal(
            "upload",
            "aborted",
            "未选择文件".into(),
        ));
        return Ok(());
    }
    let items_total = files.len();
    let mut items_done = 0usize;

    // 标签块 + break 带值：内部 return 语义统一为 break 'outer（避免绕过收尾事件）
    let result: Result<(), String> = 'outer: {
        let mut sender = match Sender::new().map_err(es) {
            Ok(s) => s,
            Err(e) => break 'outer Err(e),
        };
        // Bound unacknowledged data to about 1 MiB on streaming-capable SSH peers.
        sender.set_streaming_window(1024);
        let mut leftover: Vec<u8> = Vec::new();
        let mut last_response = tokio::time::Instant::now();
        for path in &files {
            let meta = match tokio::fs::metadata(path).await {
                Ok(m) => m,
                Err(e) => break 'outer Err(format!("读取源文件失败 {}: {e}", path.display())),
            };
            if !meta.is_file() {
                break 'outer Err("ZModem 仅支持普通文件".into());
            }
            let size = match u32::try_from(meta.len()) {
                Ok(s) => s,
                Err(_) => {
                    break 'outer Err(format!("{} 超过 4GB，ZModem 单文件上限", path.display()))
                }
            };
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".into());
            if let Err(e) =
                sender.start_file(FileInfo::new(name.as_bytes(), Some(Position::new(size))))
            {
                break 'outer Err(es(e));
            }

            let mut file = match tokio::fs::File::open(path).await {
                Ok(f) => tokio::io::BufReader::with_capacity(256 * 1024, f),
                Err(e) => break 'outer Err(format!("打开源文件失败 {}: {e}", path.display())),
            };
            let mut offset: u64 = 0;
            on_event(ZmodemProgress {
                direction: "upload",
                phase: "transferring",
                current_path: path.display().to_string(),
                transferred: 0,
                total: meta.len(),
                items_done,
                items_total,
                message: String::new(),
            });

            'file: loop {
                if cancel.is_cancelled() {
                    break 'outer Err("已取消".into());
                }
                match sender.poll() {
                    Action::WriteWire(bytes) => {
                        let n = bytes.len();
                        if let Err(e) = write_wire(writer, bytes, &cancel).await {
                            break 'outer Err(e);
                        }
                        sender.wire_written(n);
                    }
                    Action::ReadFile {
                        offset: req,
                        max_len,
                    } => {
                        use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
                        if req.get() as u64 != offset {
                            if let Err(e) = file.seek(SeekFrom::Start(req.get() as u64)).await {
                                break 'outer Err(format!("源文件定位失败：{e}"));
                            }
                            offset = req.get() as u64;
                        }
                        let Some(remaining) = meta.len().checked_sub(offset) else {
                            break 'outer Err("远端请求超出文件范围".into());
                        };
                        let remaining = remaining as usize;
                        let want = max_len.min(remaining).max(1);
                        let mut buf = vec![0u8; want];
                        let n = match file.read(&mut buf).await {
                            Ok(n) => n,
                            Err(e) => break 'outer Err(format!("源文件读取失败：{e}")),
                        };
                        if n == 0 {
                            break 'outer Err(format!("源文件读取提前结束 {}", path.display()));
                        }
                        if let Err(e) = sender.submit_file(&buf[..n]) {
                            break 'outer Err(es(e));
                        }
                        last_response = tokio::time::Instant::now();
                        offset += n as u64;
                        on_event(ZmodemProgress {
                            direction: "upload",
                            phase: "transferring",
                            current_path: path.display().to_string(),
                            transferred: offset,
                            total: meta.len(),
                            items_done,
                            items_total,
                            message: String::new(),
                        });
                    }
                    Action::Event(ev) => match ev {
                        Event::FileCompleted => break 'file,
                        Event::SessionCompleted => break 'outer Ok(()),
                        Event::Aborted => break 'outer Err("已取消".into()),
                        Event::FileStarted(_) => {}
                        _ => {}
                    },
                    Action::WriteFile(_) => {
                        break 'outer Err("zmodem: Sender 不产生 WriteFile".into())
                    }
                    Action::Idle => {
                        if !leftover.is_empty() {
                            match sender.submit_wire(&leftover) {
                                Ok(n) => {
                                    leftover.drain(..n);
                                    continue 'file;
                                }
                                Err(e) => break 'outer Err(es(e)),
                            }
                        }
                        tokio::select! {
                            maybe = rx.recv() => match maybe {
                                Some(bytes) => { last_response = tokio::time::Instant::now(); match sender.submit_wire(&bytes) {
                                    Ok(0) => leftover.extend_from_slice(&bytes),
                                    Ok(n) => {
                                        if n < bytes.len() {
                                            leftover.extend_from_slice(&bytes[n..]);
                                        }
                                    }
                                    Err(e) => break 'outer Err(es(e)),
                                }},
                                None => break 'outer Err("连接已断开".into()),
                            },
                            _ = cancel.cancelled() => {
                                sender.abort();
                                abort_wire(writer).await;
                                break 'outer Err("已取消".into());
                            }
                            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                                if last_response.elapsed() >= RESPONSE_TIMEOUT {
                                    break 'outer Err(RESPONSE_TIMEOUT_MESSAGE.into());
                                }
                                if let Err(e) = sender.timeout() {
                                    break 'outer Err(es(e));
                                }
                            }
                        }
                    }
                    // non_exhaustive 兜底（Sender 不产生 ReadFile 之外的未知动作）
                    _ => {}
                }
            }
            items_done += 1;
        }
        if let Err(e) = sender.finish() {
            break 'outer Err(es(e));
        }
        // 收尾：驱动到 SessionCompleted（ZFIN 交互）
        last_response = tokio::time::Instant::now();
        loop {
            if cancel.is_cancelled() {
                break 'outer Err("已取消".into());
            }
            match sender.poll() {
                Action::WriteWire(bytes) => {
                    let n = bytes.len();
                    if let Err(e) = write_wire(writer, bytes, &cancel).await {
                        break 'outer Err(e);
                    }
                    sender.wire_written(n);
                }
                Action::Event(Event::SessionCompleted) => {
                    // 完成事件优先于待写 OO；先排空，否则远端 rz 会一直等收尾。
                    while let Action::WriteWire(bytes) = sender.poll() {
                        let n = bytes.len();
                        if let Err(e) = write_wire(writer, bytes, &cancel).await {
                            break 'outer Err(e);
                        }
                        sender.wire_written(n);
                    }
                    break 'outer Ok(());
                }
                Action::Event(Event::Aborted) => break 'outer Err("已取消".into()),
                Action::Event(_) => {}
                Action::Idle => {
                    if !leftover.is_empty() {
                        match sender.submit_wire(&leftover) {
                            Ok(n) => {
                                leftover.drain(..n);
                                continue;
                            }
                            Err(e) => break 'outer Err(es(e)),
                        }
                    }
                    tokio::select! {
                        maybe = rx.recv() => match maybe {
                            Some(bytes) => { last_response = tokio::time::Instant::now(); match sender.submit_wire(&bytes) {
                                Ok(0) => leftover.extend_from_slice(&bytes),
                                Ok(n) => {
                                    if n < bytes.len() {
                                        leftover.extend_from_slice(&bytes[n..]);
                                    }
                                }
                                Err(e) => break 'outer Err(es(e)),
                            }},
                            None => break 'outer Err("连接已断开".into()),
                        },
                        _ = cancel.cancelled() => {
                            sender.abort();
                            abort_wire(writer).await;
                            break 'outer Err("已取消".into());
                        }
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {
                            if last_response.elapsed() >= RESPONSE_TIMEOUT {
                                break 'outer Err(RESPONSE_TIMEOUT_MESSAGE.into());
                            }
                            if let Err(e) = sender.timeout() {
                                break 'outer Err(es(e));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    };

    if result.is_err() {
        abort_wire(writer).await;
    }
    match &result {
        Ok(()) => on_event(ZmodemProgress::done("upload", items_done, items_total)),
        Err(msg) if msg == "已取消" => {
            on_event(ZmodemProgress::terminal("upload", "aborted", String::new()))
        }
        Err(msg) => on_event(ZmodemProgress::terminal("upload", "error", msg.clone())),
    }
    result
}

async fn abort_wire<W: ZmodemWire>(writer: &W) {
    let _ = tokio::time::timeout(Duration::from_secs(2), writer.write_wire(&CAN_ABORT)).await;
}

// ── wire 抽象（生产 = russh write half；测试可注入）────────────────────────

/// ZModem 会话的 wire 写端。生产实现为 russh `ChannelWriteHalf::data`；
/// 抽象出 trait 以便测试注入内存管道。
pub trait ZmodemWire: Send + Sync {
    fn write_wire(
        &self,
        bytes: &[u8],
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;
}

impl ZmodemWire for russh::ChannelWriteHalf<russh::client::Msg> {
    async fn write_wire(&self, bytes: &[u8]) -> Result<(), String> {
        self.data(bytes)
            .await
            .map_err(|e| format!("通道写入失败：{e}"))
    }
}
