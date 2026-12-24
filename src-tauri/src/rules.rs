use serde::{Deserialize, Serialize};

/// 命令风险三级裁决：safe 直接执行 / cautious 需确认 / dangerous 高危告警。
/// serde 序列化为小写字符串（前端 types.ts 的 Verdict.level 联合类型与之对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Safe,
    Cautious,
    Dangerous,
}

#[derive(Debug, Clone, Serialize)]
pub struct Verdict {
    pub level: Level,
    pub reason: String,
}

/// 用户自定义规则（M4 设置页接线）：kind "allow"|"deny"，pattern 为正则。
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CustomRule {
    pub kind: String,
    pub pattern: String,
}

const READONLY: &[&str] = &[
    "ls",
    "cat",
    "head",
    "tail",
    "grep",
    "find",
    "ps",
    "free",
    "df",
    "du",
    "uname",
    "uptime",
    "ss",
    "netstat",
    "whoami",
    "id",
    "pwd",
    "echo",
    "wc",
    "which",
    "date",
    "ip",
    "ping",
    "systemctl",
    "journalctl",
    "docker",
    "kubectl",
];

const DANGEROUS: &[&str] = &[
    "rm",
    "dd",
    "mkfs",
    "mkfs.ext4",
    "shutdown",
    "reboot",
    "halt",
    "poweroff",
    "kill",
    "killall",
    "pkill",
    "iptables",
    "nft",
    "useradd",
    "userdel",
    "usermod",
    "passwd",
    "visudo",
    "crontab",
    "chown",
    "chmod",
    "fdisk",
    "parted",
    "mv",
];

fn first_word(seg: &str) -> &str {
    seg.split_whitespace().next().unwrap_or("")
}

fn assess_segment(seg: &str) -> Verdict {
    let w = first_word(seg);
    if DANGEROUS.iter().any(|&d| w.starts_with(d)) {
        return Verdict {
            level: Level::Dangerous,
            reason: format!("命令 {w} 属危险操作"),
        };
    }
    // 覆盖系统路径的写重定向
    if let Some(pos) = seg.find('>') {
        let target = seg[pos..].trim_start_matches(['>', ' ']);
        if target.starts_with("/etc/")
            || target.starts_with("/boot/")
            || target.starts_with("/sys/")
        {
            return Verdict {
                level: Level::Dangerous,
                reason: "重定向覆盖系统路径".into(),
            };
        }
    }
    let words: Vec<_> = seg.split_whitespace().collect();
    let sub = words.get(1).copied().unwrap_or("");
    let readonly = match w {
        "docker" => matches!(sub, "ps" | "images" | "stats" | "version"),
        "kubectl" => matches!(sub, "get" | "describe" | "logs" | "version"),
        "systemctl" => matches!(sub, "status" | "is-active" | "is-enabled" | "list-units"),
        "ip" => words.iter().any(|v| matches!(*v, "show" | "list")) && !words.iter().any(|v| matches!(*v, "add" | "del" | "delete" | "set" | "flush" | "exec")),
        "find" | "date" | "journalctl" => false,
        _ => READONLY.contains(&w),
    };
    // Shell syntax, expansions and option hooks require explicit approval. This is a
    // conservative classifier, not a sandbox: aliases and executables remain trusted.
    let mutating = seg.chars().any(|c| matches!(c, '>' | '<' | '$' | '`' | '\n' | '\r' | '\\' | '\'' | '"' | '(' | ')' | '{' | '}'))
        || words.iter().any(|v| v.starts_with("--output") || v.starts_with("--exec") || *v == "-o");
    if readonly && !mutating {
        Verdict {
            level: Level::Safe,
            reason: "只读白名单命令".into(),
        }
    } else {
        Verdict {
            level: Level::Cautious,
            reason: "未命中白名单或含写操作/替换".into(),
        }
    }
}

fn order(l: Level) -> u8 {
    match l {
        Level::Safe => 0,
        Level::Cautious => 1,
        Level::Dangerous => 2,
    }
}

pub fn assess(cmd: &str, custom: &[CustomRule]) -> Verdict {
    // Custom rules can tighten approval, never bypass built-in risk assessment.
    let mut confirmation = None;
    for r in custom {
        let Ok(re) = regex::Regex::new(&r.pattern) else {
            return Verdict { level: Level::Cautious, reason: "自定义规则无效，需要手动审批".into() };
        };
        if re.is_match(cmd) && r.kind == "deny" {
            return Verdict { level: Level::Dangerous, reason: format!("命中用户高危规则：{}", r.pattern) };
        }
        if re.is_match(cmd) && r.kind == "confirm" {
            confirmation = Some(format!("命中用户手动审批规则：{}", r.pattern));
        }
    }
    // 管道/&&/; 拆段，取最危险段；全空串防御
    let segs = split_segments(cmd);
    // curl/wget 管道到 shell：段已按 '|' 拆开，单段内看不到管道符，
    // 需跨相邻段判定（前段下载 + 后段 shell 即视为危险）
    for pair in segs.windows(2) {
        let w0 = first_word(&pair[0]);
        let w1 = first_word(&pair[1]);
        if (w0 == "curl" || w0 == "wget") && matches!(w1, "sh" | "bash" | "zsh" | "dash" | "ksh") {
            return Verdict {
                level: Level::Dangerous,
                reason: "下载内容直接执行".into(),
            };
        }
    }
    let mut best: Option<Verdict> = None;
    for seg in &segs {
        let v = assess_segment(seg);
        if best
            .as_ref()
            .is_none_or(|b| order(v.level) > order(b.level))
        {
            best = Some(v);
        }
    }
    let verdict = best.unwrap_or(Verdict {
        level: Level::Cautious,
        reason: "空命令".into(),
    });
    if verdict.level == Level::Dangerous { return verdict; }
    if let Some(reason) = confirmation { return Verdict { level: Level::Cautious, reason }; }
    if verdict.level == Level::Safe && cmd.chars().any(|c| c.is_control() || matches!(c, '&' | ';')) {
        Verdict { level: Level::Cautious, reason: "复合命令需要手动审批".into() }
    } else { verdict }
}

fn split_segments(cmd: &str) -> Vec<String> {
    // Quote-aware split on unquoted `;`, `&`, and `|` so regex alternation inside quotes
    // (e.g. `grep -E 'error|kill|rm' app.log`) is never misparsed as separate shell commands.
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                }
                cur.push(c);
            }
            Some('"') => {
                if c == '\\' {
                    cur.push(c);
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    if c == '"' {
                        quote = None;
                    }
                    cur.push(c);
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    cur.push(c);
                }
                ';' | '|' | '&' => {
                    // Keep `2>&1` attached to its segment instead of splitting into `1`.
                    if c == '&' && cur.ends_with("2>") && matches!(chars.peek(), Some('1')) {
                        cur.push(c);
                        continue;
                    }
                    let seg = cur.trim().to_string();
                    if !seg.is_empty() {
                        out.push(seg);
                    }
                    cur.clear();
                }
                _ => cur.push(c),
            },
            _ => unreachable!(),
        }
    }
    let tail = cur.trim().to_string();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

/// Validate before persisting; invalid stored rules fail closed at the IPC boundary.
pub fn validate_rules(rules: &[CustomRule]) -> Result<(), String> {
    if rules.len() > 100 { return Err("最多 100 条规则".into()); }
    for r in rules {
        if !["deny", "confirm", "allow"].contains(&r.kind.as_str()) || r.pattern.is_empty() || r.pattern.len() > 512 {
            return Err("规则类型或长度无效".into());
        }
        regex::RegexBuilder::new(&r.pattern).size_limit(1_000_000).build().map_err(|e| format!("正则无效：{e}"))?;
    }
    Ok(())
}
pub fn stored_rules(store: &crate::store::Store) -> Result<Vec<CustomRule>, String> {
    let rules: Vec<CustomRule> = serde_json::from_str(&store.setting_get("agent.rules")?.unwrap_or_else(|| "[]".into())).map_err(|e| format!("规则损坏：{e}"))?;
    validate_rules(&rules)?;
    Ok(rules)
}
