//! Import a bounded, non-executing subset of OpenSSH config. First matching value wins.
//! Supports `Include <glob>` expansion (max depth 5, canonical-path cycle guard),
//! non-fatal `Match` block skipping, `ForwardAgent`, and opt-in `ProxyCommand` capture.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

const MAX_INCLUDE_DEPTH: usize = 5;
const MAX_INCLUDED_FILES: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SshHostEntry {
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub identity_file: Option<String>,
    #[serde(default)]
    pub proxy_jump: Option<String>,
    #[serde(default)]
    pub proxy_jumps: Vec<String>,
    #[serde(default)]
    pub keepalive_interval: Option<i64>,
    #[serde(default)]
    pub keepalive_max: Option<i64>,
    #[serde(default)]
    pub connect_timeout: Option<i64>,
    #[serde(default)]
    pub forward_agent: Option<bool>,
    #[serde(default)]
    pub proxy_command: Option<String>,
    #[serde(default)]
    pub certificate_file: Option<String>,
    #[serde(default)]
    pub forward_x11: Option<String>,
}

// Quotes protect spaces and #; no interpolation or shell execution.
fn tokens(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    for c in line.chars() {
        if escaped {
            word.push(c);
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '#' => break,
            c if c.is_whitespace() || c == '=' => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if quote.is_some() || escaped {
        return None;
    }
    if !word.is_empty() {
        words.push(word);
    }
    Some(words)
}

fn pattern(pat: &str, host: &str) -> bool {
    let re = format!(
        "^{}$",
        regex::escape(pat).replace(r"\*", ".*").replace(r"\?", ".")
    );
    regex::Regex::new(&re).is_ok_and(|r| r.is_match(host))
}

fn matches(patterns: &[String], host: &str) -> bool {
    !patterns
        .iter()
        .any(|p| p.strip_prefix('!').is_some_and(|p| pattern(p, host)))
        && patterns
            .iter()
            .filter(|p| !p.starts_with('!'))
            .any(|p| pattern(p, host))
}

fn expand_glob_pattern(base_dir: &Path, raw_pattern: &str) -> Vec<PathBuf> {
    let expanded = crate::ssh::expand_tilde(raw_pattern.trim());
    if expanded.is_empty() || expanded.contains('\0') {
        return Vec::new();
    }
    let raw_path = PathBuf::from(&expanded);
    let full = if raw_path.is_absolute() {
        raw_path
    } else {
        base_dir.join(raw_path)
    };
    let comps: Vec<Component<'_>> = full.components().collect();
    if comps.is_empty() {
        return Vec::new();
    }

    let mut current: Vec<PathBuf> = vec![PathBuf::new()];
    for comp in comps {
        match comp {
            Component::Prefix(p) => {
                for base in &mut current {
                    base.push(p.as_os_str());
                }
            }
            Component::RootDir => {
                for base in &mut current {
                    base.push(Component::RootDir.as_os_str());
                }
            }
            Component::CurDir => {}
            Component::ParentDir => {
                for base in &mut current {
                    base.push("..");
                }
            }
            Component::Normal(seg) => {
                let seg_str = seg.to_string_lossy();
                let has_glob = seg_str.contains(['*', '?']);
                let mut next = Vec::new();
                for base in current {
                    if !has_glob {
                        let candidate = base.join(seg);
                        if candidate.exists() {
                            next.push(candidate);
                        }
                    } else if let Ok(rd) = std::fs::read_dir(&base) {
                        let mut matched: Vec<PathBuf> = rd
                            .flatten()
                            .filter_map(|e| {
                                let name = e.file_name().to_string_lossy().to_string();
                                if pattern(&seg_str, &name) {
                                    Some(e.path())
                                } else {
                                    None
                                }
                            })
                            .collect();
                        matched.sort();
                        next.extend(matched);
                    }
                }
                current = next;
                if current.is_empty() {
                    break;
                }
            }
        }
    }
    let mut files: Vec<PathBuf> = current.into_iter().filter(|p| p.is_file()).collect();
    files.sort();
    files.dedup();
    files
}

type HostBlock = (Vec<String>, Vec<(String, String)>);

struct ParseState {
    blocks: Vec<HostBlock>,
    aliases: Vec<String>,
    warnings: Vec<String>,
    included_count: usize,
}

impl ParseState {
    fn new() -> Self {
        Self {
            blocks: vec![(vec!["*".into()], vec![])],
            aliases: Vec::new(),
            warnings: Vec::new(),
            included_count: 0,
        }
    }

    fn feed_text(
        &mut self,
        text: &str,
        base_dir: Option<&Path>,
        source_label: Option<&str>,
        depth: usize,
        active_stack: &mut HashSet<PathBuf>,
    ) -> bool {
        let mut in_match_block = false;
        let loc_prefix = source_label
            .map(|l| format!("{l} "))
            .unwrap_or_default();
        for (i, line) in text.lines().enumerate() {
            let Some(parts) = tokens(line) else {
                self.warnings.push(format!(
                    "{loc_prefix}第 {} 行引号或转义不完整；请修正后导入",
                    i + 1
                ));
                return false;
            };
            if parts.len() < 2 {
                continue;
            }
            let key = parts[0].to_ascii_lowercase();
            if key == "match" {
                in_match_block = true;
                self.warnings.push(format!(
                    "{loc_prefix}第 {} 行使用 Match 条件块，已跳过该块（其余 Host 正常导入）",
                    i + 1
                ));
                continue;
            }
            if key == "host" {
                in_match_block = false;
                for alias in &parts[1..] {
                    if !alias.contains(['*', '?'])
                        && !alias.starts_with('!')
                        && !self.aliases.contains(alias)
                    {
                        self.aliases.push(alias.clone());
                    }
                }
                self.blocks.push((parts[1..].to_vec(), vec![]));
                continue;
            }
            if in_match_block {
                continue;
            }
            if key == "include" {
                let Some(dir) = base_dir else {
                    self.warnings.push(format!(
                        "{loc_prefix}第 {} 行包含 Include，请使用文件路径导入以展开 Include；已跳过",
                        i + 1
                    ));
                    continue;
                };
                if depth >= MAX_INCLUDE_DEPTH {
                    self.warnings.push(format!(
                        "{loc_prefix}第 {} 行 Include 嵌套深度超过上限（{MAX_INCLUDE_DEPTH}），已跳过",
                        i + 1
                    ));
                    continue;
                }
                for raw_pat in &parts[1..] {
                    let files = expand_glob_pattern(dir, raw_pat);
                    for inc_path in files {
                        if self.included_count >= MAX_INCLUDED_FILES {
                            self.warnings.push(format!(
                                "Include 展开文件数量已达上限（{MAX_INCLUDED_FILES}），其余文件已跳过"
                            ));
                            break;
                        }
                        let canon = std::fs::canonicalize(&inc_path)
                            .unwrap_or_else(|_| inc_path.clone());
                        if !active_stack.insert(canon.clone()) {
                            self.warnings.push(format!(
                                "检测到循环 Include（{}），已跳过",
                                inc_path.display()
                            ));
                            continue;
                        }
                        self.included_count += 1;
                        let inc_label = inc_path.display().to_string();
                        match std::fs::read_to_string(&inc_path) {
                            Ok(inc_text) => {
                                let inc_base = inc_path.parent().unwrap_or(dir);
                                // Start included file with a fresh top-level wildcard scope if needed.
                                let _ = self.feed_text(
                                    &inc_text,
                                    Some(inc_base),
                                    Some(&inc_label),
                                    depth + 1,
                                    active_stack,
                                );
                            }
                            Err(err) => {
                                self.warnings.push(format!(
                                    "无法读取 Include 文件 {inc_label}：{err}"
                                ));
                            }
                        }
                        active_stack.remove(&canon);
                    }
                }
                continue;
            }
            self.blocks
                .last_mut()
                .unwrap()
                .1
                .push((key, parts[1..].join(" ")));
        }
        true
    }

    fn finish(mut self) -> (Vec<SshHostEntry>, Vec<String>) {
        let mut out = Vec::new();
        for alias in self.aliases {
            let mut values = BTreeMap::new();
            for (patterns, options) in &self.blocks {
                if matches(patterns, &alias) {
                    for (k, v) in options {
                        values.entry(k.as_str()).or_insert(v.as_str());
                    }
                }
            }
            let get = |key| values.get(key).copied();
            let proxy_command = get("proxycommand")
                .filter(|v| !v.eq_ignore_ascii_case("none"))
                .map(str::to_owned);
            if let Some(ref cmd) = proxy_command {
                self.warnings.push(format!(
                    "{alias}：包含 ProxyCommand（{cmd}），导入后将保留为显式代理命令（不自动静默直连），请确认命令可信"
                ));
            }
            let jump_raw = get("proxyjump")
                .filter(|v| !v.eq_ignore_ascii_case("none"))
                .map(str::to_owned);
            let mut proxy_jumps: Vec<String> = Vec::new();
            let mut bad_jump = false;
            if let Some(ref raw) = jump_raw {
                for hop in raw.split(',') {
                    let h = hop.trim();
                    if h.is_empty() || h.contains(['@', ':', ' ', '%']) {
                        bad_jump = true;
                        break;
                    }
                    proxy_jumps.push(h.to_string());
                }
            }
            if bad_jump || proxy_jumps.len() > 8 {
                self.warnings.push(format!(
                    "{alias}：ProxyJump 仅支持逗号分隔的 Host 别名（最多 8 跳），不支持内联 user@host:port，已跳过"
                ));
                continue;
            }
            let jump = if proxy_jumps.len() == 1 {
                Some(proxy_jumps[0].clone())
            } else {
                None
            };
            let host = get("hostname").unwrap_or(&alias).replace("%h", &alias);
            let identity = get("identityfile")
                .filter(|v| !v.eq_ignore_ascii_case("none"))
                .map(str::to_owned);
            let certificate_file = get("certificatefile")
                .filter(|v| !v.eq_ignore_ascii_case("none"))
                .map(str::to_owned);
            if host.contains('%')
                || identity.as_ref().is_some_and(|p| p.contains('%'))
                || certificate_file.as_ref().is_some_and(|p| p.contains('%'))
            {
                self.warnings
                    .push(format!("{alias}：包含尚未支持的路径或主机占位符，已跳过"));
                continue;
            }
            let port = get("port")
                .unwrap_or("22")
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0);
            let number = |key, max| {
                get(key)
                    .and_then(|v| v.parse::<i64>().ok())
                    .filter(|v| *v >= 0 && *v <= max)
            };
            if port.is_none() {
                self.warnings.push(format!("{alias}：端口无效，已跳过"));
                continue;
            }
            let parse_bool = |v: &str| -> Option<bool> {
                if v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true") {
                    Some(true)
                } else if v.eq_ignore_ascii_case("no") || v.eq_ignore_ascii_case("false") {
                    Some(false)
                } else {
                    None
                }
            };
            let forward_agent = get("forwardagent").and_then(parse_bool);
            let fx11 = get("forwardx11").and_then(parse_bool);
            let fx11_trusted = get("forwardx11trusted").and_then(parse_bool);
            let forward_x11 = match (fx11, fx11_trusted) {
                (Some(false), _) => Some("off".into()),
                (Some(true), Some(true)) => Some("trusted".into()),
                (Some(true), _) => Some("untrusted".into()),
                (None, Some(true)) => Some("trusted".into()),
                _ => None,
            };
            out.push(SshHostEntry {
                alias,
                host,
                port: port.unwrap(),
                username: get("user").map(str::to_owned),
                identity_file: identity,
                proxy_jump: jump,
                proxy_jumps,
                keepalive_interval: number("serveraliveinterval", 3600),
                keepalive_max: number("serveralivecountmax", 100),
                connect_timeout: number("connecttimeout", 300),
                forward_agent,
                proxy_command,
                certificate_file,
                forward_x11,
            });
        }
        loop {
            let names: Vec<_> = out.iter().map(|e| e.alias.clone()).collect();
            let before = out.len();
            out.retain(|e| {
                let missing_single = e.proxy_jump.as_ref().is_some_and(|j| !names.contains(j));
                let missing_multi = e.proxy_jumps.iter().any(|j| !names.contains(j));
                let missing = missing_single || missing_multi;
                if missing {
                    self.warnings.push(format!(
                        "{}：跳板未在本次可导入 Host 中，已跳过以避免直连",
                        e.alias
                    ));
                }
                !missing
            });
            if out.len() == before {
                break;
            }
        }
        (out, self.warnings)
    }
}

pub fn parse(text: &str) -> Vec<SshHostEntry> {
    parse_with_warnings(text).0
}

pub fn parse_with_warnings(text: &str) -> (Vec<SshHostEntry>, Vec<String>) {
    let mut state = ParseState::new();
    let mut stack = HashSet::new();
    if !state.feed_text(text, None, None, 0, &mut stack) {
        return (vec![], state.warnings);
    }
    state.finish()
}

/// Parse an OpenSSH config file on disk, expanding `Include <glob>` relative to the config's parent
/// directory (e.g. `~/.ssh`) with max depth 5 and canonical-path cycle protection.
pub fn parse_file_with_warnings(path: &Path) -> Result<(Vec<SshHostEntry>, Vec<String>), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut state = ParseState::new();
    let mut stack = HashSet::new();
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    stack.insert(canon);
    if !state.feed_text(&text, Some(base_dir), None, 0, &mut stack) {
        return Ok((vec![], state.warnings));
    }
    Ok(state.finish())
}
