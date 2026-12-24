//! Secret redaction for Remote Assist tool outputs, arguments, and audit logs.
//!
//! All tool output is scrubbed BEFORE encryption so secrets never leave the
//! target host even across the E2EE tunnel or local JSONL audit logs.

use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

const SENSITIVE_KEY_ALT: &str = concat!(
    "(?:[A-Z0-9_-]*[_-])?",
    "(?:PASSWORD|PASSWD|SECRET|TOKEN|API[_-]?KEY|APIKEY|ACCESS[_-]?TOKEN|AUTH[_-]?TOKEN|",
    "REFRESH[_-]?TOKEN|ID[_-]?TOKEN|SESSION[_-]?TOKEN|BEARER[_-]?TOKEN|PRIVATE[_-]?KEY|",
    "SECRET[_-]?KEY|SIGNING[_-]?KEY|ENCRYPTION[_-]?KEY|MASTER[_-]?KEY|",
    "AWS_SECRET_ACCESS_KEY|DB_PASS|MYSQL_PWD|PGPASSWORD|REDIS_PASSWORD|CLIENT[_-]?SECRET|",
    "CLIENT[-_]KEY[-_]DATA|CLIENT[-_]CERTIFICATE[-_]DATA|CERTIFICATE[-_]AUTHORITY[-_]DATA)",
    "|(?:[a-z][a-zA-Z0-9]*)(?:Password|Passwd|Secret|Token|ApiKey|AccessToken|AuthToken|",
    "RefreshToken|IdToken|SessionToken|PrivateKey|SecretKey|ClientSecret)"
);

struct Rules {
    pem_block: Regex,
    pem_truncated: Regex,
    auth_header: Regex,
    standalone_bearer: Regex,
    extra_secret_header: Regex,
    url_query_secret: Regex,
    jwt: Regex,
    aws_access: Regex,
    api_keys: Regex,
    url_creds: Regex,
    quoted_double_kv: Regex,
    quoted_single_kv: Regex,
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
            pem_truncated: Regex::new(
                r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*",
            )
            .unwrap(),
            auth_header: Regex::new(
                r#"(?i)(["']?authorization["']?\s*[:=]\s*["']?(?:bearer|basic|token)\s+)[^\s"',;]+"#,
            )
            .unwrap(),
            standalone_bearer: Regex::new(r#"(?i)\b(bearer\s+)([A-Za-z0-9_\-.~+/=]{8,})"#)
                .unwrap(),
            extra_secret_header: Regex::new(
                r#"(?i)(["']?(?:x-api-key|x-auth-token|private-token|x-access-token)["']?\s*[:=]\s*["']?)[^\s"',;]+"#,
            )
            .unwrap(),
            url_query_secret: Regex::new(
                r#"(?i)([?&](?:access_token|token|api_key|apikey|key|secret|password|passwd|sign|signature)=)[^&\s"'<>]+"#,
            )
            .unwrap(),
            jwt: Regex::new(
                r"\beyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\b",
            )
            .unwrap(),
            aws_access: Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").unwrap(),
            api_keys: Regex::new(
                r"\b(?:sk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_\-]{16,}|(?:ghp|gho|ghu|ghs|ghr|github_pat)_[A-Za-z0-9_]{16,}|glpat-[A-Za-z0-9_\-]{16,}|xox[baprs]-[A-Za-z0-9\-]{10,})\b",
            )
            .unwrap(),
            url_creds: Regex::new(
                r#"([a-zA-Z][a-zA-Z0-9+.\-]{1,15}://[^:/\s@"']{1,64}:)([^@\s/'"]{1,})(@)"#,
            )
            .unwrap(),
            quoted_double_kv: Regex::new(&format!(
                r#"(?i)(^|[\s{{,(\[])({key_group}")((?:[^"\\]|\\.)+)(")"#
            ))
            .unwrap(),
            quoted_single_kv: Regex::new(&format!(
                r#"(?i)(^|[\s{{,(\[])({key_group}')((?:[^'\\]|\\.)+)(')"#
            ))
            .unwrap(),
            unquoted_kv: Regex::new(&format!(
                r#"(?i)(^|[\s{{,(\[])({key_group})([^\s"'`,;}}\]]{{3,}})"#
            ))
            .unwrap(),
        }
    })
}

fn is_harmless_placeholder(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "true" | "false" | "null" | "none" | "[redacted]" | "<redacted>" | "redacted" | "****"
    ) || lower.starts_with("[redacted")
}

/// Scrub secrets (PEM keys, Bearer tokens, JWTs, AWS/API keys, URL creds, KV passwords) from text.
pub fn redact_text(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let r = rules();
    let s = r
        .pem_block
        .replace_all(input, "[REDACTED_PRIVATE_KEY]");
    let s = r
        .pem_truncated
        .replace_all(&s, "[REDACTED_PRIVATE_KEY]");
    let s = r.auth_header.replace_all(&s, "${1}[REDACTED]");
    let s = r.standalone_bearer.replace_all(&s, "${1}[REDACTED]");
    let s = r.extra_secret_header.replace_all(&s, "${1}[REDACTED]");
    let s = r.url_creds.replace_all(&s, "${1}[REDACTED]${3}");
    let s = r.url_query_secret.replace_all(&s, "${1}[REDACTED]");
    let s = r.jwt.replace_all(&s, "[REDACTED_JWT]");
    let s = r.aws_access.replace_all(&s, "[REDACTED_AWS_KEY]");
    let s = r.api_keys.replace_all(&s, "[REDACTED_API_KEY]");

    let s = r
        .quoted_double_kv
        .replace_all(&s, |caps: &regex::Captures| {
            let val = &caps[4];
            if is_harmless_placeholder(val) {
                caps[0].to_string()
            } else {
                format!("{}{}[REDACTED]{}", &caps[1], &caps[2], &caps[5])
            }
        });
    let s = r
        .quoted_single_kv
        .replace_all(&s, |caps: &regex::Captures| {
            let val = &caps[4];
            if is_harmless_placeholder(val) {
                caps[0].to_string()
            } else {
                format!("{}{}[REDACTED]{}", &caps[1], &caps[2], &caps[5])
            }
        });
    let s = r.unquoted_kv.replace_all(&s, |caps: &regex::Captures| {
        let val = &caps[4];
        if is_harmless_placeholder(val) {
            caps[0].to_string()
        } else {
            format!("{}{}[REDACTED]", &caps[1], &caps[2])
        }
    });

    s.into_owned()
}

fn is_sensitive_json_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "password"
            | "passwd"
            | "passphrase"
            | "secret"
            | "token"
            | "api_key"
            | "apikey"
            | "access_token"
            | "auth_token"
            | "refresh_token"
            | "private_key"
            | "secret_key"
            | "client_secret"
            | "authorization"
            | "mysql_pwd"
            | "pgpassword"
            | "redis_password"
    ) || lower.ends_with("_password")
        || lower.ends_with("_passwd")
        || lower.ends_with("_secret")
        || lower.ends_with("_token")
        || lower.ends_with("_api_key")
        || lower.ends_with("_apikey")
        || lower.ends_with("_private_key")
}

/// Recursively redact secrets in a `serde_json::Value` while preserving structure.
pub fn redact_json_value(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(redact_text(s)),
        Value::Array(items) => Value::Array(items.iter().map(redact_json_value).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if is_sensitive_json_key(k) && !matches!(v, Value::Bool(_) | Value::Null) {
                    out.insert(k.clone(), Value::String("[REDACTED]".to_string()));
                } else {
                    out.insert(k.clone(), redact_json_value(v));
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}
