//! Standalone desktop control CLI subcommands (`conch open`, `conch clusters ls/show/connect`,
//! `conch open-url <conch://...>`, `conch --safe-mode`).
//!
//! Talks directly to the running Conch desktop instance over `~/.conch/cli.sock`
//! (or falls back to offline kubeconfig inspection for `clusters ls`).

use crate::ai_tools::cli_socket_path;
use serde_json::{json, Value};
use std::io::{Read, Write};

const CLI_HELP: &str = "\
Conch Desktop CLI

Usage:
  conch [command]

Commands:
  open                                     Focus the running Conch desktop application
  clusters ls [--json]                     List discovered Kubernetes clusters
  clusters show <name>                     Open & focus a cluster in Conch
  clusters connect <name>                  Connect & focus a cluster in Conch
  clusters disconnect <name>               Disconnect & clear cached pool for a cluster
  open-url <conch://...>                   Dispatch a conch:// resource or view deep-link
  get-eks-token --cluster-name <name>      Emit K8s ExecCredential JSON via aws CLI
  get-aks-token [--server-id <id>]         Emit K8s ExecCredential JSON via kubelogin/az CLI
  get-gke-token [--account <email>]        Emit K8s ExecCredential JSON via gcloud CLI
  mcp-serve [flags]                        Run standalone headless MCP 2.0 server
  version                                  Print Conch version

Flags:
  --safe-mode                              Launch Conch GUI with extensions disabled
";

pub fn maybe_run_control_cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    // Propagate --safe-mode flag cleanly into the GUI process without hijacking launch.
    if args.iter().any(|a| a == "--safe-mode") {
        // SAFETY: called at process startup on the main thread before spawning worker threads.
        #[allow(unsafe_code)]
        unsafe {
            std::env::set_var("CONCH_SAFE_MODE", "1");
        }
        if args.len() == 2 {
            return None;
        }
    }
    let cmd = args.get(1)?.as_str();
    match cmd {
        "open" => Some(run_open()),
        "clusters" => Some(run_clusters(&args[2..])),
        "open-url" => Some(run_open_url(&args[2..])),
        "get-eks-token" => Some(run_get_eks_token(&args[2..])),
        "get-aks-token" => Some(run_get_aks_token(&args[2..])),
        "get-gke-token" => Some(run_get_gke_token(&args[2..])),
        "version" | "--version" => {
            println!("conch {}", env!("CARGO_PKG_VERSION"));
            Some(0)
        }
        "help" | "--help" | "-h" => {
            print!("{CLI_HELP}");
            Some(0)
        }
        _ => None,
    }
}

fn send_socket_request(method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), String> {
    let payload = body
        .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "{}".into()))
        .unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );

    #[cfg(unix)]
    let raw_response = {
        use std::os::unix::net::UnixStream;
        let sock = cli_socket_path();
        let mut stream = UnixStream::connect(&sock).map_err(|e| {
            format!(
                "无法连接运行中的 Conch（{}）：{e}",
                sock.display()
            )
        })?;
        stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut resp = String::new();
        stream.read_to_string(&mut resp).map_err(|e| e.to_string())?;
        resp
    };

    #[cfg(windows)]
    let raw_response = {
        use std::net::TcpStream;
        let port_file = cli_socket_path();
        let port: u16 = std::fs::read_to_string(&port_file)
            .map_err(|e| format!("无法读取 Conch CLI 端口文件：{e}"))?
            .trim()
            .parse()
            .map_err(|_| "无效的 CLI 端口号".to_string())?;
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .map_err(|e| format!("无法连接运行中的 Conch：{e}"))?;
        stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut resp = String::new();
        stream.read_to_string(&mut resp).map_err(|e| e.to_string())?;
        resp
    };

    let (head, body_str) = raw_response
        .split_once("\r\n\r\n")
        .unwrap_or((&raw_response, "{}"));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(500);
    let parsed: Value = serde_json::from_str(body_str).unwrap_or_else(|_| json!({ "raw": body_str }));
    Ok((status, parsed))
}

fn spawn_desktop_app() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        if std::path::Path::new("/Applications/Conch.app").exists() {
            std::process::Command::new("open")
                .args(["-a", "/Applications/Conch.app"])
                .spawn()
                .map_err(|e| format!("无法启动 Conch.app：{e}"))?;
            return Ok(());
        }
        std::process::Command::new("open")
            .args(["-a", "Conch"])
            .spawn()
            .map_err(|e| format!("无法启动 Conch：{e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let exe = std::env::current_exe().map_err(|e| format!("无法定位 Conch 可执行文件：{e}"))?;
        std::process::Command::new(exe)
            .spawn()
            .map_err(|e| format!("无法启动 Conch：{e}"))?;
        Ok(())
    }
}

fn offline_kubeconfig_contexts() -> Vec<Value> {
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(env_kc) = std::env::var("KUBECONFIG") {
        for p in std::env::split_paths(&env_kc) {
            if p.is_file() {
                paths.push(p);
            }
        }
    }
    if paths.is_empty() {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            let default_kc = std::path::PathBuf::from(home).join(".kube/config");
            if default_kc.is_file() {
                paths.push(default_kc);
            }
        }
    }
    let mut out = Vec::new();
    for path in paths {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(doc) = serde_saphyr::from_str::<Value>(&raw) else {
            continue;
        };
        let source_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("kubeconfig")
            .to_string();
        if let Some(contexts) = doc.get("contexts").and_then(|v| v.as_array()) {
            for ctx in contexts {
                let Some(name) = ctx.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let ns = ctx
                    .get("context")
                    .and_then(|c| c.get("namespace"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                out.push(json!({
                    "name": name,
                    "namespace": ns,
                    "source": source_name,
                }));
            }
        }
    }
    out
}

fn run_open() -> i32 {
    match send_socket_request("POST", "/cli/open", None) {
        Ok((200, _)) => {
            println!("Conch window focused.");
            0
        }
        Ok((code, body)) => {
            eprintln!("Conch returned HTTP {code}: {body}");
            1
        }
        Err(_) => {
            if let Err(err) = spawn_desktop_app() {
                eprintln!("{err}");
                return 1;
            }
            for _ in 0..25 {
                std::thread::sleep(std::time::Duration::from_millis(200));
                if matches!(send_socket_request("POST", "/cli/open", None), Ok((200, _))) {
                    println!("Conch launched and ready.");
                    return 0;
                }
            }
            println!("Conch launch requested (startup still in progress).");
            0
        }
    }
}

fn run_clusters(args: &[String]) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("ls");
    match sub {
        "ls" | "list" => {
            let as_json = args.iter().any(|a| a == "--json");
            match send_socket_request("GET", "/cli/clusters", None) {
                Ok((200, body)) => {
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&body["inventory"]).unwrap_or_default()
                        );
                        return 0;
                    }
                    let contexts = body["inventory"]["contexts"].as_array();
                    if let Some(items) = contexts {
                        println!("{:<32} {:<18} SOURCE", "NAME", "NAMESPACE");
                        for item in items {
                            println!(
                                "{:<32} {:<18} {}",
                                item["name"].as_str().unwrap_or(""),
                                item["namespace"].as_str().unwrap_or("default"),
                                item["source"].as_str().unwrap_or("kubeconfig"),
                            );
                        }
                    }
                    0
                }
                Err(_) => {
                    let offline = offline_kubeconfig_contexts();
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&json!({ "contexts": offline, "offline": true }))
                                .unwrap_or_default()
                        );
                        return 0;
                    }
                    println!("{:<32} {:<18} SOURCE", "NAME", "NAMESPACE");
                    for item in &offline {
                        println!(
                            "{:<32} {:<18} {}",
                            item["name"].as_str().unwrap_or(""),
                            item["namespace"].as_str().unwrap_or("default"),
                            item["source"].as_str().unwrap_or("kubeconfig"),
                        );
                    }
                    0
                }
                Ok((code, body)) => {
                    eprintln!("HTTP {code}: {body}");
                    1
                }
            }
        }
        "show" | "connect" | "disconnect" => {
            let Some(name) = args.get(1).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
                eprintln!("Usage: conch clusters {sub} <cluster-name>");
                return 2;
            };
            let route = match sub {
                "connect" => "/cli/clusters/connect",
                "disconnect" => "/cli/clusters/disconnect",
                _ => "/cli/clusters/show",
            };
            match send_socket_request("POST", route, Some(&json!({ "cluster": name }))) {
                Ok((200, _)) => {
                    if sub == "disconnect" {
                        println!("Disconnected cluster `{name}` in Conch.");
                    } else {
                        println!("Opened cluster `{name}` in Conch.");
                    }
                    0
                }
                Ok((code, body)) => {
                    eprintln!("HTTP {code}: {body}");
                    1
                }
                Err(err) => {
                    eprintln!("{err}");
                    1
                }
            }
        }
        _ => {
            eprintln!("Unknown clusters subcommand: {sub}. Use ls, show, connect, or disconnect.");
            2
        }
    }
}

fn run_open_url(args: &[String]) -> i32 {
    let Some(url) = args.first().map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        eprintln!("Usage: conch open-url \"conch://app/resource?cluster=...&type=...&name=...\"");
        return 2;
    };
    match send_socket_request("POST", "/cli/deep-link", Some(&json!({ "url": url }))) {
        Ok((200, _)) => {
            println!("Dispatched deep link: {url}");
            0
        }
        Ok((code, body)) => {
            eprintln!("HTTP {code}: {body}");
            1
        }
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliInstallStatus {
    pub executable_path: String,
    pub installed_path: Option<String>,
    pub on_path: bool,
    pub recommended_path: String,
    pub shell_hint: String,
}

fn candidate_cli_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(unix)]
    {
        dirs.push(std::path::PathBuf::from("/usr/local/bin"));
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            dirs.push(std::path::PathBuf::from(home).join(".local/bin"));
        }
    }
    #[cfg(windows)]
    {
        if let Some(local_app) = std::env::var_os("LOCALAPPDATA").filter(|h| !h.is_empty()) {
            dirs.push(std::path::PathBuf::from(local_app).join("Conch/bin"));
        }
    }
    dirs
}

fn path_contains_dir(dir: &std::path::Path) -> bool {
    std::env::var_os("PATH")
        .map(|raw| std::env::split_paths(&raw).any(|p| p == dir))
        .unwrap_or(false)
}

pub fn inspect_cli_install() -> CliInstallStatus {
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "/Applications/Conch.app/Contents/MacOS/conch".into());

    let bin_name = if cfg!(windows) { "conch.exe" } else { "conch" };
    let mut installed_path = None;
    let mut on_path = false;

    if let Some(raw_path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&raw_path) {
            let candidate = dir.join(bin_name);
            if candidate.exists() {
                installed_path = Some(candidate.display().to_string());
                on_path = true;
                break;
            }
        }
    }
    if installed_path.is_none() {
        for dir in candidate_cli_dirs() {
            let candidate = dir.join(bin_name);
            if candidate.symlink_metadata().is_ok() {
                installed_path = Some(candidate.display().to_string());
                on_path = path_contains_dir(&dir);
                break;
            }
        }
    }

    let recommended_dir = candidate_cli_dirs()
        .into_iter()
        .find(|d| {
            d.is_dir()
                && tempfile::NamedTempFile::new_in(d)
                    .map(|_| true)
                    .unwrap_or(false)
        })
        .or_else(|| candidate_cli_dirs().into_iter().last())
        .unwrap_or_else(|| std::path::PathBuf::from("/usr/local/bin"));
    let recommended_path = recommended_dir.join(bin_name).display().to_string();
    let shell_hint = if path_contains_dir(&recommended_dir) {
        format!("ln -sf \"{exe}\" \"{recommended_path}\"")
    } else {
        format!(
            "export PATH=\"{}:$PATH\"",
            recommended_dir.display()
        )
    };

    CliInstallStatus {
        executable_path: exe,
        installed_path,
        on_path,
        recommended_path,
        shell_hint,
    }
}

#[tauri::command]
pub fn cli_install_status() -> CliInstallStatus {
    inspect_cli_install()
}

#[tauri::command]
pub fn cli_install_symlink() -> Result<CliInstallStatus, String> {
    #[cfg(not(unix))]
    {
        return Err("Windows 请将 Conch 安装目录添加到系统 PATH。".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let exe = std::env::current_exe().map_err(|e| format!("无法获取当前可执行文件路径：{e}"))?;
        let dirs = candidate_cli_dirs();
        let target_dir = dirs
            .iter()
            .find(|d| {
                d.is_dir()
                    && tempfile::NamedTempFile::new_in(d)
                        .map(|_| true)
                        .unwrap_or(false)
            })
            .cloned()
            .or_else(|| dirs.last().cloned())
            .ok_or("找不到可写的 CLI 安装目录。")?;

        std::fs::create_dir_all(&target_dir)
            .map_err(|e| format!("创建目录 {} 失败：{e}", target_dir.display()))?;
        let link_path = target_dir.join("conch");
        if let Ok(meta) = std::fs::symlink_metadata(&link_path) {
            if meta.file_type().is_symlink() {
                std::fs::remove_file(&link_path)
                    .map_err(|e| format!("替换旧软链失败：{e}"))?;
            } else {
                return Err(format!(
                    "{} 已存在且不是软链，已跳过覆盖。",
                    link_path.display()
                ));
            }
        }
        symlink(&exe, &link_path)
            .map_err(|e| format!("创建软链 {} 失败：{e}", link_path.display()))?;
        Ok(inspect_cli_install())
    }
}

fn parse_cli_flag(args: &[String], flag: &str) -> Option<String> {
    let prefix = format!("{flag}=");
    for (idx, arg) in args.iter().enumerate() {
        if let Some(val) = arg.strip_prefix(&prefix) {
            return Some(val.trim().to_string());
        }
        if arg == flag {
            return args.get(idx + 1).map(|v| v.trim().to_string());
        }
    }
    None
}

pub fn format_exec_credential_json(token: &str, expires_iso: Option<&str>) -> Value {
    let mut status = json!({ "token": token.trim() });
    if let Some(exp) = expires_iso.filter(|s| !s.trim().is_empty()) {
        status["expirationTimestamp"] = json!(exp.trim());
    }
    json!({
        "apiVersion": "client.authentication.k8s.io/v1beta1",
        "kind": "ExecCredential",
        "spec": {},
        "status": status
    })
}

fn valid_cli_arg(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 200
        && !v.starts_with('-')
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/@".contains(&b))
}

fn run_get_eks_token(args: &[String]) -> i32 {
    let Some(cluster) = parse_cli_flag(args, "--cluster-name").filter(|v| valid_cli_arg(v)) else {
        eprintln!("Usage: conch get-eks-token --cluster-name <name> [--region <region>] [--profile <profile>]");
        return 2;
    };
    let mut cmd = std::process::Command::new("aws");
    cmd.args(["eks", "get-token", "--cluster-name", &cluster]);
    if let Some(region) = parse_cli_flag(args, "--region").filter(|v| valid_cli_arg(v)) {
        cmd.args(["--region", &region]);
    }
    if let Some(profile) = parse_cli_flag(args, "--profile").filter(|v| valid_cli_arg(v)) {
        cmd.args(["--profile", &profile]);
    }
    match cmd.output() {
        Ok(out) if out.status.success() => {
            print!("{}", String::from_utf8_lossy(&out.stdout));
            0
        }
        Ok(out) => {
            eprintln!("{}", String::from_utf8_lossy(&out.stderr));
            1
        }
        Err(err) => {
            eprintln!("Failed to execute `aws`: {err}");
            1
        }
    }
}

fn run_get_aks_token(args: &[String]) -> i32 {
    // AKS AAD server app ID default: 6dae42f8-4368-4678-94ff-3960e28e3630
    let server_id = parse_cli_flag(args, "--server-id")
        .filter(|v| valid_cli_arg(v))
        .unwrap_or_else(|| "6dae42f8-4368-4678-94ff-3960e28e3630".into());

    if let Ok(out) = std::process::Command::new("kubelogin")
        .args(["get-token", "--login", "azurecli", "--server-id", &server_id])
        .output()
    {
        if out.status.success() {
            print!("{}", String::from_utf8_lossy(&out.stdout));
            return 0;
        }
    }

    match std::process::Command::new("az")
        .args([
            "account",
            "get-access-token",
            "--resource",
            &server_id,
            "--output",
            "json",
        ])
        .output()
    {
        Ok(out) if out.status.success() => {
            let Ok(val) = serde_json::from_slice::<Value>(&out.stdout) else {
                eprintln!("Invalid JSON from `az account get-access-token`");
                return 1;
            };
            let Some(token) = val["accessToken"].as_str() else {
                eprintln!("Missing accessToken in `az` output");
                return 1;
            };
            let cred = format_exec_credential_json(token, val["expires_on"].as_str());
            println!("{cred}");
            0
        }
        Ok(out) => {
            eprintln!("{}", String::from_utf8_lossy(&out.stderr));
            1
        }
        Err(err) => {
            eprintln!("Failed to execute `kubelogin` or `az`: {err}");
            1
        }
    }
}

fn run_get_gke_token(args: &[String]) -> i32 {
    let account = parse_cli_flag(args, "--account").filter(|v| valid_cli_arg(v));
    let mut plugin = std::process::Command::new("gke-gcloud-auth-plugin");
    if let Some(acct) = &account {
        plugin.arg(format!("--account={acct}"));
    }
    if let Ok(out) = plugin.output() {
        if out.status.success() {
            print!("{}", String::from_utf8_lossy(&out.stdout));
            return 0;
        }
    }
    let mut gcloud = std::process::Command::new("gcloud");
    gcloud.args(["auth", "print-access-token"]);
    if let Some(acct) = &account {
        gcloud.arg(format!("--account={acct}"));
    }
    match gcloud.output() {
        Ok(out) if out.status.success() => {
            let token = String::from_utf8_lossy(&out.stdout);
            let cred = format_exec_credential_json(token.trim(), None);
            println!("{cred}");
            0
        }
        Ok(out) => {
            eprintln!("{}", String::from_utf8_lossy(&out.stderr));
            1
        }
        Err(err) => {
            eprintln!("Failed to execute `gke-gcloud-auth-plugin` or `gcloud`: {err}");
            1
        }
    }
}
