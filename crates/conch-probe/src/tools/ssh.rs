use super::*;

/// Reject malformed target filters rather than accidentally expanding them to all hosts.
pub fn validate_cluster_request(args: &Value) -> Result<(), String> {
    let object = args.as_object().ok_or("Expected SSH preset arguments")?;
    let preset = args
        .get("preset")
        .and_then(Value::as_str)
        .ok_or("Missing SSH preset")?;
    let log = matches!(preset, "log_tail" | "log_grep");
    if object.keys().any(|k| {
        !matches!(k.as_str(), "targets" | "preset")
            && !(log && matches!(k.as_str(), "path" | "lines"))
            && !(preset == "log_grep" && k == "pattern")
    }) {
        return Err("Unexpected SSH argument".into());
    }
    if let Some(filter) = args.get("targets") {
        let targets = filter.as_array().ok_or("Invalid SSH target list")?;
        let mut seen = std::collections::HashSet::new();
        if targets.is_empty()
            || targets.len() > 32
            || targets.iter().any(|v| {
                v.as_str().is_none_or(|s| {
                    s.trim() != s || validate_ssh_target(s).is_err() || !seen.insert(s)
                })
            })
        {
            return Err("Choose 1–32 distinct authorized SSH targets".into());
        }
    }
    if args
        .get("lines")
        .is_some_and(|v| !matches!(v.as_u64(), Some(1..=200)))
    {
        return Err("Invalid line count".into());
    }
    build_cluster_ssh_preset_command(preset, args).map(|_| ())
}

impl ToolExecutor {
    pub(super) async fn tool_cluster_ssh_ro(&self, args: &Value) -> Result<String, String> {
        validate_cluster_request(args)?;
        let preset = args
            .get("preset")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "missing required 'preset' (metrics|top_procs|docker_ps|disk|ports|log_tail|log_grep)"
                    .to_string()
            })?;

        let selected_targets: Vec<String> = match args.get("targets").and_then(Value::as_array) {
            Some(arr) if !arr.is_empty() => {
                let mut out = Vec::with_capacity(arr.len());
                for v in arr {
                    let t = v
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            "every target in 'targets' must be a non-empty string".to_string()
                        })?;
                    if !self.ssh_targets.iter().any(|allowed| allowed == t) {
                        return Err(format!(
                            "access denied: SSH target '{t}' is not in configured --ssh-targets allowlist"
                        ));
                    }
                    out.push(t.to_string());
                }
                out
            }
            _ => self.ssh_targets.clone(),
        };

        let remote_cmd = build_cluster_ssh_preset_command(preset, args)?;
        let max_output = 8192.min(48000 / selected_targets.len().max(1));
        let sem = Arc::new(Semaphore::new(MAX_CLUSTER_SSH_CONCURRENCY));

        let futs = selected_targets.into_iter().map(|target| {
            let sem = Arc::clone(&sem);
            let cmd = remote_cmd.clone();
            async move {
                let _permit = sem.acquire_owned().await.ok();
                let started = Instant::now();
                let (ssh_host, ssh_port) = split_ssh_target_port(&target);
                let mut argv: Vec<String> = vec![
                    "-o".into(),
                    "BatchMode=yes".into(),
                    "-o".into(),
                    "ConnectTimeout=5".into(),
                ];
                if let Some(p) = ssh_port {
                    argv.push("-p".into());
                    argv.push(p.to_string());
                }
                argv.push(ssh_host.to_string());
                argv.push(cmd);
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                let res = run_cmd_bounded("ssh", &refs, Duration::from_secs(10), None, &[]).await;
                let duration_ms = started.elapsed().as_millis() as u64;
                match res {
                    Ok(out) => json!({
                        "target": target,
                        "ok": true,
                        "duration_ms": duration_ms,
                        "output": excerpt(&redact_text(&out), max_output, "\n…\n"),
                    }),
                    Err(err) => json!({
                        "target": target,
                        "ok": false,
                        "duration_ms": duration_ms,
                        "error": excerpt(&redact_text(&err), 1024, "\n…\n"),
                    }),
                }
            }
        });

        let results = join_all(futs).await;
        let total = results.len();
        let succeeded = results
            .iter()
            .filter(|r| r.get("ok").and_then(Value::as_bool) == Some(true))
            .count();

        Ok(json!({
            "preset": preset,
            "total": total,
            "succeeded": succeeded,
            "results": results,
        })
        .to_string())
    }
}

pub(super) fn validate_ssh_target(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.is_empty() || t.len() > 128 || t.starts_with('-') {
        return Err(format!("invalid --ssh-targets entry '{raw}'"));
    }
    if !t
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '@' | ':'))
    {
        return Err(format!("unsafe characters in --ssh-targets entry '{raw}'"));
    }
    Ok(t.to_string())
}

pub(super) fn split_ssh_target_port(target: &str) -> (&str, Option<u16>) {
    if let Some((host, port_str)) = target.rsplit_once(':') {
        if !host.is_empty() && !host.contains(':') {
            if let Ok(port) = port_str.parse::<u16>() {
                if port > 0 {
                    return (host, Some(port));
                }
            }
        }
    }
    (target, None)
}

fn build_cluster_ssh_preset_command(preset: &str, args: &Value) -> Result<String, String> {
    match preset {
        "metrics" => Ok(
            "uname -a && uptime && (free -m 2>/dev/null || vm_stat 2>/dev/null) && df -Pk /"
                .to_string(),
        ),
        "top_procs" => Ok(
            "ps -eo pid,pcpu,pmem,comm --sort=-pcpu 2>/dev/null | head -n 15 || ps -arcxo pid,pcpu,pmem,comm | head -n 15"
                .to_string(),
        ),
        "docker_ps" => Ok(
            "docker ps -a --format '{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Status}}' 2>/dev/null || podman ps -a --format '{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Status}}'"
                .to_string(),
        ),
        "disk" => Ok("df -Pk".to_string()),
        "ports" => Ok(
            "ss -tlnp 2>/dev/null | head -n 40 || netstat -tln 2>/dev/null | head -n 40"
                .to_string(),
        ),
        "log_tail" => {
            let path = validate_remote_log_path(args.get("path").and_then(Value::as_str))?;
            let lines = args
                .get("lines")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200);
            Ok(format!("tail -n {lines} -- '{path}'"))
        }
        "log_grep" => {
            let path = validate_remote_log_path(args.get("path").and_then(Value::as_str))?;
            let pattern = validate_remote_grep_pattern(args.get("pattern").and_then(Value::as_str))?;
            let lines = args
                .get("lines")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 100);
            Ok(format!("grep -F -m {lines} -- '{pattern}' '{path}'"))
        }
        other => Err(format!(
            "forbidden preset '{other}': allowed metrics, top_procs, docker_ps, disk, ports, log_tail, log_grep"
        )),
    }
}

fn validate_remote_log_path(raw: Option<&str>) -> Result<String, String> {
    let p = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required 'path' argument".to_string())?;
    if p.len() > 256 || !p.starts_with('/') || p.contains("..") {
        return Err(format!("invalid remote log path '{p}'"));
    }
    if !p
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
    {
        return Err(format!("unsafe characters in remote log path '{p}'"));
    }
    if is_sensitive_path(p) {
        return Err("access denied: sensitive path is blocked".to_string());
    }
    Ok(p.to_string())
}

fn validate_remote_grep_pattern(raw: Option<&str>) -> Result<String, String> {
    let pat = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required 'pattern' argument".to_string())?;
    if pat.len() > 128 {
        return Err("pattern exceeds 128-char limit".to_string());
    }
    if !pat
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | ' ' | '/'))
    {
        return Err(format!("unsafe characters in grep pattern '{pat}'"));
    }
    Ok(pat.to_string())
}
