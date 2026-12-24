use crate::kube::{
    aks, cli_command, context_name, launch_error, streams::Streams, url_encode, CliChild, PodRef,
    Scope,
};
use serde::{Deserialize, Serialize};
use std::{process::Stdio, time::Duration};
use tauri::State;
use tokio::time::timeout;

pub(super) fn tool_id(id: &str) -> bool {
    id.starts_with("kube-")
        && id.len() <= 64
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalMode {
    Shell,
    Attach,
}

pub(in crate::kube) fn terminal_id(owner: &str, sid: &str) -> bool {
    let valid = if owner == "main" { sid.strip_prefix("kube-shell-") }
        else { crate::kube::windows::window_token(owner).and_then(|token| sid.strip_prefix(&format!("kube-shell-{token}-"))) };
    valid.is_some_and(|value| value.len() == 36 && value.bytes().enumerate().all(|(index, byte)| {
        if [8, 13, 18, 23].contains(&index) { byte == b'-' } else { byte.is_ascii_hexdigit() }
    }))
}

pub fn validate_exec_shell(shell: Option<&str>) -> Result<String, String> {
    let Some(raw) = shell.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok("/bin/sh".into());
    };
    const ALLOWED: &[&str] = &[
        "/bin/sh",
        "/bin/bash",
        "/bin/ash",
        "/bin/zsh",
        "/bin/dash",
        "/bin/fish",
        "/usr/bin/sh",
        "/usr/bin/bash",
        "/usr/bin/ash",
        "/usr/bin/zsh",
        "/usr/bin/fish",
        "sh",
        "bash",
        "ash",
        "zsh",
        "dash",
        "fish",
    ];
    if ALLOWED.contains(&raw) {
        Ok(raw.to_owned())
    } else {
        Err("不支持的容器 Shell 路径（仅允许 /bin/sh、/bin/bash、/bin/ash、/bin/zsh 等标准 Shell）。".into())
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_shell<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    scope: Scope,
    target: PodRef,
    container: String,
    sid: String,
    mode: Option<TerminalMode>,
    shell: Option<String>,
    profiles: State<'_, aks::Profiles>,
    sessions: State<'_, crate::pty::SessionManager>,
) -> Result<(), String> {
    use tauri::Manager;
    let label = window.label();
    if !terminal_id(label, &sid) {
        return Err("终端标识与当前窗口不匹配。".into());
    }
    open_kube_shell_with_exec(
        scope,
        target,
        container,
        sid,
        mode,
        shell,
        window.app_handle().clone(),
        profiles,
        sessions,
        Some(label),
    )
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_pod_shell_open<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    scope: Scope,
    target: PodRef,
    container: String,
    sid: String,
    mode: Option<TerminalMode>,
    shell: Option<String>,
    profiles: State<'_, aks::Profiles>,
    sessions: State<'_, crate::pty::SessionManager>,
) -> Result<(), String> {
    kube_shell(window, scope, target, container, sid, mode, shell, profiles, sessions).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn open_kube_shell_with_exec<R: tauri::Runtime>(
    scope: Scope,
    target: PodRef,
    container: String,
    sid: String,
    mode: Option<TerminalMode>,
    shell: Option<String>,
    app: tauri::AppHandle<R>,
    profiles: State<'_, aks::Profiles>,
    sessions: State<'_, crate::pty::SessionManager>,
    owner: Option<&str>,
) -> Result<(), String> {
    if !tool_id(&sid) || !context_name(&scope.context) {
        return Err("终端或集群标识无效。".into());
    }
    let validated_shell = validate_exec_shell(shell.as_deref())?;
    let scope = scope.bind(&profiles)?;
    let startup = sessions.kube_terminal_startups.register(sid.clone(), 32, "正在连接的 Kubernetes 终端已达到上限。")?;
    let (config_fingerprint, pod) = tokio::select! {
        biased;
        _ = startup.cancel.cancelled() => return Err("终端连接已取消。".into()),
        result = async { Ok::<_, String>((scope.tool_config().await?, target.current_raw(&scope).await?)) } => result?,
    };
    let running = crate::kube::pod(&pod)?
        .containers
        .into_iter()
        .find(|item| item.name == container && item.state == "running")
        .ok_or("所选容器已不存在或尚未运行。")?;
    let attach = matches!(mode, Some(TerminalMode::Attach));
    scope.verify_tool_config(config_fingerprint)?;
    scope.verify_source(&profiles)?;

    // Native kube-rs WebSocket exec/attach pilot (K8s >= 1.30), with transparent kubectl PTY fallback.
    if crate::kube::client_pool::is_auto_mode() {
        let ws_connect = async {
            let client = crate::kube::client_pool::streaming_client_for_ws(
                &scope,
                scope.config_os(),
                config_fingerprint,
            )
            .await?;
            let api: kube_client::Api<k8s_openapi::api::core::v1::Pod> =
                kube_client::Api::namespaced(client, &scope.namespace);
            let params = if attach {
                let tty = running.stdin && running.tty;
                kube_client::api::AttachParams {
                    container: Some(container.clone()),
                    stdin: running.stdin,
                    stdout: true,
                    stderr: !tty,
                    tty,
                    ..kube_client::api::AttachParams::default()
                }
            } else {
                kube_client::api::AttachParams::interactive_tty().container(container.clone())
            };
            let fut = async {
                if attach {
                    api.attach(&target.name, &params).await
                } else {
                    api.exec(&target.name, [validated_shell.as_str()], &params).await
                }
            };
            match timeout(Duration::from_secs(10), fut).await {
                Ok(Ok(proc)) => Ok(proc),
                Ok(Err(err)) => {
                    if matches!(
                        err,
                        kube_client::Error::Auth(_)
                            | kube_client::Error::HyperError(_)
                            | kube_client::Error::Service(_)
                    ) || matches!(&err, kube_client::Error::Api(api_err) if api_err.code == 401)
                    {
                        crate::kube::client_pool::evict_scope(&scope, config_fingerprint);
                    }
                    Err(format!("kube-rs WebSocket 终端升级失败：{err}"))
                }
                Err(_) => {
                    crate::kube::client_pool::evict_scope(&scope, config_fingerprint);
                    Err("kube-rs WebSocket 终端连接超时。".into())
                }
            }
        };
        let ws_result = tokio::select! {
            biased;
            _ = startup.cancel.cancelled() => return Err("终端连接已取消。".into()),
            res = ws_connect => res,
        };
        match ws_result {
            Ok(attached) => {
                crate::kube::client_pool::record_native_request();
                if let Err(err) = scope.verify_source(&profiles) {
                    attached.abort();
                    return Err(err);
                }
                let terminal = owner.map(|owner| crate::pty::WindowTerminalStart {
                    owner,
                    target: Some(crate::pty::KubeTerminalTarget {
                        scope,
                        pod: target,
                        container,
                        tool: if attach { "attach" } else { "shell" },
                        node_shell: None,
                    }),
                    completion: None,
                });
                sessions.open_kube_ws(
                    &app,
                    &sid,
                    attached,
                    None,
                    terminal,
                )?;
                if startup.cancel.is_cancelled() {
                    sessions.close(&sid).await?;
                    return Err("终端连接已取消。".into());
                }
                return Ok(());
            }
            Err(_) => {
                if startup.cancel.is_cancelled() {
                    return Err("终端连接已取消。".into());
                }
                crate::kube::client_pool::record_cli_fallback();
            }
        }
    }

    let snapshot = scope.snapshot_config(config_fingerprint)?;
    let config = scope.command_config(&snapshot);
    let mut cmd = portable_pty::CommandBuilder::new("kubectl");
    #[cfg(target_os = "macos")]
    cmd.env("PATH", crate::kube::cli_path()?);
    cmd.env("TERM", "xterm-256color");
    if let Some(config) = config {
        cmd.env("KUBECONFIG", config);
    }
    cmd.args([
        format!("--context={}", scope.context),
        format!("--namespace={}", scope.namespace),
        if attach {
            "attach".into()
        } else {
            "exec".into()
        },
        format!("pod/{}", target.name),
        format!("--container={container}"),
    ]);
    if attach {
        if running.stdin {
            cmd.arg("-i");
        }
        if running.stdin && running.tty {
            cmd.arg("-t");
        }
    } else {
        cmd.args(["-it", "--", &validated_shell]);
    }
    scope.verify_source(&profiles)?;
    let terminal = owner.map(|owner| crate::pty::WindowTerminalStart {
        owner, target: Some(crate::pty::KubeTerminalTarget {
            scope, pod: target, container, tool: if attach { "attach" } else { "shell" }, node_shell: None,
        }), completion: None,
    });
    sessions.open_pty_command(&app, &sid, cmd, true, snapshot.map(|snapshot| snapshot.directory), terminal)?;
    if startup.cancel.is_cancelled() {
        sessions.close(&sid).await?;
        return Err("终端连接已取消。".into());
    }
    Ok(())
}

pub(super) fn validate_debug_request(
    image: &str,
    target_container: Option<&str>,
    profile: Option<&str>,
    pod: &crate::kube::Pod,
) -> Result<(String, Option<String>, Option<String>), String> {
    let image = image.trim();
    if image.is_empty() || image.len() > 256 || image.starts_with('-') || image.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("请输入合法的调试容器镜像名称。".into());
    }
    if pod.phase != "Running" {
        return Err("仅支持对运行中的 Pod 注入临时调试容器。".into());
    }
    let target_container = match target_container.map(str::trim).filter(|v| !v.is_empty()) {
        Some(name) => {
            if !pod.containers.iter().any(|item| item.name == name) {
                return Err(format!("目标容器 {name} 不在当前 Pod 中。"));
            }
            Some(name.to_owned())
        }
        None => None,
    };
    let profile = match profile.map(str::trim).filter(|v| !v.is_empty()) {
        Some(value) => {
            if !matches!(value, "general" | "baseline" | "netadmin" | "restricted" | "sysadmin") {
                return Err("不支持的调试安全策略。".into());
            }
            Some(value.to_owned())
        }
        None => None,
    };
    Ok((image.to_owned(), target_container, profile))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_debug_pod<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    scope: Scope,
    target: PodRef,
    image: String,
    sid: String,
    target_container: Option<String>,
    profile: Option<String>,
    profiles: State<'_, aks::Profiles>,
    sessions: State<'_, crate::pty::SessionManager>,
) -> Result<(), String> {
    use tauri::Manager;
    let label = window.label();
    if !terminal_id(label, &sid) {
        return Err("终端标识与当前窗口不匹配。".into());
    }
    if !tool_id(&sid) || !context_name(&scope.context) {
        return Err("终端或集群标识无效。".into());
    }
    let scope = scope.bind(&profiles)?;
    let startup = sessions.kube_terminal_startups.register(sid.clone(), 32, "正在连接的 Kubernetes 终端已达到上限。")?;
    let (config_fingerprint, raw_pod) = tokio::select! {
        biased;
        _ = startup.cancel.cancelled() => return Err("终端连接已取消。".into()),
        result = async { Ok::<_, String>((scope.tool_config().await?, target.current_raw(&scope).await?)) } => result?,
    };
    let pod = crate::kube::pod(&raw_pod)?;
    let (image, target_container, profile) = validate_debug_request(
        &image,
        target_container.as_deref(),
        profile.as_deref(),
        &pod,
    )?;
    let snapshot = scope.snapshot_config(config_fingerprint)?;
    let config = scope.command_config(&snapshot);
    let mut cmd = portable_pty::CommandBuilder::new("kubectl");
    #[cfg(target_os = "macos")]
    cmd.env("PATH", crate::kube::cli_path()?);
    cmd.env("TERM", "xterm-256color");
    if let Some(config) = config {
        cmd.env("KUBECONFIG", config);
    }
    cmd.args([
        format!("--context={}", scope.context),
        format!("--namespace={}", scope.namespace),
        "debug".into(),
        "-it".into(),
        format!("pod/{}", target.name),
        format!("--image={image}"),
    ]);
    if let Some(container) = &target_container {
        cmd.arg(format!("--target={container}"));
    }
    if let Some(profile) = &profile {
        cmd.arg(format!("--profile={profile}"));
    }
    scope.verify_source(&profiles)?;
    let terminal = Some(crate::pty::WindowTerminalStart {
        owner: label,
        target: Some(crate::pty::KubeTerminalTarget {
            scope,
            pod: target,
            container: target_container.unwrap_or_else(|| "debug".into()),
            tool: "shell",
            node_shell: None,
        }),
        completion: None,
    });
    sessions.open_pty_command(window.app_handle(), &sid, cmd, true, snapshot.map(|snapshot| snapshot.directory), terminal)?;
    if startup.cancel.is_cancelled() {
        sessions.close(&sid).await?;
        return Err("终端连接已取消。".into());
    }
    Ok(())
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PodCopyResult {
    saved_path: String,
    bytes: u64,
}

pub(super) fn validate_pod_copy_path(raw: &str) -> Result<(String, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.starts_with('/') || trimmed.ends_with('/') {
        return Err("请输入容器内的完整文件绝对路径（例如 /var/log/app.log）。".into());
    }
    if trimmed.len() > 1024 || trimmed.chars().any(|c| c.is_control() || c == '\0') {
        return Err("容器文件路径包含非法字符或过长。".into());
    }
    if trimmed.split('/').any(|seg| seg == "..") {
        return Err("容器文件路径不允许包含 .. 上级目录跳转。".into());
    }
    let basename = trimmed.rsplit('/').next().unwrap_or("file").to_owned();
    if basename.is_empty() || basename == "." {
        return Err("无法解析目标文件名。".into());
    }
    Ok((trimmed.to_owned(), basename))
}

#[tauri::command]
pub async fn kube_copy_from_pod(
    scope: Scope,
    target: PodRef,
    container: String,
    remote_path: String,
    profiles: State<'_, aks::Profiles>,
) -> Result<Option<PodCopyResult>, String> {
    if !context_name(&scope.context) {
        return Err("集群标识无效。".into());
    }
    let (clean_path, basename) = validate_pod_copy_path(&remote_path)?;
    let scope = scope.bind(&profiles)?;
    let (config_fingerprint, raw_pod) = (scope.tool_config().await?, target.current_raw(&scope).await?);
    let pod = crate::kube::pod(&raw_pod)?;
    if !pod.containers.iter().any(|item| item.name == container && item.state == "running") {
        return Err("所选容器已不存在或尚未运行，无法拷贝文件。".into());
    }
    let Some(handle) = rfd::AsyncFileDialog::new().set_file_name(&basename).save_file().await else {
        return Ok(None);
    };
    let dest = handle.path().to_path_buf();
    let snapshot = scope.snapshot_config(config_fingerprint)?;
    let config = scope.command_config(&snapshot);
    let mut cmd = cli_command("kubectl", config)?;
    cmd.kill_on_drop(true);
    cmd.args([
        format!("--context={}", scope.context),
        format!("--namespace={}", scope.namespace),
        "cp".into(),
        "-c".into(),
        container,
        format!("{}/{}:{}", scope.namespace, target.name, clean_path),
        dest.to_string_lossy().into_owned(),
    ]);
    let output = tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .map_err(|_| "容器文件下载超时（60s）。".to_string())?
        .map_err(|err| format!("无法启动 kubectl cp：{err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() { "kubectl cp 执行失败。".into() } else { stderr });
    }
    let bytes = tokio::fs::metadata(&dest).await.map(|m| m.len()).unwrap_or(0);
    Ok(Some(PodCopyResult {
        saved_path: dest.to_string_lossy().into_owned(),
        bytes,
    }))
}

#[tauri::command]
pub async fn kube_copy_to_pod(
    scope: Scope,
    target: PodRef,
    container: String,
    remote_path: String,
    profiles: State<'_, aks::Profiles>,
) -> Result<Option<PodCopyResult>, String> {
    if !context_name(&scope.context) {
        return Err("集群标识无效。".into());
    }
    let (clean_path, _) = validate_pod_copy_path(&remote_path)?;
    let scope = scope.bind(&profiles)?;
    let (config_fingerprint, raw_pod) = (scope.tool_config().await?, target.current_raw(&scope).await?);
    let pod = crate::kube::pod(&raw_pod)?;
    if !pod.containers.iter().any(|item| item.name == container && item.state == "running") {
        return Err("所选容器已不存在或尚未运行，无法上传文件。".into());
    }
    let Some(handle) = rfd::AsyncFileDialog::new().pick_file().await else {
        return Ok(None);
    };
    let src = handle.path().to_path_buf();
    let bytes = tokio::fs::metadata(&src).await.map(|m| m.len()).unwrap_or(0);
    let snapshot = scope.snapshot_config(config_fingerprint)?;
    let config = scope.command_config(&snapshot);
    let mut cmd = cli_command("kubectl", config)?;
    cmd.kill_on_drop(true);
    cmd.args([
        format!("--context={}", scope.context),
        format!("--namespace={}", scope.namespace),
        "cp".into(),
        "-c".into(),
        container,
        src.to_string_lossy().into_owned(),
        format!("{}/{}:{}", scope.namespace, target.name, clean_path),
    ]);
    let output = tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .map_err(|_| "容器文件上传超时（60s）。".to_string())?
        .map_err(|err| format!("无法启动 kubectl cp：{err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() { "kubectl cp 上传失败。".into() } else { stderr });
    }
    Ok(Some(PodCopyResult {
        saved_path: clean_path,
        bytes,
    }))
}

#[derive(Clone, Default)]
pub struct LogStreams(pub(super) Streams);

impl LogStreams {
    pub(crate) fn stop_window(&self, prefix: &str) {
        self.0.stop_window(prefix);
    }

    pub(crate) async fn shutdown(&self) {
        self.0.shutdown().await;
    }
}

#[derive(Serialize)]
pub struct LogChunk {
    data: Option<String>,
    ended: bool,
    error: Option<String>,
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn kube_follow_logs(
    id: String,
    scope: Scope,
    target: PodRef,
    container: String,
    since: Option<String>,
    expected_cluster_uid: Option<String>,
    events: tauri::ipc::Channel<LogChunk>,
    profiles: State<'_, aks::Profiles>,
    streams: State<'_, LogStreams>,
) -> Result<(), String> {
    use base64::Engine;
    use tokio::io::AsyncReadExt;
    if !tool_id(&id) || !context_name(&scope.context) {
        return Err("日志会话或集群标识无效。".into());
    }
    let window = match since {
        Some(time) => {
            // Keep the boundary second. The client skips the replay using nanosecond timestamps.
            let time = crate::kube::log_time(&time)?
                .to_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            format!("sinceTime={}", url_encode(&time))
        }
        None => "tailLines=100".into(),
    };
    let scope = scope.bind(&profiles)?;
    let stream = streams.0.register(id, 32, "日志会话已存在或达到上限。")?;
    let config_fingerprint = tokio::select! {
        biased;
        _ = stream.cancel.cancelled() => return Ok(()),
        result = async {
            let fingerprint = scope.tool_config().await?;
            scope.verify_log_cluster(expected_cluster_uid.as_deref(), fingerprint).await?;
            let pod = crate::kube::pod(&target.current_raw_at(&scope, fingerprint).await?)?;
            if !pod.containers.iter().any(|item| item.name == container) {
                return Err("所选容器已不存在或尚未运行。".into());
            }
            Ok::<_, String>(fingerprint)
        } => result?,
    };
    let path = scope.path(&format!(
        "pods/{}/log?container={container}&follow=true&{window}&timestamps=true",
        target.name
    ))?;
    scope.verify_source(&profiles)?;
    scope.verify_tool_config(config_fingerprint)?;

    // Hybrid kube-rs fast path for pod log streaming without spawning a persistent kubectl child
    // or materializing temporary kubeconfig snapshots on disk.
    if crate::kube::client_pool::is_auto_mode() {
        let open_res = tokio::select! {
            biased;
            _ = stream.cancel.cancelled() => return Ok(()),
            res = crate::kube::client_pool::open_stream(&scope, scope.config_os(), &path, config_fingerprint) => res,
        };
        match open_res {
            Ok(resp) if resp.status().is_success() => {
                tokio::spawn(async move {
                    use http_body_util::BodyExt;
                    let mut body = resp.into_body();
                    let result = async {
                        let mut verified = false;
                        while let Some(frame_res) = body.frame().await {
                            let frame = frame_res.map_err(|e| format!("unexpected eof: 日志流中断 ({e})"))?;
                            let Some(chunk) = frame.data_ref() else { continue };
                            if chunk.is_empty() {
                                continue;
                            }
                            if !verified {
                                target.current_raw_at(&scope, config_fingerprint).await?;
                                scope.verify_log_cluster(expected_cluster_uid.as_deref(), config_fingerprint).await?;
                                verified = true;
                            }
                            let data = base64::engine::general_purpose::STANDARD.encode(chunk);
                            events
                                .send(LogChunk {
                                    data: Some(data),
                                    ended: false,
                                    error: None,
                                })
                                .map_err(|e| e.to_string())?;
                        }
                        Ok::<_, String>(())
                    };
                    let outcome = tokio::select! {
                        biased;
                        _ = stream.cancel.cancelled() => None,
                        res = result => Some(res),
                    };
                    drop(stream);
                    if let Some(res) = outcome {
                        let _ = events.send(LogChunk {
                            data: None,
                            ended: true,
                            error: res.err(),
                        });
                    }
                });
                return Ok(());
            }
            Ok(resp) => {
                use http_body_util::BodyExt;
                let status = resp.status();
                let mut body = resp.into_body();
                let mut err_buf = Vec::new();
                let collect = timeout(Duration::from_secs(5), async {
                    while let Some(Ok(frame)) = body.frame().await {
                        if let Some(chunk) = frame.data_ref() {
                            let take = (16 * 1024usize).saturating_sub(err_buf.len());
                            err_buf.extend_from_slice(&chunk[..chunk.len().min(take)]);
                            if err_buf.len() >= 16 * 1024 {
                                break;
                            }
                        }
                    }
                });
                tokio::select! {
                    biased;
                    _ = stream.cancel.cancelled() => return Ok(()),
                    _ = collect => {}
                }
                return Err(crate::kube::client_pool::format_api_error(status, &err_buf));
            }
            Err(_) => {
                if stream.cancel.is_cancelled() {
                    return Ok(());
                }
                crate::kube::client_pool::record_cli_fallback();
            }
        }
    }

    if stream.cancel.is_cancelled() {
        return Ok(());
    }
    let snapshot = scope.snapshot_config(config_fingerprint)?;
    let config = scope.command_config(&snapshot);
    let mut command = cli_command("kubectl", config)?;
    let mut process = CliChild::spawn(command.args([
            format!("--context={}", scope.context),
            "get".into(),
            format!("--raw={path}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped()))
        .map_err(|error| launch_error("kubectl", error))?;
    let mut output = process.child.stdout.take().expect("piped stdout");
    let stderr = process.child.stderr.take().expect("piped stderr");
    tokio::spawn(async move {
        let _snapshot = snapshot;
        let mut err = tokio::spawn(crate::kube::read_cap(stderr, 16 * 1024));
        let result = async {
            let mut bytes = [0; 8192];
            let mut verified = false;
            loop {
                let n = output.read(&mut bytes).await.map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                if !verified {
                    // The log endpoint addresses a name, so hold the first chunk until its UID is rechecked.
                    target.current_raw_at(&scope, config_fingerprint).await?;
                    scope.verify_log_cluster(expected_cluster_uid.as_deref(), config_fingerprint).await?;
                    verified = true;
                }
                let data = base64::engine::general_purpose::STANDARD.encode(&bytes[..n]);
                events
                    .send(LogChunk {
                        data: Some(data),
                        ended: false,
                        error: None,
                    })
                    .map_err(|e| e.to_string())?;
            }
            let status = process.child.wait().await.map_err(|e| e.to_string())?;
            if !status.success() {
                // Process exit can arrive before the stderr task has consumed the transport error.
                let message = timeout(Duration::from_secs(1), &mut err).await
                    .ok().and_then(Result::ok).and_then(Result::ok)
                    .filter(|data| !data.is_empty())
                    .map(|data| String::from_utf8_lossy(&data).chars().take(800).collect());
                return Err(message.unwrap_or_else(|| format!("日志流已结束（{status}）。")));
            }
            Ok(())
        };
        let result = tokio::select! {
            biased;
            _ = stream.cancel.cancelled() => None,
            result = result => Some(result),
        };
        let _ = process.kill().await;
        err.abort();
        drop(stream);
        if let Some(result) = result {
            let _ = events.send(LogChunk {
                data: None,
                ended: true,
                error: result.err(),
            });
        }
    });
    Ok(())
}

#[tauri::command]
pub fn kube_stop_logs(id: String, streams: State<'_, LogStreams>) -> Result<(), String> {
    streams.0.stop(&id)
}
