//! Read-only Pod container filesystem browser (`kube_pod_ls` + `kube_pod_read_file`)
//! with sensitive-path guard and secret redaction.

use crate::kube::{aks, context_name, dns_fragment, label, run_cli, Scope};
use crate::redact::redact_sensitive;
use serde::Serialize;
use std::time::Duration;
use tauri::State;
use tokio::io::AsyncReadExt;
use tokio::time::timeout;

const DEFAULT_READ_BYTES: usize = 128 * 1024;
const MAX_READ_BYTES: usize = 256 * 1024;
const MAX_LS_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PodFileEntry {
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub mode: String,
    pub modified: String,
}

pub fn validate_pod_dir_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.starts_with('/') {
        return Err("请输入容器内的绝对路径（例如 / 或 /app）。".into());
    }
    if trimmed.len() > 1024 || trimmed.chars().any(|c| c.is_control() || c == '\0') {
        return Err("容器路径包含非法字符或过长。".into());
    }
    if trimmed.split('/').any(|seg| seg == "..") {
        return Err("容器路径不允许包含 .. 上级目录跳转。".into());
    }
    Ok(trimmed.to_owned())
}

pub fn validate_pod_read_path(raw: &str) -> Result<String, String> {
    let clean = validate_pod_dir_path(raw)?;
    if clean == "/" || clean.ends_with('/') {
        return Err("请选择具体的容器文件路径。".into());
    }
    if crate::agent_policy::is_sensitive_path(&clean) {
        return Err("拒绝读取敏感路径文件（密钥、凭据或系统机密文件）。".into());
    }
    Ok(clean)
}

fn validate_pod_name(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 253 || !trimmed.split('.').all(dns_fragment) {
        return Err("Pod 名称无效。".into());
    }
    Ok(trimmed)
}

fn validate_optional_container(container: Option<&str>) -> Result<Option<String>, String> {
    match container.map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) if label(c) => Ok(Some(c.to_owned())),
        Some(_) => Err("容器名称无效。".into()),
        None => Ok(None),
    }
}

fn is_iso_date(tok: &str) -> bool {
    let b = tok.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn split_token_offsets(line: &str) -> Vec<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        out.push((start, i));
    }
    out
}

pub fn parse_ls_la(output: &str) -> Vec<PodFileEntry> {
    let mut entries = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with("total ") {
            continue;
        }
        let tokens = split_token_offsets(line);
        if tokens.len() < 7 {
            continue;
        }
        let mode = &line[tokens[0].0..tokens[0].1];
        let Some(first_char) = mode.chars().next() else {
            continue;
        };
        let kind = match first_char {
            'd' => "dir",
            'l' => "symlink",
            '-' => "file",
            'c' | 'b' | 'p' | 's' => "other",
            _ => continue,
        };

        // Handle device nodes (`major, minor` occupy two columns instead of one `size`).
        let mut idx = 4;
        let size = if tokens.get(idx).is_some_and(|&(s, e)| line[s..e].ends_with(',')) {
            idx += 2;
            0
        } else {
            let tok = &line[tokens[idx].0..tokens[idx].1];
            idx += 1;
            tok.parse::<u64>().unwrap_or(0)
        };
        if tokens.len() <= idx + 2 {
            continue;
        }

        let date_tok = &line[tokens[idx].0..tokens[idx].1];
        let (modified, name_tok_idx) = if is_iso_date(date_tok) {
            // GNU `--full-time`: `YYYY-MM-DD HH:MM:SS.nnnnnnnnn +0000 NAME`
            // BusyBox ISO: `YYYY-MM-DD HH:MM NAME`
            let time_tok = &line[tokens[idx + 1].0..tokens[idx + 1].1];
            let has_tz = tokens
                .get(idx + 2)
                .map(|&(s, e)| &line[s..e])
                .is_some_and(|t| {
                    (t.starts_with('+') || t.starts_with('-'))
                        && t.len() >= 4
                        && t[1..].bytes().all(|b| b.is_ascii_digit() || b == b':')
                });
            if has_tz && tokens.len() > idx + 3 {
                let tz = &line[tokens[idx + 2].0..tokens[idx + 2].1];
                (format!("{date_tok} {time_tok} {tz}"), idx + 3)
            } else if tokens.len() > idx + 2 {
                (format!("{date_tok} {time_tok}"), idx + 2)
            } else {
                continue;
            }
        } else if tokens.len() > idx + 3 {
            // Traditional POSIX / BusyBox: `Nov 27 11:00 NAME` or `Nov 27  2026 NAME`
            let m = &line[tokens[idx].0..tokens[idx].1];
            let d = &line[tokens[idx + 1].0..tokens[idx + 1].1];
            let y = &line[tokens[idx + 2].0..tokens[idx + 2].1];
            (format!("{m} {d} {y}"), idx + 3)
        } else {
            continue;
        };

        let raw_name = line[tokens[name_tok_idx].0..].trim();
        let name = if kind == "symlink" {
            raw_name.split(" -> ").next().unwrap_or(raw_name).trim()
        } else {
            raw_name
        };
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        entries.push(PodFileEntry {
            name: name.to_owned(),
            kind: kind.to_owned(),
            size,
            mode: mode.to_owned(),
            modified,
        });
    }
    entries.sort_by(|a, b| {
        let rank = |k: &str| if k == "dir" { 0 } else { 1 };
        rank(&a.kind)
            .cmp(&rank(&b.kind))
            .then_with(|| a.name.cmp(&b.name))
    });
    entries
}

async fn exec_pod_native(
    scope: &Scope,
    pod: &str,
    container: Option<&str>,
    argv: &[&str],
    max_bytes: usize,
    fingerprint: Option<u64>,
) -> Result<Result<Vec<u8>, String>, ()> {
    if !crate::kube::client_pool::is_auto_mode() {
        return Err(());
    }
    let client = crate::kube::client_pool::streaming_client_for_ws(
        scope,
        scope.config_os(),
        fingerprint,
    )
    .await
    .map_err(|_| ())?;
    let api: kube_client::Api<k8s_openapi::api::core::v1::Pod> =
        kube_client::Api::namespaced(client, &scope.namespace);
    let params = kube_client::api::AttachParams {
        container: container.map(str::to_owned),
        stdin: false,
        stdout: true,
        stderr: true,
        tty: false,
        ..Default::default()
    };
    let mut attached = match timeout(Duration::from_secs(10), api.exec(pod, argv.iter().copied(), &params)).await {
        Ok(Ok(proc)) => proc,
        _ => return Err(()),
    };
    crate::kube::client_pool::record_native_request();
    let Some(mut stdout) = attached.stdout() else {
        attached.abort();
        return Err(());
    };
    let stderr_reader = attached.stderr();
    let read_fut = async {
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let n = stdout.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            let take = max_bytes.saturating_sub(out.len());
            out.extend_from_slice(&buf[..n.min(take)]);
            if out.len() >= max_bytes {
                break;
            }
        }
        let mut err_buf = Vec::new();
        if let Some(mut stderr) = stderr_reader {
            let mut sbuf = [0u8; 4096];
            while err_buf.len() < 16 * 1024 {
                match stderr.read(&mut sbuf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let take = (16 * 1024usize).saturating_sub(err_buf.len());
                        err_buf.extend_from_slice(&sbuf[..n.min(take)]);
                    }
                }
            }
        }
        let status = attached.take_status();
        let failed = if let Some(fut) = status {
            fut.await
                .is_some_and(|st| st.status.as_deref() == Some("Failure"))
        } else {
            false
        };
        if failed {
            let msg = String::from_utf8_lossy(&err_buf).trim().to_owned();
            return Err(if msg.is_empty() {
                "容器命令执行失败。".into()
            } else {
                msg
            });
        }
        Ok(out)
    };
    match timeout(Duration::from_secs(15), read_fut).await {
        Ok(res) => Ok(res),
        Err(_) => Ok(Err("读取容器文件超时（15s）。".into())),
    }
}

async fn exec_pod_capture(
    scope: &Scope,
    pod: &str,
    container: Option<&str>,
    argv: &[&str],
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let fingerprint = scope.tool_config().await?;
    if let Ok(res) = exec_pod_native(scope, pod, container, argv, max_bytes, fingerprint).await {
        scope.verify_tool_config(fingerprint)?;
        return res;
    }
    let snapshot = scope.snapshot_config(fingerprint)?;
    let config = scope.command_config(&snapshot);
    let ctx = format!("--context={}", scope.context);
    let ns = format!("--namespace={}", scope.namespace);
    let pod_arg = format!("pod/{pod}");
    let mut args = vec![ctx.as_str(), ns.as_str(), "exec", &pod_arg];
    if let Some(c) = container {
        args.extend(["-c", c]);
    }
    args.push("--");
    args.extend(argv);
    let result = run_cli("kubectl", &args, max_bytes, 15, config).await;
    scope.verify_tool_config(fingerprint)?;
    result
}

#[tauri::command]
pub async fn kube_pod_ls(
    scope: Scope,
    pod: String,
    container: Option<String>,
    path: String,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<PodFileEntry>, String> {
    if !context_name(&scope.context) || !label(&scope.namespace) {
        return Err("请选择有效的集群上下文与命名空间。".into());
    }
    let pod = validate_pod_name(&pod)?.to_owned();
    let container = validate_optional_container(container.as_deref())?;
    let clean_path = validate_pod_dir_path(&path)?;
    let scope = scope.bind(&profiles)?;

    let bytes = match exec_pod_capture(
        &scope,
        &pod,
        container.as_deref(),
        &["ls", "-la", "--full-time", "--", &clean_path],
        MAX_LS_BYTES,
    )
    .await
    {
        Ok(b) => b,
        Err(_) => {
            exec_pod_capture(
                &scope,
                &pod,
                container.as_deref(),
                &["ls", "-la", "--", &clean_path],
                MAX_LS_BYTES,
            )
            .await?
        }
    };
    Ok(parse_ls_la(&String::from_utf8_lossy(&bytes)))
}

#[tauri::command]
pub async fn kube_pod_read_file(
    scope: Scope,
    pod: String,
    container: Option<String>,
    path: String,
    max_bytes: Option<usize>,
    profiles: State<'_, aks::Profiles>,
) -> Result<String, String> {
    if !context_name(&scope.context) || !label(&scope.namespace) {
        return Err("请选择有效的集群上下文与命名空间。".into());
    }
    let pod = validate_pod_name(&pod)?.to_owned();
    let container = validate_optional_container(container.as_deref())?;
    let clean_path = validate_pod_read_path(&path)?;
    let cap = max_bytes.unwrap_or(DEFAULT_READ_BYTES).clamp(1, MAX_READ_BYTES);
    let cap_str = cap.to_string();
    let scope = scope.bind(&profiles)?;

    let bytes = exec_pod_capture(
        &scope,
        &pod,
        container.as_deref(),
        &["head", "-c", &cap_str, "--", &clean_path],
        cap,
    )
    .await?;
    Ok(redact_sensitive(&String::from_utf8_lossy(&bytes)))
}
