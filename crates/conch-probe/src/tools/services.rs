use super::*;

impl ToolExecutor {
    pub(super) async fn tool_services_ro(&self, args: &Value) -> Result<String, String> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "missing required 'action' (services|service_logs|processes|ports|jvm|oom)"
                    .to_string()
            })?;

        match action.as_str() {
            "services" => self.services_ro_list().await,
            "service_logs" => self.services_ro_logs(args).await,
            "processes" => self.services_ro_processes().await,
            "ports" => self.services_ro_ports().await,
            "jvm" => self.services_ro_jvm(args).await,
            "oom" => self.services_ro_oom().await,
            other => Err(format!(
                "forbidden probe_services_ro action '{other}': allowed services, service_logs, processes, ports, jvm, oom"
            )),
        }
    }

    async fn services_ro_list(&self) -> Result<String, String> {
        let mut managers: Vec<&'static str> = Vec::new();
        let mut items: Vec<Value> = Vec::new();

        if has_binary_in_path("systemctl") {
            if let Ok((code, stdout, stderr)) = run_cmd_output_bounded(
                "systemctl",
                &[
                    "list-units",
                    "--type=service",
                    "--all",
                    "--no-pager",
                    "--no-legend",
                    "--plain",
                ],
                DEFAULT_TOOL_TIMEOUT,
            )
            .await
            {
                let not_systemd = stderr
                    .to_ascii_lowercase()
                    .contains("not been booted with systemd");
                if !not_systemd && (code == Some(0) || !stdout.trim().is_empty()) {
                    managers.push("systemd");
                    items.extend(parse_systemd_units(&stdout, 120));
                }
            }
        }

        if has_binary_in_path("pm2") {
            if let Ok((_, stdout, _)) =
                run_cmd_output_bounded("pm2", &["jlist"], DEFAULT_TOOL_TIMEOUT).await
            {
                if let Some(pm2_items) = parse_pm2_jlist(&stdout) {
                    managers.push("pm2");
                    items.extend(pm2_items);
                }
            }
        }

        if has_binary_in_path("supervisorctl") {
            if let Ok((_, stdout, _)) =
                run_cmd_output_bounded("supervisorctl", &["status"], DEFAULT_TOOL_TIMEOUT).await
            {
                let sup_items = parse_supervisorctl_status(&stdout);
                if !sup_items.is_empty() {
                    managers.push("supervisor");
                    items.extend(sup_items);
                }
            }
        }

        if managers.is_empty() && cfg!(target_os = "macos") && has_binary_in_path("launchctl") {
            if let Ok((_, stdout, _)) =
                run_cmd_output_bounded("launchctl", &["list"], DEFAULT_TOOL_TIMEOUT).await
            {
                managers.push("launchd");
                items.extend(parse_launchctl_list(&stdout, 60));
            }
        }

        Ok(json!({
            "managers": managers,
            "items": items,
        })
        .to_string())
    }

    async fn services_ro_logs(&self, args: &Value) -> Result<String, String> {
        let service = validate_service_name(args.get("service").and_then(Value::as_str))?;
        let tail = args
            .get("tail")
            .and_then(Value::as_u64)
            .unwrap_or(150)
            .clamp(1, MAX_TAIL_LINES as u64);
        let grep = args
            .get("grep")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(g) = grep {
            if g.len() > 256 {
                return Err("grep filter exceeds 256-char limit".to_string());
            }
        }

        if cfg!(target_os = "macos") {
            return Ok(
                "journalctl is only available on Linux systemd hosts; use Logs tab or processes action on macOS."
                    .to_string(),
            );
        }
        if !has_binary_in_path("journalctl") {
            return Ok("journalctl is not available on this host.".to_string());
        }

        let tail_str = tail.to_string();
        let (code, stdout, stderr) = run_cmd_output_bounded(
            "journalctl",
            &[
                "-u",
                &service,
                "-n",
                &tail_str,
                "--no-pager",
                "-o",
                "short-iso",
            ],
            DEFAULT_TOOL_TIMEOUT,
        )
        .await?;

        if code != Some(0) && stdout.trim().is_empty() {
            return Err(format!(
                "journalctl failed (exit {}): {}",
                code.unwrap_or(-1),
                stderr.trim()
            ));
        }

        Ok(filter_lines_case_insensitive(&stdout, grep))
    }

    async fn services_ro_processes(&self) -> Result<String, String> {
        #[cfg(target_os = "linux")]
        let raw = run_cmd_bounded(
            "ps",
            &["-eo", "pid,user,%cpu,%mem,rss,comm,args", "--sort=-%cpu"],
            DEFAULT_TOOL_TIMEOUT,
            None,
            &[],
        )
        .await?;

        #[cfg(target_os = "macos")]
        let raw = run_cmd_bounded(
            "ps",
            &["-erww", "-o", "pid,user,%cpu,%mem,rss,comm,args"],
            DEFAULT_TOOL_TIMEOUT,
            None,
            &[],
        )
        .await?;

        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let raw = run_cmd_bounded(
            "ps",
            &["-eo", "pid,user,%cpu,%mem,rss,comm,args"],
            DEFAULT_TOOL_TIMEOUT,
            None,
            &[],
        )
        .await?;

        let items = parse_ps_processes(&raw, 40);
        Ok(json!({ "items": items }).to_string())
    }

    async fn services_ro_ports(&self) -> Result<String, String> {
        let items = if cfg!(target_os = "macos") {
            match run_cmd_output_bounded(
                "lsof",
                &["-nP", "-iTCP", "-sTCP:LISTEN"],
                DEFAULT_TOOL_TIMEOUT,
            )
            .await
            {
                Ok((_, stdout, _)) => parse_lsof_ports(&stdout),
                Err(_) => Vec::new(),
            }
        } else {
            match run_cmd_output_bounded("ss", &["-tulnp"], DEFAULT_TOOL_TIMEOUT).await {
                Ok((code, stdout, _)) if code == Some(0) || !stdout.trim().is_empty() => {
                    parse_ss_ports(&stdout)
                }
                _ => match run_cmd_output_bounded("netstat", &["-tulnp"], DEFAULT_TOOL_TIMEOUT)
                    .await
                {
                    Ok((_, stdout, _)) => parse_netstat_ports(&stdout),
                    Err(_) => Vec::new(),
                },
            }
        };

        Ok(json!({ "items": items }).to_string())
    }

    async fn services_ro_jvm(&self, args: &Value) -> Result<String, String> {
        if !has_binary_in_path("jps") {
            return Ok(json!({
                "available": false,
                "message": "JDK tools (jps/jstat/jstack) not found on this host",
                "processes": [],
            })
            .to_string());
        }

        let jps_out = match run_cmd_output_bounded("jps", &["-l"], DEFAULT_TOOL_TIMEOUT).await {
            Ok((_, stdout, _)) => stdout,
            Err(_) => {
                return Ok(json!({
                    "available": false,
                    "message": "JDK tools (jps/jstat/jstack) not found on this host",
                    "processes": [],
                })
                .to_string());
            }
        };
        let procs = parse_jps_output(&jps_out);

        if let Some(pid_val) = args.get("pid").filter(|v| !v.is_null()) {
            let pid = pid_val
                .as_u64()
                .and_then(|p| u32::try_from(p).ok())
                .filter(|&p| p > 0)
                .ok_or_else(|| "invalid 'pid': must be a positive integer".to_string())?;
            let Some((_, main_class)) = procs.iter().find(|(p, _)| *p == pid) else {
                return Err(format!(
                    "PID {pid} is not a running Java process visible to jps"
                ));
            };

            let pid_str = pid.to_string();
            let gcutil = if has_binary_in_path("jstat") {
                run_cmd_output_bounded(
                    "jstat",
                    &["-gcutil", &pid_str, "1", "1"],
                    DEFAULT_TOOL_TIMEOUT,
                )
                .await
                .ok()
                .map(|(_, out, _)| out.trim().to_string())
                .filter(|s| !s.is_empty())
            } else {
                None
            };

            let threads = if has_binary_in_path("jstack") {
                match run_cmd_output_bounded("jstack", &["-l", &pid_str], DEFAULT_TOOL_TIMEOUT)
                    .await
                {
                    Ok((_, out, _)) if !out.trim().is_empty() => parse_jstack_summary(&out),
                    Ok((_, _, err)) => json!({
                        "error": err.trim(),
                    }),
                    Err(e) => json!({ "error": e }),
                }
            } else {
                json!({ "error": "jstack not found in PATH" })
            };

            return Ok(json!({
                "available": true,
                "pid": pid,
                "main_class": main_class,
                "gcutil": gcutil,
                "threads": threads,
            })
            .to_string());
        }

        let has_jstat = has_binary_in_path("jstat");
        let mut proc_items = Vec::with_capacity(procs.len());
        for (idx, (pid, main_class)) in procs.into_iter().enumerate() {
            let gcutil = if idx < 3 && has_jstat {
                let pid_str = pid.to_string();
                run_cmd_output_bounded(
                    "jstat",
                    &["-gcutil", &pid_str, "1", "1"],
                    Duration::from_secs(5),
                )
                .await
                .ok()
                .map(|(_, out, _)| out.trim().to_string())
                .filter(|s| !s.is_empty())
            } else {
                None
            };
            proc_items.push(json!({
                "pid": pid,
                "main_class": main_class,
                "gcutil": gcutil,
            }));
        }

        Ok(json!({
            "available": true,
            "processes": proc_items,
        })
        .to_string())
    }

    async fn services_ro_oom(&self) -> Result<String, String> {
        let mut source = "unavailable";
        let mut raw = String::new();
        let mut note: Option<String> = None;

        if !cfg!(target_os = "macos") && has_binary_in_path("journalctl") {
            if let Ok((code, stdout, stderr)) = run_cmd_output_bounded(
                "journalctl",
                &["-k", "-n", "200", "--no-pager"],
                DEFAULT_TOOL_TIMEOUT,
            )
            .await
            {
                if code == Some(0) || !stdout.trim().is_empty() {
                    source = "journalctl";
                    raw = stdout;
                } else if !stderr.trim().is_empty() {
                    note = Some(stderr.trim().to_string());
                }
            }
        }

        if source == "unavailable" && has_binary_in_path("dmesg") {
            if let Ok((code, stdout, stderr)) =
                run_cmd_output_bounded("dmesg", &["-T"], DEFAULT_TOOL_TIMEOUT).await
            {
                if code == Some(0) || !stdout.trim().is_empty() {
                    source = "dmesg";
                    raw = stdout;
                } else if let Ok((code2, stdout2, stderr2)) =
                    run_cmd_output_bounded("dmesg", &[], DEFAULT_TOOL_TIMEOUT).await
                {
                    if code2 == Some(0) || !stdout2.trim().is_empty() {
                        source = "dmesg";
                        raw = stdout2;
                    } else {
                        let err_msg = if !stderr2.trim().is_empty() {
                            stderr2.trim()
                        } else {
                            stderr.trim()
                        };
                        if !err_msg.is_empty() {
                            note = Some(err_msg.to_string());
                        }
                    }
                }
            }
        }

        let events = filter_oom_events(&raw);
        let mut payload = json!({
            "source": source,
            "count": events.len(),
            "events": events,
        });
        if let Some(n) = note {
            if source == "unavailable" {
                payload["note"] = Value::String(n);
            }
        }
        Ok(payload.to_string())
    }
}

pub(super) fn validate_service_name(raw: Option<&str>) -> Result<String, String> {
    let val = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required string argument 'service'".to_string())?;
    if val.len() > 128 || val.starts_with('-') || val.contains("..") {
        return Err(format!("invalid systemd service name '{val}'"));
    }
    if !val
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | ':' | '-'))
    {
        return Err(format!(
            "unsafe characters in systemd service name '{val}': allowed [A-Za-z0-9@._:-]"
        ));
    }
    Ok(val.to_string())
}

fn filter_lines_case_insensitive(raw: &str, grep: Option<&str>) -> String {
    let Some(needle) = grep.filter(|s| !s.is_empty()) else {
        return raw.to_string();
    };
    let needle_lower = needle.to_ascii_lowercase();
    raw.lines()
        .filter(|line| line.to_ascii_lowercase().contains(&needle_lower))
        .collect::<Vec<_>>()
        .join("\n")
}

fn systemd_state_priority(active_state: &str, sub_state: &str) -> u8 {
    if active_state.eq_ignore_ascii_case("failed") || sub_state.eq_ignore_ascii_case("failed") {
        0
    } else if matches!(
        active_state.to_ascii_lowercase().as_str(),
        "activating" | "reloading" | "deactivating"
    ) {
        1
    } else if active_state.eq_ignore_ascii_case("active") {
        2
    } else {
        3
    }
}

pub(super) fn parse_systemd_units(raw: &str, max_items: usize) -> Vec<Value> {
    let mut rows: Vec<(u8, String, String, String, String, String)> = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim().trim_start_matches(['●', '*', '•']).trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let mut iter = trimmed.split_whitespace();
        let Some(unit) = iter.next() else { continue };
        let Some(load_state) = iter.next() else {
            continue;
        };
        let Some(active_state) = iter.next() else {
            continue;
        };
        let Some(sub_state) = iter.next() else {
            continue;
        };
        let description = slice_after_nth_field(trimmed, 4).trim().to_string();
        let prio = systemd_state_priority(active_state, sub_state);
        rows.push((
            prio,
            unit.to_string(),
            load_state.to_string(),
            active_state.to_string(),
            sub_state.to_string(),
            description,
        ));
    }

    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    rows.into_iter()
        .take(max_items)
        .map(
            |(_, name, load_state, active_state, sub_state, description)| {
                json!({
                    "manager": "systemd",
                    "name": name,
                    "load_state": load_state,
                    "active_state": active_state,
                    "sub_state": sub_state,
                    "description": description,
                })
            },
        )
        .collect()
}

pub(super) fn parse_pm2_jlist(raw: &str) -> Option<Vec<Value>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let json_slice = if trimmed.starts_with('[') {
        trimmed
    } else {
        let start = trimmed.find('[')?;
        &trimmed[start..]
    };
    let arr: Vec<Value> = serde_json::from_str(json_slice).ok()?;
    let mut items = Vec::with_capacity(arr.len());
    for entry in arr.into_iter().take(120) {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        let pid = entry.get("pid").and_then(Value::as_u64).unwrap_or(0);
        let status = entry
            .get("pm2_env")
            .and_then(|e| e.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let cpu = entry
            .get("monit")
            .and_then(|m| m.get("cpu"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let mem_bytes = entry
            .get("monit")
            .and_then(|m| m.get("memory"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let mem_mb = round1(mem_bytes as f64 / (1024.0 * 1024.0));
        let active_state = match status.to_ascii_lowercase().as_str() {
            "online" => "active",
            "errored" => "failed",
            "launching" | "one-launch-status" | "stopping" => "activating",
            _ => "inactive",
        };
        items.push(json!({
            "manager": "pm2",
            "name": name,
            "load_state": "loaded",
            "active_state": active_state,
            "sub_state": status,
            "description": format!("pid={pid} cpu={:.1}% mem={:.1}MB", round1(cpu), mem_mb),
            "pid": pid,
            "cpu_pct": round1(cpu),
            "memory_mb": mem_mb,
        }));
    }
    Some(items)
}

pub(super) fn parse_supervisorctl_status(raw: &str) -> Vec<Value> {
    let mut items = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut iter = trimmed.split_whitespace();
        let Some(name) = iter.next() else { continue };
        let Some(status) = iter.next() else { continue };
        let status_upper = status.to_ascii_uppercase();
        if !matches!(
            status_upper.as_str(),
            "RUNNING"
                | "STOPPED"
                | "STARTING"
                | "BACKOFF"
                | "STOPPING"
                | "EXITED"
                | "FATAL"
                | "UNKNOWN"
        ) {
            continue;
        }
        let description = slice_after_nth_field(trimmed, 2).trim().to_string();
        let active_state = match status_upper.as_str() {
            "RUNNING" => "active",
            "FATAL" | "BACKOFF" | "EXITED" => "failed",
            "STARTING" | "STOPPING" => "activating",
            _ => "inactive",
        };
        items.push(json!({
            "manager": "supervisor",
            "name": name,
            "load_state": "loaded",
            "active_state": active_state,
            "sub_state": status.to_ascii_lowercase(),
            "description": description,
        }));
        if items.len() >= 120 {
            break;
        }
    }
    items
}

pub(super) fn parse_launchctl_list(raw: &str, max_items: usize) -> Vec<Value> {
    let mut non_apple: Vec<(u8, String, String, String, String)> = Vec::new();
    let mut apple_running: Vec<(u8, String, String, String, String)> = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("PID") {
            continue;
        }
        let mut iter = trimmed.split_whitespace();
        let Some(pid_s) = iter.next() else { continue };
        let Some(status_s) = iter.next() else {
            continue;
        };
        let Some(label) = iter.next() else { continue };

        let running = pid_s != "-" && pid_s.parse::<u32>().is_ok();
        let exit_code = status_s.parse::<i32>().unwrap_or(0);
        let (prio, active_state, sub_state) = if running {
            (1u8, "active", "running")
        } else if exit_code != 0 {
            (0u8, "failed", "exited")
        } else {
            (2u8, "inactive", "idle")
        };
        let desc = format!("pid={pid_s} exit_status={status_s}");
        let row = (
            prio,
            label.to_string(),
            active_state.to_string(),
            sub_state.to_string(),
            desc,
        );
        if label.starts_with("com.apple.") || label.starts_with("application.com.apple.") {
            if running {
                apple_running.push(row);
            }
        } else {
            non_apple.push(row);
        }
    }

    let mut chosen = if non_apple.is_empty() {
        apple_running
    } else {
        non_apple
    };
    chosen.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    chosen
        .into_iter()
        .take(max_items)
        .map(|(_, name, active_state, sub_state, description)| {
            json!({
                "manager": "launchd",
                "name": name,
                "load_state": "loaded",
                "active_state": active_state,
                "sub_state": sub_state,
                "description": description,
            })
        })
        .collect()
}

fn slice_after_nth_field(s: &str, n: usize) -> &str {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    for _ in 0..n {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        while i < len && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
    }
    while i < len && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    &s[i..]
}

fn split_comm_and_args(rest: &str) -> (&str, &str) {
    match rest.find(char::is_whitespace) {
        Some(idx) => (&rest[..idx], rest[idx..].trim_start()),
        None => (rest, rest),
    }
}

fn normalize_process_name(raw_comm: &str, raw_args: &str) -> String {
    if raw_comm.contains('/') && raw_args.starts_with(raw_comm) {
        let exe_part = raw_args.split(" -").next().unwrap_or(raw_args).trim();
        let candidate = if exe_part.contains(".app/") {
            exe_part
        } else {
            exe_part.split_whitespace().next().unwrap_or(exe_part)
        };
        if let Some(base) = Path::new(candidate).file_name().and_then(|s| s.to_str()) {
            if !base.is_empty() {
                return base.to_string();
            }
        }
    }
    raw_comm.to_string()
}

fn is_sensitive_cli_key(key: &str) -> bool {
    let lower = key.trim_start_matches('-').to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "api_key",
        "api-key",
        "apikey",
        "private_key",
        "private-key",
        "client_secret",
        "client-secret",
        "db_pass",
        "mysql_pwd",
        "pgpassword",
        "redis_password",
        "auth_key",
        "auth-key",
    ];
    PATTERNS.iter().any(|p| lower.contains(p))
}

fn redact_process_command(raw: &str) -> String {
    let base = redact_text(raw);
    let mut out_tokens: Vec<String> = Vec::new();
    let mut mask_next = false;

    for tok in base.split_whitespace() {
        if mask_next {
            out_tokens.push("[REDACTED]".to_string());
            mask_next = false;
            continue;
        }
        if let Some((flag_k, flag_v)) = tok.split_once('=') {
            if is_sensitive_cli_key(flag_k)
                && !flag_v.is_empty()
                && !flag_v.starts_with("[REDACTED")
            {
                out_tokens.push(format!("{flag_k}=[REDACTED]"));
                continue;
            }
        } else if tok.starts_with("--") && is_sensitive_cli_key(tok) {
            out_tokens.push(tok.to_string());
            mask_next = true;
            continue;
        }
        out_tokens.push(tok.to_string());
    }

    truncate_chars(&out_tokens.join(" "), 512)
}

fn classify_process_runtime(name: &str, command: &str) -> &'static str {
    let n = name.trim().to_ascii_lowercase();
    let c = command.to_ascii_lowercase();

    if matches!(n.as_str(), "java" | "javaw")
        || c.contains("/java ")
        || c.contains(" -jar ")
        || c.contains("org.apache.")
        || c.contains("org.springframework.")
    {
        return "java";
    }
    if matches!(n.as_str(), "nginx" | "openresty")
        || c.starts_with("nginx:")
        || c.contains("/nginx")
    {
        return "nginx";
    }
    if matches!(n.as_str(), "mysqld" | "mariadbd" | "mysql")
        || c.contains("/mysqld")
        || c.contains("/mariadbd")
    {
        return "mysql";
    }
    if matches!(n.as_str(), "postgres" | "postmaster")
        || c.starts_with("postgres:")
        || c.contains("/postgres")
    {
        return "postgres";
    }
    if matches!(
        n.as_str(),
        "redis-server" | "redis-sentinel" | "valkey-server"
    ) || c.contains("redis-server")
        || c.contains("valkey-server")
    {
        return "redis";
    }
    if matches!(n.as_str(), "node" | "nodejs" | "deno" | "bun" | "pm2")
        || c.contains("/node ")
        || c.starts_with("node ")
        || c.contains("pm2 ")
    {
        return "node";
    }
    if n.starts_with("python")
        || matches!(
            n.as_str(),
            "gunicorn" | "uvicorn" | "celery" | "supervisord"
        )
        || c.contains("/python")
        || c.starts_with("python ")
        || c.starts_with("python3 ")
        || c.contains("gunicorn")
        || c.contains("uvicorn")
    {
        return "python";
    }
    if n == "go"
        || n.starts_with("go1.")
        || matches!(
            n.as_str(),
            "dlv"
                | "caddy"
                | "prometheus"
                | "etcd"
                | "traefik"
                | "coredns"
                | "alertmanager"
                | "consul"
                | "vault"
        )
        || c.contains("/go/bin/")
        || c.contains("go-build")
        || c.contains("go run ")
    {
        return "go";
    }
    "system"
}

pub(super) fn parse_ps_processes(raw: &str, max_items: usize) -> Vec<Value> {
    let mut items = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut iter = trimmed.split_whitespace();
        let Some(pid_s) = iter.next() else { continue };
        let Ok(pid) = pid_s.parse::<u32>() else {
            continue;
        };
        let Some(user) = iter.next() else { continue };
        let Some(cpu_s) = iter.next() else { continue };
        let Some(mem_s) = iter.next() else { continue };
        let Some(rss_s) = iter.next() else { continue };

        let cpu_pct = round1(cpu_s.parse::<f64>().unwrap_or(0.0));
        let mem_pct = round1(mem_s.parse::<f64>().unwrap_or(0.0));
        let rss_kb = rss_s.parse::<u64>().unwrap_or(0);
        let rss_mb = round1(rss_kb as f64 / 1024.0);

        let rest = slice_after_nth_field(trimmed, 5);
        if rest.is_empty() {
            continue;
        }
        let (raw_comm, raw_args) = split_comm_and_args(rest);
        let name = normalize_process_name(raw_comm, raw_args);
        let command = redact_process_command(if raw_args.is_empty() {
            raw_comm
        } else {
            raw_args
        });
        let runtime = classify_process_runtime(&name, &command);

        items.push(json!({
            "pid": pid,
            "user": user,
            "cpu_pct": cpu_pct,
            "mem_pct": mem_pct,
            "rss_mb": rss_mb,
            "runtime": runtime,
            "name": name,
            "command": command,
        }));
        if items.len() >= max_items {
            break;
        }
    }
    items
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ListeningPort {
    port: u16,
    proto: String,
    bind: String,
    pid: Option<u32>,
    process: String,
}

fn split_host_port(addr: &str) -> Option<(String, u16)> {
    let (raw_host, port_s) = addr.rsplit_once(':')?;
    let port: u16 = port_s.parse().ok()?;
    let host_no_iface = match raw_host.split_once('%') {
        Some((h, _)) => h,
        None => raw_host,
    };
    let bind = if host_no_iface.is_empty() {
        "*".to_string()
    } else {
        host_no_iface.to_string()
    };
    Some((bind, port))
}

fn finalize_listening_ports(mut ports: Vec<ListeningPort>) -> Vec<Value> {
    ports.sort();
    ports.dedup();
    ports
        .into_iter()
        .take(200)
        .map(|p| {
            json!({
                "proto": p.proto,
                "bind": p.bind,
                "port": p.port,
                "pid": p.pid,
                "process": p.process,
            })
        })
        .collect()
}

fn extract_ss_process_pid(proc_col: &str) -> (Option<u32>, String) {
    let process = proc_col.split('"').nth(1).unwrap_or("").to_string();
    let pid = proc_col.find("pid=").and_then(|idx| {
        let rest = &proc_col[idx + 4..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse::<u32>().ok()
    });
    (pid, process)
}

pub(super) fn parse_ss_ports(raw: &str) -> Vec<Value> {
    let mut ports = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Netid") || trimmed.starts_with("State") {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        let netid = cols[0].to_ascii_lowercase();
        let proto = if netid.starts_with("tcp") {
            "tcp"
        } else if netid.starts_with("udp") {
            "udp"
        } else {
            continue;
        };
        let state = cols[1].to_ascii_uppercase();
        if proto == "tcp" && state != "LISTEN" {
            continue;
        }
        let Some((bind, port)) = split_host_port(cols[4]) else {
            continue;
        };
        let proc_col = if cols.len() > 6 {
            cols[6..].join(" ")
        } else {
            String::new()
        };
        let (pid, process) = extract_ss_process_pid(&proc_col);
        ports.push(ListeningPort {
            port,
            proto: proto.to_string(),
            bind,
            pid,
            process,
        });
    }
    finalize_listening_ports(ports)
}

pub(super) fn parse_netstat_ports(raw: &str) -> Vec<Value> {
    let mut ports = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        let proto_raw = cols[0].to_ascii_lowercase();
        let proto = if proto_raw.starts_with("tcp") {
            "tcp"
        } else if proto_raw.starts_with("udp") {
            "udp"
        } else {
            continue;
        };
        let Some((bind, port)) = split_host_port(cols[3]) else {
            continue;
        };
        let pid_prog = if proto == "tcp" {
            if cols.get(5).map(|s| s.to_ascii_uppercase()).as_deref() != Some("LISTEN") {
                continue;
            }
            cols.get(6).copied().unwrap_or("")
        } else {
            cols.get(5).copied().unwrap_or("")
        };
        let (pid, process) = if let Some((p_str, prog)) = pid_prog.split_once('/') {
            (
                p_str.parse::<u32>().ok(),
                prog.trim_end_matches(':').to_string(),
            )
        } else {
            (None, String::new())
        };
        ports.push(ListeningPort {
            port,
            proto: proto.to_string(),
            bind,
            pid,
            process,
        });
    }
    finalize_listening_ports(ports)
}

pub(super) fn parse_lsof_ports(raw: &str) -> Vec<Value> {
    let mut ports = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("COMMAND") {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 9 {
            continue;
        }
        let process = cols[0].to_string();
        let pid = cols[1].parse::<u32>().ok();
        let Some(proto_idx) = cols
            .iter()
            .position(|c| c.eq_ignore_ascii_case("TCP") || c.eq_ignore_ascii_case("UDP"))
        else {
            continue;
        };
        let proto = cols[proto_idx].to_ascii_lowercase();
        let Some(name_col) = cols.get(proto_idx + 1) else {
            continue;
        };
        let Some((bind, port)) = split_host_port(name_col) else {
            continue;
        };
        ports.push(ListeningPort {
            port,
            proto,
            bind,
            pid,
            process,
        });
    }
    finalize_listening_ports(ports)
}

pub(super) fn parse_jps_output(raw: &str) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut iter = trimmed.splitn(2, char::is_whitespace);
        let Some(pid_s) = iter.next() else { continue };
        let Ok(pid) = pid_s.parse::<u32>() else {
            continue;
        };
        let main_class = iter.next().map(str::trim).unwrap_or("").to_string();
        let lower = main_class.to_ascii_lowercase();
        if lower == "jps" || lower.ends_with(".jps") {
            continue;
        }
        out.push((pid, main_class));
    }
    out
}

pub(super) fn parse_jstack_summary(raw: &str) -> Value {
    let mut runnable = 0usize;
    let mut blocked = 0usize;
    let mut waiting = 0usize;
    let mut timed_waiting = 0usize;
    let mut other_states = 0usize;

    let mut deadlock_lines: Vec<String> = Vec::new();
    let mut highlight_stack_lines: Vec<String> = Vec::new();

    let mut current_block: Vec<&str> = Vec::new();
    let mut current_is_blocked = false;
    let mut in_deadlock_section = false;

    let flush_block = |block: &mut Vec<&str>, is_blocked: &mut bool, out: &mut Vec<String>| {
        if *is_blocked && out.len() < 80 {
            for line in block.iter() {
                if out.len() >= 80 {
                    break;
                }
                out.push((*line).to_string());
            }
            if out.len() < 80 {
                out.push(String::new());
            }
        }
        block.clear();
        *is_blocked = false;
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();

        if lower.contains("deadlock") {
            in_deadlock_section = true;
            if deadlock_lines.len() < 40 {
                deadlock_lines.push(trimmed.to_string());
            }
        }

        if in_deadlock_section {
            flush_block(
                &mut current_block,
                &mut current_is_blocked,
                &mut highlight_stack_lines,
            );
            if highlight_stack_lines.len() < 80 {
                highlight_stack_lines.push(line.to_string());
            }
            if deadlock_lines.len() < 40
                && !trimmed.is_empty()
                && !lower.contains("deadlock")
                && (trimmed.starts_with('"')
                    || lower.contains("waiting to lock")
                    || lower.contains("which is held by"))
            {
                deadlock_lines.push(trimmed.to_string());
            }
            continue;
        }

        if line.starts_with('"') {
            flush_block(
                &mut current_block,
                &mut current_is_blocked,
                &mut highlight_stack_lines,
            );
            current_block.push(line);
            continue;
        }

        if trimmed.is_empty() {
            flush_block(
                &mut current_block,
                &mut current_is_blocked,
                &mut highlight_stack_lines,
            );
            continue;
        }

        if !current_block.is_empty() {
            current_block.push(line);
        }

        if let Some(state_rest) = trimmed.strip_prefix("java.lang.Thread.State:") {
            let state = state_rest.split_whitespace().next().unwrap_or("");
            match state {
                "RUNNABLE" => runnable += 1,
                "BLOCKED" => {
                    blocked += 1;
                    current_is_blocked = true;
                }
                "WAITING" => waiting += 1,
                "TIMED_WAITING" => timed_waiting += 1,
                _ => other_states += 1,
            }
        }
    }

    flush_block(
        &mut current_block,
        &mut current_is_blocked,
        &mut highlight_stack_lines,
    );

    let total = runnable + blocked + waiting + timed_waiting + other_states;
    json!({
        "total": total,
        "runnable": runnable,
        "blocked": blocked,
        "waiting": waiting,
        "timed_waiting": timed_waiting,
        "deadlock_detected": !deadlock_lines.is_empty(),
        "deadlock_lines": deadlock_lines,
        "blocked_and_deadlock_stacks": highlight_stack_lines.join("\n").trim().to_string(),
    })
}

pub(super) fn filter_oom_events(raw: &str) -> Vec<String> {
    const KEYWORDS: &[&str] = &[
        "out of memory",
        "oom-killer",
        "killed process",
        "segfault",
        "i/o error",
    ];
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            KEYWORDS.iter().any(|kw| lower.contains(kw))
        })
        .take(100)
        .map(redact_text)
        .collect()
}
