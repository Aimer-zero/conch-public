//! FTP/explicit FTPS using the platform curl client. Passwords travel over stdin, never argv.
use crate::sftp::{child_path, local_child, Directory, RemoteEntry};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::PathBuf, sync::Mutex, time::Duration};
use tauri::{ipc::Channel, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Deserialize, Serialize)]
pub struct FtpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub tls: bool,
}
#[derive(Clone)]
struct Connection {
    config: FtpConfig,
    password: String,
}
#[derive(Default)]
pub struct FtpState(Mutex<HashMap<String, Connection>>);
impl FtpState { pub fn has_sessions(&self) -> bool { self.0.lock().map(|s|!s.is_empty()).unwrap_or(true) } }

fn checked(c: &FtpConfig) -> Result<(), String> {
    if c.host.is_empty()
        || c.port == 0
        || c.host
            .chars()
            .any(|c| c.is_whitespace() || "/\\@?#".contains(c))
        || c.username.is_empty()
        || c.username.contains([':', '\r', '\n', '\0'])
    {
        return Err("请输入有效的主机、端口和用户名（不含协议/路径）".into());
    }
    reqwest::Url::parse(&format!("ftp://{}:{}/", c.host, c.port)).map_err(|e| e.to_string())?;
    Ok(())
}
fn quote(s: &str) -> Result<String, String> {
    if s.contains(['\r', '\n', '\0']) {
        return Err("FTP 参数不能包含换行或空字符".into());
    }
    Ok(format!(
        "\"{}\"",
        s.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}
fn config(conn: &Connection, path: &str, directory: bool) -> Result<String, String> {
    checked(&conn.config)?;
    if !path.starts_with('/') || path.contains(['\r', '\n', '\0']) {
        return Err("FTP 路径必须为绝对路径且不含换行".into());
    }
    let mut url = reqwest::Url::parse(&format!("ftp://{}:{}/", conn.config.host, conn.config.port))
        .map_err(|e| e.to_string())?;
    // A double leading slash addresses the server root instead of the login working directory.
    url.set_path(&format!(
        "/{path}{}",
        if directory && !path.ends_with('/') {
            "/"
        } else {
            ""
        }
    ));
    Ok(format!(
        "url = {}\nuser = {}\n{}",
        quote(url.as_str())?,
        quote(&format!("{}:{}", conn.config.username, conn.password))?,
        if conn.config.tls { "ssl-reqd\n" } else { "" }
    ))
}
fn ftp_limit_rate_bps(rate_kbps: u64) -> Option<u64> {
    let bps = rate_kbps.saturating_mul(1024);
    (bps > 0).then_some(bps)
}

async fn curl(
    conn: &Connection,
    path: &str,
    directory: bool,
    extra: &str,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, String> {
    curl_progress(conn, path, directory, extra, cancel, None, None).await
}
fn progress_bytes(line:&[u8])->Option<(u64,u64)>{
    let line=std::str::from_utf8(line).ok()?;let fields=line.split_whitespace().collect::<Vec<_>>();
    if fields.len()!=12||fields[0].parse::<u8>().ok()? >100||fields[2].parse::<u8>().ok()? >100||fields[4].parse::<u8>().ok()? >100{return None;}
    fn bytes(value:&str)->Option<u64>{
        let suffix=value.chars().last()?;let factor=match suffix{'k'|'K'=>1024f64,'M'=>1024f64.powi(2),'G'=>1024f64.powi(3),'T'=>1024f64.powi(4),_=>1.};
        let number=if factor==1.{value}else{&value[..value.len()-1]};let n=number.parse::<f64>().ok()?;if !n.is_finite()||n<0.{return None;}Some((n*factor) as u64)
    }
    Some((bytes(fields[3])?,bytes(fields[5])?))
}
async fn curl_progress(
    conn: &Connection,
    path: &str,
    directory: bool,
    extra: &str,
    cancel: &CancellationToken,
    report: Option<&(dyn Fn(u64, u64) + Sync)>,
    limit_rate_bps: Option<u64>,
) -> Result<Vec<u8>, String> {
    let input = config(conn, path, directory)? + extra;
    let mut cmd = tokio::process::Command::new(if cfg!(windows) {
        "curl.exe"
    } else {
        "/usr/bin/curl"
    });
    cmd.args([
        "--disable",
        "--silent",
        "--show-error",
        "--fail",
        "--globoff",
        "--noproxy",
        "*",
        "--proto",
        "=ftp,ftps",
        "--connect-timeout",
        "15",
        "--speed-time",
        "30",
        "--speed-limit",
        "1",
        "--ftp-pasv",
        "--ftp-skip-pasv-ip",
        "--config",
        "-",
    ])
    .stdin(std::process::Stdio::piped())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    if let Some(bps) = limit_rate_bps.filter(|&v| v > 0) {
        cmd.arg("--limit-rate").arg(bps.to_string());
    }
    if report.is_some(){cmd.arg("--no-silent").arg("--progress-meter");}
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动系统 curl（需要 FTP/FTPS 支持）：{e}"))?;
    child
        .stdin
        .take()
        .ok_or("curl stdin 不可用")?
        .write_all(input.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut stderr=child.stderr.take().ok_or("curl stderr 不可用")?;
    let read_progress=async {
        let mut buffer=[0u8;4096];let mut line=Vec::new();let mut errors=Vec::new();
        loop{let n=stderr.read(&mut buffer).await.map_err(|e|e.to_string())?;if n==0{break;}
            for b in &buffer[..n]{if *b==b'\r'||*b==b'\n'{
                if let Some((received,sent))=progress_bytes(&line){if let Some(report)=report{report(received,sent);}}
                else if errors.len()<65536{errors.extend_from_slice(&line);errors.push(b'\n');}
                line.clear();
            }else if line.len()<65536{line.push(*b);}}
        }if errors.len()<65536{errors.extend_from_slice(&line);}Ok::<_,String>(errors)
    };
    let (out,errors) = tokio::select! {
        out = async {tokio::try_join!(async {child.wait_with_output().await.map_err(|e|e.to_string())},read_progress)} => out?,
        _ = cancel.cancelled() => return Err("已取消 FTP 传输".into()),
        _ = tokio::time::sleep(Duration::from_secs(24 * 3600)) => return Err("FTP 操作超时".into()),
    };
    if !out.status.success() {
        let raw = String::from_utf8_lossy(&errors);
        let message = if conn.password.is_empty() {
            raw.into_owned()
        } else {
            raw.replace(&conn.password, "[已隐藏]")
        };
        return Err(format!(
            "FTP/FTPS 请求失败：{}",
            message.chars().take(600).collect::<String>()
        ));
    }
    Ok(out.stdout)
}
fn connection(state: &FtpState, sid: &str) -> Result<Connection, String> {
    state
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .get(sid)
        .cloned()
        .ok_or("FTP 连接已关闭，请重新连接".into())
}
fn parse_mlsd(path: &str, raw: &str) -> Result<Directory, String> {
    let mut entries = Vec::new();
    for line in raw.lines().filter(|l| !l.is_empty()) {
        let (facts, name) = line
            .split_once(' ')
            .ok_or("服务器返回了不支持的目录格式；需要 MLSD 支持")?;
        let mut kind = "other";
        let mut size = None;
        let mut skip = false;
        for fact in facts.split(';') {
            if let Some((key, value)) = fact.split_once('=') {
                match key.to_ascii_lowercase().as_str() {
                    "type" => match value.to_ascii_lowercase().as_str() {
                        "dir" => kind = "directory",
                        "file" => kind = "file",
                        "cdir" | "pdir" => skip = true,
                        v if v.contains("slink") => kind = "link",
                        _ => {}
                    },
                    "size" => size = value.parse::<u64>().ok(),
                    _ => {}
                }
            }
        }
        if skip {
            continue;
        }
        child_path(path, name)?;
        entries.push(RemoteEntry {
            name: name.into(),
            kind,
            size,
            modified: None,
        });
    }
    entries.sort_by(|a, b| (a.kind != "directory", &a.name).cmp(&(b.kind != "directory", &b.name)));
    Ok(Directory {
        path: path.to_string(),
        entries,
    })
}
async fn list(conn: &Connection, path: &str) -> Result<Directory, String> {
    let raw = curl(
        conn,
        path,
        true,
        "request = \"MLSD\"\n",
        &CancellationToken::new(),
    )
    .await?;
    parse_mlsd(
        path,
        std::str::from_utf8(&raw).map_err(|_| "目录编码不是 UTF-8")?,
    )
}

#[tauri::command]
pub async fn ftp_connect(
    updates: State<'_, crate::updater::Updates>,
    state: State<'_, FtpState>,
    sid: String,
    config: FtpConfig,
    password: String,
) -> Result<Directory, String> {
    let _gate = updates.connections.try_read().map_err(|_|"正在安装更新，请稍后连接")?;
    checked(&config)?;
    let conn = Connection { config, password };
    let dir = list(&conn, "/").await?;
    state.0.lock().map_err(|e| e.to_string())?.insert(sid, conn);
    Ok(dir)
}
#[tauri::command]
pub fn ftp_disconnect(state: State<'_, FtpState>, sid: String) -> Result<(), String> {
    state.0.lock().map_err(|e| e.to_string())?.remove(&sid);
    Ok(())
}
#[tauri::command]
pub async fn ftp_list(
    state: State<'_, FtpState>,
    sid: String,
    path: String,
) -> Result<Directory, String> {
    let conn = connection(&state, &sid)?;
    // Normalize .. locally, never allow a URL host/scheme through the path field.
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    list(&conn, &format!("/{}", parts.join("/"))).await
}
#[tauri::command]
pub async fn ftp_change(
    state: State<'_, FtpState>,
    sid: String,
    dir: String,
    name: String,
    action: String,
    new_name: Option<String>,
) -> Result<(), String> {
    let conn = connection(&state, &sid)?;
    let path = child_path(&dir, &name)?;
    let listing = list(&conn, &dir).await?;
    let item = listing
        .entries
        .iter()
        .find(|e| e.name == name)
        .ok_or("文件不存在")?;
    let commands = match action.as_str() {
        "rename" => {
            let name = new_name.ok_or("请输入新名称")?;
            if listing.entries.iter().any(|e| e.name == name) {
                return Err("目标已存在，不覆盖".into());
            }
            format!(
                "quote = {}\nquote = {}\n",
                quote(&format!("RNFR {path}"))?,
                quote(&format!("RNTO {}", child_path(&dir, &name)?))?
            )
        }
        "delete" => format!(
            "quote = {}\n",
            quote(&format!(
                "{} {path}",
                if item.kind == "directory" {
                    "RMD"
                } else {
                    "DELE"
                }
            ))?
        ),
        _ => return Err("不支持的操作".into()),
    };
    curl(
        &conn,
        &dir,
        true,
        &(commands + "request = \"MLSD\"\n"),
        &CancellationToken::new(),
    )
    .await?;
    Ok(())
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    transferred: u64,
    total: u64,
    items_done: usize,
    items_total: usize,
    current_path: String,
    phase: &'static str,
}
#[derive(Default)]
pub struct FtpTransfers(Mutex<HashMap<String, CancellationToken>>);
impl FtpTransfers { pub fn active_sessions(&self) -> Result<Vec<String>, String> { Ok(self.0.lock().map_err(|e|e.to_string())?.keys().cloned().collect()) } }
#[tauri::command]
pub fn ftp_cancel(transfers: State<'_, FtpTransfers>, sid: String) -> Result<(), String> {
    if let Some(token) = transfers.0.lock().map_err(|e| e.to_string())?.get(&sid) {
        token.cancel();
    }
    Ok(())
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn ftp_transfer(
    queue: State<'_, crate::transfer_queue::Queue>,
    store: State<'_, Mutex<crate::store::Store>>,
    state: State<'_, FtpState>,
    transfers: State<'_, FtpTransfers>,
    sid: String,
    dir: String,
    name: Option<String>,
    direction: String,
    progress: Channel<Progress>,
) -> Result<Option<String>, String> {
    let conn = connection(&state, &sid)?;
    let cancel = CancellationToken::new();
    {
        let mut tasks = transfers.0.lock().map_err(|e| e.to_string())?;
        if tasks.contains_key(&sid) {
            return Err("已有 FTP 传输进行中".into());
        }
        tasks.insert(sid.clone(), cancel.clone());
    }
    let mut queued=None;
    let result = async {
        let (local, remote, total) = if direction == "upload" {
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_title("选择上传文件（FTP 单文件）")
                .pick_file()
                .await
            else {
                return Ok(None);
            };
            let local = file.path().to_path_buf();
            let name = local
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or("无效文件名")?;
            if list(&conn, &dir)
                .await?
                .entries
                .iter()
                .any(|e| e.name == name)
            {
                return Err("远端同名文件已存在，不覆盖".into());
            }
            let meta = tokio::fs::symlink_metadata(&local)
                .await
                .map_err(|e| e.to_string())?;
            if !meta.is_file() {
                return Err("FTP 仅支持普通文件".into());
            }
            {
                let remote = child_path(&dir, name)?;
                (local, remote, meta.len())
            }
        } else if direction == "download" {
            let name = name.ok_or("请选择文件")?;
            let item = list(&conn, &dir)
                .await?
                .entries
                .into_iter()
                .find(|e| e.name == name && e.kind == "file")
                .ok_or("FTP 仅支持普通文件下载")?;
            let Some(folder) = rfd::AsyncFileDialog::new()
                .set_title("选择下载目录（不覆盖同名文件）")
                .pick_folder()
                .await
            else {
                return Ok(None);
            };
            (
                local_child(folder.path(), &name)?,
                child_path(&dir, &name)?,
                item.size.ok_or("服务器未提供文件大小")?,
            )
        } else {
            return Err("FTP 暂不支持目录传输，请使用 SFTP".into());
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let scope=serde_json::json!(["ftp",conn.config.host,conn.config.port,conn.config.username,conn.config.tls]).to_string();
        let record=crate::transfer_queue::Record::new(format!("ftp-{stamp:x}"),scope,format!("{}:{}",conn.config.host,conn.config.port),conn.config.username.clone(),if conn.config.tls{"FTPS"}else{"FTP"},&direction,if direction=="upload"{remote.clone()}else{local.display().to_string()});
        queued=Some(queue.begin(&*store.lock().map_err(|e|e.to_string())?,record,&sid,cancel.clone())?);
        let queued=queued.as_ref().unwrap();
        let _=progress.send(Progress{transferred:0,total,items_done:0,items_total:1,current_path:remote.clone(),phase:"queued"});
        let _slots=queue.acquire(&format!("ftp:{}:{}",conn.config.host,conn.config.port),&cancel).await?;
        let limit_rate_bps = ftp_limit_rate_bps(queue.limiter().rate_kbps());
        queued.progress("transferring",0,total,0,1);
        queued.save(&*store.lock().map_err(|e|e.to_string())?)?;
        let report=|received:u64,sent:u64|{let transferred=if direction=="upload"{sent}else{received}.min(total);
            queued.progress("transferring",transferred,total,0,1);
            let _=progress.send(Progress{transferred,total,items_done:0,items_total:1,current_path:remote.clone(),phase:"transferring"});};
        let temp_name = format!(".conch-{stamp:x}.part");
        let _ = progress.send(Progress {
            transferred: 0,
            total,
            items_done: 0,
            items_total: 1,
            current_path: remote.clone(),
            phase: "transferring",
        });
        if direction == "upload" {
            let temp = child_path(&dir, &temp_name)?;
            let extra = format!(
                "upload-file = {}\n",
                quote(local.to_str().ok_or("本地路径不是 UTF-8")?)?
            );
            curl_progress(
                &conn,
                &temp,
                false,
                &extra,
                &cancel,
                Some(&report),
                limit_rate_bps,
            )
                .await
                .map_err(|e| format!("{e}；远端残片（可手动删除）：{temp}"))?;
            let uploaded = list(&conn, &dir)
                .await?
                .entries
                .into_iter()
                .find(|e| e.name == temp_name);
            if !uploaded.is_some_and(|e| e.kind == "file" && e.size == Some(total)) {
                return Err(format!("上传大小校验失败，未发布；残片：{temp}"));
            }
            if list(&conn, &dir)
                .await?
                .entries
                .iter()
                .any(|e| child_path(&dir, &e.name).ok().as_ref() == Some(&remote))
            {
                return Err(format!("目标已出现，未发布；残片：{temp}"));
            }
            let commands = format!(
                "quote = {}\nquote = {}\nrequest = \"MLSD\"\n",
                quote(&format!("RNFR {temp}"))?,
                quote(&format!("RNTO {remote}"))?
            );
            curl(&conn, &dir, true, &commands, &cancel).await?;
        } else {
            let temp: PathBuf = local.with_file_name(temp_name);
            tokio::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temp)
                .await
                .map_err(|e| e.to_string())?;
            let extra = format!(
                "output = {}\n",
                quote(temp.to_str().ok_or("本地路径不是 UTF-8")?)?
            );
            if let Err(e) = curl_progress(
                &conn,
                &remote,
                false,
                &extra,
                &cancel,
                Some(&report),
                limit_rate_bps,
            )
            .await
            {
                let _ = tokio::fs::remove_file(&temp).await;
                return Err(e);
            }
            if tokio::fs::metadata(&temp)
                .await
                .map_err(|e| e.to_string())?
                .len()
                != total
            {
                return Err(format!("大小校验失败，未发布；残片：{}", temp.display()));
            }
            tokio::fs::hard_link(&temp, &local).await.map_err(|e| {
                format!("目标已存在或不可写，不覆盖：{e}；残片：{}", temp.display())
            })?;
            tokio::fs::remove_file(&temp)
                .await
                .map_err(|e| e.to_string())?;
        }
        let _ = progress.send(Progress {
            transferred: total,
            total,
            items_done: 1,
            items_total: 1,
            current_path: remote.clone(),
            phase: "complete",
        });
        queued.progress("complete",total,total,1,1);
        Ok(Some(if direction == "upload" {
            remote
        } else {
            local.display().to_string()
        }))
    }
    .await;
    transfers.0.lock().map_err(|e| e.to_string())?.remove(&sid);
    if let Some(queued)=queued{queued.finish(&*store.lock().map_err(|e|e.to_string())?,result.as_ref().err().map(String::as_str),cancel.is_cancelled())?;}
    result
}
