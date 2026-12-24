use super::*;

impl ToolExecutor {
    pub(super) async fn tool_docker_readonly(&self, args: &Value) -> Result<String, String> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .ok_or_else(|| {
                "missing required 'action' (ps|stats|compose_ls|logs|inspect|top)".to_string()
            })?;
        let container = args
            .get("container")
            .or_else(|| args.get("target"))
            .and_then(Value::as_str)
            .map(str::trim);
        let runtime = detect_container_runtime();

        match action {
            "ps" => {
                let raw = run_cmd_bounded(
                    runtime,
                    &["ps", "-a", "--no-trunc", "--format", "{{json .}}"],
                    DEFAULT_TOOL_TIMEOUT,
                    None,
                    &[],
                )
                .await?;
                Ok(parse_docker_ps_ndjson(&raw))
            }
            "stats" => {
                let mut argv = vec!["stats", "--no-stream", "--format", "{{json .}}"];
                let owned_target;
                if let Some(t) = container.filter(|s| !s.is_empty()) {
                    owned_target = require_safe_identifier(Some(t), "container")?;
                    argv.push(&owned_target);
                }
                let raw = run_cmd_bounded(runtime, &argv, DEFAULT_TOOL_TIMEOUT, None, &[]).await?;
                Ok(parse_docker_stats_ndjson(&raw))
            }
            "compose_ls" => {
                match run_cmd_bounded(
                    runtime,
                    &["compose", "ls", "--all", "--format", "json"],
                    DEFAULT_TOOL_TIMEOUT,
                    None,
                    &[],
                )
                .await
                {
                    Ok(raw) => Ok(raw),
                    Err(_) => {
                        run_cmd_bounded(
                            runtime,
                            &["compose", "ls", "--all"],
                            DEFAULT_TOOL_TIMEOUT,
                            None,
                            &[],
                        )
                        .await
                    }
                }
            }
            "inspect" => {
                let t = require_safe_identifier(container, "container")?;
                let raw =
                    run_cmd_bounded(runtime, &["inspect", &t], DEFAULT_TOOL_TIMEOUT, None, &[])
                        .await?;
                Ok(redact_docker_inspect_json(&raw))
            }
            "logs" => {
                let t = require_safe_identifier(container, "container")?;
                let tail = args
                    .get("tail")
                    .and_then(Value::as_u64)
                    .unwrap_or(100)
                    .clamp(1, MAX_TAIL_LINES as u64);
                let mut argv = vec![
                    "logs".to_string(),
                    "--tail".to_string(),
                    tail.to_string(),
                    "--timestamps".to_string(),
                ];
                if let Some(since) = args
                    .get("since")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    argv.push("--since".to_string());
                    argv.push(require_safe_identifier(Some(since), "since")?);
                }
                argv.push(t);
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                let raw = run_cmd_bounded(runtime, &refs, DEFAULT_TOOL_TIMEOUT, None, &[]).await?;
                if let Some(grep_pat) = args
                    .get("grep")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    if grep_pat.len() > 256 {
                        return Err("grep pattern exceeds 256-char limit".to_string());
                    }
                    let re = RegexBuilder::new(grep_pat)
                        .case_insensitive(true)
                        .size_limit(1 << 20)
                        .build()
                        .map_err(|e| format!("invalid grep regex: {e}"))?;
                    let filtered: Vec<&str> = raw.lines().filter(|l| re.is_match(l)).collect();
                    Ok(filtered.join("\n"))
                } else {
                    Ok(raw)
                }
            }
            "top" => {
                let t = require_safe_identifier(container, "container")?;
                run_cmd_bounded(runtime, &["top", &t], DEFAULT_TOOL_TIMEOUT, None, &[]).await
            }
            other => Err(format!(
                "forbidden docker action '{other}': allowed ps, stats, compose_ls, logs, inspect, top"
            )),
        }
    }
}

fn detect_container_runtime() -> &'static str {
    if let Some(path_var) = std::env::var_os("PATH") {
        for bin in ["docker", "podman", "nerdctl"] {
            for dir in std::env::split_paths(&path_var) {
                if dir.join(bin).is_file() {
                    return bin;
                }
            }
        }
    }
    "docker"
}

fn parse_docker_ps_ndjson(raw: &str) -> String {
    let mut items = Vec::new();
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            items.push(json!({
                "id": v.get("ID").and_then(Value::as_str).unwrap_or(""),
                "name": v.get("Names").and_then(Value::as_str).unwrap_or(""),
                "image": v.get("Image").and_then(Value::as_str).unwrap_or(""),
                "status": v.get("Status").and_then(Value::as_str).unwrap_or(""),
                "state": v.get("State").and_then(Value::as_str).unwrap_or(""),
                "ports": v.get("Ports").and_then(Value::as_str).unwrap_or(""),
                "running_for": v.get("RunningFor").and_then(Value::as_str).unwrap_or(""),
            }));
        }
    }
    if items.is_empty() && !raw.trim().is_empty() {
        return raw.to_string();
    }
    Value::Array(items).to_string()
}

fn parse_docker_stats_ndjson(raw: &str) -> String {
    let mut items = Vec::new();
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            items.push(json!({
                "id": v.get("ID").and_then(Value::as_str).unwrap_or(""),
                "name": v.get("Name").and_then(Value::as_str).unwrap_or(""),
                "cpu_pct": v.get("CPUPerc").and_then(Value::as_str).unwrap_or(""),
                "mem_usage": v.get("MemUsage").and_then(Value::as_str).unwrap_or(""),
                "mem_pct": v.get("MemPerc").and_then(Value::as_str).unwrap_or(""),
                "net_io": v.get("NetIO").and_then(Value::as_str).unwrap_or(""),
                "pids": v.get("PIDs").and_then(Value::as_str).unwrap_or(""),
            }));
        }
    }
    if items.is_empty() && !raw.trim().is_empty() {
        return raw.to_string();
    }
    Value::Array(items).to_string()
}

fn is_sensitive_env_key(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    const PATTERNS: &[&str] = &[
        "PASS",
        "PWD",
        "SECRET",
        "TOKEN",
        "KEY",
        "AUTH",
        "CRED",
        "DSN",
        "PRIVATE",
        "CERT",
        "COOKIE",
        "SESSION",
        "JWT",
        "SIGN",
        "SALT",
        "DATABASE_URL",
        "REDIS_URL",
        "MYSQL_",
        "POSTGRES_",
        "PGPASS",
        "MONGO",
        "AWS_",
        "GCP_",
        "AZURE_",
        "SMTP_",
        "API",
    ];
    PATTERNS.iter().any(|p| upper.contains(p))
}

/// Scrub `Config.Env` secret values (and sensitive labels) from `docker inspect` JSON output.
pub fn redact_docker_inspect_json(raw: &str) -> String {
    let Ok(mut val) = serde_json::from_str::<Value>(raw) else {
        return redact_text(raw);
    };

    let scrub_container = |obj: &mut serde_json::Map<String, Value>| {
        if let Some(cfg) = obj.get_mut("Config").and_then(Value::as_object_mut) {
            if let Some(env_arr) = cfg.get_mut("Env").and_then(Value::as_array_mut) {
                for entry in env_arr.iter_mut() {
                    if let Some(s) = entry.as_str() {
                        if let Some((k, v)) = s.split_once('=') {
                            if is_sensitive_env_key(k) {
                                *entry = Value::String(format!("{k}=[REDACTED]"));
                            } else {
                                *entry = Value::String(format!("{k}={}", redact_text(v)));
                            }
                        } else {
                            *entry = Value::String(redact_text(s));
                        }
                    }
                }
            }
            if let Some(labels) = cfg.get_mut("Labels").and_then(Value::as_object_mut) {
                for (k, v) in labels.iter_mut() {
                    if is_sensitive_env_key(k) {
                        *v = Value::String("[REDACTED]".to_string());
                    } else if let Some(s) = v.as_str() {
                        *v = Value::String(redact_text(s));
                    }
                }
            }
        }
    };

    match &mut val {
        Value::Array(items) => {
            for item in items.iter_mut() {
                if let Some(obj) = item.as_object_mut() {
                    scrub_container(obj);
                }
            }
        }
        Value::Object(obj) => scrub_container(obj),
        _ => {}
    }

    serde_json::to_string(&val).unwrap_or_else(|_| redact_text(raw))
}
