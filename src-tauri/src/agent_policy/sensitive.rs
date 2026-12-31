//! Unified sensitive command and path detection for Agent Policy and MCP.
//!
//! Shell-token-aware checks prevent template exemptions (`-o jsonpath={...}`)
//! from bleeding across token boundaries into adjacent file arguments.

use super::{split_safe_readonly_pipes, words};

/// Sensitive path/filename substrings blocked across both shell commands and SFTP reads.
const SENSITIVE_SUBSTRINGS: &[&str] = &[
    ".ssh/",
    ".aws/",
    ".kube/",
    "kubeconfig",
    "/secrets/",
    "/var/run/secrets/",
    ".docker/config.json",
    "/etc/kubernetes/admin.conf",
    "/etc/rancher/k3s/k3s.yaml",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    "/etc/shadow",
    "/etc/gshadow",
    "/proc/",
    "credentials",
    ".netrc",
    ".pgpass",
    ".my.cnf",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    "application_default_credentials.json",
    "azure/accesstokens.json",
    "terraform.tfstate",
    ".vault-token",
];

/// Extensions that are ALWAYS blocked (never exempted by template expressions).
const ALWAYS_SENSITIVE_EXTENSIONS: &[&str] = &[".p12", ".pfx", ".jks", ".kdbx", ".keystore"];

/// Extensions that may appear as field names ONLY inside a verified template flag value.
const TEMPLATE_EXEMPTABLE_EXTENSIONS: &[&str] = &[".pem", ".key"];

const TEMPLATE_ALLOWED_BINS: &[&str] = &["kubectl", "oc", "k3s", "microk8s", "docker"];
const KUBE_BINS: &[&str] = &["kubectl", "oc", "k3s", "microk8s"];

fn bin_basename(tok: &str) -> &str {
    tok.rsplit(['/', '\\']).next().unwrap_or(tok)
}

fn find_dotenv_positions(lower: &str) -> Vec<usize> {
    let bytes = lower.as_bytes();
    let mut positions = Vec::new();
    let mut i = 0;
    while let Some(pos) = lower[i..].find(".env") {
        let abs = i + pos;
        let prev_ok = abs == 0
            || matches!(
                bytes[abs - 1],
                b' ' | b'\t' | b'\n' | b'/' | b'\\' | b'"' | b'\'' | b'=' | b':' | b';' | b'{'
            );
        let after = abs + 4;
        let next_ok = after >= bytes.len()
            || matches!(
                bytes[after],
                b' ' | b'\t' | b'\n' | b'.' | b'"' | b'\'' | b';' | b'|' | b'&' | b')' | b'}' | b'*' | b'?'
            );
        if prev_ok && next_ok {
            positions.push(abs);
        }
        i = abs + 4;
    }
    positions
}

fn find_extension_positions(lower: &str, ext: &str) -> Vec<usize> {
    let bytes = lower.as_bytes();
    let mut positions = Vec::new();
    let mut i = 0;
    while let Some(pos) = lower[i..].find(ext) {
        let abs = i + pos;
        let after = abs + ext.len();
        let next_ok = after >= bytes.len()
            || matches!(
                bytes[after],
                b' ' | b'\t' | b'\n' | b'"' | b'\'' | b';' | b'|' | b'&' | b')' | b',' | b'}' | b'*' | b'?'
            );
        if next_ok {
            positions.push(abs);
        }
        i = abs + ext.len();
    }
    positions
}

fn has_always_sensitive_substring(lower: &str) -> bool {
    let normalized = lower.replace('\\', "/");
    SENSITIVE_SUBSTRINGS
        .iter()
        .any(|p| normalized.contains(p))
}

fn has_always_sensitive_extension(lower: &str) -> bool {
    ALWAYS_SENSITIVE_EXTENSIONS
        .iter()
        .any(|ext| !find_extension_positions(lower, ext).is_empty())
}

/// If `val` is an inline kubectl/oc output template (not a `*-file=` path),
/// returns the byte offset inside `val` where the template expression starts.
fn inline_output_template_offset(val_lower: &str) -> Option<usize> {
    for prefix in ["jsonpath=", "jsonpath-as-json=", "go-template=", "template="] {
        if val_lower.starts_with(prefix) {
            return Some(prefix.len());
        }
    }
    None
}

/// Returns the byte offset inside `argv[idx]` (lowercased) where a balanced `{...}` template
/// expression begins, ONLY if `argv[0]` is a supported CLI (`kubectl`/`oc`/`k3s`/`microk8s`/`docker`)
/// and `argv[idx]` is the value of an actual `-o`/`--output`/`--template` flag.
fn template_expr_offset(argv: &[String], idx: usize) -> Option<usize> {
    let head = argv.first()?;
    let bin = bin_basename(head).to_ascii_lowercase();
    if !TEMPLATE_ALLOWED_BINS.contains(&bin.as_str()) || idx == 0 {
        return None;
    }
    let tok_lower = argv[idx].to_ascii_lowercase();
    let expr_start = if idx >= 2 && matches!(argv[idx - 1].as_str(), "-o" | "--output") {
        inline_output_template_offset(&tok_lower)?
    } else if idx >= 2 && argv[idx - 1] == "--template" {
        0
    } else if let Some(rest) = tok_lower.strip_prefix("--output=") {
        "--output=".len() + inline_output_template_offset(rest)?
    } else if tok_lower.starts_with("-o") && tok_lower.len() > 2 {
        let after_o = &tok_lower[2..];
        let eq_skip = usize::from(after_o.starts_with('='));
        2 + eq_skip + inline_output_template_offset(&after_o[eq_skip..])?
    } else if tok_lower.starts_with("--template=") {
        "--template=".len()
    } else {
        return None;
    };

    let expr = &tok_lower[expr_start..];
    if !has_balanced_braces(expr) {
        return None;
    }
    Some(expr_start)
}

fn has_balanced_braces(expr: &str) -> bool {
    let mut depth = 0usize;
    let mut saw_brace = false;
    for b in expr.bytes() {
        match b {
            b'{' => {
                saw_brace = true;
                depth += 1;
            }
            b'}' => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    saw_brace && depth == 0
}

fn is_inside_balanced_braces(expr: &str, rel_pos: usize) -> bool {
    let mut depth = 0usize;
    for b in expr[..rel_pos].bytes() {
        match b {
            b'{' => depth += 1,
            b'}' => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    depth > 0
}

fn positions_exempted_in_token(
    argv: &[String],
    idx: usize,
    tok_lower: &str,
    positions: &[usize],
) -> bool {
    if positions.is_empty() {
        return true;
    }
    let Some(expr_start) = template_expr_offset(argv, idx) else {
        return false;
    };
    let expr = &tok_lower[expr_start..];
    positions
        .iter()
        .all(|&pos| pos >= expr_start && is_inside_balanced_braces(expr, pos - expr_start))
}

/// Permissively split a shell command into `;`/`|`/`&`/`\n` chunks and whitespace/quote tokens
/// so even compound or malformed shell commands cannot evade Kubernetes secret dump detection.
fn split_shell_chunks_for_kube(command: &str) -> Vec<Vec<String>> {
    let mut chunks = Vec::new();
    let mut current_chunk = Vec::new();
    let mut current_word = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();

    let flush_word = |word: &mut String, started: &mut bool, chunk: &mut Vec<String>| {
        if *started {
            chunk.push(std::mem::take(word));
            *started = false;
        }
    };

    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    current_word.push(c);
                }
            }
            Some('"') => {
                if c == '\\' {
                    if let Some(next) = chars.next() {
                        current_word.push(next);
                    }
                } else if c == '"' {
                    quote = None;
                } else {
                    current_word.push(c);
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    started = true;
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        current_word.push(next);
                        started = true;
                    }
                }
                ';' | '|' | '&' | '\n' => {
                    flush_word(&mut current_word, &mut started, &mut current_chunk);
                    if !current_chunk.is_empty() {
                        chunks.push(std::mem::take(&mut current_chunk));
                    }
                }
                ch if ch.is_whitespace() => {
                    flush_word(&mut current_word, &mut started, &mut current_chunk);
                }
                _ => {
                    current_word.push(c);
                    started = true;
                }
            },
            _ => unreachable!(),
        }
    }
    flush_word(&mut current_word, &mut started, &mut current_chunk);
    if !current_chunk.is_empty() {
        chunks.push(current_chunk);
    }
    chunks
}

fn is_kube_secret_dump_chunk(tokens: &[String]) -> bool {
    // Skip leading env assignments or wrapper commands (`sudo`, `env`, `command`, `exec`).
    let mut start = 0usize;
    while start < tokens.len() {
        let lower = tokens[start].to_ascii_lowercase();
        let bin = bin_basename(&lower);
        if matches!(bin, "sudo" | "env" | "command" | "exec") {
            start += 1;
            // Skip short flags on wrapper (`sudo -n`, `sudo -u root`).
            while start < tokens.len() && tokens[start].starts_with('-') {
                let flag = tokens[start].as_str();
                start += 1;
                if matches!(flag, "-u" | "-g" | "-C") && start < tokens.len() {
                    start += 1;
                }
            }
            continue;
        }
        if lower.contains('=') && !lower.starts_with('-') {
            start += 1;
            continue;
        }
        break;
    }
    let Some(first) = tokens.get(start) else {
        return false;
    };
    let bin = bin_basename(first).to_ascii_lowercase();
    if !KUBE_BINS.contains(&bin.as_str()) {
        return false;
    }

    let args: Vec<String> = tokens[start + 1..]
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    // Any `--raw` request targeting `/secrets` dumps raw Secret payloads.
    let has_raw = args.iter().any(|a| a == "--raw" || a.starts_with("--raw="));
    if has_raw
        && args
            .iter()
            .any(|a| a.contains("/secrets") || a.ends_with("/secret"))
    {
        return true;
    }

    // Determine whether the command references `secret` / `secrets` as a resource operand.
    let mut mentions_secret = false;
    let mut skip_next = false;
    for arg in &args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(
            arg.as_str(),
            "-n" | "--namespace"
                | "--context"
                | "--kubeconfig"
                | "--cluster"
                | "--user"
                | "-s"
                | "--server"
                | "-l"
                | "--selector"
                | "-o"
                | "--output"
                | "--template"
                | "--field-selector"
                | "--request-timeout"
        ) {
            skip_next = true;
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        let hits = arg.split(',').any(|part| {
            let res = part.split('/').next().unwrap_or("");
            matches!(res, "secret" | "secrets") || res.starts_with("secrets.")
        });
        if hits {
            mentions_secret = true;
            break;
        }
    }
    if !mentions_secret {
        return false;
    }

    // Metadata-only commands (`get secret`, `describe secret`, `get secret -o name/wide`) stay allowed;
    // any payload-dumping output or template flag is blocked.
    for (i, arg) in args.iter().enumerate() {
        if arg == "-o" || arg == "--output" {
            let val = args.get(i + 1).map(String::as_str).unwrap_or("");
            if !matches!(val, "name" | "wide") {
                return true;
            }
        } else if let Some(val) = arg.strip_prefix("--output=") {
            if !matches!(val, "name" | "wide") {
                return true;
            }
        } else if arg.starts_with("-o") && arg.len() > 2 {
            let val = arg[2..].trim_start_matches('=');
            if !matches!(val, "name" | "wide") {
                return true;
            }
        } else if arg == "--template" || arg.starts_with("--template=") {
            return true;
        }
    }
    false
}

pub(crate) fn is_kube_secret_dump(command: &str) -> bool {
    split_shell_chunks_for_kube(command)
        .iter()
        .any(|chunk| is_kube_secret_dump_chunk(chunk))
}

/// Unified sensitive file-path check (used by MCP SFTP read and command inspection).
pub(crate) fn is_sensitive_path(path: &str) -> bool {
    let lower = path.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if has_always_sensitive_substring(&lower) || has_always_sensitive_extension(&lower) {
        return true;
    }
    if !find_dotenv_positions(&lower).is_empty() {
        return true;
    }
    TEMPLATE_EXEMPTABLE_EXTENSIONS
        .iter()
        .any(|ext| !find_extension_positions(&lower, ext).is_empty())
}

/// Unified sensitive shell command check.
pub(crate) fn is_sensitive_command(command: &str) -> bool {
    if super::is_metadata_probe(command) || super::is_network_counter_read(command) {
        return false;
    }
    if is_kube_secret_dump(command) {
        return true;
    }
    let lower = command.to_ascii_lowercase();
    if has_always_sensitive_substring(&lower) || has_always_sensitive_extension(&lower) {
        return true;
    }

    // Attempt strict shell tokenization (including safe read-only pipes).
    // Only when every pipe segment tokenizes cleanly with `words()` may `.env`/`.pem`/`.key`
    // inside a balanced `{...}` template value of `-o`/`--output`/`--template` on a supported CLI
    // be exempted — never across token boundaries or on arbitrary shell syntax.
    if let Some(segments) = split_safe_readonly_pipes(command) {
        let mut parsed_segments = Vec::with_capacity(segments.len());
        let mut all_tokenized = true;
        for seg in &segments {
            if let Some(argv) = words(seg) {
                parsed_segments.push(argv);
            } else {
                all_tokenized = false;
                break;
            }
        }
        if all_tokenized {
            for argv in &parsed_segments {
                for (idx, tok) in argv.iter().enumerate() {
                    let tok_lower = tok.to_ascii_lowercase();
                    if has_always_sensitive_substring(&tok_lower)
                        || has_always_sensitive_extension(&tok_lower)
                    {
                        return true;
                    }
                    let dotenv_pos = find_dotenv_positions(&tok_lower);
                    if !positions_exempted_in_token(argv, idx, &tok_lower, &dotenv_pos) {
                        return true;
                    }
                    for ext in TEMPLATE_EXEMPTABLE_EXTENSIONS {
                        let ext_pos = find_extension_positions(&tok_lower, ext);
                        if !positions_exempted_in_token(argv, idx, &tok_lower, &ext_pos) {
                            return true;
                        }
                    }
                }
            }
            return false;
        }
    }

    // Fallback (unparseable / compound / glob / subshell command): fail closed with zero template exemptions.
    if !find_dotenv_positions(&lower).is_empty() {
        return true;
    }
    TEMPLATE_EXEMPTABLE_EXTENSIONS
        .iter()
        .any(|ext| !find_extension_positions(&lower, ext).is_empty())
}
