//! Redact credentials, private keys, tokens and Kubernetes Secret payloads before text
//! leaves the local process (LLM API requests, diagnostics, etc.).

mod log_boundary;
pub(crate) use log_boundary::LogBoundary;

use regex::Regex;
use std::sync::OnceLock;

const SENSITIVE_KEY_ALT: &str = concat!(
    "(?:[A-Z0-9_-]*[_-])?",
    "(?:PASSWORD|PASSWD|SECRET|API[_-]?KEY|APIKEY|ACCESS[_-]?TOKEN|AUTH[_-]?TOKEN|",
    "REFRESH[_-]?TOKEN|ID[_-]?TOKEN|SESSION[_-]?TOKEN|BEARER[_-]?TOKEN|PRIVATE[_-]?KEY|",
    "SECRET[_-]?KEY|SIGNING[_-]?KEY|ENCRYPTION[_-]?KEY|MASTER[_-]?KEY|",
    "AWS_SECRET_ACCESS_KEY|DB_PASS|MYSQL_PWD|PGPASSWORD|REDIS_PASSWORD|CLIENT[_-]?SECRET|",
    "CLIENT[-_]KEY[-_]DATA|CLIENT[-_]CERTIFICATE[-_]DATA|CERTIFICATE[-_]AUTHORITY[-_]DATA)",
    "|(?:[a-z][a-zA-Z0-9]*)(?:Password|Passwd|Secret|ApiKey|AccessToken|AuthToken|",
    "RefreshToken|IdToken|SessionToken|PrivateKey|SecretKey|ClientSecret)"
);

struct Rules {
    pem_block: Regex,
    pem_truncated: Regex,
    auth_header: Regex,
    standalone_bearer: Regex,
    extra_secret_header: Regex,
    webhook_url: Regex,
    url_query_secret: Regex,
    jwt: Regex,
    aws_access: Regex,
    api_keys: Regex,
    k3s_token: Regex,
    url_creds: Regex,
    yaml_multiline_sensitive_key: Regex,
    quoted_double_kv: Regex,
    quoted_single_kv: Regex,
    line_unquoted_kv: Regex,
    unquoted_kv: Regex,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| {
        let key_group = format!(r#"(["']?(?:{SENSITIVE_KEY_ALT})["']?\s*[:=]\s*)"#);
        Rules {
            pem_block: Regex::new(
                r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----",
            )
            .unwrap(),
            pem_truncated: Regex::new(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*").unwrap(),
            auth_header: Regex::new(
                r#"(?i)(["']?authorization["']?\s*[:=]\s*["']?(?:bearer|basic|token)\s+)[^\s"',;]+"#,
            )
            .unwrap(),
            standalone_bearer: Regex::new(
                r#"(?i)\b(bearer\s+)([A-Za-z0-9_\-.~+/=]{8,})"#,
            )
            .unwrap(),
            extra_secret_header: Regex::new(
                r#"(?i)(["']?(?:x-api-key|x-auth-token|private-token|x-access-token)["']?\s*[:=]\s*["']?)[^\s"',;]+"#,
            )
            .unwrap(),
            webhook_url: Regex::new(
                r#"(?i)(https?://(?:hooks\.slack\.com/services/|open\.(?:feishu\.cn|larksuite\.com)/open-apis/bot/v2/hook/|discord(?:app)?\.com/api/webhooks/))[^\s"'<>]+"#,
            )
            .unwrap(),
            url_query_secret: Regex::new(
                r#"(?i)([?&](?:access_token|token|api_key|apikey|key|secret|sign|signature)=)[^&\s"'<>]+"#,
            )
            .unwrap(),
            jwt: Regex::new(
                r"\beyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\b",
            )
            .unwrap(),
            aws_access: Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").unwrap(),
            api_keys: Regex::new(
                r"\b(?:sk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_\-]{20,}|(?:ghp|gho|ghu|ghs|ghr|github_pat)_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_\-]{20,}|xox[baprs]-[A-Za-z0-9\-]{10,})\b",
            )
            .unwrap(),
            k3s_token: Regex::new(r"\bK10[0-9a-fA-F]{32,}::(?:server|node):[0-9a-fA-F]{16,}\b")
                .unwrap(),
            url_creds: Regex::new(
                r#"([a-zA-Z][a-zA-Z0-9+.\-]{1,15}://[^:/\s@"']{1,64}:)([^@\s/'"]{3,})(@)"#,
            )
            .unwrap(),
            yaml_multiline_sensitive_key: Regex::new(&format!(
                r#"(?i)^(\s*["']?(?:{SENSITIVE_KEY_ALT})["']?\s*:)\s*(?:[|>][+-]?[0-9]*(?:\s+#.*)?)$"#
            ))
            .unwrap(),
            // Matches `"password": "my secret"` or `password="my secret"` (preserving escaped quotes).
            quoted_double_kv: Regex::new(&format!(
                r#"(?i)(?:^|[\s{{,(\[])({key_group}")((?:[^"\\]|\\.)+)(")"#
            ))
            .unwrap(),
            quoted_single_kv: Regex::new(&format!(
                r#"(?i)(?:^|[\s{{,(\[])({key_group}')((?:[^'\\]|\\.)+)(')"#
            ))
            .unwrap(),
            // Matches line-anchored unquoted YAML/env values that may contain spaces (e.g. `password: my secret pass`).
            line_unquoted_kv: Regex::new(&format!(
                r#"(?im)^(\s*{key_group})([^"'{{}}\[\],;\r\n]{{4,}})$"#
            ))
            .unwrap(),
            // Matches unquoted `PASSWORD=foo`, `client-key-data: LS0t...`, `"password": foo`
            unquoted_kv: Regex::new(&format!(
                r#"(?i)(?:^|[\s{{,(\[])({key_group})([^\s"'`,;}}\]]{{4,}})"#
            ))
            .unwrap(),
        }
    })
}

fn is_harmless_placeholder(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "true"
            | "false"
            | "null"
            | "none"
            | "[redacted]"
            | "<redacted>"
            | "redacted"
            | "changeme"
            | "****"
    ) || lower.starts_with("[redacted")
        || (val.starts_with("${")
            && val[2..]
                .trim_end_matches('}')
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')))
        || (val.starts_with('$')
            && val[1..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

fn is_yaml_secret_section_header(trimmed: &str) -> bool {
    matches!(
        trimmed,
        "data:" | "stringData:" | "\"data\":" | "\"stringData\":" | "'data':" | "'stringData':"
    )
}

/// Mask YAML block-scalar multiline values for sensitive keys even outside Kubernetes Secrets
/// (e.g., `values.yaml` or app config with `private_key: |` or `password: >-`).
fn redact_yaml_multiline_sensitive_keys(input: &str, r: &Rules) -> String {
    let mut out = Vec::new();
    let mut skip_indent: Option<usize> = None;
    for line in input.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if let Some(key_indent) = skip_indent {
            if trimmed.is_empty() {
                continue;
            }
            if indent > key_indent {
                continue;
            }
            skip_indent = None;
        }
        if let Some(caps) = r.yaml_multiline_sensitive_key.captures(line) {
            out.push(format!("{} [REDACTED]", &caps[1]));
            skip_indent = Some(indent);
            continue;
        }
        out.push(line.to_string());
    }
    let mut res = out.join("\n");
    if input.ends_with('\n') {
        res.push('\n');
    }
    res
}

/// Brace- and string-aware JSON redactor for `"data": { ... }` / `"stringData": { ... }`
/// inside Kubernetes Secret payloads, handling embedded `}`, escaped quotes, and multiline values.
fn redact_json_secret_data_objects(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        // Look for `"data"` or `"stringData"` followed by optional whitespace, `:`, whitespace, `{`.
        let matched_key = if input[i..].starts_with("\"data\"") {
            Some("\"data\"")
        } else if input[i..].starts_with("\"stringData\"") {
            Some("\"stringData\"")
        } else {
            None
        };

        if let Some(key) = matched_key {
            let mut j = i + key.len();
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < len && bytes[j] == b':' {
                j += 1;
                while j < len && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < len && bytes[j] == b'{' {
                    // Emit `"data": {` verbatim, then scan key-value pairs inside `{ ... }`.
                    out.push_str(&input[i..=j]);
                    j += 1;
                    let mut depth = 1usize;
                    let mut expecting_value = false;
                    while j < len && depth > 0 {
                        let b = bytes[j];
                        if b == b'"' {
                            // Scan JSON string literal respecting `\"` escapes.
                            let str_start = j;
                            j += 1;
                            while j < len {
                                if bytes[j] == b'\\' {
                                    j = (j + 2).min(len);
                                    continue;
                                }
                                if bytes[j] == b'"' {
                                    j += 1;
                                    break;
                                }
                                j += 1;
                            }
                            if depth == 1 && expecting_value {
                                out.push_str("\"[REDACTED:K8S_SECRET]\"");
                                expecting_value = false;
                            } else {
                                out.push_str(&input[str_start..j]);
                            }
                            continue;
                        }
                        match b {
                            b'{' => {
                                depth += 1;
                                out.push('{');
                            }
                            b'}' => {
                                depth -= 1;
                                if depth == 0 {
                                    expecting_value = false;
                                }
                                out.push('}');
                            }
                            b':' if depth == 1 => {
                                expecting_value = true;
                                out.push(':');
                            }
                            b',' if depth == 1 => {
                                expecting_value = false;
                                out.push(',');
                            }
                            _ => {
                                // Copy UTF-8 character safely.
                                let ch = input[j..].chars().next().unwrap();
                                out.push(ch);
                                j += ch.len_utf8();
                                continue;
                            }
                        }
                        j += 1;
                    }
                    i = j;
                    continue;
                }
            }
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn looks_like_kube_secret(input: &str) -> bool {
    input.contains("kind: Secret")
        || input.contains("kind: \"Secret\"")
        || input.contains("kind: 'Secret'")
        || input.contains("\"kind\":\"Secret\"")
        || input.contains("\"kind\": \"Secret\"")
        || input.contains("kind: SecretList")
        || input.contains("\"kind\":\"SecretList\"")
        || input.contains("\"kind\": \"SecretList\"")
}

/// Mask YAML `data:` / `stringData:` values (including multiline block scalars & folded/indented
/// continuations) and JSON `"data": {...}` / `"stringData": {...}` values when a Kubernetes Secret
/// manifest appears in command output or user-pasted text.
fn redact_k8s_secret_blocks(input: &str) -> String {
    if !looks_like_kube_secret(input) {
        return input.to_string();
    }
    // 1. YAML line-based pass for `data:` / `stringData:` sections, including multiline values.
    let mut out = Vec::new();
    let mut in_secret_data_indent: Option<usize> = None;
    let mut in_multiline_val_indent: Option<usize> = None;
    for line in input.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();

        if let Some(key_indent) = in_multiline_val_indent {
            if trimmed.is_empty() {
                continue;
            }
            if indent > key_indent {
                // Continuation line of a YAML block scalar (`|`, `|-`, `>`, etc.) or folded value.
                continue;
            }
            in_multiline_val_indent = None;
        }

        if let Some(section_indent) = in_secret_data_indent {
            if trimmed.is_empty() || trimmed.starts_with('#') {
                out.push(line.to_string());
                continue;
            }
            if indent <= section_indent {
                in_secret_data_indent = None;
            } else if let Some(colon) = trimmed.find(':') {
                let key = &trimmed[..colon];
                if !key.starts_with('-') {
                    out.push(format!("{}{}: [REDACTED:K8S_SECRET]", &line[..indent], key));
                    // Always suppress indented continuation lines under this Secret key.
                    in_multiline_val_indent = Some(indent);
                    continue;
                }
            } else {
                // Stray indented secret value line inside `data:`/`stringData:`.
                out.push(format!("{}[REDACTED:K8S_SECRET]", &line[..indent]));
                continue;
            }
        }
        if is_yaml_secret_section_header(trimmed) {
            in_secret_data_indent = Some(indent);
        }
        out.push(line.to_string());
    }
    let mut res = out.join("\n");
    if input.ends_with('\n') {
        res.push('\n');
    }

    // 2. Brace- and string-aware JSON pass for `"data": { ... }` / `"stringData": { ... }`.
    if res.contains("\"data\"") || res.contains("\"stringData\"") {
        res = redact_json_secret_data_objects(&res);
    }
    res
}

fn replace_kv_capture(full: &str, prefix_end: usize, val: &str, suffix: &str) -> String {
    if is_harmless_placeholder(val) {
        full.to_string()
    } else {
        format!("{}[REDACTED]{}", &full[..prefix_end], suffix)
    }
}

/// Alias for `redact_sensitive` used by recording/export callers.
pub fn redact_text(input: &str) -> String {
    redact_sensitive(input)
}

/// Redact sensitive secrets from text before sending it to an external LLM provider.
pub fn redact_sensitive(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let r = rules();
    let mut s = redact_k8s_secret_blocks(input);
    s = redact_yaml_multiline_sensitive_keys(&s, r);
    s = r
        .pem_block
        .replace_all(&s, "[REDACTED:PRIVATE_KEY]")
        .into_owned();
    s = r
        .pem_truncated
        .replace_all(&s, "[REDACTED:PRIVATE_KEY]")
        .into_owned();
    s = r.auth_header.replace_all(&s, "${1}[REDACTED]").into_owned();
    s = r
        .standalone_bearer
        .replace_all(&s, |caps: &regex::Captures| {
            let prefix = caps.get(1).unwrap().as_str();
            let val = caps.get(2).unwrap().as_str();
            let lower = val.to_ascii_lowercase();
            let prose = matches!(
                lower.as_str(),
                "authentication" | "authorization" | "credentials" | "credential" | "provided" | "required" | "expected" | "placeholder"
            );
            if prose || is_harmless_placeholder(val) {
                caps.get(0).unwrap().as_str().to_string()
            } else {
                format!("{prefix}[REDACTED]")
            }
        })
        .into_owned();
    s = r.extra_secret_header.replace_all(&s, "${1}[REDACTED]").into_owned();
    s = r.webhook_url.replace_all(&s, "${1}[REDACTED]").into_owned();
    s = r.url_query_secret.replace_all(&s, "${1}[REDACTED]").into_owned();
    s = r.jwt.replace_all(&s, "[REDACTED:JWT]").into_owned();
    s = r
        .aws_access
        .replace_all(&s, "[REDACTED:AWS_KEY]")
        .into_owned();
    s = r
        .api_keys
        .replace_all(&s, "[REDACTED:API_KEY]")
        .into_owned();
    s = r
        .k3s_token
        .replace_all(&s, "[REDACTED:K3S_TOKEN]")
        .into_owned();
    s = r
        .url_creds
        .replace_all(&s, "${1}[REDACTED]${3}")
        .into_owned();
    s = r
        .quoted_double_kv
        .replace_all(&s, |caps: &regex::Captures| {
            let full = caps.get(0).unwrap();
            let val = caps.get(3).unwrap();
            let suffix = caps.get(4).unwrap().as_str();
            replace_kv_capture(
                full.as_str(),
                val.start() - full.start(),
                val.as_str(),
                suffix,
            )
        })
        .into_owned();
    s = r
        .quoted_single_kv
        .replace_all(&s, |caps: &regex::Captures| {
            let full = caps.get(0).unwrap();
            let val = caps.get(3).unwrap();
            let suffix = caps.get(4).unwrap().as_str();
            replace_kv_capture(
                full.as_str(),
                val.start() - full.start(),
                val.as_str(),
                suffix,
            )
        })
        .into_owned();
    s = r
        .line_unquoted_kv
        .replace_all(&s, |caps: &regex::Captures| {
            let full = caps.get(0).unwrap();
            let val = caps.get(3).unwrap();
            let trimmed = val.as_str().trim();
            if trimmed.starts_with('[') || trimmed.starts_with('{') || trimmed.contains('=') {
                return full.as_str().to_string();
            }
            replace_kv_capture(full.as_str(), val.start() - full.start(), trimmed, "")
        })
        .into_owned();
    s = r
        .unquoted_kv
        .replace_all(&s, |caps: &regex::Captures| {
            let full = caps.get(0).unwrap();
            let val = caps.get(3).unwrap();
            replace_kv_capture(full.as_str(), val.start() - full.start(), val.as_str(), "")
        })
        .into_owned();
    s
}
