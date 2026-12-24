use super::*;

impl ToolExecutor {
    pub(super) async fn tool_exec_readonly(&self, args: &Value) -> Result<String, String> {
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing required string argument 'command'".to_string())?;

        // Strict shell metacharacter rejection.
        for forbidden in [";", "&&", "||", "|", "`", "$(", ">", "<", "\n", "\r", "&"] {
            if command.contains(forbidden) {
                return Err(format!(
                    "forbidden shell metacharacter '{forbidden}' in probe_exec_readonly"
                ));
            }
        }

        let tokens = shell_words::split(command)
            .map_err(|e| format!("failed to parse command tokens: {e}"))?;
        if tokens.is_empty() {
            return Err("empty command".to_string());
        }

        let bin = Path::new(&tokens[0])
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&tokens[0]);
        let mut rest: Vec<String> = tokens[1..].to_vec();

        // Check every token against sensitive path policy.
        for tok in &rest {
            if is_sensitive_path(tok) {
                return Err(format!("access denied: sensitive path '{tok}' is blocked"));
            }
        }

        if READONLY_EXEC_SIMPLE_BINS.contains(&bin) {
            // Allowed read-only diagnostic utility.
        } else if bin == "cat" {
            let mut file_count = 0usize;
            for tok in &rest {
                if tok.starts_with('-') {
                    continue;
                }
                file_count += 1;
                if !tok.starts_with("/proc/") || tok.contains("..") {
                    return Err(
                        "cat in probe_exec_readonly is strictly limited to /proc/... paths"
                            .to_string(),
                    );
                }
                let lower = tok.to_ascii_lowercase();
                if lower.ends_with("/environ")
                    || lower.ends_with("/mem")
                    || lower.ends_with("/maps")
                    || lower.contains("/root/")
                {
                    return Err(format!(
                        "access denied: sensitive procfs file '{tok}' is blocked"
                    ));
                }
            }
            if file_count == 0 {
                return Err("cat requires at least one /proc/... path".to_string());
            }
        } else if bin == "systemctl" {
            if rest.first().map(String::as_str) != Some("status") {
                return Err(
                    "systemctl in probe_exec_readonly only allows 'systemctl status <unit>'"
                        .to_string(),
                );
            }
            if !rest.iter().any(|a| a == "--no-pager") {
                rest.push("--no-pager".to_string());
            }
        } else if bin == "journalctl" {
            for tok in &rest {
                let lower = tok.to_ascii_lowercase();
                if lower.starts_with("--vacuum")
                    || lower == "--rotate"
                    || lower == "--flush"
                    || lower == "--sync"
                    || lower == "--relinquish-var"
                {
                    return Err(format!(
                        "forbidden mutating journalctl flag '{tok}' in probe_exec_readonly"
                    ));
                }
            }
            if !rest.iter().any(|a| a == "--no-pager") {
                rest.push("--no-pager".to_string());
            }
            if !rest.iter().any(|a| {
                a == "-n" || a.starts_with("-n") || a == "--lines" || a.starts_with("--lines=")
            }) {
                rest.push("-n".to_string());
                rest.push("100".to_string());
            }
        } else {
            return Err(format!(
                "command '{bin}' is not in the probe_exec_readonly whitelist"
            ));
        }

        let refs: Vec<&str> = rest.iter().map(String::as_str).collect();
        run_cmd_bounded(bin, &refs, DEFAULT_TOOL_TIMEOUT, None, &[]).await
    }

    pub(super) async fn tool_exec_custom(&self, args: &Value) -> Result<String, String> {
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing required string argument 'command'".to_string())?;

        if let Some(reason) = check_custom_command_denylist(command) {
            return Err(format!("blocked by probe safety denylist: {reason}"));
        }

        #[cfg(unix)]
        let out = run_cmd_bounded("sh", &["-c", command], DEFAULT_TOOL_TIMEOUT, None, &[]).await?;
        #[cfg(windows)]
        let out = run_cmd_bounded("cmd", &["/C", command], DEFAULT_TOOL_TIMEOUT, None, &[]).await?;

        Ok(out)
    }
}

pub(super) async fn run_cmd_bounded(
    program: &str,
    args: &[&str],
    timeout: Duration,
    stdin_bytes: Option<&[u8]>,
    env: &[(&str, &str)],
) -> Result<String, String> {
    let (code, stdout, stderr) = capture_command(program, args, timeout, stdin_bytes, env).await?;
    let mut combined = stdout;
    if !stderr.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }

    if code != Some(0) {
        return Err(format!("exit {}: {}", code.unwrap_or(-1), combined.trim()));
    }

    Ok(combined)
}

pub(super) fn has_binary_in_path(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(bin).is_file())
}

pub(super) async fn run_cmd_output_bounded(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<(Option<i32>, String, String), String> {
    capture_command(program, args, timeout, None, &[]).await
}

// Structured tools parse complete CLI output before formatting a 64 KiB response.
// Reject an oversized stream rather than parsing partial JSON or redacting a severed secret.
pub(super) const MAX_COMMAND_STREAM_BYTES: usize = 1024 * 1024;

async fn read_command_stream(stream: impl tokio::io::AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    stream
        .take((MAX_COMMAND_STREAM_BYTES + 1) as u64)
        .read_to_end(&mut out)
        .await?;
    if out.len() > MAX_COMMAND_STREAM_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "command output exceeds 1 MiB per stream; narrow the query",
        ));
    }
    Ok(out)
}

async fn capture_command(
    program: &str,
    args: &[&str],
    timeout: Duration,
    stdin_bytes: Option<&[u8]>,
    env: &[(&str, &str)],
) -> Result<(Option<i32>, String, String), String> {
    let mut cmd = Command::new(program);
    cmd.args(args).envs(env.iter().copied());
    capture_process(cmd, timeout, stdin_bytes).await
}

pub(super) async fn capture_process(
    mut cmd: Command,
    timeout: Duration,
    stdin_bytes: Option<&[u8]>,
) -> Result<(Option<i32>, String, String), String> {
    let program = cmd.as_std().get_program().to_string_lossy().into_owned();
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn '{program}': {e}"))?;

    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let stdin = child.stdin.take();
    let write_input = async move {
        if let (Some(mut input), Some(bytes)) = (stdin, stdin_bytes) {
            if let Err(err) = input.write_all(bytes).await {
                if err.kind() != io::ErrorKind::BrokenPipe {
                    return Err(err);
                }
            }
        }
        Ok(())
    };
    let capture = async {
        tokio::try_join!(
            child.wait(),
            read_command_stream(stdout),
            read_command_stream(stderr),
            write_input
        )
    };
    let (status, out, err, ()) = time::timeout(timeout, capture)
        .await
        .map_err(|_| format!("command '{program}' timed out after {}s", timeout.as_secs()))?
        .map_err(|e| format!("command '{program}' failed: {e}"))?;
    Ok((
        status.code(),
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    ))
}
