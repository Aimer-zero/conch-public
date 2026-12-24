//! Enterprise Networking & Air-Gapped Offline Mode configuration.
//!
//! Persists Air-Gapped mode (disables external update checks / remote lookups),
//! PAC / System / Manual HTTP proxy preferences, and custom PEM CA certificate
//! trust paths cleanly in SQLite (`enterprise.network.v1`), and propagates those
//! settings into both `reqwest` (LLM / HTTP clients) and `kube-client` TLS/proxy
//! pools at runtime.

use crate::store::Store;
use base64::{engine::general_purpose::STANDARD as BASE64_STD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{Mutex, OnceLock, RwLock},
    time::{Duration, Instant},
};
use tauri::State;

pub const ENTERPRISE_NETWORK_KEY: &str = "enterprise.network.v1";
const MAX_CA_FILE_BYTES: usize = 512 * 1024;
const PAC_CACHE_TTL: Duration = Duration::from_secs(300);

static RUNTIME_CONFIG: OnceLock<RwLock<EnterpriseNetworkConfig>> = OnceLock::new();
static PAC_CACHE: OnceLock<Mutex<HashMap<String, (Instant, String)>>> = OnceLock::new();

fn runtime_slot() -> &'static RwLock<EnterpriseNetworkConfig> {
    RUNTIME_CONFIG.get_or_init(|| RwLock::new(EnterpriseNetworkConfig::default()))
}

fn pac_cache() -> &'static Mutex<HashMap<String, (Instant, String)>> {
    PAC_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn default_proxy_mode() -> String {
    "system".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EnterpriseNetworkConfig {
    #[serde(default)]
    pub air_gapped: bool,
    /// `"system" | "none" | "manual" | "pac"`
    #[serde(default = "default_proxy_mode")]
    pub proxy_mode: String,
    #[serde(default)]
    pub proxy_url: String,
    #[serde(default)]
    pub pac_url: String,
    #[serde(default)]
    pub custom_ca_paths: Vec<String>,
}

impl Default for EnterpriseNetworkConfig {
    fn default() -> Self {
        Self {
            air_gapped: false,
            proxy_mode: "system".into(),
            proxy_url: String::new(),
            pac_url: String::new(),
            custom_ca_paths: Vec::new(),
        }
    }
}

pub fn load_config(store: &Store) -> EnterpriseNetworkConfig {
    store
        .setting_get(ENTERPRISE_NETWORK_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<EnterpriseNetworkConfig>(&raw).ok())
        .unwrap_or_default()
}

/// Hydrates the in-memory runtime snapshot from SQLite during app startup.
pub fn init_from_store(store: &Store) {
    let cfg = load_config(store);
    if let Ok(mut guard) = runtime_slot().write() {
        *guard = cfg;
    }
}

/// Returns the current active enterprise network configuration.
pub fn runtime_config() -> EnterpriseNetworkConfig {
    runtime_slot()
        .read()
        .map(|g| g.clone())
        .unwrap_or_default()
}

/// Updates the active in-memory snapshot and evicts pooled Kubernetes clients
/// so CA / proxy changes take effect immediately.
pub fn set_runtime_config(cfg: EnterpriseNetworkConfig) {
    if let Ok(mut guard) = runtime_slot().write() {
        *guard = cfg;
    }
    if let Ok(mut cache) = pac_cache().lock() {
        cache.clear();
    }
    crate::kube::client_pool::invalidate_all();
}

pub fn is_air_gapped(store: &Store) -> bool {
    load_config(store).air_gapped
}

/// Parses one or more X.509 certificates from a PEM bundle into DER byte vectors.
/// Strictly refuses bundles containing any `PRIVATE KEY` block.
pub fn parse_pem_certificates_der(pem: &str) -> Result<Vec<Vec<u8>>, String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";

    if pem.len() > MAX_CA_FILE_BYTES {
        return Err("CA 证书文件超过 512 KiB 上限。".into());
    }
    if pem.contains("PRIVATE KEY") {
        return Err("安全拒绝：CA 信任库文件不得包含私钥（PRIVATE KEY）。".into());
    }

    let mut certs = Vec::new();
    let mut rest = pem;
    while let Some(start_idx) = rest.find(BEGIN) {
        let after_begin = &rest[start_idx + BEGIN.len()..];
        let Some(end_idx) = after_begin.find(END) else {
            return Err("所选 PEM 证书存在未闭合的 CERTIFICATE 区块。".into());
        };
        let b64: String = after_begin[..end_idx]
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        if b64.is_empty() {
            return Err("所选 PEM 证书内容为空。".into());
        }
        let der = BASE64_STD
            .decode(b64.as_bytes())
            .map_err(|_| "所选 PEM 证书 Base64 编码无效。".to_string())?;
        certs.push(der);
        rest = &after_begin[end_idx + END.len()..];
    }

    if certs.is_empty() {
        return Err("所选文件不是有效的 PEM X.509 证书（缺少 BEGIN CERTIFICATE 标记）。".into());
    }
    Ok(certs)
}

pub fn validate_ca_file(path: &str) -> Result<String, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(char::is_control) {
        return Err("CA 证书路径无效。".into());
    }
    let p = Path::new(trimmed);
    if !p.is_file() {
        return Err(format!("找不到 CA 证书文件：{trimmed}"));
    }
    let content = fs::read_to_string(p).map_err(|e| format!("读取 CA 证书失败：{e}"))?;
    let _ = parse_pem_certificates_der(&content)?;
    Ok(trimmed.to_string())
}

/// Loads all configured custom CA PEM files as DER buffers for `kube-client`.
/// Missing or unreadable files are logged and skipped rather than deadlocking all requests.
pub fn load_custom_ca_ders(paths: &[String]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for path in paths {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            continue;
        }
        match fs::read_to_string(trimmed).and_then(|pem| {
            parse_pem_certificates_der(&pem).map_err(std::io::Error::other)
        }) {
            Ok(ders) => out.extend(ders),
            Err(err) => eprintln!("[conch] skipping enterprise CA `{trimmed}`: {err}"),
        }
    }
    out
}

/// Loads all configured custom CA PEM files as `reqwest::Certificate` entries.
pub fn load_custom_ca_reqwest_certs(paths: &[String]) -> Vec<reqwest::Certificate> {
    let mut out = Vec::new();
    for der in load_custom_ca_ders(paths) {
        match reqwest::Certificate::from_der(&der) {
            Ok(cert) => out.push(cert),
            Err(err) => eprintln!("[conch] invalid enterprise CA DER certificate: {err}"),
        }
    }
    out
}

fn is_loopback_target(target_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(target_url) else {
        return false;
    };
    matches!(
        parsed.host_str(),
        Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
    )
}

fn pac_wildcard_match(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let (mut ti, mut pi) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi].eq_ignore_ascii_case(&t[ti])) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn pac_ipv4_in_net(host: &str, net: &str, mask: &str) -> bool {
    let (Ok(h), Ok(n), Ok(m)) = (
        host.parse::<std::net::Ipv4Addr>(),
        net.parse::<std::net::Ipv4Addr>(),
        mask.parse::<std::net::Ipv4Addr>(),
    ) else {
        return false;
    };
    (u32::from(h) & u32::from(m)) == (u32::from(n) & u32::from(m))
}

fn extract_quoted_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != q {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if let Ok(seg) = std::str::from_utf8(&bytes[start..i]) {
                out.push(seg.to_string());
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

fn eval_pac_atom(atom: &str, host: &str, target_url: &str) -> bool {
    let trimmed = atom.trim();
    if let Some(inner) = trimmed.strip_prefix('!') {
        return !eval_pac_atom(inner, host, target_url);
    }
    if trimmed.starts_with("isPlainHostName(") {
        return !host.is_empty() && !host.contains('.');
    }
    if trimmed.starts_with("dnsDomainIs(") {
        let args = extract_quoted_args(trimmed);
        return args
            .first()
            .is_some_and(|dom| host.ends_with(&dom.to_ascii_lowercase()));
    }
    if trimmed.starts_with("localHostOrDomainIs(") {
        let args = extract_quoted_args(trimmed);
        return args.first().is_some_and(|full| {
            let full_l = full.to_ascii_lowercase();
            host == full_l || full_l.starts_with(&format!("{host}."))
        });
    }
    if trimmed.starts_with("shExpMatch(") {
        let args = extract_quoted_args(trimmed);
        if let Some(pattern) = args.last() {
            let subject = if trimmed.contains("(url") || trimmed.contains("( url") {
                target_url
            } else {
                host
            };
            return pac_wildcard_match(subject, pattern);
        }
    }
    if trimmed.starts_with("isInNet(") {
        let args = extract_quoted_args(trimmed);
        if args.len() >= 2 {
            return pac_ipv4_in_net(host, &args[args.len() - 2], &args[args.len() - 1]);
        }
    }
    false
}

fn eval_pac_condition(cond: &str, host: &str, target_url: &str) -> bool {
    // Support top-level `||` and `&&` combinations cleanly.
    for or_branch in cond.split("||") {
        let and_ok = or_branch
            .split("&&")
            .all(|part| eval_pac_atom(part.trim().trim_matches(|c| c == '(' || c == ')'), host, target_url));
        if and_ok {
            return true;
        }
    }
    false
}

fn parse_pac_directive(directive_str: &str) -> Option<String> {
    for entry in directive_str.split(';') {
        let token = entry.trim();
        if token.is_empty() {
            continue;
        }
        if token.eq_ignore_ascii_case("DIRECT") {
            return None;
        }
        let mut parts = token.split_whitespace();
        let Some(scheme) = parts.next() else {
            continue;
        };
        let Some(addr) = parts.next() else {
            continue;
        };
        if addr.chars().any(char::is_control) {
            continue;
        }
        let normalized = match scheme.to_ascii_uppercase().as_str() {
            "PROXY" | "HTTP" => format!("http://{addr}"),
            "HTTPS" => format!("https://{addr}"),
            "SOCKS" | "SOCKS4" | "SOCKS5" => format!("socks5h://{addr}"),
            _ => continue,
        };
        if url::Url::parse(&normalized).is_ok() {
            return Some(normalized);
        }
    }
    None
}

fn extract_first_return_directive(segment: &str) -> Option<&str> {
    let ret_idx = segment.find("return")?;
    let after_ret = segment[ret_idx + "return".len()..].trim_start();
    let q = after_ret.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let end = after_ret[1..].find(q)?;
    Some(after_ret[1..1 + end].trim())
}

/// Strip `//` line comments ONLY outside quoted strings (`"..."` / `'...'`) so
/// URL patterns like `shExpMatch(url, "https://*.corp.internal/*")` are never truncated.
fn strip_pac_line_comments(script: &str) -> String {
    let mut out = String::with_capacity(script.len());
    for line in script.lines() {
        let mut quote: Option<char> = None;
        let mut escaped = false;
        let mut chars = line.chars().peekable();
        while let Some(ch) = chars.next() {
            if let Some(q) = quote {
                out.push(ch);
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            } else if ch == '"' || ch == '\'' {
                quote = Some(ch);
                out.push(ch);
            } else if ch == '/' && chars.peek() == Some(&'/') {
                break;
            } else {
                out.push(ch);
            }
        }
        out.push('\n');
    }
    out
}

/// Safe, zero-JS-eval PAC parser supporting standard `FindProxyForURL` conditions
/// (`isPlainHostName`, `dnsDomainIs`, `localHostOrDomainIs`, `shExpMatch`, `isInNet`)
/// and directives (`DIRECT`, `PROXY`, `HTTPS`, `SOCKS`, `SOCKS5`) evaluated in order.
pub fn parse_pac_proxy_for_host(pac_script: &str, target_host: &str) -> Option<String> {
    let host = target_host
        .trim()
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    if matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") {
        return None;
    }
    let synthetic_url = format!("https://{host}/");

    // Strip `//` line comments safely without truncating `http://` or `https://` inside strings.
    let cleaned = strip_pac_line_comments(pac_script);

    // 1. Evaluate `if (<cond>) { return "..."; }` or `if (<cond>) return "...";` statements in order.
    let mut scan = cleaned.as_str();
    let mut last_unconditional_tail = cleaned.as_str();
    while let Some(if_pos) = scan.find("if") {
        let prev_ok = if_pos == 0
            || !scan.as_bytes()[if_pos - 1].is_ascii_alphanumeric();
        let after_if = scan[if_pos + 2..].trim_start();
        if !prev_ok || !after_if.starts_with('(') {
            scan = &scan[if_pos + 2..];
            continue;
        }
        // Find matching ')' for condition
        let mut depth = 0i32;
        let mut cond_end = None;
        for (idx, ch) in after_if.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        cond_end = Some(idx);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(ce) = cond_end else {
            break;
        };
        let cond = &after_if[1..ce];
        let body_start = after_if[ce + 1..].trim_start();
        let (body, remainder) = if let Some(braced) = body_start.strip_prefix('{') {
            if let Some(close) = braced.find('}') {
                (&braced[..close], &braced[close + 1..])
            } else {
                (braced, "")
            }
        } else if let Some(semi) = body_start.find(';') {
            (&body_start[..=semi], &body_start[semi + 1..])
        } else {
            (body_start, "")
        };

        if eval_pac_condition(cond, &host, &synthetic_url) {
            if let Some(dir) = extract_first_return_directive(body) {
                return parse_pac_directive(dir);
            }
        }
        scan = remainder;
        last_unconditional_tail = remainder;
    }

    // 2. Fallback to the unconditional default `return "..."` after conditional blocks.
    if let Some(dir) = extract_first_return_directive(last_unconditional_tail)
        .or_else(|| extract_first_return_directive(&cleaned))
    {
        return parse_pac_directive(dir);
    }
    None
}

async fn fetch_pac_script(pac_url: &str) -> Option<String> {
    let trimmed = pac_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(cache) = pac_cache().lock() {
        if let Some((fetched_at, body)) = cache.get(trimmed) {
            if fetched_at.elapsed() < PAC_CACHE_TTL {
                return Some(body.clone());
            }
        }
    }

    let body = if let Some(path_str) = trimmed.strip_prefix("file://") {
        let path = url::Url::parse(trimmed)
            .ok()
            .and_then(|u| u.to_file_path().ok())
            .unwrap_or_else(|| Path::new(path_str).to_path_buf());
        fs::read_to_string(path).ok()?
    } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let cfg = runtime_config();
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(5));
        for cert in load_custom_ca_reqwest_certs(&cfg.custom_ca_paths) {
            builder = builder.add_root_certificate(cert);
        }
        let client = builder.build().ok()?;
        let resp = client.get(trimmed).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let text = resp.text().await.ok()?;
        if text.len() > 256 * 1024 {
            return None;
        }
        text
    } else {
        return None;
    };

    if let Ok(mut cache) = pac_cache().lock() {
        cache.insert(trimmed.to_string(), (Instant::now(), body.clone()));
    }
    Some(body)
}

/// Resolves the effective proxy URL for `target_url` under the given enterprise config.
/// Returns `Ok(Some(url))` for an explicit proxy, or `Ok(None)` for direct / system mode.
pub async fn resolve_proxy_for_url(
    cfg: &EnterpriseNetworkConfig,
    target_url: &str,
) -> Option<String> {
    if is_loopback_target(target_url) {
        return None;
    }
    match cfg.proxy_mode.as_str() {
        "manual" => {
            let trimmed = cfg.proxy_url.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        "pac" => {
            let host = url::Url::parse(target_url)
                .ok()
                .and_then(|u| u.host_str().map(|s| s.to_string()))
                .unwrap_or_default();
            let script = fetch_pac_script(&cfg.pac_url).await?;
            parse_pac_proxy_for_host(&script, &host)
        }
        _ => None,
    }
}

/// Applies active Enterprise custom CA certificates and proxy mode to a `reqwest::ClientBuilder`.
/// An explicit per-profile `override_proxy` (e.g. from an LLM profile) takes precedence over
/// global enterprise proxy settings while still inheriting custom enterprise CA certificates.
pub async fn apply_to_reqwest_builder(
    mut builder: reqwest::ClientBuilder,
    target_url: &str,
    override_proxy: Option<&str>,
) -> Result<reqwest::ClientBuilder, String> {
    let cfg = runtime_config();
    for cert in load_custom_ca_reqwest_certs(&cfg.custom_ca_paths) {
        builder = builder.add_root_certificate(cert);
    }

    if let Some(proxy_url) = override_proxy.filter(|s| !s.trim().is_empty()) {
        let proxy = reqwest::Proxy::all(proxy_url)
            .map_err(|e| format!("代理配置无效：{e}"))?;
        return Ok(builder.proxy(proxy));
    }

    if is_loopback_target(target_url) {
        return Ok(builder.no_proxy());
    }

    match cfg.proxy_mode.as_str() {
        "none" => Ok(builder.no_proxy()),
        "manual" | "pac" => {
            if let Some(proxy_url) = resolve_proxy_for_url(&cfg, target_url).await {
                let proxy = reqwest::Proxy::all(&proxy_url)
                    .map_err(|e| format!("企业代理配置无效：{e}"))?;
                Ok(builder.proxy(proxy))
            } else {
                Ok(builder.no_proxy())
            }
        }
        // "system": let reqwest honor OS/environment proxy settings
        _ => Ok(builder),
    }
}

/// Applies active Enterprise custom CA certificates and proxy settings into a `kube_client::Config`.
/// Respects `NO_PROXY` bypass rules and preserves cluster-specific CA certificates from kubeconfig.
pub async fn apply_to_kube_config(cfg: &mut kube_client::Config, bypass_proxy: bool) {
    let net = runtime_config();
    let extra_ders = load_custom_ca_ders(&net.custom_ca_paths);
    if !extra_ders.is_empty() {
        let bundle = cfg.root_cert.get_or_insert_with(Vec::new);
        bundle.extend(extra_ders);
    }

    if bypass_proxy || net.proxy_mode == "none" {
        cfg.proxy_url = None;
        return;
    }

    if matches!(net.proxy_mode.as_str(), "manual" | "pac") {
        let target_url = cfg.cluster_url.to_string();
        if let Some(proxy_str) = resolve_proxy_for_url(&net, &target_url).await {
            if let Ok(uri) = proxy_str.parse::<http::Uri>() {
                cfg.proxy_url = Some(uri);
            }
        } else if net.proxy_mode == "pac" {
            cfg.proxy_url = None;
        }
    }
}

pub fn validate_config(cfg: &EnterpriseNetworkConfig) -> Result<(), String> {
    if !matches!(cfg.proxy_mode.as_str(), "system" | "none" | "manual" | "pac") {
        return Err("代理模式无效（仅支持 system / none / manual / pac）。".into());
    }
    if cfg.proxy_mode == "manual" {
        let u = cfg.proxy_url.trim();
        if u.is_empty()
            || (!u.starts_with("http://")
                && !u.starts_with("https://")
                && !u.starts_with("socks5://")
                && !u.starts_with("socks5h://"))
        {
            return Err("手动代理地址必须以 http://、https:// 或 socks5:// 开头。".into());
        }
    }
    if cfg.proxy_mode == "pac" {
        let u = cfg.pac_url.trim();
        if u.is_empty()
            || (!u.starts_with("http://")
                && !u.starts_with("https://")
                && !u.starts_with("file://"))
        {
            return Err("PAC 脚本地址必须以 http://、https:// 或 file:// 开头。".into());
        }
    }
    if cfg.custom_ca_paths.len() > 32 {
        return Err("自定义 CA 证书数量不能超过 32 个。".into());
    }
    for path in &cfg.custom_ca_paths {
        if path.trim().is_empty() || path.chars().any(char::is_control) {
            return Err("自定义 CA 证书路径包含非法字符。".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub fn enterprise_network_get(
    store: State<'_, Mutex<Store>>,
) -> Result<EnterpriseNetworkConfig, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    let cfg = load_config(&s);
    if let Ok(mut guard) = runtime_slot().write() {
        *guard = cfg.clone();
    }
    Ok(cfg)
}

#[tauri::command]
pub fn enterprise_network_save(
    store: State<'_, Mutex<Store>>,
    config: EnterpriseNetworkConfig,
) -> Result<EnterpriseNetworkConfig, String> {
    validate_config(&config)?;
    let s = store.lock().map_err(|e| e.to_string())?;
    let raw = serde_json::to_string(&config).map_err(|e| e.to_string())?;
    s.setting_set(ENTERPRISE_NETWORK_KEY, &raw)?;
    drop(s);
    set_runtime_config(config.clone());
    Ok(config)
}

#[tauri::command]
pub fn enterprise_network_add_ca(
    store: State<'_, Mutex<Store>>,
    path: String,
) -> Result<EnterpriseNetworkConfig, String> {
    let validated = validate_ca_file(&path)?;
    let s = store.lock().map_err(|e| e.to_string())?;
    let mut cfg = load_config(&s);
    if !cfg.custom_ca_paths.contains(&validated) {
        if cfg.custom_ca_paths.len() >= 32 {
            return Err("自定义 CA 证书数量已达上限（32）。".into());
        }
        cfg.custom_ca_paths.push(validated);
    }
    let raw = serde_json::to_string(&cfg).map_err(|e| e.to_string())?;
    s.setting_set(ENTERPRISE_NETWORK_KEY, &raw)?;
    drop(s);
    set_runtime_config(cfg.clone());
    Ok(cfg)
}
