use crate::{kube::run_cli, pty::SessionManager, store::Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;
use tauri::State;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Containers,
    Images,
    Volumes,
    Networks,
}
#[derive(Serialize)]
pub struct Row {
    id: String,
    name: String,
    summary: String,
    detail: String,
    status: String,
}
#[derive(Serialize)]
pub struct Inventory {
    engine: String,
    items: Vec<Row>,
}

pub(crate) fn valid_context(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
fn field<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

pub(crate) fn ssh_context_sid(context: &str) -> Option<&str> {
    let sid = context.strip_prefix("ssh:")?;
    if sid.is_empty() || sid.len() > 128 || sid.chars().any(char::is_control) {
        return None;
    }
    Some(sid)
}

pub(crate) fn build_remote_docker_cmd(args: &[&str], merge_stderr: bool) -> String {
    let mut cmd = String::from("docker");
    for arg in args {
        cmd.push(' ');
        cmd.push_str(&crate::shell_integration::shell_quote(arg));
    }
    if merge_stderr {
        cmd.push_str(" 2>&1");
    }
    cmd
}

pub(crate) fn next_docker_exec_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:x}-{seq}")
}

pub(crate) async fn docker(
    sessions: Option<&SessionManager>,
    context: &str,
    args: &[&str],
    seconds: u64,
) -> Result<Vec<u8>, String> {
    if let Some(sid) = ssh_context_sid(context) {
        let mgr = sessions.ok_or_else(|| "缺少 SSH 会话管理器，无法访问远端 Docker。".to_string())?;
        let cmd = build_remote_docker_cmd(args, false);
        let exec_id = next_docker_exec_id("docker-ssh");
        let res = mgr.exec(sid, &cmd, seconds, &exec_id).await?;
        if res.code != Some(0) {
            return Err(format!("远端 Docker 执行失败：{}", res.output.trim()));
        }
        return Ok(res.output.into_bytes());
    }
    if !valid_context(context) {
        return Err("请选择有效的 Docker context。".into());
    }
    let mut command = vec!["--context", context];
    command.extend(args);
    run_cli("docker", &command, 8 * 1024 * 1024, seconds, None).await
}
async fn engine(sessions: Option<&SessionManager>, context: &str) -> Result<String, String> {
    let data = docker(sessions, context, &["info", "--format", "{{.ID}}"], 12).await?;
    let id = String::from_utf8_lossy(&data).trim().to_owned();
    if id.is_empty() || id.len() > 256 {
        return Err("无法识别 Docker 引擎。".into());
    }
    Ok(id)
}
pub(crate) async fn require_engine(sessions: Option<&SessionManager>, context: &str, expected: &str) -> Result<(), String> {
    if engine(sessions, context).await? != expected {
        return Err("Docker 引擎已变化，请重新读取资源。".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn docker_contexts() -> Result<Vec<String>, String> {
    let bytes = run_cli(
        "docker",
        &["context", "ls", "--format", "{{.Current}}\t{{.Name}}"],
        1024 * 1024,
        12,
        None,
    )
    .await?;
    let mut current = Vec::new();
    let mut others = Vec::new();
    for line in String::from_utf8_lossy(&bytes).lines() {
        let mut parts = line.splitn(2, '\t');
        let is_cur = parts.next().unwrap_or("") == "true";
        let name = parts.next().unwrap_or(line).trim();
        if !valid_context(name) { continue; }
        if is_cur { current.push(name.to_owned()); } else { others.push(name.to_owned()); }
    }
    current.extend(others);
    Ok(current)
}
async fn inventory(sessions: Option<&SessionManager>, context: &str, kind: Kind) -> Result<Inventory, String> {
    let current = engine(sessions, context).await?;
    let args: &[&str] = match kind {
        Kind::Containers => &["container", "ls", "--all", "--no-trunc"],
        Kind::Images => &["image", "ls", "--all", "--no-trunc"],
        Kind::Volumes => &["volume", "ls"],
        Kind::Networks => &["network", "ls", "--no-trunc"],
    };
    let mut args = args.to_vec();
    args.extend(["--format", "{{json .}}"]);
    let data = docker(sessions, context, &args, 20).await?;
    require_engine(sessions, context, &current).await?;
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in String::from_utf8_lossy(&data)
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        let v: Value = serde_json::from_str(line).map_err(|_| "Docker 返回了无效的资源列表。")?;
        let (id, name, summary, detail, status): (String, String, String, String, String) =
            match kind {
                Kind::Containers => (
                    field(&v, "ID").into(),
                    field(&v, "Names").into(),
                    field(&v, "Image").into(),
                    field(&v, "Ports").into(),
                    field(&v, "State").into(),
                ),
                Kind::Images => (
                    field(&v, "ID").into(),
                    format!("{}:{}", field(&v, "Repository"), field(&v, "Tag")),
                    field(&v, "Size").into(),
                    field(&v, "CreatedSince").into(),
                    String::new(),
                ),
                Kind::Volumes => (
                    field(&v, "Name").into(),
                    field(&v, "Name").into(),
                    field(&v, "Driver").into(),
                    field(&v, "Scope").into(),
                    String::new(),
                ),
                Kind::Networks => (
                    field(&v, "ID").into(),
                    field(&v, "Name").into(),
                    field(&v, "Driver").into(),
                    field(&v, "Scope").into(),
                    String::new(),
                ),
            };
        if seen.insert((id.clone(), name.clone())) && !id.is_empty() {
            items.push(Row {
                id,
                name,
                summary,
                detail,
                status,
            });
        }
    }
    Ok(Inventory {
        engine: current,
        items,
    })
}

#[tauri::command]
pub async fn docker_inventory(
    context: String,
    kind: Kind,
    sessions: State<'_, SessionManager>,
) -> Result<Inventory, String> {
    inventory(Some(&sessions), &context, kind).await
}
fn id_valid(id: &str, kind: Kind) -> bool {
    match kind {
        Kind::Containers | Kind::Networks => {
            id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
        }
        Kind::Images => id
            .strip_prefix("sha256:")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
        Kind::Volumes => valid_context(id),
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Start,
    Stop,
    Restart,
    Remove,
}
#[tauri::command]
pub async fn docker_action(
    context: String,
    expected: String,
    kind: Kind,
    id: String,
    action: Action,
    store: State<'_, Mutex<Store>>,
    sessions: State<'_, SessionManager>,
) -> Result<(), String> {
    if !id_valid(&id, kind) {
        return Err("请选择有效的 Docker 资源。".into());
    }
    let (target, op) = match (kind, action) {
        (Kind::Containers, Action::Start) => ("container", "start"),
        (Kind::Containers, Action::Stop) => ("container", "stop"),
        (Kind::Containers, Action::Restart) => ("container", "restart"),
        (Kind::Containers, Action::Remove) => ("container", "rm"),
        (Kind::Images, Action::Remove) => ("image", "rm"),
        (Kind::Volumes, Action::Remove) => ("volume", "rm"),
        (Kind::Networks, Action::Remove) => ("network", "rm"),
        _ => return Err("当前资源不支持此操作。".into()),
    };
    require_engine(Some(&sessions), &context, &expected).await?;
    let result = docker(Some(&sessions), &context, &[target, op, "--", &id], 45).await;
    crate::ops_activity::record(
        &store,
        "Docker",
        op,
        &format!("{context}/{target}/{id}"),
        result.is_ok(),
    );
    result.map(|_| ())
}

#[tauri::command]
pub async fn docker_prune(
    store: State<'_, Mutex<Store>>,
    sessions: State<'_, SessionManager>,
    context: String,
    expected: String,
    kind: Kind,
) -> Result<String, String> {
    require_engine(Some(&sessions), &context, &expected).await?;
    let args: &[&str] = match kind {
        Kind::Containers => &["container", "prune", "-f"],
        Kind::Images => &["image", "prune", "-f"],
        Kind::Volumes => &["volume", "prune", "-f"],
        Kind::Networks => &["network", "prune", "-f"],
    };
    let output = String::from_utf8_lossy(&docker(Some(&sessions), &context, args, 60).await?)
        .trim()
        .to_owned();
    let label = format!("docker --context {context} {}", args.join(" "));
    if let Ok(s) = store.lock() {
        let _ = s.audit_add(0, &label, "cautious", "Docker 清理", "executed");
    }
    Ok(if output.is_empty() { "已完成清理，无可回收资源。".into() } else { output })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskUsageRow {
    pub resource_type: String,
    pub total_count: String,
    pub active: String,
    pub size: String,
    pub reclaimable: String,
}

#[tauri::command]
pub async fn docker_disk_usage(
    context: String,
    sessions: State<'_, SessionManager>,
) -> Result<Vec<DiskUsageRow>, String> {
    let data = docker(Some(&sessions), &context, &["system", "df", "--format", "{{json .}}"], 20).await?;
    let mut rows = Vec::new();
    for line in String::from_utf8_lossy(&data).lines().filter(|l| !l.trim().is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue; };
        rows.push(DiskUsageRow {
            resource_type: field(&v, "Type").into(),
            total_count: field(&v, "TotalCount").into(),
            active: field(&v, "Active").into(),
            size: field(&v, "Size").into(),
            reclaimable: field(&v, "Reclaimable").into(),
        });
    }
    Ok(rows)
}

#[tauri::command]
pub async fn docker_builder_prune(
    store: State<'_, Mutex<Store>>,
    sessions: State<'_, SessionManager>,
    context: String,
    expected: String,
) -> Result<String, String> {
    require_engine(Some(&sessions), &context, &expected).await?;
    let output = String::from_utf8_lossy(&docker(Some(&sessions), &context, &["builder", "prune", "-f"], 90).await?)
        .trim()
        .to_owned();
    let label = format!("docker --context {context} builder prune -f");
    if let Ok(s) = store.lock() {
        let _ = s.audit_add(0, &label, "cautious", "Docker 构建缓存清理", "executed");
    }
    Ok(if output.is_empty() { "构建缓存已清理。".into() } else { output })
}

#[tauri::command]
pub async fn docker_logs(
    context: String,
    expected: String,
    id: String,
    sessions: State<'_, SessionManager>,
) -> Result<String, String> {
    if !id_valid(&id, Kind::Containers) {
        return Err("请选择容器。".into());
    }
    require_engine(Some(&sessions), &context, &expected).await?;
    if let Some(sid) = ssh_context_sid(&context) {
        let cmd = build_remote_docker_cmd(&["container", "logs", "--timestamps", "--tail=300", "--", &id], true);
        let exec_id = next_docker_exec_id("docker-logs");
        let res = sessions.exec(sid, &cmd, 15, &exec_id).await?;
        if res.code != Some(0) {
            return Err(format!("读取远端容器日志失败：{}", res.output.trim()));
        }
        return Ok(res.output.chars().take(256 * 1024).collect());
    }
    let bytes = crate::kube::run_cli_output(
        "docker",
        &[
            "--context",
            &context,
            "container",
            "logs",
            "--timestamps",
            "--tail=300",
            "--",
            &id,
        ],
        1024 * 1024,
        15,
        None,
        None,
        true,
    )
    .await?;
    Ok(String::from_utf8_lossy(&bytes)
        .chars()
        .take(256 * 1024)
        .collect())
}

#[tauri::command]
pub async fn docker_shell(
    context: String,
    expected: String,
    id: String,
    sid: String,
    app: tauri::AppHandle,
    sessions: State<'_, SessionManager>,
) -> Result<(), String> {
    if ssh_context_sid(&context).is_some() {
        return Err("远端 SSH Docker 容器请在对应 SSH 终端中执行 docker exec -it，或点击「问 AI」排查。".into());
    }
    if !id_valid(&id, Kind::Containers)
        || !sid.starts_with("docker-")
        || sid.len() > 64
        || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err("请选择有效的容器。".into());
    }
    require_engine(Some(&sessions), &context, &expected).await?;
    let mut cmd = portable_pty::CommandBuilder::new("docker");
    #[cfg(target_os = "macos")]
    cmd.env("PATH", crate::kube::cli_path()?);
    cmd.env("TERM", "xterm-256color");
    cmd.args([
        "--context",
        &context,
        "container",
        "exec",
        "-it",
        &id,
        "/bin/sh",
    ]);
    sessions.open_pty_command(&app, &sid, cmd, true, None, None)
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContainerStats {
    pub cpu_perc: String,
    pub mem_usage: String,
    pub mem_perc: String,
    pub net_io: String,
    pub block_io: String,
    pub pids: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContainerInspect {
    pub id: String,
    pub name: String,
    pub image: String,
    pub created: String,
    pub state: String,
    pub health: String,
    pub restart_policy: String,
    pub restart_count: i64,
    pub platform: String,
    pub ip_addresses: Vec<[String; 2]>,
    pub ports: Vec<String>,
    pub mounts: Vec<[String; 3]>,
    pub env: Vec<[String; 2]>,
}

pub fn parse_docker_stats(raw: &str) -> Result<ContainerStats, String> {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .ok_or_else(|| "容器暂无运行统计数据。".to_string())?;
    let v: Value = serde_json::from_str(line).map_err(|_| "无法解析 Docker stats 输出。".to_string())?;
    Ok(ContainerStats {
        cpu_perc: field(&v, "CPUPerc").into(),
        mem_usage: field(&v, "MemUsage").into(),
        mem_perc: field(&v, "MemPerc").into(),
        net_io: field(&v, "NetIO").into(),
        block_io: field(&v, "BlockIO").into(),
        pids: field(&v, "PIDs").into(),
    })
}

pub fn parse_docker_inspect(raw: &str) -> Result<ContainerInspect, String> {
    let parsed: Value = serde_json::from_str(raw).map_err(|_| "无法解析 Docker inspect 输出。".to_string())?;
    let v = parsed
        .as_array()
        .and_then(|arr| arr.first())
        .unwrap_or(&parsed);
    let id = v["Id"].as_str().unwrap_or_default().to_string();
    if id.is_empty() {
        return Err("Docker inspect 未返回容器数据。".into());
    }
    let name = v["Name"].as_str().unwrap_or_default().trim_start_matches('/').to_string();
    let image = v["Config"]["Image"].as_str().unwrap_or_default().to_string();
    let created = v["Created"].as_str().unwrap_or_default().to_string();
    let state = v["State"]["Status"].as_str().unwrap_or_default().to_string();
    let health = v["State"]["Health"]["Status"].as_str().unwrap_or("none").to_string();
    let restart_policy = v["HostConfig"]["RestartPolicy"]["Name"].as_str().unwrap_or("no").to_string();
    let restart_count = v["RestartCount"].as_i64().unwrap_or(0);
    let platform = v["Platform"].as_str().unwrap_or_default().to_string();

    let mut ip_addresses = Vec::new();
    if let Some(nets) = v["NetworkSettings"]["Networks"].as_object() {
        for (net_name, net_val) in nets {
            let ip = net_val["IPAddress"].as_str().unwrap_or_default();
            if !ip.is_empty() {
                ip_addresses.push([net_name.clone(), ip.to_string()]);
            }
        }
    }

    let mut ports = Vec::new();
    if let Some(port_map) = v["NetworkSettings"]["Ports"].as_object() {
        for (container_port, bindings) in port_map {
            if let Some(arr) = bindings.as_array() {
                for b in arr {
                    let host_ip = b["HostIp"].as_str().unwrap_or("0.0.0.0");
                    let host_port = b["HostPort"].as_str().unwrap_or_default();
                    if !host_port.is_empty() {
                        ports.push(format!("{host_ip}:{host_port} -> {container_port}"));
                    }
                }
            } else {
                ports.push(container_port.clone());
            }
        }
    }

    let mut mounts = Vec::new();
    if let Some(arr) = v["Mounts"].as_array() {
        for m in arr {
            mounts.push([
                m["Type"].as_str().unwrap_or_default().to_string(),
                m["Source"].as_str().unwrap_or_default().to_string(),
                m["Destination"].as_str().unwrap_or_default().to_string(),
            ]);
        }
    }

    let mut env = Vec::new();
    if let Some(arr) = v["Config"]["Env"].as_array() {
        for item in arr {
            if let Some(s) = item.as_str() {
                if let Some((k, val)) = s.split_once('=') {
                    env.push([k.to_string(), val.to_string()]);
                } else {
                    env.push([s.to_string(), String::new()]);
                }
            }
        }
    }

    Ok(ContainerInspect {
        id,
        name,
        image,
        created,
        state,
        health,
        restart_policy,
        restart_count,
        platform,
        ip_addresses,
        ports,
        mounts,
        env,
    })
}

#[tauri::command]
pub async fn docker_stats(
    context: String,
    expected: String,
    id: String,
    sessions: State<'_, SessionManager>,
) -> Result<ContainerStats, String> {
    if !id_valid(&id, Kind::Containers) {
        return Err("请选择有效的容器。".into());
    }
    require_engine(Some(&sessions), &context, &expected).await?;
    let bytes = docker(
        Some(&sessions),
        &context,
        &["stats", "--no-stream", "--format", "{{json .}}", &id],
        15,
    )
    .await?;
    parse_docker_stats(&String::from_utf8_lossy(&bytes))
}

#[tauri::command]
pub async fn docker_inspect(
    context: String,
    expected: String,
    id: String,
    sessions: State<'_, SessionManager>,
) -> Result<ContainerInspect, String> {
    if !id_valid(&id, Kind::Containers) {
        return Err("请选择有效的容器。".into());
    }
    require_engine(Some(&sessions), &context, &expected).await?;
    let bytes = docker(Some(&sessions), &context, &["container", "inspect", &id], 15).await?;
    parse_docker_inspect(&String::from_utf8_lossy(&bytes))
}

pub fn validate_docker_path(path: &str) -> Result<String, String> {
    let trimmed = path.trim();
    if trimmed.is_empty()
        || trimmed.len() > 1024
        || trimmed.starts_with('-')
        || trimmed.chars().any(char::is_control)
        || trimmed.split('/').any(|seg| seg == "..")
    {
        return Err("请输入合法的容器内绝对路径（不可包含 .. 或控制字符）。".into());
    }
    Ok(trimmed.to_string())
}

pub fn validate_image_ref(image: &str) -> Result<String, String> {
    let trimmed = image.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.starts_with('-')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("请输入有效的镜像名称（如 nginx:alpine）。".into());
    }
    Ok(trimmed.to_string())
}

#[tauri::command]
pub async fn docker_copy_from(
    context: String,
    expected: String,
    id: String,
    container_path: String,
) -> Result<Option<String>, String> {
    if ssh_context_sid(&context).is_some() {
        return Err("远端 SSH Docker 容器暂不支持直接 docker cp，请通过 SFTP 文件面板传输。".into());
    }
    if !id_valid(&id, Kind::Containers) {
        return Err("请选择有效的容器。".into());
    }
    let remote = validate_docker_path(&container_path)?;
    require_engine(None, &context, &expected).await?;
    let suggested = std::path::Path::new(&remote)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("container-file")
        .to_string();
    let Some(dest) = tokio::task::spawn_blocking(move || {
        rfd::FileDialog::new().set_file_name(&suggested).save_file()
    })
    .await
    .map_err(|_| "打开保存对话框失败。".to_string())?
    else {
        return Ok(None);
    };
    let dest_str = dest.to_string_lossy().to_string();
    let src_spec = format!("{id}:{remote}");
    docker(None, &context, &["cp", &src_spec, &dest_str], 120).await?;
    Ok(Some(dest_str))
}

#[tauri::command]
pub async fn docker_copy_to(
    context: String,
    expected: String,
    id: String,
    container_path: String,
) -> Result<Option<String>, String> {
    if ssh_context_sid(&context).is_some() {
        return Err("远端 SSH Docker 容器暂不支持直接 docker cp，请通过 SFTP 文件面板传输。".into());
    }
    if !id_valid(&id, Kind::Containers) {
        return Err("请选择有效的容器。".into());
    }
    let remote = validate_docker_path(&container_path)?;
    require_engine(None, &context, &expected).await?;
    let Some(src) = tokio::task::spawn_blocking(|| rfd::FileDialog::new().pick_file())
        .await
        .map_err(|_| "打开文件选择框失败。".to_string())?
    else {
        return Ok(None);
    };
    let src_str = src.to_string_lossy().to_string();
    let dst_spec = format!("{id}:{remote}");
    docker(None, &context, &["cp", &src_str, &dst_spec], 120).await?;
    Ok(Some(
        src.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&src_str)
            .to_string(),
    ))
}

#[tauri::command]
pub async fn docker_pull(
    context: String,
    expected: String,
    image: String,
    sessions: State<'_, SessionManager>,
) -> Result<String, String> {
    let img = validate_image_ref(&image)?;
    require_engine(Some(&sessions), &context, &expected).await?;
    let bytes = docker(Some(&sessions), &context, &["pull", &img], 180).await?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_string())
}
