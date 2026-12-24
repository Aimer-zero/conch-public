//! Ephemeral zero-install CLI entrypoint for `conch-probe`.

use conch_assist_proto::{ApproveMode, ProbeMode};
use conch_probe::{
    parse_ttl_duration, run_probe_with_approver, ProbeConfig, TerminalApprover,
};
use std::{io::{self, Read, Write}, path::{Path, PathBuf}, str::FromStr, sync::Arc};

fn open_invitation(path: &Path) -> Result<Option<ProbeConfig>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("读取同目录的 conch-invite.json 失败: {e}"))?;
    let mut data = Vec::new();
    file.take(32769).read_to_end(&mut data).map_err(|e| e.to_string())?;
    if data.len() > 32768 { return Err("Invitation exceeds 32 KiB".into()); }
    let invitation: conch_assist_proto::Invitation = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    let cfg = conch_probe::invitation::config(&invitation, now())?;
    eprintln!("Conch 远程协助 / Remote assistance\n中继 Relay: {}\n控制端公钥 Controller: {}\n剩余有效期 / Minutes remaining: {}",
        cfg.relay_url, invitation.trust_key, cfg.ttl.as_secs().div_ceil(60));
    eprintln!("日志目录 {:?} · Docker {} · Kubernetes {}\n数据库环境变量 {:?} · SSH 目标 {:?}",
        cfg.allow_log_dirs, cfg.enable_docker, cfg.enable_kube, cfg.db_env_vars, cfg.ssh_targets);
    if cfg.relay_url.starts_with("ws://") { eprintln!("此中继使用无 TLS 的 WS 连接，请核对地址。 / Relay transport has no TLS."); }
    if invitation.offer_readonly_auto {
        eprintln!("输入 r 可在本次会话内自动批准上述范围的只读查询。 / Enter r to allow read-only queries in the listed scope until this session ends.");
    }
    if cfg!(feature = "desktop") && invitation.offer_desktop {
        eprintln!("输入 d 开始桌面协助：允许控制端与其 AI 查看所有窗口、操作鼠标键盘、读取剪贴板，直到退出助手。可操作已有终端、浏览器和远控软件。 / Enter d to grant desktop, keyboard, mouse and clipboard access to the controller and its AI until you exit. Ctrl+C stops assistance.");
    }
    eprint!("输入 y 逐次审批，回车退出 / Enter y to approve each request, or press Enter to exit: ");
    io::stderr().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).map_err(|e| e.to_string())?;
    let mut cfg = conch_probe::invitation::config(&invitation, now())?;
    match answer.trim().to_ascii_lowercase().as_str() {
        "d" if cfg!(feature = "desktop") && invitation.offer_desktop => { cfg.enable_desktop = true; cfg.approve_mode = ApproveMode::ReadonlyAuto; },
        "y" => {}
        "r" if invitation.offer_readonly_auto => cfg.approve_mode = ApproveMode::ReadonlyAuto,
        _ => return Ok(None),
    }
    Ok(Some(cfg))
}

fn print_usage() {
    eprintln!(
        "conch-probe — Ephemeral E2EE diagnostics probe for Conch Remote Assist\n\n\
         USAGE:\n\
           conch-probe join <CODE> --relay <WS_OR_WSS_URL> [OPTIONS]\n\n\
         OPTIONS:\n\
           --relay <URL>                         Relay WebSocket URL (wss:// required for remote hosts)\n\
           --label <NAME>                        Human-friendly node label (default: hostname)\n\
           --role <ROLE>                         Node role tag (app|db|cache|gateway|k8s|bastion|node)\n\
           --mode <readonly|standard>            Capability mode ceiling (default: readonly)\n\
           --approve <none|readonly-auto|every>  Approval mode (default: readonly-auto)\n\
           --trust-key <conch-ed25519:...>       Trusted controller Ed25519 public key (repeatable)\n\
           --authorized-keys <PATH>              Authorized controller keys file (default: ~/.config/conch-probe/authorized_keys)\n\
           --allow-unverified-none               Permit --approve none without Ed25519 trust keys (private networks only)\n\
           --require-sas-confirm                 Require operator confirmation of 4-digit SAS before RPCs\n\
           --ttl <DURATION>                      Auto-disconnect TTL, e.g. 30m, 1h, 900s (default: 30m)\n\
           --allow-log <DIR1,DIR2>               Comma-separated whitelisted log dirs (repeatable)\n\
           --db <ALIAS=DSN|DSN>                  Database DSN (alias for --db-dsn; repeatable)\n\
           --db-dsn <ALIAS=DSN|DSN>              Database DSN (mysql://, postgres://, redis://; repeatable)\n\
           --db-env <ALIAS=ENV_VAR|ENV_VAR>      Read database DSN from environment variable (repeatable)\n\
           --db-file <ALIAS=/path|/path>         Read database DSN from file (repeatable)\n\
           --desktop                             Offer desktop control (customer confirmation required)\n\
           --docker                              Opt-in read-only docker/podman/nerdctl diagnostics\n\
           --kube                                Opt-in read-only kubectl diagnostics (Secrets blocked)\n\
           --ssh-targets <user@host,...>         Opt-in read-only fleet SSH targets (comma-separated, repeatable)\n\
           --allow-custom-exec                   Enable custom shell tool (requires --mode standard)\n\
           --allow-insecure-ws                   Permit plaintext ws:// for non-loopback relay URLs\n\
           --audit-log <PATH>                    Append redacted JSONL audit log to PATH\n\
           -h, --help                            Show this help message"
    );
}

fn parse_cli() -> Result<Option<ProbeConfig>, String> {
    let mut args = std::env::args().skip(1);
    let Some(first) = args.next() else {
        let path = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("conch-invite.json");
        if path.exists() { return open_invitation(&path); }
        if cfg!(windows) {
            return Err("请先完整解压 Conch-Windows-x64.zip，将 conch-probe.exe 与 conch-invite.json 放在同一文件夹。".into());
        }
        print_usage();
        return Ok(None);
    };
    if first == "-h" || first == "--help" {
        print_usage();
        return Ok(None);
    }
    if first != "join" {
        return Err(format!(
            "unknown subcommand '{first}': expected 'conch-probe join <CODE> --relay <URL>'"
        ));
    }

    let mut code = args
        .next()
        .ok_or_else(|| "missing pairing <CODE> after 'join'".to_string())?;
    if code == "--code" { code = args.next().ok_or("missing code after --code")?; }
    if code == "-h" || code == "--help" {
        print_usage();
        return Ok(None);
    }

    let mut cfg = ProbeConfig {
        code,
        ..Default::default()
    };

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "--relay" => {
                cfg.relay_url = args
                    .next()
                    .ok_or_else(|| "--relay requires a WebSocket URL".to_string())?;
            }
            "--label" => {
                cfg.label = args
                    .next()
                    .ok_or_else(|| "--label requires a node label".to_string())?;
            }
            "--role" => {
                cfg.role = args
                    .next()
                    .ok_or_else(|| "--role requires a role name".to_string())?;
            }
            "--mode" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--mode requires readonly or standard".to_string())?;
                cfg.mode = ProbeMode::from_str(&raw)?;
            }
            "--approve" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--approve requires none, readonly-auto, or every".to_string())?;
                cfg.approve_mode = ApproveMode::from_str(&raw)?;
            }
            "--trust-key" => {
                let key = args
                    .next()
                    .ok_or_else(|| "--trust-key requires a conch-ed25519:... public key".to_string())?;
                cfg.trust_keys.push(key);
            }
            "--authorized-keys" => {
                let p = args
                    .next()
                    .ok_or_else(|| "--authorized-keys requires a file path".to_string())?;
                cfg.authorized_keys_path = Some(PathBuf::from(p));
            }
            "--allow-unverified-none" => cfg.allow_unverified_none = true,
            "--require-sas-confirm" => cfg.require_sas_confirm = true,
            "--ttl" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--ttl requires a duration (e.g. 30m)".to_string())?;
                cfg.ttl = parse_ttl_duration(&raw)?;
            }
            "--allow-log" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--allow-log requires comma-separated directories".to_string())?;
                for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    cfg.allow_log_dirs.push(PathBuf::from(part));
                }
            }
            "--db" | "--db-dsn" => {
                let dsn = args
                    .next()
                    .ok_or_else(|| format!("{arg} requires a DSN"))?;
                cfg.db_dsns.push(dsn);
            }
            "--db-env" => {
                let spec = args
                    .next()
                    .ok_or_else(|| "--db-env requires ALIAS=ENV_VAR or ENV_VAR".to_string())?;
                cfg.db_env_vars.push(spec);
            }
            "--db-file" => {
                let spec = args
                    .next()
                    .ok_or_else(|| "--db-file requires ALIAS=/path or /path".to_string())?;
                cfg.db_files.push(spec);
            }
            "--desktop" => {
                if !cfg!(feature = "desktop") {
                    return Err("--desktop is unavailable in this headless Linux build".into());
                }
                cfg.enable_desktop = true;
            }
            "--docker" => cfg.enable_docker = true,
            "--kube" => cfg.enable_kube = true,
            "--ssh-targets" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--ssh-targets requires comma-separated user@host targets".to_string())?;
                for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    cfg.ssh_targets.push(part.to_string());
                }
            }
            "--allow-custom-exec" => cfg.allow_custom_exec = true,
            "--allow-insecure-ws" => cfg.allow_insecure_ws = true,
            "--audit-log" => {
                let p = args
                    .next()
                    .ok_or_else(|| "--audit-log requires a file path".to_string())?;
                cfg.audit_log_path = Some(PathBuf::from(p));
            }
            other => {
                return Err(format!("unknown argument '{other}' (run with --help)"));
            }
        }
    }

    if cfg.relay_url.is_empty() {
        return Err("missing required --relay <WS_OR_WSS_URL>".to_string());
    }
    if cfg.allow_custom_exec && cfg.mode != ProbeMode::Standard {
        eprintln!(
            "[conch-probe] note: --allow-custom-exec is ignored because --mode is readonly"
        );
    }

    if cfg.enable_desktop {
        eprint!("允许控制端与 AI 查看窗口、操作鼠标键盘、读取剪贴板直到退出助手？输入 d 允许 / Allow desktop control until exit? Enter d: ");
        io::stderr().flush().map_err(|e| e.to_string())?;
        let mut reply = String::new(); io::stdin().read_line(&mut reply).map_err(|e| e.to_string())?;
        if reply.trim() != "d" { return Ok(None); }
        if cfg.approve_mode != ApproveMode::Every { cfg.approve_mode = ApproveMode::ReadonlyAuto; }
    }
    Ok(Some(cfg))
}

fn exit_error(error: &str, code: i32) -> ! {
    eprintln!("conch-probe: {error}");
    if cfg!(windows) && std::env::args_os().len() == 1 {
        eprint!("按 Enter 关闭 / Press Enter to close ");
        let _ = io::stderr().flush();
        let _ = io::stdin().read_line(&mut String::new());
    }
    std::process::exit(code)
}

#[tokio::main]
async fn main() {
    // Match physical screenshot pixels on scaled and mixed-DPI Windows displays.
    #[cfg(all(windows, feature = "desktop"))]
    let _ = enigo::set_dpi_awareness();
    let cfg = match parse_cli() {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(e) => exit_error(&e, 2),
    };

    let approver = Arc::new(TerminalApprover::new());
    if let Err(e) = run_probe_with_approver(cfg, approver).await {
        exit_error(&e, 1);
    }
    eprintln!("[conch-probe] disconnected cleanly");
}
