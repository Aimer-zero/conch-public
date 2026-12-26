//! Local non-executing SSH session importers.
//!
//! Only connection metadata (alias, host, port, username, group, key path) is parsed.
//! Proprietary encrypted/plaintext passwords are never imported into SQLite.


use crate::store::{HostInput, Store};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::State;

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SCAN_FILES: usize = 500;
const MAX_ENTRIES: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportedHost {
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub group_name: String,
    #[serde(default)]
    pub key_path: Option<String>,
    pub source_client: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientImportPreview {
    pub client: String,
    pub source_path: String,
    pub entries: Vec<ImportedHost>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientImportResult {
    pub saved: usize,
    pub skipped: usize,
}

fn clean_text(raw: &str, max_len: usize) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_len)
        .collect()
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('-')
        && !host.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn make_entry(
    client: &str,
    alias: &str,
    host: &str,
    port: u16,
    username: &str,
    group_name: &str,
    key_path: Option<&str>,
) -> Option<ImportedHost> {
    let host = clean_text(host, 253);
    if !valid_host(&host) || port == 0 {
        return None;
    }
    let alias = {
        let a = clean_text(alias, 120);
        if a.is_empty() { host.clone() } else { a }
    };
    let username = {
        let u = clean_text(username, 120);
        if u.is_empty() { "root".into() } else { u }
    };
    let group_name = clean_text(group_name, 80);
    let key_path = key_path
        .map(|p| clean_text(p, 512))
        .filter(|p| !p.is_empty());
    Some(ImportedHost {
        alias,
        host,
        port,
        username,
        group_name,
        key_path,
        source_client: client.to_string(),
    })
}

/// Parse a single `.xsh` INI file (UTF-8 or UTF-16 LE BOM).
pub fn parse_xshell_content(
    text: &str,
    fallback_alias: &str,
    group_name: &str,
) -> Option<ImportedHost> {
    let mut section = String::new();
    let mut host = String::new();
    let mut port: u16 = 22;
    let mut username = String::new();
    let mut protocol = String::from("SSH");

    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_uppercase();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        match (section.as_str(), key.as_str()) {
            ("CONNECTION", "host") => host = val.to_string(),
            ("CONNECTION", "port") => {
                if let Ok(p) = val.parse::<u16>() {
                    port = p;
                }
            }
            ("CONNECTION", "protocol") => protocol = val.to_ascii_uppercase(),
            ("CONNECTION:AUTHENTICATION", "username") => username = val.to_string(),
            _ => {}
        }
    }

    if protocol != "SSH" && !protocol.is_empty() {
        return None;
    }
    make_entry("xshell", fallback_alias, &host, port, &username, group_name, None)
}

/// Parse session JSON (single connection file or exported array).
pub fn parse_finalshell_json(
    text: &str,
    fallback_alias: &str,
    group_name: &str,
) -> (Vec<ImportedHost>, Vec<String>) {
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    let clean_text = text.trim_start_matches('\u{feff}');
    let Ok(val) = serde_json::from_str::<serde_json::Value>(clean_text) else {
        warnings.push(format!("{fallback_alias}：JSON 格式无效，已跳过"));
        return (entries, warnings);
    };
    let items: Vec<&serde_json::Value> = match &val {
        serde_json::Value::Array(arr) => arr.iter().collect(),
        serde_json::Value::Object(map) => {
            if let Some(arr) = map.get("connections").and_then(|v| v.as_array()) {
                arr.iter().collect()
            } else {
                vec![&val]
            }
        }
        _ => vec![],
    };
    for item in items.into_iter().take(MAX_ENTRIES) {
        let Some(obj) = item.as_object() else { continue };
        // Session type=101 (or absent) is SSH; skip RDP (102) and folder nodes.
        if let Some(kind) = obj.get("type") {
            let is_ssh = match kind {
                serde_json::Value::Number(n) => n.as_u64() == Some(101),
                serde_json::Value::String(s) => {
                    let t = s.trim();
                    t.is_empty() || t == "101" || t.eq_ignore_ascii_case("ssh")
                }
                serde_json::Value::Null => true,
                _ => false,
            };
            if !is_ssh {
                continue;
            }
        }
        let host = obj
            .get("host")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if host.trim().is_empty() {
            continue;
        }
        let alias = obj
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_alias);
        let port = obj
            .get("port")
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .and_then(|p| u16::try_from(p).ok())
            .unwrap_or(22);
        let user = obj
            .get("user_name")
            .or_else(|| obj.get("username"))
            .or_else(|| obj.get("user"))
            .and_then(|v| v.as_str())
            .unwrap_or("root");
        let grp = obj
            .get("group")
            .or_else(|| obj.get("group_name"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(group_name);
        if let Some(e) = make_entry("finalshell", alias, host, port, user, grp, None) {
            entries.push(e);
        }
    }
    (entries, warnings)
}

/// Parse a session export in JSON or CSV format.
pub fn parse_termius(text: &str) -> (Vec<ImportedHost>, Vec<String>) {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return parse_termius_json(trimmed);
    }
    parse_termius_csv(trimmed)
}

fn parse_termius_json(text: &str) -> (Vec<ImportedHost>, Vec<String>) {
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    let Ok(val) = serde_json::from_str::<serde_json::Value>(text) else {
        warnings.push("Termius JSON 格式无效".into());
        return (entries, warnings);
    };
    let arr = val
        .as_array()
        .or_else(|| val.get("hosts").and_then(|v| v.as_array()))
        .or_else(|| val.get("data").and_then(|v| v.as_array()));
    let Some(items) = arr else {
        warnings.push("Termius JSON 中未找到 hosts 数组".into());
        return (entries, warnings);
    };
    for item in items.iter().take(MAX_ENTRIES) {
        let Some(obj) = item.as_object() else { continue };
        let host = obj
            .get("address")
            .or_else(|| obj.get("hostname"))
            .or_else(|| obj.get("host"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let alias = obj
            .get("label")
            .or_else(|| obj.get("name"))
            .or_else(|| obj.get("alias"))
            .and_then(|v| v.as_str())
            .unwrap_or(host);
        let port = obj
            .get("port")
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .and_then(|p| u16::try_from(p).ok())
            .unwrap_or(22);
        let user = obj
            .get("username")
            .or_else(|| obj.get("user"))
            .and_then(|v| v.as_str())
            .unwrap_or("root");
        let group = obj
            .get("group")
            .or_else(|| obj.get("groups"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if let Some(e) = make_entry("termius", alias, host, port, user, group, None) {
            entries.push(e);
        }
    }
    (entries, warnings)
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == ',' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

fn parse_termius_csv(text: &str) -> (Vec<ImportedHost>, Vec<String>) {
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(header_line) = lines.next() else {
        warnings.push("CSV 文件为空".into());
        return (entries, warnings);
    };
    let headers: Vec<String> = split_csv_line(header_line)
        .into_iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();
    let idx = |names: &[&str]| headers.iter().position(|h| names.contains(&h.as_str()));
    let host_i = idx(&["hostname", "address", "host", "ip"]);
    let label_i = idx(&["label", "name", "alias"]);
    let port_i = idx(&["port"]);
    let user_i = idx(&["username", "user"]);
    let group_i = idx(&["groups", "group", "folder"]);

    let Some(host_i) = host_i else {
        warnings.push("CSV 缺少 Hostname / Address 列".into());
        return (entries, warnings);
    };
    for line in lines.take(MAX_ENTRIES) {
        let cols = split_csv_line(line);
        let get = |i: Option<usize>| i.and_then(|p| cols.get(p)).map(String::as_str).unwrap_or("");
        let host = get(Some(host_i));
        let alias = get(label_i);
        let port = get(port_i).trim().parse::<u16>().unwrap_or(22);
        let user = get(user_i);
        let group = get(group_i);
        if let Some(e) = make_entry("termius", alias, host, port, user, group, None) {
            entries.push(e);
        }
    }
    (entries, warnings)
}

/// Parse `config.yaml` SSH profiles.
pub fn parse_tabby_yaml(text: &str) -> (Vec<ImportedHost>, Vec<String>) {
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    let Ok(root) = serde_saphyr::from_str::<serde_json::Value>(text) else {
        warnings.push("Tabby YAML 格式无效".into());
        return (entries, warnings);
    };
    let Some(profiles) = root.get("profiles").and_then(|v| v.as_array()) else {
        warnings.push("Tabby 配置中未找到 profiles 列表".into());
        return (entries, warnings);
    };
    for p in profiles.iter().take(MAX_ENTRIES) {
        let Some(obj) = p.as_object() else { continue };
        let kind = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if kind != "ssh" {
            continue;
        }
        let Some(opts) = obj.get("options").and_then(|v| v.as_object()) else {
            continue;
        };
        let host = opts.get("host").and_then(|v| v.as_str()).unwrap_or("");
        let port = opts
            .get("port")
            .and_then(|v| v.as_u64())
            .and_then(|n| u16::try_from(n).ok())
            .unwrap_or(22);
        let user = opts.get("user").and_then(|v| v.as_str()).unwrap_or("root");
        let alias = obj.get("name").and_then(|v| v.as_str()).unwrap_or(host);
        let group = obj.get("group").and_then(|v| v.as_str()).unwrap_or("");
        let key_path_owned = opts
            .get("privateKeys")
            .and_then(|v| v.as_array())
            .and_then(|a| a.iter().filter_map(|v| v.as_str()).find_map(normalize_tabby_key_path));
        if let Some(e) = make_entry("tabby", alias, host, port, user, group, key_path_owned.as_deref()) {
            entries.push(e);
        }
    }
    (entries, warnings)
}

fn normalize_tabby_key_path(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix("file://") {
        let decoded = rest.replace("%20", " ");
        // Strip leading slash on Windows drive paths like /C:/Users/...
        let trimmed = if decoded.len() >= 3
            && decoded.as_bytes()[0] == b'/'
            && decoded.as_bytes()[1].is_ascii_alphabetic()
            && decoded.as_bytes()[2] == b':'
        {
            &decoded[1..]
        } else {
            &decoded
        };
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    if s.contains("://") {
        // Ignore vault:// or other non-filesystem key URIs.
        return None;
    }
    Some(s.to_string())
}

fn read_text_bounded(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("无法读取文件：{e}"))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err("文件超过 4 MiB 上限，已跳过".into());
    }
    let bytes = fs::read(path).map_err(|e| format!("读取失败：{e}"))?;
    // Handle UTF-16 LE BOM files.
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() >= 4 {
        // 保持与原有导入行为一致，忽略末尾不足一个 UTF-16 码元的单字节。
        let (pairs, _) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = pairs
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        return Ok(String::from_utf16_lossy(&units));
    }
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}

fn collect_files(
    scan_root: &Path,
    current: &Path,
    ext: &str,
    out: &mut Vec<(PathBuf, String)>,
    depth: usize,
) {
    if depth > 4 || out.len() >= MAX_SCAN_FILES {
        return;
    }
    if current.is_file() {
        out.push((current.to_path_buf(), String::new()));
        return;
    }
    let Ok(rd) = fs::read_dir(current) else { return };
    for entry in rd.flatten() {
        if out.len() >= MAX_SCAN_FILES {
            break;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_files(scan_root, &path, ext, out, depth + 1);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            let grp = path
                .parent()
                .filter(|p| *p != scan_root)
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            out.push((path, grp));
        }
    }
}

pub fn scan_client_path(client: &str, path: &Path) -> Result<ClientImportPreview, String> {
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    match client {
        "xshell" => {
            let mut files = Vec::new();
            collect_files(path, path, "xsh", &mut files, 0);
            for (file, grp) in files {
                let stem = file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("xshell");
                match read_text_bounded(&file) {
                    Ok(text) => {
                        if let Some(e) = parse_xshell_content(&text, stem, &grp) {
                            entries.push(e);
                        }
                    }
                    Err(e) => warnings.push(format!("{stem}：{e}")),
                }
            }
        }
        "finalshell" => {
            let mut files = Vec::new();
            collect_files(path, path, "json", &mut files, 0);
            for (file, grp) in files {
                let stem = file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("finalshell");
                match read_text_bounded(&file) {
                    Ok(text) => {
                        let (mut e, mut w) = parse_finalshell_json(&text, stem, &grp);
                        entries.append(&mut e);
                        warnings.append(&mut w);
                    }
                    Err(e) => warnings.push(format!("{stem}：{e}")),
                }
            }
        }
        "termius" => {
            let text = read_text_bounded(path)?;
            let (e, w) = parse_termius(&text);
            entries = e;
            warnings = w;
        }
        "tabby" => {
            let text = read_text_bounded(path)?;
            let (e, w) = parse_tabby_yaml(&text);
            entries = e;
            warnings = w;
        }
        _ => return Err(format!("不支持的客户端格式：{client}")),
    }
    entries.truncate(MAX_ENTRIES);
    Ok(ClientImportPreview {
        client: client.to_string(),
        source_path: path.display().to_string(),
        entries,
        warnings,
    })
}

#[tauri::command]
pub async fn import_client_pick(
    client: String,
    pick_folder: Option<bool>,
) -> Result<Option<ClientImportPreview>, String> {
    let kind = client.trim().to_ascii_lowercase();
    if !matches!(kind.as_str(), "xshell" | "finalshell" | "termius" | "tabby") {
        return Err("不支持的导入来源（支持 xshell / finalshell / termius / tabby）".into());
    }
    let folder_mode = pick_folder.unwrap_or(matches!(kind.as_str(), "xshell" | "finalshell"));
    let kind_for_dialog = kind.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let dialog = rfd::FileDialog::new();
        if folder_mode {
            dialog
                .set_title(format!("选择 {kind_for_dialog} 会话目录"))
                .pick_folder()
        } else {
            let d = match kind_for_dialog.as_str() {
                "xshell" => dialog.add_filter("Xshell Session", &["xsh"]),
                "finalshell" => dialog.add_filter("FinalShell JSON", &["json"]),
                "termius" => dialog.add_filter("Termius Export", &["json", "csv"]),
                "tabby" => dialog.add_filter("Tabby Config", &["yaml", "yml"]),
                _ => dialog,
            };
            d.set_title(format!("选择 {kind_for_dialog} 配置文件")).pick_file()
        }
    })
    .await
    .map_err(|e| e.to_string())?;

    let Some(path) = picked else {
        return Ok(None);
    };
    let preview = tauri::async_runtime::spawn_blocking(move || scan_client_path(&kind, &path))
        .await
        .map_err(|e| e.to_string())??;
    Ok(Some(preview))
}

#[tauri::command]
pub fn import_client_commit(
    store: State<'_, Mutex<Store>>,
    entries: Vec<ImportedHost>,
) -> Result<ClientImportResult, String> {
    if entries.len() > MAX_ENTRIES {
        return Err("单次最多导入 500 台主机".into());
    }
    let store = store.lock().map_err(|e| e.to_string())?;
    let existing = store.host_list()?;
    let mut seen: HashSet<(String, u16, String)> = existing
        .iter()
        .map(|h| (h.host.to_ascii_lowercase(), h.port, h.username.clone()))
        .collect();
    let mut saved = 0usize;
    let mut skipped = 0usize;
    for item in entries {
        let Some(clean) = make_entry(
            &item.source_client,
            &item.alias,
            &item.host,
            item.port,
            &item.username,
            &item.group_name,
            item.key_path.as_deref(),
        ) else {
            skipped += 1;
            continue;
        };
        let key = (clean.host.to_ascii_lowercase(), clean.port, clean.username.clone());
        if !seen.insert(key) {
            skipped += 1;
            continue;
        }
        let auth_type = if clean.key_path.is_some() { "key" } else { "password" };
        store.host_save(HostInput {
            id: None,
            alias: clean.alias,
            host: clean.host,
            port: clean.port,
            username: clean.username,
            auth_type: auth_type.into(),
            group_name: clean.group_name,
            key_path: clean.key_path,
            jump_host_id: None,
            password: None,
            passphrase: None,
            keepalive_enabled: true,
            keepalive_interval_secs: 30,
            keepalive_max: 3,
            connect_timeout_secs: 15,
            auth_timeout_secs: 30,
            env: None,
            forward_agent: false,
            proxy_type: String::new(),
            proxy_host: String::new(),
            proxy_port: 0,
            proxy_command: String::new(), proxy_username: String::new(), proxy_password: None,
            auto_record: false,
            legacy_crypto: false,
            mosh_mode: "off".into(),
            bastion_single_pty: false,
            certificate_path: None,
            forward_x11: "off".into(),
            file_transfer_mode: "auto".into(),
            ..Default::default()
        })?;
        saved += 1;
    }
    Ok(ClientImportResult { saved, skipped })
}
