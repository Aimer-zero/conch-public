//! Windowless standalone CLI entrypoint: `conch mcp-serve`.
//!
//! Runs Conch's full MCP 2.0 server (including on-demand authorized SSH host connections
//! and async long-running diagnostic jobs) over `stdio` or loopback `http` with ZERO GUI window.

use super::{
    bind_loopback, ensure_token_async, headless::HeadlessMcpBackend, jobs::McpJobManager,
    load_config, proposals::PendingProposals, protocol, McpConfig, ServerShared, DEFAULT_PORT,
    MAX_CONCURRENT_PROPOSALS, MAX_CONCURRENT_READS, MAX_LOGS,
};
use crate::store::Store;
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    io::{BufRead, Write},
    path::PathBuf,
    sync::{
        atomic::AtomicU64,
        Arc, Mutex,
    },
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliTransport {
    Stdio,
    Http,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliArgs {
    pub transport: CliTransport,
    pub port: u16,
    pub data_dir: Option<PathBuf>,
    pub hosts: Vec<String>,
    pub envs: Option<Vec<String>>,
    pub access_level: Option<String>,
    pub allow_exec: bool,
    pub no_local: bool,
    pub token_env: Option<String>,
    pub show_help: bool,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            transport: CliTransport::Stdio,
            port: DEFAULT_PORT,
            data_dir: None,
            hosts: Vec::new(),
            envs: None,
            access_level: None,
            allow_exec: false,
            no_local: false,
            token_env: None,
            show_help: false,
        }
    }
}

pub fn parse_mcp_serve_args<I, S>(iter: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut args = CliArgs::default();
    let mut it = iter.into_iter().peekable();
    while let Some(raw) = it.next() {
        let arg = raw.as_ref();
        match arg {
            "-h" | "--help" => {
                args.show_help = true;
                return Ok(args);
            }
            "--transport" => {
                let val = it
                    .next()
                    .ok_or_else(|| "缺少 --transport 参数值（stdio 或 http）".to_string())?;
                args.transport = match val.as_ref().trim().to_ascii_lowercase().as_str() {
                    "stdio" => CliTransport::Stdio,
                    "http" => CliTransport::Http,
                    other => {
                        return Err(format!(
                            "不支持的 --transport：{other}（仅支持 stdio 或 http）"
                        ))
                    }
                };
            }
            "--port" => {
                let val = it
                    .next()
                    .ok_or_else(|| "缺少 --port 参数值".to_string())?;
                let port: u16 = val
                    .as_ref()
                    .trim()
                    .parse()
                    .map_err(|_| format!("无效端口：{}", val.as_ref()))?;
                if port < 1024 {
                    return Err("端口必须为 1024–65535 之间的非特权端口".into());
                }
                args.port = port;
            }
            "--data-dir" => {
                let val = it
                    .next()
                    .ok_or_else(|| "缺少 --data-dir 参数值".to_string())?;
                args.data_dir = Some(PathBuf::from(val.as_ref().trim()));
            }
            "--hosts" => {
                let val = it
                    .next()
                    .ok_or_else(|| "缺少 --hosts 参数值（逗号分隔的主机别名或 ID）".to_string())?;
                for item in val.as_ref().split(',') {
                    let clean = item.trim();
                    if !clean.is_empty() {
                        args.hosts.push(clean.to_string());
                    }
                }
            }
            "--envs" => {
                let val = it
                    .next()
                    .ok_or_else(|| "缺少 --envs 参数值（如 dev,staging,prod,untagged）".to_string())?;
                let list: Vec<String> = val
                    .as_ref()
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                args.envs = Some(list);
            }
            "--access-level" => {
                let val = it
                    .next()
                    .ok_or_else(|| "缺少 --access-level 参数值（readonly、data_rw 或 full）".to_string())?;
                args.access_level = Some(McpConfig::parse_access_level(val.as_ref())?.to_string());
            }
            "--allow-exec" => {
                args.allow_exec = true;
            }
            "--no-local" => {
                args.no_local = true;
            }
            "--token-env" => {
                let val = it
                    .next()
                    .ok_or_else(|| "缺少 --token-env 环境变量名".to_string())?;
                args.token_env = Some(val.as_ref().trim().to_string());
            }
            other => {
                return Err(format!(
                    "未知参数：{other}（运行 `conch mcp-serve --help` 查看帮助）"
                ));
            }
        }
    }
    Ok(args)
}

/// Resolve Conch's standard desktop Tauri app_data_dir (`cc.conch.app`) ignoring `CONCH_DATA_DIR`.
fn standard_desktop_data_dir() -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").map_err(|_| "无法读取 HOME 环境变量".to_string())?;
        Ok(PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("cc.conch.app"))
    }
    #[cfg(target_os = "windows")]
    {
        let appdata =
            std::env::var("APPDATA").map_err(|_| "无法读取 APPDATA 环境变量".to_string())?;
        Ok(PathBuf::from(appdata).join("cc.conch.app"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            if !xdg.trim().is_empty() {
                return Ok(PathBuf::from(xdg.trim()).join("cc.conch.app"));
            }
        }
        let home = std::env::var("HOME").map_err(|_| "无法读取 HOME 环境变量".to_string())?;
        Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("cc.conch.app"))
    }
}

/// Resolve Conch's standard Tauri app_data_dir (`cc.conch.app`) without initializing a GUI window.
pub fn default_data_dir() -> Result<PathBuf, String> {
    if let Ok(override_dir) = std::env::var("CONCH_DATA_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    standard_desktop_data_dir()
}

/// Resolve the OS Keychain credential namespace for `conch mcp-serve`.
///
/// Matches Conch desktop (`cc.conch.app`) when operating on the standard desktop data directory
/// so saved SSH passwords/passphrases and MCP tokens are readable headless, while isolating
/// custom `--data-dir` / test profiles into a deterministic per-directory scope.
pub(crate) fn resolve_secret_scope(data_dir: &std::path::Path, explicit_data_dir: bool) -> String {
    if let Ok(explicit_scope) = std::env::var("CONCH_SECRET_SCOPE") {
        let clean = explicit_scope.trim();
        if !clean.is_empty() {
            return clean.to_string();
        }
    }
    if !explicit_data_dir && std::env::var_os("CONCH_DATA_DIR").is_none() {
        return "cc.conch.app".into();
    }
    if let Ok(desktop_dir) = standard_desktop_data_dir() {
        let same = match (
            std::fs::canonicalize(data_dir),
            std::fs::canonicalize(&desktop_dir),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => data_dir == desktop_dir,
        };
        if same {
            return "cc.conch.app".into();
        }
    }
    let canonical = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in canonical.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("cc.conch.headless.{hash:016x}")
}

fn print_help() {
    println!(
        "Conch Headless MCP 2.0 Server (v{})\n\n\
         USAGE:\n  \
         conch mcp-serve [OPTIONS]\n\n\
         OPTIONS:\n  \
         --transport <stdio|http>   MCP transport mode (default: stdio)\n  \
         --port <PORT>              Loopback port for --transport http (default: 38921)\n  \
         --data-dir <PATH>          Override Conch data directory containing conch.db\n  \
         --hosts <CSV>              Restrict access to specific host aliases or IDs (e.g. b-diag,3)\n  \
         --envs <CSV>               Override allowed environment tags (dev,staging,prod,untagged)\n  \
         --access-level <LEVEL>     Override MCP permission tier (readonly, data_rw, full)\n  \
         --allow-exec               Allow non-readonly async diagnostic jobs (deny rules & redaction stay enforced)\n  \
         --no-local                 Disable local shell access\n  \
         --token-env <VAR>          Read HTTP Bearer token from env var instead of OS Keychain\n  \
         -h, --help                 Show this help message",
        env!("CARGO_PKG_VERSION")
    );
}

/// Entrypoint hook called from `main.rs` before Tauri initializes any GUI/WebView.
pub fn maybe_run_cli() -> Option<i32> {
    let mut raw_args = std::env::args();
    let _bin = raw_args.next();
    if raw_args.next().as_deref() != Some("mcp-serve") {
        return None;
    }
    let parsed = match parse_mcp_serve_args(raw_args) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("[conch mcp-serve] {err}");
            return Some(2);
        }
    };
    if parsed.show_help {
        print_help();
        return Some(0);
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("[conch mcp-serve] 无法初始化异步运行时：{err}");
            return Some(1);
        }
    };

    match rt.block_on(run_headless_server(parsed)) {
        Ok(()) => Some(0),
        Err(err) => {
            eprintln!("[conch mcp-serve] 启动失败：{err}");
            Some(1)
        }
    }
}

async fn run_headless_server(args: CliArgs) -> Result<(), String> {
    let explicit_data_dir = args.data_dir.is_some();
    let data_dir = match args.data_dir {
        Some(dir) => dir,
        None => default_data_dir()?,
    };
    std::fs::create_dir_all(&data_dir)
        .map_err(|e| format!("无法创建数据目录 {}：{e}", data_dir.display()))?;
    let secret_scope = resolve_secret_scope(&data_dir, explicit_data_dir);
    crate::secrets::configure_scope(&secret_scope)?;
    crate::secrets::configure_vault_dir(&data_dir)?;
    let db_path = data_dir.join("conch.db");
    let store = Store::open(&db_path)?;

    let mut cfg: McpConfig = load_config(&store);
    if let Some(envs) = &args.envs {
        cfg.allowed_envs = envs.clone();
    }
    if let Some(level) = &args.access_level {
        cfg.access_level = level.clone();
    }
    if args.no_local {
        cfg.allow_local_session = false;
    }
    cfg = cfg.normalized();

    let backend = Arc::new(HeadlessMcpBackend::new_with_overrides(
        store,
        data_dir,
        args.hosts,
        args.allow_exec,
        args.envs,
        args.no_local,
        args.access_level,
    ));
    let jobs = Arc::new(McpJobManager::default());

    let token = match args.transport {
        CliTransport::Stdio => String::new(),
        CliTransport::Http => {
            if let Some(var) = args.token_env {
                let v = std::env::var(&var)
                    .map_err(|_| format!("未设置环境变量 {var}"))?;
                if v.trim().len() < 16 {
                    return Err(format!("环境变量 {var} 中的 Bearer token 长度不足 16 位"));
                }
                v.trim().to_string()
            } else {
                ensure_token_async().await?
            }
        }
    };

    let shared = Arc::new(ServerShared {
        token,
        config: Arc::new(Mutex::new(cfg)),
        proposals: Arc::new(PendingProposals::default()),
        jobs: jobs.clone(),
        read_concurrency: Arc::new(Semaphore::new(MAX_CONCURRENT_READS)),
        proposal_concurrency: Arc::new(Semaphore::new(MAX_CONCURRENT_PROPOSALS)),
        requests_total: Arc::new(AtomicU64::new(0)),
        blocked_total: Arc::new(AtomicU64::new(0)),
        next_log_id: Arc::new(AtomicU64::new(1)),
        logs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOGS))),
        backend: backend.clone(),
    });

    let res = match args.transport {
        CliTransport::Stdio => run_stdio_loop(shared).await,
        CliTransport::Http => {
            let (listener, actual_port) = bind_loopback(args.port).await?;
            eprintln!(
                "[conch mcp-serve] headless HTTP MCP 2.0 listening on http://127.0.0.1:{actual_port}/mcp"
            );
            let cancel = CancellationToken::new();
            let cancel_sig = cancel.clone();
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                cancel_sig.cancel();
            });
            protocol::serve_loop(listener, shared, cancel).await;
            Ok(())
        }
    };

    jobs.cancel_all();
    backend.shutdown().await;
    res
}

/// Line-delimited JSON-RPC 2.0 over stdin/stdout (MCP stdio transport).
/// Dispatches requests concurrently so slow commands do not head-of-line block
/// `ping`, `conch_job_cancel`, or concurrent read calls, while bounding line size to 4 MiB.
pub(crate) async fn run_stdio_loop(shared: Arc<ServerShared>) -> Result<(), String> {
    const MAX_STDIO_LINE_BYTES: usize = 4 * 1024 * 1024;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Result<String, String>>(64);
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let mut overflow = false;
            loop {
                match reader.fill_buf() {
                    Ok([]) => return,
                    Ok(avail) => {
                        if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
                            let take = nl + 1;
                            if !overflow && buf.len() + take <= MAX_STDIO_LINE_BYTES {
                                buf.extend_from_slice(&avail[..take]);
                            } else {
                                overflow = true;
                            }
                            reader.consume(take);
                            break;
                        }
                        let len = avail.len();
                        if !overflow && buf.len() + len <= MAX_STDIO_LINE_BYTES {
                            buf.extend_from_slice(avail);
                        } else {
                            overflow = true;
                        }
                        reader.consume(len);
                    }
                    Err(e) => {
                        let _ = tx.blocking_send(Err(e.to_string()));
                        return;
                    }
                }
            }
            let item = if overflow {
                Err("JSON-RPC 请求单行超过 4 MiB 上限".into())
            } else {
                String::from_utf8(buf.clone()).map_err(|e| format!("stdin 非 UTF-8：{e}"))
            };
            if tx.blocking_send(item).is_err() {
                return;
            }
        }
    });

    let write_lock = Arc::new(tokio::sync::Mutex::new(()));
    let mut tasks = tokio::task::JoinSet::new();

    while let Some(item) = rx.recv().await {
        let line = match item {
            Ok(l) => l,
            Err(msg) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32600, "message": msg }
                });
                let _g = write_lock.lock().await;
                write_stdio_json(&err_resp)?;
                continue;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let payload: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": "Parse error: invalid JSON" }
                });
                let _g = write_lock.lock().await;
                write_stdio_json(&err_resp)?;
                continue;
            }
        };
        let shared_clone = Arc::clone(&shared);
        let lock_clone = Arc::clone(&write_lock);
        tasks.spawn(async move {
            if let Some(response) = protocol::dispatch_rpc_value(&shared_clone, payload).await {
                let _g = lock_clone.lock().await;
                let _ = write_stdio_json(&response);
            }
        });
    }
    while tasks.join_next().await.is_some() {}
    Ok(())
}

fn write_stdio_json(value: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    handle.write_all(&bytes).map_err(|e| e.to_string())?;
    handle.flush().map_err(|e| e.to_string())
}
