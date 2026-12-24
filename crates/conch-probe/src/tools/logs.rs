use super::*;

impl ToolExecutor {
    pub(super) async fn tool_read_log(&self, args: &Value) -> Result<String, String> {
        if self.allow_log_dirs.is_empty() {
            return Err(
                "probe_read_log is disabled: no --allow-log directories were configured"
                    .to_string(),
            );
        }
        let raw_path = args
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing required string argument 'path'".to_string())?;
        if raw_path.contains('\0') {
            return Err("invalid path containing NUL byte".to_string());
        }

        let canonical = std::fs::canonicalize(raw_path)
            .map_err(|e| format!("cannot resolve log path '{raw_path}': {e}"))?;

        if !self
            .allow_log_dirs
            .iter()
            .any(|allowed| canonical.starts_with(allowed))
        {
            return Err(format!(
                "access denied: '{}' is outside configured --allow-log directories",
                raw_path
            ));
        }

        if is_sensitive_path(&canonical.to_string_lossy()) {
            return Err("access denied: sensitive file path is blocked by policy".to_string());
        }

        let meta = std::fs::metadata(&canonical)
            .map_err(|e| format!("failed to stat '{}': {e}", raw_path))?;
        if !meta.is_file() {
            return Err(format!("'{}' is not a regular file", raw_path));
        }

        let mode = args
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("tail")
            .to_ascii_lowercase();

        match mode.as_str() {
            "tail" => {
                let lines = args
                    .get("lines")
                    .and_then(Value::as_u64)
                    .unwrap_or(100)
                    .clamp(1, MAX_TAIL_LINES as u64) as usize;
                let path_clone = canonical.clone();
                tokio::task::spawn_blocking(move || tail_file_backwards(&path_clone, lines))
                    .await
                    .map_err(|e| format!("tail task failed: {e}"))?
            }
            "grep" => {
                let pattern = args
                    .get("pattern")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "mode='grep' requires non-empty 'pattern'".to_string())?;
                if pattern.len() > 256 {
                    return Err("grep pattern exceeds 256-char limit".to_string());
                }
                let case_insensitive = args
                    .get("case_insensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let max_matches = args
                    .get("max_matches")
                    .and_then(Value::as_u64)
                    .unwrap_or(100)
                    .clamp(1, MAX_GREP_MATCHES as u64) as usize;
                let pattern_owned = pattern.to_string();
                let path_clone = canonical.clone();
                tokio::task::spawn_blocking(move || {
                    grep_file_streaming(&path_clone, &pattern_owned, case_insensitive, max_matches)
                })
                .await
                .map_err(|e| format!("grep task failed: {e}"))?
            }
            other => Err(format!(
                "unsupported mode '{other}': expected 'tail' or 'grep'"
            )),
        }
    }
}

/// Pure-Rust backwards-seek `tail`: seeks from EOF in 64 KiB chunks so even multi-GB files
/// return the last `max_lines` lines in < 1 ms with constant memory.
pub fn tail_file_backwards(path: &Path, max_lines: usize) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("failed to open log file: {e}"))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("failed to read log metadata: {e}"))?
        .len();
    if file_len == 0 || max_lines == 0 {
        return Ok(String::new());
    }

    let mut pos = file_len;
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut newline_count = 0usize;
    let mut total_collected = 0usize;
    let max_scan_bytes = MAX_TOOL_OUTPUT_BYTES * 2;
    let mut trimmed_start_in_last_chunk: Option<usize> = None;

    while pos > 0 && total_collected < max_scan_bytes {
        let to_read = (pos as usize).min(TAIL_CHUNK_BYTES);
        pos -= to_read as u64;
        file.seek(SeekFrom::Start(pos))
            .map_err(|e| format!("seek failed: {e}"))?;
        let mut buf = vec![0u8; to_read];
        file.read_exact(&mut buf)
            .map_err(|e| format!("read failed: {e}"))?;

        let mut found_idx = None;
        for idx in (0..buf.len()).rev() {
            if buf[idx] == b'\n' {
                // Ignore a single trailing newline at exact EOF when counting lines.
                if chunks.is_empty() && idx + 1 == buf.len() && pos + (to_read as u64) == file_len {
                    continue;
                }
                newline_count += 1;
                if newline_count == max_lines {
                    found_idx = Some(idx + 1);
                    break;
                }
            }
        }

        total_collected += buf.len();
        chunks.push(buf);
        if let Some(start) = found_idx {
            trimmed_start_in_last_chunk = Some(start);
            break;
        }
    }

    let mut result_bytes = Vec::with_capacity(total_collected.min(max_scan_bytes));
    for (idx, chunk) in chunks.iter().rev().enumerate() {
        if idx == 0 {
            if let Some(start) = trimmed_start_in_last_chunk {
                result_bytes.extend_from_slice(&chunk[start..]);
                continue;
            }
        }
        result_bytes.extend_from_slice(chunk);
    }

    Ok(String::from_utf8_lossy(&result_bytes).into_owned())
}

/// Streaming pure-Rust `grep` scanning via 64 KiB `BufReader`, capped at `max_matches` and 64 KiB.
pub fn grep_file_streaming(
    path: &Path,
    pattern: &str,
    case_insensitive: bool,
    max_matches: usize,
) -> Result<String, String> {
    let re = RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| format!("invalid grep regex: {e}"))?;

    let file = File::open(path).map_err(|e| format!("failed to open log file: {e}"))?;
    let mut reader = BufReader::with_capacity(TAIL_CHUNK_BYTES, file);
    let mut line = String::new();
    let mut line_no = 0usize;
    let mut matches = 0usize;
    let mut out = String::new();

    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("failed reading log file: {e}"))?;
        if n == 0 {
            break;
        }
        line_no += 1;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if re.is_match(trimmed) {
            matches += 1;
            let entry = format!("{line_no}: {trimmed}\n");
            if out.len() + entry.len() > MAX_TOOL_OUTPUT_BYTES {
                out.push_str("...[grep output capped at 64 KiB]\n");
                break;
            }
            out.push_str(&entry);
            if matches >= max_matches {
                break;
            }
        }
    }

    Ok(out)
}
