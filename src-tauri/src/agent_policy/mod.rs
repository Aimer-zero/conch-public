//! Persistent policy is separate from a single, connection-bound approval.
mod sensitive;

use crate::{pty::SessionManager, store::Store};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::State;

const KEY: &str = "agent.policy.v1";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Confirm,
    Inspect,
    Authorized,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Resource {
    pub kind: String,
    pub directory: String,
    pub names: Vec<String>,
    pub operations: Vec<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    pub mode: Option<Mode>,
    #[serde(default)]
    pub deny: Vec<String>,
    #[serde(default)]
    pub resources: Vec<Resource>,
    pub binding: Option<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policies {
    pub revision: u64,
    #[serde(default)]
    pub global: Policy,
    #[serde(default)]
    pub groups: BTreeMap<String, Policy>,
    #[serde(default)]
    pub hosts: BTreeMap<i64, Policy>,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Effective {
    pub revision: u64,
    pub mode: Mode,
    pub source: String,
    pub deny: Vec<String>,
    pub resources: Vec<Resource>,
    pub binding: String,
    pub requires_reconfirmation: bool,
}
impl Policies {
    pub fn load(store: &Store) -> Result<Self, String> {
        store
            .setting_get(KEY)?
            .map(|v| serde_json::from_str(&v).map_err(|e| format!("权限设置无法读取：{e}")))
            .unwrap_or_else(|| Ok(Self::default()))
    }
    pub fn effective(&self, host: i64, group: &str, binding: &str) -> Effective {
        let group_policy = self.groups.get(group);
        let host_policy = self.hosts.get(&host);
        let (mode, source) = host_policy
            .and_then(|p| p.mode)
            .map(|m| (m, "主机配置"))
            .or_else(|| group_policy.and_then(|p| p.mode).map(|m| (m, "分组配置")))
            .unwrap_or((self.global.mode.unwrap_or_default(), "全局默认"));
        let deny = std::iter::once(&self.global)
            .chain(group_policy)
            .chain(host_policy)
            .flat_map(|p| p.deny.clone())
            .collect();
        let bound = host_policy.filter(|p| p.binding.as_deref() == Some(binding));
        Effective {
            revision: self.revision,
            mode,
            source: source.into(),
            deny,
            resources: bound.map(|p| p.resources.clone()).unwrap_or_default(),
            binding: binding.into(),
            requires_reconfirmation: host_policy
                .is_some_and(|p| !p.resources.is_empty() && bound.is_none()),
        }
    }
}
fn name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.starts_with('-')
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.@:-".contains(c))
}
fn validate(policy: &Policy, host: bool) -> Result<(), String> {
    if policy.deny.len() > 100 || policy.resources.len() > 50 {
        return Err("权限规则过多".into());
    }
    for pattern in &policy.deny {
        if pattern.is_empty() || pattern.len() > 512 {
            return Err("禁止规则为空或过长".into());
        }
        regex::Regex::new(pattern).map_err(|e| format!("禁止规则无效：{e}"))?;
    }
    if !host && (!policy.resources.is_empty() || policy.binding.is_some()) {
        return Err("具体资源授权必须绑定实际主机与账户".into());
    }
    for r in &policy.resources {
        if !["docker", "compose", "systemd"].contains(&r.kind.as_str())
            || !r.directory.starts_with('/')
            || r.directory.len() > 4096
            || r.directory.chars().any(char::is_control)
            || r.directory
                .split('/')
                .any(|part| part == ".." || part == ".")
            || r.names.is_empty()
            || r.names.len() > 50
            || r.names.iter().any(|v| !name(v))
            || r.operations.is_empty()
            || r.operations
                .iter()
                .any(|s| !["inspect", "restart", "start", "stop", "deploy"].contains(&s.as_str()))
        {
            return Err("资源授权需要绝对项目目录、明确服务名称和支持的操作".into());
        }
    }
    Ok(())
}
fn effective(store: &Store, manager: &SessionManager, sid: &str) -> Result<Effective, String> {
    let id = manager.ssh_target(sid).map(|v| v.0).unwrap_or(0);
    let group = store
        .host_list()?
        .into_iter()
        .find(|h| h.id == id)
        .map(|h| h.group_name)
        .unwrap_or_default();
    let mut policy = Policies::load(store)?.effective(id, &group, &manager.persistence_scope(sid)?);
    policy.deny.extend(
        crate::rules::stored_rules(store)?
            .into_iter()
            .filter(|r| r.kind == "deny")
            .map(|r| r.pattern),
    );
    Ok(policy)
}
#[tauri::command]
pub fn agent_policy_get(store: State<'_, Mutex<Store>>) -> Result<Policies, String> {
    Policies::load(&*store.lock().map_err(|e| e.to_string())?)
}
#[tauri::command]
pub fn agent_policy_effective(
    store: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    sid: String,
) -> Result<Effective, String> {
    effective(&*store.lock().map_err(|e| e.to_string())?, &mgr, &sid)
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn agent_policy_save(
    store: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    scope: String,
    host_id: Option<i64>,
    group: Option<String>,
    mut policy: Policy,
    revision: u64,
    sid: Option<String>,
) -> Result<Policies, String> {
    let store = store.lock().map_err(|e| e.to_string())?;
    let mut policies = Policies::load(&store)?;
    if policies.revision != revision {
        return Err("权限已在其他位置修改，请重新载入后保存".into());
    }
    validate(&policy, scope == "host")?;
    match scope.as_str() {
        "global" => policies.global = policy,
        "group" => {
            let group = group
                .filter(|g| !g.is_empty() && g.len() <= 256 && !g.chars().any(char::is_control))
                .ok_or("分组无效")?;
            policies.groups.insert(group, policy);
        }
        "host" => {
            let id = host_id.ok_or("缺少主机")?;
            let host = store
                .host_list()?
                .into_iter()
                .find(|h| h.id == id)
                .ok_or("主机已不存在")?;
            if !policy.resources.is_empty() {
                if let Some(sid) = sid {
                    if mgr.ssh_target(&sid)?.0 != id {
                        return Err("连接与授权主机不一致".into());
                    }
                    let binding = mgr.persistence_scope(&sid)?;
                    let parts: serde_json::Value =
                        serde_json::from_str(&binding).map_err(|_| "无法核实主机身份")?;
                    if parts[2] != host.host || parts[3] != host.port || parts[4] != host.username {
                        return Err("主机配置已改变，请重新连接后授权".into());
                    }
                    policy.binding = Some(binding);
                } else {
                    let old = policies
                        .hosts
                        .get(&id)
                        .ok_or("授权具体资源前请连接目标主机")?;
                    if !policy.resources.iter().all(|new| {
                        old.resources.iter().any(|r| {
                            r.kind == new.kind
                                && r.directory == new.directory
                                && new.names.iter().all(|n| r.names.contains(n))
                                && new.operations.iter().all(|op| r.operations.contains(op))
                        })
                    }) {
                        return Err("离线时只能缩小已有授权；新增范围请先连接主机".into());
                    }
                    policy.binding = old.binding.clone();
                }
            } else {
                policy.binding = None;
            }
            policies.hosts.insert(id, policy);
        }
        _ => return Err("权限作用范围无效".into()),
    }
    policies.revision = policies.revision.checked_add(1).ok_or("权限版本溢出")?;
    store.setting_set(
        KEY,
        &serde_json::to_string(&policies).map_err(|e| e.to_string())?,
    )?;
    Ok(policies)
}

// Only literal arguments can qualify for automatic execution; scripts stay manual.
pub(crate) fn words(command: &str) -> Option<Vec<String>> {
    tokenize_words(command, false)
}

/// Tokenize a read-only inspection segment, permitting glob filter characters (`*`, `?`)
/// such as `--include=*.conf` or `/etc/nginx/conf.d/*.conf` while still rejecting shell
/// operators, subshells, redirections, and expansions.
pub(crate) fn readonly_words(command: &str) -> Option<Vec<String>> {
    tokenize_words(command, true)
}

fn tokenize_words(command: &str, allow_globs: bool) -> Option<Vec<String>> {
    if command.len() > 32768 || command.chars().any(char::is_control) {
        return None;
    }
    let (mut result, mut word, mut quote, mut started) = (Vec::new(), String::new(), None, false);
    for c in command.chars() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None
                } else {
                    word.push(c)
                }
            }
            Some('"') => {
                if c == '"' {
                    quote = None
                } else if "$`\\".contains(c) {
                    return None;
                } else {
                    word.push(c)
                }
            }
            _ => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                    started = true;
                } else if c.is_whitespace() {
                    if started {
                        result.push(std::mem::take(&mut word));
                        started = false;
                    }
                } else if (allow_globs && ";&|<>$`(){}\\[]~".contains(c))
                    || (!allow_globs && ";&|<>$`(){}\\*?[]~".contains(c))
                {
                    return None;
                } else {
                    word.push(c);
                    started = true;
                }
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if started {
        result.push(word)
    }
    Some(result)
}
fn sensitive(command: &str) -> bool {
    // Apply even for manual commands; credentials need a separate explicit workflow.
    sensitive::is_sensitive_command(command)
}
fn operation(words: &[String]) -> Option<(&str, &str, &str)> {
    let w: Vec<_> = words.iter().map(String::as_str).collect();
    match w.as_slice() {
        ["docker", action, target]
            if ["restart", "start", "stop"].contains(action) && name(target) =>
        {
            Some(("docker", action, target))
        }
        ["docker", "logs", "--tail", count, target]
            if count.parse::<u32>().is_ok_and(|n| n <= 1000) && name(target) =>
        {
            Some(("docker", "inspect", target))
        }
        ["docker", "inspect", "--format", format, target]
            if [
                "{{.State.Status}}",
                "{{.State.Running}}",
                "{{.State.Health.Status}}",
                "{{.RestartCount}}",
            ]
            .contains(format)
                && name(target) =>
        {
            Some(("docker", "inspect", target))
        }
        ["docker", "compose", action, target]
            if ["restart", "start", "stop"].contains(action) && name(target) =>
        {
            Some(("compose", action, target))
        }
        ["docker", "compose", "up", "-d", "--no-deps", target] if name(target) => {
            Some(("compose", "deploy", target))
        }
        ["docker", "compose", "ps", target] if name(target) => Some(("compose", "inspect", target)),
        ["docker", "compose", "logs", "--tail", count, target]
            if count.parse::<u32>().is_ok_and(|n| n <= 1000) && name(target) =>
        {
            Some(("compose", "inspect", target))
        }
        ["systemctl", action, target]
            if ["restart", "start", "stop", "is-active", "is-enabled"].contains(action)
                && name(target) =>
        {
            Some((
                "systemd",
                if action.starts_with("is-") {
                    "inspect"
                } else {
                    action
                },
                target,
            ))
        }
        ["systemctl", "status", "--no-pager", target] if name(target) => {
            Some(("systemd", "inspect", target))
        }
        _ => None,
    }
}
fn auto_allowed(policy: &Effective, command: &str, directory: Option<&str>, target: &str) -> bool {
    if policy.mode == Mode::Confirm || target != "host" {
        return false;
    }
    let Some(w) = words(command) else {
        return false;
    };
    if matches!(
        w.iter().map(String::as_str).collect::<Vec<_>>().as_slice(),
        ["pwd"] | ["whoami"] | ["uname", "-srm"] | ["df", "-h"] | ["uptime"]
    ) {
        return true;
    }
    let Some((kind, action, resource)) = operation(&w) else {
        return false;
    };
    if policy.mode == Mode::Inspect && action != "inspect" {
        return false;
    }
    policy.resources.iter().any(|r| {
        r.kind == kind
            && directory == Some(r.directory.as_str())
            && r.names.iter().any(|n| n == resource)
            && r.operations.iter().any(|a| a == action)
    })
}
pub(crate) fn is_sensitive_command(command: &str) -> bool {
    sensitive::is_sensitive_command(command)
}

pub(crate) fn is_sensitive_path(path: &str) -> bool {
    sensitive::is_sensitive_path(path)
}

pub(crate) fn check_denial(
    store: &Store,
    mgr: &SessionManager,
    sid: &str,
    command: &str,
) -> Result<Option<String>, String> {
    let policy = effective(store, mgr, sid)?;
    denial(&policy, command)
}

/// Enforce sensitive-command checks plus global/group/host & custom deny rules without a live terminal session.
pub fn check_host_denial(store: &Store, host_id: i64, command: &str) -> Result<(), String> {
    let group = if host_id > 0 {
        store
            .host_by_id(host_id)
            .ok()
            .map(|h| h.group_name)
            .unwrap_or_default()
    } else {
        String::new()
    };
    let mut policy = Policies::load(store)?.effective(host_id, &group, "");
    policy.deny.extend(
        crate::rules::stored_rules(store)?
            .into_iter()
            .filter(|r| r.kind == "deny")
            .map(|r| r.pattern),
    );
    if let Some(reason) = denial(&policy, command)? {
        return Err(reason);
    }
    Ok(())
}

fn is_raw_block_device_path(raw: &str) -> bool {
    let p = raw.trim().trim_matches(|c| matches!(c, '\'' | '"'));
    let Some(rest) = p.strip_prefix("/dev/") else {
        return false;
    };
    let rest = rest.to_ascii_lowercase();
    rest.starts_with("sd")
        || rest.starts_with("vd")
        || rest.starts_with("xvd")
        || rest.starts_with("hd")
        || rest.starts_with("nvme")
        || rest.starts_with("disk")
        || rest.starts_with("rdisk")
        || rest.starts_with("mmcblk")
}

fn is_catastrophic_rm_target(raw: &str) -> bool {
    let trimmed = raw.trim().trim_matches(|c| matches!(c, '\'' | '"'));
    if trimmed.is_empty() {
        return false;
    }
    // Collapse duplicate slashes (e.g. "///" -> "/")
    let mut normalized = String::with_capacity(trimmed.len());
    let mut prev_slash = false;
    for ch in trimmed.chars() {
        if ch == '/' {
            if !prev_slash {
                normalized.push('/');
            }
            prev_slash = true;
        } else {
            normalized.push(ch);
            prev_slash = false;
        }
    }
    let stripped = normalized.trim_end_matches('/');
    let stripped = if stripped.is_empty() && normalized.starts_with('/') {
        "/"
    } else {
        stripped
    };
    matches!(
        stripped,
        "/" | "/*"
            | "/."
            | "/.."
            | "~"
            | "~/*"
            | "$HOME"
            | "${HOME}"
            | "$HOME/*"
            | "${HOME}/*"
            | "/etc"
            | "/etc/*"
            | "/usr"
            | "/usr/*"
            | "/bin"
            | "/bin/*"
            | "/sbin"
            | "/sbin/*"
            | "/lib"
            | "/lib/*"
            | "/lib64"
            | "/lib64/*"
            | "/boot"
            | "/boot/*"
            | "/var"
            | "/var/*"
            | "/sys"
            | "/sys/*"
            | "/proc"
            | "/proc/*"
            | "/dev"
            | "/dev/*"
            | "/root"
            | "/root/*"
            | "/home"
            | "/home/*"
            | "/System"
            | "/System/*"
            | "/Applications"
            | "/Applications/*"
            | "/Users"
            | "/Users/*"
    )
}

fn split_shell_segments_quote_aware(command: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                cur.push(c);
                if c == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    cur.push(c);
                }
                '\\' => {
                    cur.push(c);
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                ';' | '\n' => {
                    if !cur.trim().is_empty() {
                        segments.push(std::mem::take(&mut cur));
                    } else {
                        cur.clear();
                    }
                }
                '|' => {
                    if chars.peek() == Some(&'|') {
                        chars.next();
                    }
                    if !cur.trim().is_empty() {
                        segments.push(std::mem::take(&mut cur));
                    } else {
                        cur.clear();
                    }
                }
                '&' => {
                    if chars.peek() == Some(&'&') {
                        chars.next();
                        if !cur.trim().is_empty() {
                            segments.push(std::mem::take(&mut cur));
                        } else {
                            cur.clear();
                        }
                    } else {
                        cur.push(c);
                    }
                }
                _ => cur.push(c),
            },
        }
    }
    if !cur.trim().is_empty() {
        segments.push(cur);
    }
    segments
}

fn split_segment_tokens(seg: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = seg.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else if c == q {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '\'' | '"' => quote = Some(c),
                '\\' => {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(c),
            },
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn unwrap_command_tokens(tokens: &[String]) -> &[String] {
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = tokens[i].as_str();
        // Skip env assignments like FOO=bar
        if tok.contains('=') && !tok.starts_with('-') && !tok.starts_with('/') {
            i += 1;
            continue;
        }
        let base = tok.rsplit('/').next().unwrap_or(tok);
        match base {
            "sudo" | "doas" | "env" | "command" | "nohup" | "nice" | "ionice" | "timeout" => {
                i += 1;
                // Skip short/long options attached to wrapper
                while i < tokens.len() {
                    let opt = tokens[i].as_str();
                    if matches!(opt, "-u" | "-g" | "-C" | "-n" | "-s" | "-k") {
                        i += 2;
                    } else if opt.starts_with('-')
                        || (base == "timeout"
                            && opt.chars().next().is_some_and(|c| c.is_ascii_digit()))
                    {
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            _ => break,
        }
    }
    &tokens[i.min(tokens.len())..]
}

fn is_shell_fork_bomb(command: &str) -> bool {
    let compact: String = command.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.contains(":(){:|:&};:") {
        return true;
    }
    // Detect generalized shell function fork bombs like `f(){f|f&};f`
    let mut rest = compact.as_str();
    while let Some(paren_idx) = rest.find("(){") {
        let prefix = &rest[..paren_idx];
        let fn_name: String = prefix
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':'))
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let after = &rest[paren_idx + 3..];
        if !fn_name.is_empty() {
            if let Some(close_idx) = after.find('}') {
                let body = &after[..close_idx];
                let pipe_self = format!("{fn_name}|{fn_name}");
                if body.contains(&pipe_self) && body.contains('&') {
                    return true;
                }
            }
        }
        rest = after;
    }
    false
}

/// Built-in non-overridable guardrail blocking unconditionally catastrophic OS-destroying
/// commands even under MCP `full` access mode or Agent authorized mode.
pub fn catastrophic_command_reason(command: &str) -> Option<&'static str> {
    if is_shell_fork_bomb(command) {
        return Some("命中内置灾难性命令防护（Fork 炸弹），Conch 已强制拦截。");
    }

    for seg in split_shell_segments_quote_aware(command) {
        let tokens = split_segment_tokens(&seg);
        if tokens.is_empty() {
            continue;
        }
        // Check direct redirection to raw block device (e.g. `> /dev/sda` or `echo x >/dev/nvme0n1`)
        for (idx, tok) in tokens.iter().enumerate() {
            if let Some(after) = tok.strip_prefix(">>").or_else(|| tok.strip_prefix('>')) {
                let target = if !after.is_empty() {
                    after
                } else {
                    tokens.get(idx + 1).map(String::as_str).unwrap_or("")
                };
                if is_raw_block_device_path(target) {
                    return Some("命中内置灾难性命令防护（直接覆写块设备），Conch 已强制拦截。");
                }
            }
        }

        let cmd_tokens = unwrap_command_tokens(&tokens);
        let Some(first) = cmd_tokens.first() else {
            continue;
        };
        let bin = first.rsplit('/').next().unwrap_or(first.as_str());
        let args = &cmd_tokens[1..];

        // 1. Recursive rm against root or critical OS directories, or --no-preserve-root
        if bin == "rm" {
            let mut recursive = false;
            let mut after_double_dash = false;
            let mut targets = Vec::new();
            for arg in args {
                if !after_double_dash && arg == "--" {
                    after_double_dash = true;
                    continue;
                }
                if !after_double_dash && arg == "--no-preserve-root" {
                    return Some("命中内置灾难性命令防护（rm --no-preserve-root），Conch 已强制拦截。");
                }
                if !after_double_dash && arg.starts_with("--") {
                    if arg == "--recursive" {
                        recursive = true;
                    }
                    continue;
                }
                if !after_double_dash && arg.starts_with('-') && arg.len() > 1 {
                    if arg[1..].contains('r') || arg[1..].contains('R') {
                        recursive = true;
                    }
                    continue;
                }
                targets.push(arg.as_str());
            }
            if recursive && targets.iter().any(|t| is_catastrophic_rm_target(t)) {
                return Some("命中内置灾难性命令防护（递归删除根目录或核心系统路径），Conch 已强制拦截。");
            }
        }

        // 2. Raw filesystem/partition wipe tools
        if bin == "mkfs"
            || bin.starts_with("mkfs.")
            || matches!(
                bin,
                "mke2fs" | "newfs" | "wipefs" | "fdisk" | "parted" | "gdisk" | "sgdisk"
            )
        {
            return Some("命中内置灾难性命令防护（磁盘格式化/分区破坏命令），Conch 已强制拦截。");
        }

        // 3. macOS diskutil destructive erase/partition operations
        if bin == "diskutil" {
            let sub = args.first().map(String::as_str).unwrap_or("");
            let sub2 = args.get(1).map(String::as_str).unwrap_or("");
            if matches!(
                sub.to_ascii_lowercase().as_str(),
                "erasedisk" | "erasevolume" | "zerodisk" | "secureerase" | "partitiondisk"
            ) || (sub.eq_ignore_ascii_case("apfs")
                && matches!(
                    sub2.to_ascii_lowercase().as_str(),
                    "deletecontainer" | "deletevolume"
                ))
            {
                return Some("命中内置灾难性命令防护（diskutil 磁盘抹除命令），Conch 已强制拦截。");
            }
        }

        // 4. dd writing to raw block devices (dd to regular files like /tmp/test.img stays allowed)
        if bin == "dd"
            && args
                .iter()
                .any(|a| a.strip_prefix("of=").is_some_and(is_raw_block_device_path))
        {
            return Some("命中内置灾难性命令防护（dd 写入原始块设备），Conch 已强制拦截。");
        }

        // 5. shred targeting /dev/*
        if bin == "shred" && args.iter().any(|a| is_raw_block_device_path(a)) {
            return Some("命中内置灾难性命令防护（shred 覆写块设备），Conch 已强制拦截。");
        }

        // 6. Recursive chmod/chown directly on `/` or `/*`
        if matches!(bin, "chmod" | "chown") {
            let recursive = args
                .iter()
                .any(|a| a == "-R" || a == "--recursive" || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('R')));
            if recursive
                && args.iter().any(|a| {
                    let t = a.trim().trim_matches(|c| matches!(c, '\'' | '"'));
                    matches!(t, "/" | "/*")
                })
            {
                return Some("命中内置灾难性命令防护（对根目录执行递归权限/属主修改），Conch 已强制拦截。");
            }
        }
    }

    None
}

fn denial(policy: &Effective, command: &str) -> Result<Option<String>, String> {
    if let Some(reason) = catastrophic_command_reason(command) {
        return Ok(Some(reason.into()));
    }
    if sensitive(command) {
        return Ok(Some(
            "此命令涉及凭据或敏感文件，Agent 不执行；请在 Shell 中自行处理。".into(),
        ));
    }
    for pattern in &policy.deny {
        if regex::Regex::new(pattern)
            .map_err(|_| "禁止规则无效，已停止派发")?
            .is_match(command)
        {
            return Ok(Some(
                "命中显式禁止规则；对话中的确认不能覆盖该策略。".into(),
            ));
        }
    }
    Ok(None)
}

fn explicit_confirmation(store: &Store, command: &str) -> Result<bool, String> {
    for rule in crate::rules::stored_rules(store)? {
        if (rule.kind == "confirm" || rule.kind == "allow")
            && regex::Regex::new(&rule.pattern)
                .map_err(|_| "审批规则无效")?
                .is_match(command)
        {
            return Ok(true);
        }
    }
    Ok(false)
}
struct Approval {
    sid: String,
    identity: Arc<()>,
    revision: u64,
    command: String,
    directory: Option<String>,
    target: crate::agent_target::Target,
    created: Instant,
    /// Rendered by the backend from a structurally read-only tool call.
    read_only_tool: bool,
}
#[derive(Default)]
pub struct Approvals {
    pending: Mutex<HashMap<String, Approval>>,
    /// Session-level read-only auto-approve, bound to the connection that was live when it was enabled.
    /// A reconnect (including after accepting a changed host key) yields a new identity and disables it.
    readonly_auto_sessions: Mutex<HashMap<String, Arc<()>>>,
}

impl Approvals {
    pub fn set_readonly_auto(&self, sid: &str, identity: Option<Arc<()>>) -> Result<(), String> {
        let mut map = self.readonly_auto_sessions.lock().map_err(|e| e.to_string())?;
        match identity {
            Some(identity) => { map.insert(sid.to_string(), identity); }
            None => { map.remove(sid); }
        }
        Ok(())
    }

    pub fn is_readonly_auto(&self, sid: &str, identity: &Arc<()>) -> bool {
        self.readonly_auto_sessions
            .lock()
            .map(|map| map.get(sid).is_some_and(|bound| Arc::ptr_eq(bound, identity)))
            .unwrap_or(false)
    }

    pub fn forget_session(&self, sid: &str) {
        if let Ok(mut map) = self.readonly_auto_sessions.lock() { map.remove(sid); }
        if let Ok(mut pending) = self.pending.lock() { pending.retain(|_, a| a.sid != sid); }
    }
}

/// Split a shell pipeline by unquoted `|` characters; returns None on unclosed quotes or unsafe operators.
pub(crate) fn split_safe_readonly_pipes(command: &str) -> Option<Vec<String>> {
    if command.is_empty() || command.len() > 8192 || command.chars().any(|c| c.is_control() && c != '\n') {
        return None;
    }
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' { quote = None; }
                current.push(c);
            }
            Some('"') => {
                if c == '\\' {
                    current.push(c);
                    if let Some(n) = chars.next() { current.push(n); }
                } else {
                    if c == '"' { quote = None; }
                    current.push(c);
                }
            }
            None => match c {
                '\'' | '"' => { quote = Some(c); current.push(c); }
                '`' | ';' | '&' | '\n' => return None,
                '<' => {
                    // Only permit `</dev/null` stdin redirection (e.g. non-blocking `openssl s_client`).
                    let mut rest = String::new();
                    while let Some(&nc) = chars.peek() {
                        if nc.is_ascii_whitespace() || nc == '|' { break; }
                        rest.push(chars.next().unwrap());
                    }
                    if rest != "/dev/null" { return None; }
                }
                '$' if matches!(chars.peek(), Some('(')) => return None,
                '>' => {
                    // Only permit `2>/dev/null` or `2>&1` stderr redirections.
                    let is_2 = current.ends_with('2') && (current.len() == 1 || current.as_bytes()[current.len() - 2].is_ascii_whitespace());
                    if !is_2 { return None; }
                    let mut rest = String::new();
                    while let Some(&nc) = chars.peek() {
                        if nc.is_ascii_whitespace() || nc == '|' { break; }
                        rest.push(chars.next().unwrap());
                    }
                    if rest != "/dev/null" && rest != "&1" { return None; }
                    current.pop(); // drop trailing '2'
                }
                '|' => {
                    if matches!(chars.peek(), Some('|')) { return None; }
                    let seg = current.trim().to_string();
                    if seg.is_empty() { return None; }
                    parts.push(seg);
                    current.clear();
                }
                _ => current.push(c),
            },
            _ => unreachable!(),
        }
    }
    if quote.is_some() { return None; }
    let tail = current.trim().to_string();
    if tail.is_empty() { return None; }
    parts.push(tail);
    Some(parts)
}

/// Split a short chain of read-only commands joined by unquoted `;` or `&&` (up to 4 statements).
/// Rejects backgrounding (`&`), `||`, subshells, backticks, unclosed quotes, and control chars.
pub(crate) fn split_safe_readonly_chains(command: &str) -> Option<Vec<String>> {
    if command.is_empty() || command.len() > 8192 || command.chars().any(|c| c.is_control() && c != '\n') {
        return None;
    }
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' { quote = None; }
                current.push(c);
            }
            Some('"') => {
                if c == '\\' {
                    current.push(c);
                    if let Some(n) = chars.next() { current.push(n); }
                } else {
                    if c == '"' { quote = None; }
                    current.push(c);
                }
            }
            None => match c {
                '\'' | '"' => { quote = Some(c); current.push(c); }
                '`' | '\n' => return None,
                '$' if matches!(chars.peek(), Some('(')) => return None,
                ';' => {
                    let seg = current.trim().to_string();
                    if seg.is_empty() { return None; }
                    statements.push(seg);
                    current.clear();
                }
                '&' => {
                    // Allow `2>&1` stderr merge inside a statement; only split on `&&`.
                    if current.ends_with("2>") && matches!(chars.peek(), Some('1')) {
                        current.push(c);
                        continue;
                    }
                    if matches!(chars.peek(), Some('&')) {
                        chars.next();
                        let seg = current.trim().to_string();
                        if seg.is_empty() { return None; }
                        statements.push(seg);
                        current.clear();
                    } else {
                        return None;
                    }
                }
                _ => current.push(c),
            },
            _ => unreachable!(),
        }
    }
    if quote.is_some() { return None; }
    let tail = current.trim().to_string();
    if tail.is_empty() { return None; }
    statements.push(tail);
    if statements.len() > 4 {
        return None;
    }
    Some(statements)
}

fn is_readonly_segment(segment: &str, is_pipe_filter: bool) -> bool {
    let Some(argv) = readonly_words(segment) else { return false; };
    if argv.is_empty() { return false; }
    readonly_argv(&argv, is_pipe_filter)
}

fn is_safe_cd_prefix(statement: &str) -> bool {
    let Some(argv) = words(statement) else { return false; };
    if argv.len() != 2 || argv[0] != "cd" {
        return false;
    }
    let dir = argv[1].as_str();
    !dir.is_empty() && !dir.starts_with('-') && !dir.contains('\0')
}

/// Short-option clusters (`-cT`) and long options (`--clear`) that match any denied flag.
fn has_flag(argv: &[String], short: &str, long: &[&str]) -> bool {
    argv.iter().skip(1).any(|a| {
        if let Some(rest) = a.strip_prefix("--") {
            let name = rest.split('=').next().unwrap_or("");
            long.iter().any(|l| name == *l || (l.ends_with('*') && name.starts_with(&l[..l.len() - 1])))
        } else if let Some(rest) = a.strip_prefix('-') {
            !rest.is_empty() && !rest.chars().next().is_some_and(|c| c.is_ascii_digit()) && rest.chars().any(|c| short.contains(c))
        } else {
            false
        }
    })
}

fn positionals(argv: &[String]) -> Vec<&str> {
    argv.iter().skip(1).filter(|a| !a.starts_with('-')).map(String::as_str).collect()
}

/// awk programs may only filter and print to stdout: no system(), getline, pipes, redirection or script files.
fn safe_awk(argv: &[String]) -> bool {
    let mut i = 1;
    let mut program_seen = false;
    while i < argv.len() {
        let a = argv[i].as_str();
        if a == "-v" { i += 2; continue; }
        if a.starts_with("-F") { if a == "-F" { i += 1; } i += 1; continue; }
        if a.starts_with('-') { return false; } // -f, -i (gawk inplace), -E, --exec, …
        if !program_seen {
            program_seen = true;
            let lower = a.to_ascii_lowercase();
            if a.contains('|') || a.contains('>') || ["system", "getline", "close(", "fflush", "@load", "@include", "printf(\"%c"].iter().any(|w| lower.contains(w)) {
                return false;
            }
        } else {
            return false; // file operands belong to the producer, not the filter
        }
        i += 1;
    }
    program_seen
}

const KUBECTL_VALUE_FLAGS: &[&str] = &["-n", "--namespace", "--context", "--kubeconfig", "--cluster", "--user", "-s", "--server", "--request-timeout"];

fn readonly_kubectl(argv: &[String]) -> bool {
    // Before the verb only known value flags (`-n prod`), `--flag=value` forms and -A are allowed.
    // Any other flag could consume the verb as its value (`--cache-dir get delete …`).
    let mut idx = 1usize;
    while idx < argv.len() {
        let a = argv[idx].as_str();
        if KUBECTL_VALUE_FLAGS.contains(&a) { idx += 2; continue; }
        if a.starts_with("--") && a.contains('=') && KUBECTL_VALUE_FLAGS.contains(&a.split('=').next().unwrap_or("")) { idx += 1; continue; }
        if a.starts_with('-') { return false; }
        break;
    }
    let Some(verb) = argv.get(idx).map(String::as_str) else { return false; };
    let rest = &argv[idx + 1..];
    let ok = matches!(verb, "get" | "describe" | "logs" | "top" | "events" | "version" | "api-resources" | "explain")
        || (verb == "rollout" && matches!(rest.first().map(String::as_str), Some("status" | "history")))
        || (verb == "config" && matches!(rest.first().map(String::as_str), Some("current-context" | "get-contexts")));
    if !ok { return false; }
    if rest.iter().any(|a| a == "--raw" || a.starts_with("--raw=")) { return false; }
    // Prevent non-terminating streaming flags that hang until timeout.
    if verb == "logs" && has_flag(&argv[idx..], "f", &["follow*"]) { return false; }
    if verb == "get" && has_flag(&argv[idx..], "w", &["watch*"]) { return false; }
    // Secret values must never reach the model through the auto-approved path.
    let mentions_secret = rest.iter().filter(|a| !a.starts_with('-')).any(|a| {
        a.split(',').any(|r| {
            let r = r.split('/').next().unwrap_or("").to_ascii_lowercase();
            matches!(r.as_str(), "secret" | "secrets" | "all") || r.starts_with("secrets.")
        })
    });
    if verb == "get" && mentions_secret {
        let mut output = None;
        for (i, a) in rest.iter().enumerate() {
            if a == "-o" || a == "--output" { output = rest.get(i + 1).map(String::as_str); }
            else if let Some(v) = a.strip_prefix("--output=").or_else(|| a.strip_prefix("-o")) { if !v.is_empty() { output = Some(v.trim_start_matches('=')); } }
        }
        if let Some(o) = output { if !matches!(o, "wide" | "name") { return false; } }
    }
    true
}

/// Only fields that cannot carry credentials (no Config.Env, Cmd, Entrypoint or whole-object dumps).
fn safe_docker_inspect(argv: &[String]) -> bool {
    let mut format = None;
    for (i, a) in argv.iter().enumerate().skip(2) {
        if a == "-f" || a == "--format" { format = argv.get(i + 1).cloned(); }
        else if let Some(v) = a.strip_prefix("--format=") { format = Some(v.to_string()); }
        else if a.starts_with('-') && !matches!(a.as_str(), "--type" | "-s" | "--size") && argv.get(i.wrapping_sub(1)).map(String::as_str) != Some("--type") { return false; }
    }
    let Some(format) = format else { return false; };
    static FIELD: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static ROOT_DOT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let field = FIELD.get_or_init(|| regex::Regex::new(r"\.[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)*").unwrap());
    // Reject bare root context references (`{{.}}`, `{{json .}}`, `{{printf "%v" .}}`) that dump Config.Env secrets.
    let root_dot = ROOT_DOT.get_or_init(|| regex::Regex::new(r"(?:^|[\s({|,])\.(?:[\s})|,]|$)").unwrap());
    if root_dot.is_match(&format) {
        return false;
    }
    const ALLOWED: &[&str] = &["State", "Name", "Id", "Image", "RestartCount", "Created", "Platform", "Driver", "Mounts", "NetworkSettings",
        "HostConfig.RestartPolicy", "HostConfig.NetworkMode", "HostConfig.Memory", "HostConfig.NanoCpus", "Config.Image", "Config.Labels", "Config.Healthcheck",
        "Config.ExposedPorts", "Config.User", "Config.WorkingDir", "RepoTags", "RepoDigests", "Size", "Architecture", "Os"];
    let paths: Vec<&str> = field.find_iter(&format).map(|m| &m.as_str()[1..]).collect();
    !paths.is_empty()
        && paths.iter().all(|p| ALLOWED.iter().any(|a| *p == *a || p.starts_with(&format!("{a}."))))
        && !format.to_ascii_lowercase().contains("env")
}

fn is_forbidden_curl_host(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "metadata.azure.com"
    ) || lower.ends_with(".metadata.google.internal")
        || lower.starts_with("169.254.")
    {
        return true;
    }
    if let Ok(ip) = lower.trim_matches(&['[', ']'][..]).parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => {
                let oct = v4.octets();
                return v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_multicast()
                    || v4.is_broadcast()
                    || oct == [100, 100, 100, 200];
            }
            std::net::IpAddr::V6(v6) => {
                if let Some(mapped) = v6.to_ipv4_mapped() {
                    let oct = mapped.octets();
                    return mapped.is_link_local()
                        || mapped.is_unspecified()
                        || mapped.is_multicast()
                        || mapped.is_broadcast()
                        || oct == [100, 100, 100, 200];
                }
                let seg0 = v6.segments()[0];
                let is_link_local = (seg0 & 0xffc0) == 0xfe80;
                return v6.is_unspecified() || is_link_local || v6.is_multicast();
            }
        }
    }
    false
}

/// Strictly read-only HTTP(S) GET/HEAD health probe via `curl`.
/// Forbids redirects (`-L`), non-GET/HEAD methods, request bodies, file writes (other than
/// `/dev/null`), embedded credentials, and cloud metadata SSRF targets.
fn safe_readonly_curl(argv: &[String]) -> bool {
    let mut urls = 0usize;
    let mut i = 1usize;
    while i < argv.len() {
        let v = argv[i].as_str();
        if matches!(
            v,
            "--head" | "--include" | "--insecure" | "--silent" | "--show-error" | "--fail"
        ) || (v.starts_with('-')
            && !v.starts_with("--")
            && v.len() >= 2
            && v[1..]
                .chars()
                .all(|c| matches!(c, 's' | 'S' | 'f' | 'I' | 'i' | 'k')))
        {
            i += 1;
            continue;
        }
        if matches!(v, "-m" | "--max-time" | "--connect-timeout") {
            let Some(val) = argv.get(i + 1) else {
                return false;
            };
            let Ok(secs) = val.parse::<f64>() else {
                return false;
            };
            if !(secs.is_finite() && secs > 0.0 && secs <= 30.0) {
                return false;
            }
            i += 2;
            continue;
        }
        if matches!(v, "-X" | "--request") {
            let Some(method) = argv.get(i + 1) else {
                return false;
            };
            if !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("HEAD") {
                return false;
            }
            i += 2;
            continue;
        }
        if matches!(v, "-H" | "--header" | "--resolve") {
            let Some(val) = argv.get(i + 1) else {
                return false;
            };
            if val.is_empty() || val.chars().any(char::is_control) {
                return false;
            }
            i += 2;
            continue;
        }
        if matches!(v, "-o" | "--output") {
            if argv.get(i + 1).map(String::as_str) != Some("/dev/null") {
                return false;
            }
            i += 2;
            continue;
        }
        if matches!(v, "-w" | "--write-out") {
            let Some(fmt) = argv.get(i + 1) else {
                return false;
            };
            let low = fmt.to_ascii_lowercase();
            if fmt.is_empty()
                || low.contains("%output")
                || low.contains("%header")
                || fmt.contains("@{")
            {
                return false;
            }
            i += 2;
            continue;
        }
        if v.starts_with('-') {
            return false;
        }
        let Ok(parsed) = reqwest::Url::parse(v) else {
            return false;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            return false;
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return false;
        }
        let Some(host) = parsed.host_str().filter(|h| !h.is_empty()) else {
            return false;
        };
        if is_forbidden_curl_host(host) {
            return false;
        }
        urls += 1;
        i += 1;
    }
    urls == 1
}

fn safe_readonly_openssl_s_client(argv: &[String]) -> bool {
    if argv.get(1).map(String::as_str) != Some("s_client") {
        return false;
    }
    let mut saw_connect = false;
    let mut i = 2usize;
    while i < argv.len() {
        match argv[i].as_str() {
            "-servername" => {
                let Some(host) = argv.get(i + 1) else {
                    return false;
                };
                if host.is_empty()
                    || host.starts_with('-')
                    || !host
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
                    || is_forbidden_curl_host(host)
                {
                    return false;
                }
                i += 2;
            }
            "-connect" => {
                let Some(target) = argv.get(i + 1) else {
                    return false;
                };
                let Some((host_raw, port_raw)) = target.rsplit_once(':') else {
                    return false;
                };
                let host = host_raw.trim_matches(&['[', ']'][..]);
                let Ok(port) = port_raw.parse::<u16>() else {
                    return false;
                };
                if host.is_empty()
                    || port == 0
                    || host.starts_with('-')
                    || !host
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
                    || is_forbidden_curl_host(host)
                {
                    return false;
                }
                saw_connect = true;
                i += 2;
            }
            "-showcerts" | "-brief" | "-verify_return_error" => {
                i += 1;
            }
            _ => return false,
        }
    }
    saw_connect
}

fn safe_readonly_openssl_x509(argv: &[String]) -> bool {
    if argv.get(1).map(String::as_str) != Some("x509") {
        return false;
    }
    let mut saw_noout = false;
    let mut i = 2usize;
    while i < argv.len() {
        match argv[i].as_str() {
            "-noout" => {
                saw_noout = true;
                i += 1;
            }
            "-dates" | "-startdate" | "-enddate" | "-subject" | "-issuer" | "-serial"
            | "-fingerprint" | "-sha256" | "-text" => {
                i += 1;
            }
            "-checkend" => {
                let Some(secs) = argv.get(i + 1) else {
                    return false;
                };
                if secs.parse::<u64>().is_err() {
                    return false;
                }
                i += 2;
            }
            _ => return false,
        }
    }
    saw_noout
}

fn readonly_argv(argv: &[String], is_pipe_filter: bool) -> bool {
    let head = argv[0].as_str();
    if is_pipe_filter {
        return match head {
            "grep" | "egrep" | "fgrep" | "tail" | "head" | "wc" | "cut" | "tr" | "column" => true,
            "sort" => !has_flag(argv, "oT", &["output*", "compress-program*", "temporary-directory*"]),
            "uniq" => positionals(argv).is_empty(),
            "awk" => safe_awk(argv),
            "openssl" => safe_readonly_openssl_x509(argv),
            // sed scripts can write files (`w`), run commands (`e`) or edit in place; always ask.
            _ => false,
        };
    }
    if operation(argv).is_some_and(|(_, action, _)| action == "inspect") {
        return true;
    }
    // Extended read-only K8s / Docker / Linux inspection commands eligible for session-level auto-approve.
    match head {
        "kubectl" => readonly_kubectl(argv),
        "k3s" => argv.get(1).map(String::as_str) == Some("kubectl") && readonly_kubectl(&argv[1..]),
        "docker" => {
            let sub = argv.get(1).map(String::as_str);
            let sub2 = argv.get(2).map(String::as_str);
            match sub {
                Some("compose") => {
                    let mut idx = 2usize;
                    while idx < argv.len() {
                        let a = argv[idx].as_str();
                        if matches!(
                            a,
                            "-f" | "--file"
                                | "-p"
                                | "--project-name"
                                | "--project-directory"
                                | "--profile"
                                | "--env-file"
                        ) {
                            idx += 2;
                            continue;
                        }
                        if a.starts_with("--")
                            && a.contains('=')
                            && matches!(
                                a.split('=').next().unwrap_or(""),
                                "--file"
                                    | "--project-name"
                                    | "--project-directory"
                                    | "--profile"
                                    | "--env-file"
                            )
                        {
                            idx += 1;
                            continue;
                        }
                        if a.starts_with('-') {
                            return false;
                        }
                        break;
                    }
                    match argv.get(idx).map(String::as_str) {
                        Some("logs") => !has_flag(&argv[idx..], "f", &["follow*"]),
                        Some("ps" | "ls" | "top" | "images") => true,
                        _ => false,
                    }
                }
                Some("logs") => !has_flag(&argv[1..], "f", &["follow*"]),
                Some("stats") => argv.iter().any(|a| a == "--no-stream"),
                Some("ps" | "images" | "top" | "info" | "version") => true,
                Some("inspect") => safe_docker_inspect(argv),
                Some("network" | "volume") => matches!(sub2, Some("ls")),
                Some("system") => matches!(sub2, Some("df" | "info")),
                _ => false,
            }
        }
        "systemctl" => matches!(argv.get(1).map(String::as_str), Some("status" | "is-active" | "is-enabled" | "list-units" | "list-unit-files" | "cat")),
        "find" => !argv.iter().any(|a| matches!(a.as_str(), "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fprint" | "-fprint0" | "-fprintf" | "-fls")),
        "rg" => !has_flag(argv, "z", &["pre*", "search-zip"]),
        "journalctl" => !has_flag(argv, "", &["vacuum*", "rotate", "flush", "sync", "relinquish-var", "smart-relinquish-var", "setup-keys", "update-catalog", "follow"]) && !has_flag(argv, "f", &[]),
        "dmesg" => !has_flag(argv, "cCDEnw", &["clear", "read-clear", "console-off", "console-on", "console-level*", "follow*"]),
        "ss" => !has_flag(argv, "KD", &["kill", "diag*"]),
        "ip" => {
            // iproute2 takes single-dash words (`-br`, `-j`); refuse batch files and netns switching.
            if argv.iter().any(|a| matches!(a.as_str(), "-b" | "-batch" | "--batch" | "-force" | "--force" | "-n" | "-netns" | "--netns")) { return false; }
            let pos = positionals(argv);
            match pos.as_slice() {
                [] => true,
                [obj, rest @ ..] => {
                    matches!(*obj, "addr" | "address" | "a" | "link" | "l" | "route" | "r" | "neigh" | "n" | "rule" | "ru")
                        && rest.first().is_none_or(|v| matches!(*v, "show" | "list" | "ls" | "s" | "sh"))
                }
            }
        }
        "hostname" => positionals(argv).is_empty()
            && argv
                .iter()
                .skip(1)
                .all(|a| matches!(a.as_str(), "-f" | "-s" | "-i" | "-I" | "-A" | "-d" | "-a" | "--fqdn" | "--short" | "--ip-address" | "--all-ip-addresses")),
        "command" => argv.len() >= 3 && argv[1] == "-v"
            && argv[2..].iter().all(|arg| !arg.is_empty() && !arg.starts_with('-')),
        "ps" | "top" | "df" | "du" | "free" | "uptime" | "uname" | "whoami" | "id" | "pwd" | "ls" | "stat" | "netstat" | "lsof" | "tail" | "head" | "cat" | "grep" | "egrep" | "fgrep" | "which" | "wc" | "diff" | "file" | "readlink" | "realpath" | "nproc" | "lscpu" | "lsblk" => {
            if matches!(head, "tail" | "head") && has_flag(argv, "fF", &["follow*"]) {
                return false;
            }
            if head == "top" && !has_flag(argv, "bl", &["batch*"]) {
                return false;
            }
            true
        }
        "curl" => safe_readonly_curl(argv),
        "openssl" => safe_readonly_openssl_s_client(argv),
        _ => false,
    }
}

// 只对完整的单条命令放行汇总计数器，不能把 /proc 路径规则扩展到任意文件或管道。
pub(crate) fn is_network_counter_read(command: &str) -> bool {
    matches!(
        command,
        "cat /proc/net/snmp" | "cat /proc/net/netstat" | "cat /proc/net/dev"
    )
}

pub(crate) fn is_safe_interface_name(name: &str) -> bool {
    // Linux 接口名最多 15 字节。也用于 sysfs 路径，禁止选项、路径跳转和 shell 展开。
    name.len() <= 15
        && name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub(crate) fn is_ethtool_read(command: &str) -> bool {
    // 大小写决定读写语义，-G 和 -s 都会修改网卡配置。
    command
        .strip_prefix("ethtool -g ")
        .or_else(|| command.strip_prefix("ethtool -S "))
        .is_some_and(is_safe_interface_name)
}

// Metadata probes never read file contents. Keep flags bounded and reject shell syntax.
fn is_metadata_probe(command: &str) -> bool {
    let normalized = command.replace("~/", "/");
    let Some(argv) = words(&normalized) else { return false; };
    let Some((bin, args)) = argv.split_first() else { return false; };
    if !matches!(bin.as_str(), "ls" | "stat") || args.is_empty() { return false; }
    let mut paths = 0;
    let mut options = true;
    for arg in args {
        if options && arg == "--" { options = false; continue; }
        if options && arg.starts_with('-') {
            if bin != "ls" || arg.len() < 2 || !arg[1..].chars().all(|c| "ldn".contains(c)) { return false; }
        } else {
            paths += 1;
        }
    }
    paths > 0
}

fn is_readonly_pipeline(statement: &str) -> bool {
    if is_metadata_probe(statement) {
        return true;
    }
    let Some(parts) = split_safe_readonly_pipes(statement) else {
        return false;
    };
    if parts.is_empty() || parts.len() > 6 {
        return false;
    }
    is_readonly_segment(&parts[0], false) && parts[1..].iter().all(|seg| is_readonly_segment(seg, true))
}

pub fn is_session_readonly_inspect(command: &str) -> bool {
    if is_metadata_probe(command) || is_ethtool_read(command) {
        return true;
    }
    let Some(statements) = split_safe_readonly_chains(command) else {
        return false;
    };
    let mut saw_inspect = false;
    for (i, stmt) in statements.iter().enumerate() {
        if i + 1 < statements.len() && is_safe_cd_prefix(stmt) {
            continue;
        }
        if !is_readonly_pipeline(stmt) {
            return false;
        }
        saw_inspect = true;
    }
    saw_inspect
}

#[tauri::command]
pub fn agent_session_readonly_auto_set(
    approvals: State<'_, Approvals>,
    mgr: State<'_, SessionManager>,
    sid: String,
    enabled: bool,
) -> Result<bool, String> {
    let identity = if enabled { Some(mgr.connection_identity(&sid)?) } else { None };
    approvals.set_readonly_auto(&sid, identity)?;
    Ok(enabled)
}
static NEXT: AtomicU64 = AtomicU64::new(1);
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub ticket: Option<String>,
    pub automatic: bool,
    pub blocked: Option<String>,
    pub policy: Effective,
    pub target: String,
    /// The command is a backend-rendered, structurally read-only tool query.
    pub read_only_tool: bool,
    /// Semantic inspection classification; does not grant execution permission.
    pub read_only: bool,
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn agent_prepare(
    store: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    approvals: State<'_, Approvals>,
    targets: State<'_, crate::agent_target::Targets>,
    sid: String,
    command: String,
    working_directory: Option<String>,
    target: Option<String>,
    tool: Option<crate::agent_tools::ToolSpec>,
) -> Result<Review, String> {
    if command.is_empty() || command.len() > 32768 {
        return Err("命令为空或过长".into());
    }
    // Structured tools: trust only the backend's own rendering and classification.
    let read_only_tool = match &tool {
        Some(spec) => crate::agent_tools::verify(spec, &command)?.read_only,
        None => false,
    };
    let identity = mgr.connection_identity(&sid)?;
    let store = store.lock().map_err(|e| e.to_string())?;
    let policy = effective(&store, &mgr, &sid)?;
    let selected = targets.current(&mgr, &sid)?;
    let target = target.unwrap_or_else(|| "host".into());
    if target != selected.id {
        return Err("执行目标已改变，请重新核实后发送".into());
    }
    let blocked = denial(&policy, &command)?;
    let read_only = blocked.is_none() && (read_only_tool
        || tool.as_ref().is_some_and(|spec| matches!(spec.name.as_str(), crate::agent_tools::KUBE_QUERY | crate::agent_tools::DOCKER_QUERY))
        || is_session_readonly_inspect(&command));
    let session_ro = approvals.is_readonly_auto(&sid, &identity) && is_session_readonly_inspect(&command);
    let automatic = blocked.is_none()
        && !explicit_confirmation(&store, &command)?
        && (read_only_tool || session_ro || auto_allowed(&policy, &command, working_directory.as_deref(), &target));
    let ticket = if blocked.is_none() {
        let ticket = NEXT.fetch_add(1, Ordering::Relaxed).to_string();
        let mut pending = approvals.pending.lock().map_err(|e| e.to_string())?;
        pending.retain(|_, a| a.created.elapsed() < Duration::from_secs(600));
        if pending.len() >= 500 {
            return Err("待处理审批过多，请先处理已有任务".into());
        }
        pending.insert(
            ticket.clone(),
            Approval {
                sid,
                identity,
                revision: policy.revision,
                command,
                directory: working_directory,
                target: selected,
                created: Instant::now(),
                read_only_tool,
            },
        );
        Some(ticket)
    } else {
        None
    };
    Ok(Review {
        ticket,
        automatic,
        blocked,
        policy,
        target,
        read_only_tool,
        read_only,
    })
}
impl Approvals {
    #[allow(clippy::too_many_arguments)]
    pub fn consume(
        &self,
        store: &Store,
        mgr: &SessionManager,
        targets: &crate::agent_target::Targets,
        ticket: &str,
        sid: &str,
        command: &str,
        directory: Option<&str>,
        automatic: bool,
    ) -> Result<(Arc<()>, crate::agent_target::Target), String> {
        let approval = self
            .pending
            .lock()
            .map_err(|e| e.to_string())?
            .remove(ticket)
            .ok_or("审批已使用或过期，请重新确认")?;
        let identity = mgr.connection_identity(sid)?;
        let policy = effective(store, mgr, sid)?;
        let target = targets.current(mgr, sid)?;
        if approval.target.id != target.id
            || approval.target.generation != target.generation
            || approval.created.elapsed() > Duration::from_secs(600)
            || approval.sid != sid
            || !Arc::ptr_eq(&approval.identity, &identity)
            || approval.revision != policy.revision
            || approval.command != command
            || approval.directory.as_deref() != directory
        {
            return Err("连接、命令或权限已改变，原审批失效；本条未执行。".into());
        }
        if let Some(reason) = denial(&policy, command)? {
            return Err(reason);
        }
        if automatic
            && (explicit_confirmation(store, command)?
                || !(approval.read_only_tool
                    || (self.is_readonly_auto(sid, &identity) && is_session_readonly_inspect(command))
                    || auto_allowed(&policy, command, directory, &approval.target.id)))
        {
            return Err("此操作不在自动授权范围内，请明确审批".into());
        }
        Ok((identity, approval.target))
    }
}
