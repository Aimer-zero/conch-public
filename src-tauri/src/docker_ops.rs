//! Extended Docker lifecycle operations: live log streaming (local + SSH),
//! remote SSH interactive container shell, container creation, volume/network ops,
//! image layer history, and container runtime detection (`docker` / `podman` / `nerdctl`).

use crate::{
    docker_tools::{
        build_remote_docker_cmd, docker, next_docker_exec_id, ssh_context_sid, valid_context,
        validate_image_ref,
    },
    kube::{pod_tools::validate_exec_shell, run_cli, streams::Streams},
    pty::SessionManager,
    redact::redact_sensitive,
    shell_integration::shell_quote,
};
use serde::Serialize;
use serde_json::Value;
use std::{net::IpAddr, process::Stdio, time::Duration};
use tauri::{AppHandle, Emitter, State};
use tokio::io::AsyncReadExt;

const MAX_LOG_STREAMS: usize = 16;
const DOCKER_LOG_FLUSH_INTERVAL: Duration = Duration::from_millis(16);
const DOCKER_LOG_FLUSH_BYTES: usize = 32 * 1024;

pub(crate) fn push_coalesced_log_chunk(pending: &mut String, data: &[u8]) -> Option<String> {
    if !data.is_empty() {
        pending.push_str(&String::from_utf8_lossy(data));
    }
    if pending.len() >= DOCKER_LOG_FLUSH_BYTES {
        Some(std::mem::take(pending))
    } else {
        None
    }
}

#[derive(Clone, Default)]
pub struct DockerLogStreams(pub(crate) Streams);

impl DockerLogStreams {
    pub(crate) async fn shutdown(&self) {
        self.0.shutdown().await;
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DockerImageLayer {
    pub id: String,
    pub created_since: String,
    pub created_by: String,
    pub size: String,
    pub comment: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DockerRuntimeInfo {
    pub runtime: String,
    pub server_version: String,
    pub client_version: String,
    pub os_type: String,
    pub architecture: String,
}

pub fn validate_stream_id(id: &str) -> Result<String, String> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err("无效的日志流标识。".into());
    }
    Ok(trimmed.to_owned())
}

pub fn validate_docker_name_or_id(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || !trimmed.as_bytes()[0].is_ascii_alphanumeric()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err("Docker 资源名称或 ID 无效。".into());
    }
    Ok(trimmed.to_owned())
}

pub fn validate_driver_name(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed.as_bytes()[0].is_ascii_alphanumeric()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-/:".contains(&b))
    {
        return Err("Docker 驱动名称无效。".into());
    }
    Ok(trimmed.to_owned())
}

pub fn validate_cidr_subnet(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    let Some((ip_part, prefix_part)) = trimmed.split_once('/') else {
        return Err("子网必须是合法的 CIDR 格式（例如 172.28.0.0/16）。".into());
    };
    let ip: IpAddr = ip_part
        .parse()
        .map_err(|_| "子网 IP 地址格式无效。".to_string())?;
    let prefix: u8 = prefix_part
        .parse()
        .map_err(|_| "子网掩码位数无效。".to_string())?;
    let max_bits = match ip {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    if prefix > max_bits {
        return Err("子网掩码位数超出范围。".into());
    }
    Ok(trimmed.to_owned())
}

pub fn validate_port_mapping(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.starts_with('-')
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":.-/[]".contains(&b))
    {
        return Err(format!("端口映射格式无效：{raw}"));
    }
    if let Some((_, proto)) = trimmed.split_once('/') {
        if !matches!(proto, "tcp" | "udp" | "sctp") {
            return Err(format!("不支持的端口协议：{proto}"));
        }
    }
    Ok(trimmed.to_owned())
}

pub fn validate_env_var(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.len() > 4096 || raw.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return Err("环境变量包含非法控制字符或过长。".into());
    }
    let key = raw.split_once('=').map_or(raw, |(k, _)| k);
    let valid_key = !key.is_empty()
        && key.len() <= 128
        && (key.as_bytes()[0].is_ascii_alphabetic() || key.as_bytes()[0] == b'_')
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !valid_key {
        return Err(format!("环境变量名称无效：{key}"));
    }
    Ok(raw.to_owned())
}

pub fn validate_volume_spec(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || trimmed.starts_with('-')
        || trimmed.chars().any(char::is_control)
    {
        return Err(format!("卷挂载参数无效：{raw}"));
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return Err("卷挂载格式应为 source:/container/path[:ro|rw]。".into());
    }
    let (src, dst) = (parts[0], parts[1]);
    if src.is_empty()
        || dst.is_empty()
        || !dst.starts_with('/')
        || src.split('/').any(|s| s == "..")
        || dst.split('/').any(|s| s == "..")
    {
        return Err("卷挂载路径无效（容器路径必须为绝对路径且禁止包含 ..）。".into());
    }
    if let Some(opts) = parts.get(2) {
        let valid_opts = !opts.is_empty()
            && opts
                .split(',')
                .all(|flag| matches!(flag, "ro" | "rw" | "z" | "Z" | "nocopy" | "cached" | "delegated" | "consistent"));
        if !valid_opts {
            return Err(format!("不支持的卷挂载选项：{opts}"));
        }
    }
    Ok(trimmed.to_owned())
}

pub fn validate_restart_policy(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if matches!(trimmed, "no" | "always" | "unless-stopped" | "on-failure") {
        return Ok(trimmed.to_owned());
    }
    if let Some(count) = trimmed.strip_prefix("on-failure:") {
        if count.parse::<u32>().is_ok() {
            return Ok(trimmed.to_owned());
        }
    }
    Err("不支持的重启策略（支持 no、always、unless-stopped、on-failure[:N]）。".into())
}

pub fn validate_image_or_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix("sha256:") {
        if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(trimmed.to_owned());
        }
    }
    validate_image_ref(trimmed)
}

#[allow(clippy::too_many_arguments)]
pub fn build_docker_run_args(
    image: &str,
    name: Option<&str>,
    ports: Option<&[String]>,
    env: Option<&[String]>,
    volumes: Option<&[String]>,
    restart_policy: Option<&str>,
) -> Result<Vec<String>, String> {
    let image = validate_image_ref(image)?;
    if image.chars().any(|c| ";|&$`<>(){}[]'\"\\".contains(c)) {
        return Err("镜像名称包含非法字符。".into());
    }
    let mut args = vec!["run".to_owned(), "-d".to_owned()];
    if let Some(name) = name.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--name".into());
        args.push(validate_docker_name_or_id(name)?);
    }
    if let Some(ports) = ports {
        if ports.len() > 32 {
            return Err("最多支持 32 条端口映射。".into());
        }
        for p in ports.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            args.push("-p".into());
            args.push(validate_port_mapping(p)?);
        }
    }
    if let Some(envs) = env {
        if envs.len() > 64 {
            return Err("最多支持 64 条环境变量。".into());
        }
        for e in envs.iter().filter(|s| !s.is_empty()) {
            args.push("-e".into());
            args.push(validate_env_var(e)?);
        }
    }
    if let Some(vols) = volumes {
        if vols.len() > 32 {
            return Err("最多支持 32 条卷挂载。".into());
        }
        for v in vols.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            args.push("-v".into());
            args.push(validate_volume_spec(v)?);
        }
    }
    if let Some(policy) = restart_policy.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--restart".into());
        args.push(validate_restart_policy(policy)?);
    }
    args.push("--".into());
    args.push(image);
    Ok(args)
}

pub fn parse_docker_image_history(raw: &str) -> Vec<DockerImageLayer> {
    let mut layers = Vec::new();
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let get = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
        layers.push(DockerImageLayer {
            id: get("ID"),
            created_since: get("CreatedSince"),
            created_by: redact_sensitive(&get("CreatedBy")),
            size: get("Size"),
            comment: get("Comment"),
        });
    }
    layers
}

pub fn parse_docker_runtime_info(binary_hint: &str, raw: &str) -> DockerRuntimeInfo {
    let lower_raw = raw.to_ascii_lowercase();
    let detected = if binary_hint == "podman" || lower_raw.contains("podman") {
        "podman"
    } else if binary_hint == "nerdctl" || lower_raw.contains("nerdctl") || lower_raw.contains("containerd") && binary_hint != "docker" {
        "nerdctl"
    } else {
        "docker"
    };

    if let Ok(v) = serde_json::from_str::<Value>(raw.trim()) {
        let server_ver = v["Server"]["Version"]
            .as_str()
            .or_else(|| v["Server"]["APIVersion"].as_str())
            .unwrap_or_default()
            .to_owned();
        let client_ver = v["Client"]["Version"].as_str().unwrap_or_default().to_owned();
        let os_type = v["Server"]["Os"]
            .as_str()
            .or_else(|| v["Client"]["Os"].as_str())
            .unwrap_or_default()
            .to_owned();
        let arch = v["Server"]["Arch"]
            .as_str()
            .or_else(|| v["Client"]["Arch"].as_str())
            .unwrap_or_default()
            .to_owned();
        let runtime = if v["Server"]["Platform"]["Name"]
            .as_str()
            .is_some_and(|n| n.to_ascii_lowercase().contains("podman"))
        {
            "podman"
        } else {
            detected
        };
        return DockerRuntimeInfo {
            runtime: runtime.into(),
            server_version: server_ver,
            client_version: client_ver,
            os_type,
            architecture: arch,
        };
    }

    // Fallback plain-text parser (e.g., older podman / nerdctl `version` output).
    let mut client_version = String::new();
    let mut server_version = String::new();
    let mut os_type = String::new();
    let mut architecture = String::new();
    let mut in_server = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Server") {
            in_server = true;
            continue;
        }
        if trimmed.starts_with("Client") {
            in_server = false;
            continue;
        }
        if let Some((k, val)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = val.trim();
            if key == "version" {
                if in_server {
                    server_version = val.to_owned();
                } else if client_version.is_empty() {
                    client_version = val.to_owned();
                }
            } else if key == "os/arch" {
                if let Some((os, arch)) = val.split_once('/') {
                    os_type = os.trim().to_owned();
                    architecture = arch.trim().to_owned();
                }
            }
        }
    }
    DockerRuntimeInfo {
        runtime: detected.into(),
        server_version: if server_version.is_empty() {
            client_version.clone()
        } else {
            server_version
        },
        client_version,
        os_type,
        architecture,
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn docker_logs_follow(
    app: AppHandle,
    state: State<'_, DockerLogStreams>,
    sessions: State<'_, SessionManager>,
    context: String,
    container_id: String,
    tail: Option<u32>,
    timestamps: Option<bool>,
    stream_id: String,
) -> Result<(), String> {
    let stream_id = validate_stream_id(&stream_id)?;
    let container_id = validate_docker_name_or_id(&container_id)?;
    let tail_str = tail.unwrap_or(200).min(10_000).to_string();
    let show_ts = timestamps.unwrap_or(true);

    let mut log_args: Vec<&str> = vec!["container", "logs", "-f", "--tail", &tail_str];
    if show_ts {
        log_args.push("--timestamps");
    }
    log_args.extend(["--", &container_id]);

    let stream = state.0.register(
        stream_id.clone(),
        MAX_LOG_STREAMS,
        "Docker 实时日志流已存在或达到上限。",
    )?;

    let log_event = format!("docker-log://{stream_id}");
    let end_event = format!("docker-log-end://{stream_id}");

    if let Some(ssh_sid) = ssh_context_sid(&context) {
        let handle = sessions.ssh_handle(ssh_sid)?;
        let remote_cmd = build_remote_docker_cmd(&log_args, true);
        let mut channel = handle
            .channel_open_session()
            .await
            .map_err(|e| format!("打开远端 Docker 日志通道失败：{e}"))?;
        channel
            .exec(true, remote_cmd)
            .await
            .map_err(|e| format!("启动远端 Docker 日志流失败：{e}"))?;

        tauri::async_runtime::spawn(async move {
            let mut end_error: Option<String> = None;
            let mut pending = String::new();
            let mut flush_tick = tokio::time::interval(DOCKER_LOG_FLUSH_INTERVAL);
            flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    _ = stream.cancel.cancelled() => {
                        let _ = channel.close().await;
                        break;
                    }
                    _ = flush_tick.tick(), if !pending.is_empty() => {
                        let batch = std::mem::take(&mut pending);
                        if app.emit(&log_event, batch).is_err() {
                            let _ = channel.close().await;
                            break;
                        }
                    }
                    msg = channel.wait() => match msg {
                        Some(russh::ChannelMsg::Data { data })
                        | Some(russh::ChannelMsg::ExtendedData { data, .. }) => {
                            if let Some(batch) = push_coalesced_log_chunk(&mut pending, &data) {
                                if app.emit(&log_event, batch).is_err() {
                                    let _ = channel.close().await;
                                    break;
                                }
                            }
                        }
                        Some(russh::ChannelMsg::ExitStatus { exit_status }) => {
                            if exit_status != 0 {
                                end_error = Some(format!("远端容器日志流已退出（exit {exit_status}）。"));
                            }
                        }
                        Some(russh::ChannelMsg::Eof | russh::ChannelMsg::Close) | None => break,
                        _ => {}
                    }
                }
            }
            if !pending.is_empty() {
                let _ = app.emit(&log_event, pending);
            }
            drop(stream);
            let _ = app.emit(&end_event, serde_json::json!({ "error": end_error }));
        });
        return Ok(());
    }

    if !valid_context(&context) {
        drop(stream);
        return Err("请选择有效的 Docker context。".into());
    }

    let mut cmd = tokio::process::Command::new("docker");
    #[cfg(target_os = "macos")]
    cmd.env("PATH", crate::kube::cli_path()?);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    cmd.arg("--context")
        .arg(&context)
        .args(&log_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 docker logs 失败：{e}"))?;
    let mut stdout = child.stdout.take().ok_or("docker logs stdout 不可用")?;
    let mut stderr = child.stderr.take().ok_or("docker logs stderr 不可用")?;

    tauri::async_runtime::spawn(async move {
        let mut out_buf = [0u8; 16 * 1024];
        let mut err_buf = [0u8; 16 * 1024];
        let (mut out_open, mut err_open) = (true, true);
        let mut end_error: Option<String> = None;
        let mut pending = String::new();
        let mut flush_tick = tokio::time::interval(DOCKER_LOG_FLUSH_INTERVAL);
        flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        while out_open || err_open {
            tokio::select! {
                biased;
                _ = stream.cancel.cancelled() => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    break;
                }
                _ = flush_tick.tick(), if !pending.is_empty() => {
                    let batch = std::mem::take(&mut pending);
                    if app.emit(&log_event, batch).is_err() {
                        let _ = child.start_kill();
                        break;
                    }
                }
                res = stdout.read(&mut out_buf), if out_open => match res {
                    Ok(0) => out_open = false,
                    Ok(n) => {
                        if let Some(batch) = push_coalesced_log_chunk(&mut pending, &out_buf[..n]) {
                            if app.emit(&log_event, batch).is_err() {
                                let _ = child.start_kill();
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        end_error = Some(format!("读取容器日志失败：{e}"));
                        out_open = false;
                    }
                },
                res = stderr.read(&mut err_buf), if err_open => match res {
                    Ok(0) => err_open = false,
                    Ok(n) => {
                        if let Some(batch) = push_coalesced_log_chunk(&mut pending, &err_buf[..n]) {
                            if app.emit(&log_event, batch).is_err() {
                                let _ = child.start_kill();
                                break;
                            }
                        }
                    }
                    Err(_) => err_open = false,
                },
            }
        }
        if !pending.is_empty() {
            let _ = app.emit(&log_event, pending);
        }
        if !stream.cancel.is_cancelled() {
            if let Ok(status) = child.wait().await {
                if !status.success() && end_error.is_none() {
                    end_error = Some(format!("容器日志流已退出（{status}）。"));
                }
            }
        }
        drop(stream);
        let _ = app.emit(&end_event, serde_json::json!({ "error": end_error }));
    });
    Ok(())
}

#[tauri::command]
pub fn docker_logs_stop(
    state: State<'_, DockerLogStreams>,
    stream_id: String,
) -> Result<(), String> {
    let stream_id = validate_stream_id(&stream_id)?;
    state.0.stop(&stream_id)
}

#[tauri::command]
pub async fn docker_exec_open_remote(
    app: AppHandle,
    sessions: State<'_, SessionManager>,
    sid: String,
    ssh_sid: String,
    container_id: String,
    shell: Option<String>,
) -> Result<(), String> {
    if !sid.starts_with("docker-")
        || sid.len() > 64
        || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err("无效的容器终端会话标识。".into());
    }
    let container_id = validate_docker_name_or_id(&container_id)?;
    let validated_shell = validate_exec_shell(shell.as_deref())?;
    let cmd = format!(
        "docker exec -it {} {}",
        shell_quote(&container_id),
        shell_quote(&validated_shell)
    );
    let label = format!("Docker ({})", &container_id.chars().take(12).collect::<String>());
    sessions
        .open_ssh_exec_pty(&app, &sid, &ssh_sid, &cmd, label)
        .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn docker_run_container(
    sessions: State<'_, SessionManager>,
    context: String,
    image: String,
    name: Option<String>,
    ports: Option<Vec<String>>,
    env: Option<Vec<String>>,
    volumes: Option<Vec<String>>,
    restart_policy: Option<String>,
) -> Result<String, String> {
    let owned_args = build_docker_run_args(
        &image,
        name.as_deref(),
        ports.as_deref(),
        env.as_deref(),
        volumes.as_deref(),
        restart_policy.as_deref(),
    )?;
    let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
    let bytes = docker(Some(&sessions), &context, &arg_refs, 90).await?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

#[tauri::command]
pub async fn docker_volume_create(
    sessions: State<'_, SessionManager>,
    context: String,
    name: String,
    driver: Option<String>,
) -> Result<String, String> {
    let name = validate_docker_name_or_id(&name)?;
    let driver = driver
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_driver_name)
        .transpose()?;
    let mut args = vec!["volume", "create"];
    if let Some(ref d) = driver {
        args.extend(["--driver", d.as_str()]);
    }
    args.extend(["--", &name]);
    let bytes = docker(Some(&sessions), &context, &args, 30).await?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

#[tauri::command]
pub async fn docker_network_create(
    sessions: State<'_, SessionManager>,
    context: String,
    name: String,
    driver: Option<String>,
    subnet: Option<String>,
) -> Result<String, String> {
    let name = validate_docker_name_or_id(&name)?;
    let driver = driver
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_driver_name)
        .transpose()?;
    let subnet = subnet
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_cidr_subnet)
        .transpose()?;
    let mut args = vec!["network", "create"];
    if let Some(ref d) = driver {
        args.extend(["--driver", d.as_str()]);
    }
    if let Some(ref s) = subnet {
        args.extend(["--subnet", s.as_str()]);
    }
    args.extend(["--", &name]);
    let bytes = docker(Some(&sessions), &context, &args, 30).await?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

#[tauri::command]
pub async fn docker_network_inspect(
    sessions: State<'_, SessionManager>,
    context: String,
    name: String,
) -> Result<String, String> {
    let name = validate_docker_name_or_id(&name)?;
    let bytes = docker(Some(&sessions), &context, &["network", "inspect", "--", &name], 15).await?;
    Ok(redact_sensitive(String::from_utf8_lossy(&bytes).trim()))
}

#[tauri::command]
pub async fn docker_image_history(
    sessions: State<'_, SessionManager>,
    context: String,
    image: String,
) -> Result<Vec<DockerImageLayer>, String> {
    let image = validate_image_or_id(&image)?;
    let bytes = docker(
        Some(&sessions),
        &context,
        &["image", "history", "--no-trunc", "--format", "{{json .}}", "--", &image],
        20,
    )
    .await?;
    Ok(parse_docker_image_history(&String::from_utf8_lossy(&bytes)))
}

#[tauri::command]
pub async fn docker_runtime_info(
    sessions: State<'_, SessionManager>,
    context: String,
) -> Result<DockerRuntimeInfo, String> {
    if let Some(ssh_sid) = ssh_context_sid(&context) {
        let probe_cmd = "if command -v docker >/dev/null 2>&1; then printf '__RT__docker\\n'; docker version --format '{{json .}}' 2>/dev/null || docker version 2>&1; \
            elif command -v podman >/dev/null 2>&1; then printf '__RT__podman\\n'; podman version --format '{{json .}}' 2>/dev/null || podman version 2>&1; \
            elif command -v nerdctl >/dev/null 2>&1; then printf '__RT__nerdctl\\n'; nerdctl version --format '{{json .}}' 2>/dev/null || nerdctl version 2>&1; \
            else exit 127; fi";
        let exec_id = next_docker_exec_id("docker-rt");
        let res = sessions.exec(ssh_sid, probe_cmd, 12, &exec_id).await?;
        if res.code != Some(0) {
            return Err("远端主机未检测到 docker、podman 或 nerdctl 运行时。".into());
        }
        let mut lines = res.output.lines();
        let hint = lines
            .next()
            .and_then(|l| l.strip_prefix("__RT__"))
            .unwrap_or("docker");
        let rest: String = lines.collect::<Vec<_>>().join("\n");
        return Ok(parse_docker_runtime_info(hint, &rest));
    }

    if !valid_context(&context) {
        return Err("请选择有效的 Docker context。".into());
    }
    if let Ok(bytes) = run_cli(
        "docker",
        &["--context", &context, "version", "--format", "{{json .}}"],
        512 * 1024,
        10,
        None,
    )
    .await
    {
        return Ok(parse_docker_runtime_info("docker", &String::from_utf8_lossy(&bytes)));
    }
    for bin in ["podman", "nerdctl"] {
        if let Ok(bytes) = run_cli(bin, &["version", "--format", "{{json .}}"], 512 * 1024, 10, None).await {
            return Ok(parse_docker_runtime_info(bin, &String::from_utf8_lossy(&bytes)));
        }
        if let Ok(bytes) = run_cli(bin, &["version"], 512 * 1024, 10, None).await {
            return Ok(parse_docker_runtime_info(bin, &String::from_utf8_lossy(&bytes)));
        }
    }
    Err("本机未检测到可用的 docker、podman 或 nerdctl 运行时。".into())
}
