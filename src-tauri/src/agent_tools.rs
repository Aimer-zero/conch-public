//! Structured Agent tools besides `propose_command`.
//!
//! The model never supplies a shell string for these tools: arguments are validated
//! here and rendered into one literal command (argv joined with shell quoting). The
//! rendered command then travels the existing approval / ticket / exec path, so audit,
//! connection identity, deny rules and target binding stay identical to shell
//! proposals. Rendering is deterministic, so the backend can re-render at approval time
//! and refuse any command that was altered in between.
//!
//! Read-only queries are classified here (not by the model) and may run without a
//! manual approval. Changes always require one.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SHELL_TOOL: &str = "propose_command";
pub const KUBE_QUERY: &str = "kubernetes_query";
pub const KUBE_CHANGE: &str = "kubernetes_change";
pub const DOCKER_QUERY: &str = "docker_query";
pub const DOCKER_CHANGE: &str = "docker_change";
pub const MEMORY_PROPOSE: &str = "memory_propose";

pub fn known(name: &str) -> bool {
    [SHELL_TOOL, KUBE_QUERY, KUBE_CHANGE, DOCKER_QUERY, DOCKER_CHANGE, MEMORY_PROPOSE].contains(&name)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryProposalSpec {
    pub kind: String,
    pub scope: Option<String>,
    pub title: String,
    pub content: String,
    pub evidence: Option<String>,
}

pub fn parse_memory_proposal(arguments: &str) -> Result<MemoryProposalSpec, String> {
    let map = parse(arguments)?;
    let a = Args(&map);
    let kind = a.req("kind")?;
    if !["env", "playbook", "preference"].contains(&kind) {
        return Err(format!("记忆类型无效：{kind}"));
    }
    let title = a.req("title")?.chars().take(300).collect::<String>();
    let content = a.req("content")?.chars().take(4000).collect::<String>();
    let scope = a.str("scope")?.map(|v| v.chars().take(500).collect());
    let evidence = a.str("evidence")?.map(|v| v.chars().take(1000).collect());
    Ok(MemoryProposalSpec { kind: kind.into(), scope, title, content, evidence })
}

/// Provider-facing call identity, echoed back to the backend for re-rendering.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    pub name: String,
    pub arguments: String,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    pub title: String,
    pub command: String,
    pub explanation: String,
    /// Structurally read-only: eligible for automatic execution.
    pub read_only: bool,
    /// Optional operation plan (change tools only), passed through unchanged.
    pub checkpoint: Option<Value>,
}

const COMMON: &str = r#"
  "title": {"type": "string", "description": "一句话意图（简体中文）"},
  "explanation": {"type": "string", "description": "为什么需要这一步（简体中文）"}"#;

/// Same shape as propose_command's checkpoint, so durable operation workflows apply.
const CHECKPOINT: &str = r#"
  "checkpoint": {"type":"object","description":"运维任务中的变更计划：impact、独立 verify（只读命令与预期完整行）及 rollback 或 rollbackUnavailable。","properties":{
    "stage":{"type":"string","enum":["inspect","change"]},
    "plan":{"type":"object","properties":{
      "impact":{"type":"string"},
      "verify":{"type":"object","properties":{"command":{"type":"string"},"expect":{"type":"string"}},"required":["command","expect"]},
      "rollback":{"type":"object","properties":{"command":{"type":"string"},"verify":{"type":"object","properties":{"command":{"type":"string"},"expect":{"type":"string"}},"required":["command","expect"]}},"required":["command","verify"]},
      "rollbackUnavailable":{"type":"string"}
    },"required":["impact","verify"]}
  },"required":["stage"]}"#;

const KUBE_TARGET: &str = r#"
  "runtime": {"type": "string", "enum": ["kubectl", "k3s"], "description": "kubectl：使用目标主机上的 kubectl 和其默认 kubeconfig；k3s：使用 k3s 自带的 `k3s kubectl`（主机未装 kubectl 时）"},
  "sudo": {"type": "boolean", "description": "仅 k3s：用 sudo -n 运行（k3s.yaml 通常只有 root 可读）。需要人工审批，sudo 需免密。"},
  "context": {"type": "string", "description": "kubeconfig context，省略则使用当前 context"},
  "namespace": {"type": "string"},
  "all_namespaces": {"type": "boolean"}"#;

/// OpenAI `tools` entries for the structured tools.
pub fn schemas() -> Vec<Value> {
    let kube_query = format!(
        r#"{{"type":"function","function":{{"name":"{KUBE_QUERY}",
  "description":"只读查询 Kubernetes（含 k3s）。由 Conch 生成并执行 kubectl 命令，在当前目标主机上运行（本地终端即本机 kubeconfig）。只读查询可自动执行；不能读取 Secret 内容。排查集群问题时优先使用此工具，而不是手写 kubectl。",
  "parameters":{{"type":"object","properties":{{ {COMMON}, {KUBE_TARGET},
    "verb":{{"type":"string","enum":["get","describe","logs","events","top_pods","top_nodes","rollout_status","rollout_history","api_resources","version","contexts","can_i"]}},
    "resource":{{"type":"string","description":"资源类型，如 pods、deployments、svc、nodes、ingress、pvc；logs 可省略"}},
    "name":{{"type":"string","description":"资源名；logs 可写 pod 名或 deploy/名称"}},
    "selector":{{"type":"string","description":"标签选择器，如 app=web"}},
    "output":{{"type":"string","enum":["wide","yaml","json","name"],"description":"仅 get"}},
    "container":{{"type":"string","description":"仅 logs"}},
    "tail":{{"type":"integer","description":"仅 logs，默认 200，最大 2000"}},
    "since":{{"type":"string","description":"仅 logs，如 10m、2h"}},
    "previous":{{"type":"boolean","description":"仅 logs：上一次崩溃的容器日志"}}
  }},"required":["title","explanation","verb"]}}}}}}"#
    );
    let kube_change = format!(
        r#"{{"type":"function","function":{{"name":"{KUBE_CHANGE}",
  "description":"对 Kubernetes（含 k3s）做受限变更：扩缩容、滚动重启、回滚、删除单个 Pod（让控制器重建）。每次都需要用户审批；变更后应再用 kubernetes_query 验证（例如 rollout_status）。",
  "parameters":{{"type":"object","properties":{{ {COMMON}, {KUBE_TARGET}, {CHECKPOINT},
    "verb":{{"type":"string","enum":["scale","rollout_restart","rollout_undo","delete_pod"]}},
    "resource":{{"type":"string","enum":["deployment","statefulset","daemonset","pod"]}},
    "name":{{"type":"string"}},
    "replicas":{{"type":"integer","description":"仅 scale"}},
    "to_revision":{{"type":"integer","description":"仅 rollout_undo，可选"}}
  }},"required":["title","explanation","verb","name"]}}}}}}"#
    );
    let docker_query = format!(
        r#"{{"type":"function","function":{{"name":"{DOCKER_QUERY}",
  "description":"只读查询 Docker / Docker Compose，在当前目标主机上执行。只读查询可自动执行；inspect 只返回状态、镜像、端口、挂载等字段，不返回环境变量。logs/compose_logs 支持服务端时间窗（since/until）与包含词（include）/排除词（exclude）先筛选再截取。",
  "parameters":{{"type":"object","properties":{{ {COMMON},
    "verb":{{"type":"string","enum":["ps","inspect","logs","stats","images","top","compose_ls","compose_ps","compose_logs"]}},
    "target":{{"type":"string","description":"容器名或 ID（inspect/logs/top）"}},
    "all":{{"type":"boolean","description":"仅 ps：包含已停止容器"}},
    "project":{{"type":"string","description":"Compose 项目名（compose_ps/compose_logs）"}},
    "service":{{"type":"string","description":"Compose 服务名（compose_logs，可选）"}},
    "tail":{{"type":"integer","description":"筛选后返回的最大日志行数，默认 200，最大 2000"}},
    "since":{{"type":"string","description":"起始时间：支持相对时长（10m、2h）、当天时刻（14:40、14:40:00）或 ISO/RFC3339 时间戳"}},
    "until":{{"type":"string","description":"结束时间（同 since 格式）"}},
    "include":{{"description":"包含词（字符串或字符串数组，在服务端先筛选再截取）","oneOf":[{{"type":"string"}},{{"type":"array","items":{{"type":"string"}}}}]}},
    "exclude":{{"description":"排除词（字符串或字符串数组，命中任意排除词的行在服务端先过滤掉）","oneOf":[{{"type":"string"}},{{"type":"array","items":{{"type":"string"}}}}]}},
    "include_mode":{{"type":"string","enum":["all","any"],"description":"多个包含词匹配逻辑：all（默认，全部包含）或 any（包含任意）"}},
    "case_insensitive":{{"type":"boolean","description":"包含/排除词是否忽略大小写（默认 false）"}},
    "sudo":{{"type":"boolean","description":"用 sudo -n 运行 docker（需人工审批）"}}
  }},"required":["title","explanation","verb"]}}}}}}"#
    );
    let docker_change = format!(
        r#"{{"type":"function","function":{{"name":"{DOCKER_CHANGE}",
  "description":"重启 / 启动 / 停止单个容器或 Compose 服务。每次都需要用户审批；之后用 docker_query 验证。",
  "parameters":{{"type":"object","properties":{{ {COMMON}, {CHECKPOINT},
    "verb":{{"type":"string","enum":["restart","start","stop","compose_restart"]}},
    "target":{{"type":"string","description":"容器名或 ID"}},
    "project":{{"type":"string","description":"仅 compose_restart"}},
    "service":{{"type":"string","description":"仅 compose_restart"}},
    "sudo":{{"type":"boolean"}}
  }},"required":["title","explanation","verb"]}}}}}}"#
    );
    let memory_propose = format!(
        r#"{{"type":"function","function":{{"name":"{MEMORY_PROPOSE}",
  "description":"提议保存一条长期记忆（环境事实、排障流程或用户偏好）。Conch 会向用户展示确认卡片，必须经用户同意才会保存；禁止在记忆中写入密码、Token 或密钥。",
  "parameters":{{"type":"object","properties":{{
    "kind":{{"type":"string","enum":["env","playbook","preference"],"description":"env=主机或集群环境线索；playbook=可复用的排障流程；preference=用户偏好"}},
    "scope":{{"type":"string","description":"适用范围（集群名、主机名或 global）"}},
    "title":{{"type":"string","description":"简短标题"}},
    "content":{{"type":"string","description":"具体内容（不含凭据）"}},
    "evidence":{{"type":"string","description":"核实依据，可选"}}
  }},"required":["kind","title","content"]}}}}}}"#
    );
    [kube_query, kube_change, docker_query, docker_change, memory_propose]
        .iter()
        .map(|raw| serde_json::from_str(raw).expect("compile-time tool schema is valid JSON"))
        .collect()
}

// ── argument helpers ────────────────────────────────────────────────────────

struct Args<'a>(&'a serde_json::Map<String, Value>);

impl<'a> Args<'a> {
    fn str(&self, key: &str) -> Result<Option<&'a str>, String> {
        match self.0.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.trim())),
            Some(_) => Err(format!("参数 {key} 必须是字符串")),
        }
    }
    fn req(&self, key: &str) -> Result<&'a str, String> {
        self.str(key)?.ok_or_else(|| format!("缺少参数 {key}"))
    }
    fn bool(&self, key: &str) -> Result<bool, String> {
        match self.0.get(key) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(format!("参数 {key} 必须是布尔值")),
        }
    }
    fn int(&self, key: &str, max: u64) -> Result<Option<u64>, String> {
        match self.0.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => {
                let n = v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                    .ok_or_else(|| format!("参数 {key} 必须是非负整数"))?;
                if n > max { return Err(format!("参数 {key} 不能超过 {max}")); }
                Ok(Some(n))
            }
        }
    }
    fn str_list(&self, key: &str, max_items: usize, max_len: usize) -> Result<Vec<String>, String> {
        match self.0.get(key) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    return Ok(Vec::new());
                }
                validate_filter_term(key, t, max_len)?;
                Ok(vec![t.to_string()])
            }
            Some(Value::Array(arr)) => {
                let mut out = Vec::new();
                for item in arr {
                    let Some(s) = item.as_str() else {
                        return Err(format!("参数 {key} 数组元素必须是字符串"));
                    };
                    let t = s.trim();
                    if t.is_empty() {
                        continue;
                    }
                    validate_filter_term(key, t, max_len)?;
                    out.push(t.to_string());
                    if out.len() > max_items {
                        return Err(format!("参数 {key} 最多允许 {max_items} 个词条"));
                    }
                }
                Ok(out)
            }
            Some(_) => Err(format!("参数 {key} 必须是字符串或字符串数组")),
        }
    }
}

fn validate_filter_term(key: &str, term: &str, max_len: usize) -> Result<(), String> {
    if term.chars().count() > max_len {
        return Err(format!("参数 {key} 单个词条不能超过 {max_len} 字符"));
    }
    if term.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return Err(format!("参数 {key} 不能包含换行符或空字符"));
    }
    Ok(())
}

fn check(value: &str, what: &str, max: usize, allowed: impl Fn(char) -> bool) -> Result<(), String> {
    if value.is_empty() || value.len() > max || value.starts_with('-') || !value.chars().all(allowed) {
        return Err(format!("{what} 格式无效：{}", value.chars().take(80).collect::<String>()));
    }
    Ok(())
}
fn k8s_name(value: &str, what: &str) -> Result<(), String> {
    check(value, what, 253, |c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-.".contains(c))
}
fn k8s_ref(value: &str, what: &str) -> Result<(), String> {
    // kind/name or name; kinds may carry a group (deployments.apps).
    let mut parts = value.splitn(2, '/');
    let first = parts.next().unwrap_or_default();
    k8s_name(first, what)?;
    if let Some(second) = parts.next() { k8s_name(second, what)?; }
    Ok(())
}
fn context_name(value: &str) -> Result<(), String> {
    check(value, "context", 512, |c| c.is_ascii_alphanumeric() || "_.:@/-".contains(c))
}
fn selector(value: &str) -> Result<(), String> {
    check(value, "selector", 1024, |c| c.is_ascii_alphanumeric() || "_.-/=!,() ".contains(c))
}
fn duration(value: &str) -> Result<(), String> {
    let (digits, unit) = value.split_at(value.len().saturating_sub(1));
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || !["s", "m", "h"].contains(&unit) || value.len() > 8 {
        return Err(format!("since 格式无效（示例 10m、2h）：{value}"));
    }
    Ok(())
}

/// Validated Docker `--since` / `--until` expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DockerTimeExpr {
    /// Already validated literal accepted directly by `docker logs --since/--until` (duration, epoch, ISO/RFC3339).
    Literal(String),
    /// Server-local time-of-day (`HH:MM:SS`), expanded safely on the remote host via `$(date +%Y-%m-%d)THH:MM:SS`.
    TodayTime(String),
    /// Server-local yesterday time-of-day (`HH:MM:SS`), expanded safely on Linux/macOS/BSD.
    YesterdayTime(String),
}

fn parse_hms_shorthand(raw: &str, field: &str, orig: &str) -> Result<Option<String>, String> {
    let parts: Vec<&str> = raw.split(':').collect();
    if (parts.len() == 2 || parts.len() == 3)
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit()))
    {
        let hh: u8 = parts[0].parse().unwrap_or(99);
        let mm: u8 = parts[1].parse().unwrap_or(99);
        let ss: u8 = parts.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
        if hh <= 23 && mm <= 59 && ss <= 59 {
            return Ok(Some(format!("{hh:02}:{mm:02}:{ss:02}")));
        }
        return Err(format!("{field} 时刻超出有效范围：{orig}"));
    }
    Ok(None)
}

pub(crate) fn parse_docker_time(value: &str, field: &str) -> Result<DockerTimeExpr, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return Err(format!("{field} 时间格式无效：{value}"));
    }
    // 0a. Today shorthand: "今天" / "today" / "今天 09:30" / "today 09:30:00"
    let today_rest = trimmed
        .strip_prefix("今天")
        .or_else(|| {
            trimmed
                .get(..5)
                .filter(|p| p.eq_ignore_ascii_case("today"))
                .and_then(|_| trimmed.get(5..))
        })
        .map(str::trim);
    if let Some(rest) = today_rest {
        if rest.is_empty() {
            return Ok(DockerTimeExpr::TodayTime("00:00:00".into()));
        }
        if let Some(hms) = parse_hms_shorthand(rest, field, value)? {
            return Ok(DockerTimeExpr::TodayTime(hms));
        }
        return Err(format!(
            "{field} 今天时间格式无效（示例：今天、今天 09:30 或 today 09:30:00）：{value}"
        ));
    }
    // 0b. Yesterday shorthand: "昨天" / "yesterday" / "昨天 16:45" / "昨天16:45:00" / "yesterday 16:45"
    let yesterday_rest = trimmed
        .strip_prefix("昨天")
        .or_else(|| {
            trimmed
                .get(..9)
                .filter(|p| p.eq_ignore_ascii_case("yesterday"))
                .and_then(|_| trimmed.get(9..))
        })
        .map(str::trim);
    if let Some(rest) = yesterday_rest {
        if rest.is_empty() {
            return Ok(DockerTimeExpr::YesterdayTime("00:00:00".into()));
        }
        if let Some(hms) = parse_hms_shorthand(rest, field, value)? {
            return Ok(DockerTimeExpr::YesterdayTime(hms));
        }
        return Err(format!(
            "{field} 昨天时间格式无效（示例：昨天、昨天 16:45 或 yesterday 16:45:00）：{value}"
        ));
    }
    // 1. Relative duration: 30s, 10m, 2h, 1d
    if trimmed.len() <= 8 {
        let (digits, unit) = trimmed.split_at(trimmed.len().saturating_sub(1));
        if !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && ["s", "m", "h", "d"].contains(&unit)
        {
            if unit == "d" {
                let days: u64 = digits.parse().map_err(|_| format!("{field} 格式无效：{value}"))?;
                return Ok(DockerTimeExpr::Literal(format!("{}h", days.saturating_mul(24))));
            }
            return Ok(DockerTimeExpr::Literal(trimmed.to_string()));
        }
    }
    // 2. Pure Unix timestamp seconds (9..=12 digits)
    if (9..=12).contains(&trimmed.len()) && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(DockerTimeExpr::Literal(trimmed.to_string()));
    }
    // 3. Time-of-day shorthand: HH:MM or HH:MM:SS
    if let Some(hms) = parse_hms_shorthand(trimmed, field, value)? {
        return Ok(DockerTimeExpr::TodayTime(hms));
    }
    // 4. ISO-8601 / RFC3339 date-time: YYYY-MM-DD[T| ]HH:MM[:SS][.frac][Z|±HH:MM]
    let normalized = trimmed.replacen(' ', "T", 1);
    let b = normalized.as_bytes();
    let valid_prefix = b.len() >= 16
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[4] == b'-'
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[7] == b'-'
        && b[8..10].iter().all(|c| c.is_ascii_digit())
        && b[10] == b'T'
        && b[11..13].iter().all(|c| c.is_ascii_digit())
        && b[13] == b':'
        && b[14..16].iter().all(|c| c.is_ascii_digit());
    let valid_chars = normalized
        .bytes()
        .all(|c| c.is_ascii_digit() || matches!(c, b'-' | b':' | b'T' | b'Z' | b'+' | b'.'));
    if valid_prefix && valid_chars {
        return Ok(DockerTimeExpr::Literal(normalized));
    }
    Err(format!(
        "{field} 格式无效（支持 10m、2h、14:40、昨天 16:45 或 2026-12-09T14:40:00）：{value}"
    ))
}

pub(crate) fn format_docker_time_flag(flag: &str, expr: &DockerTimeExpr) -> String {
    match expr {
        DockerTimeExpr::Literal(lit) => quote(&format!("{flag}={lit}")),
        DockerTimeExpr::TodayTime(hms) => format!("{flag}=\"$(date +%Y-%m-%d)T{hms}\""),
        DockerTimeExpr::YesterdayTime(hms) => format!(
            "{flag}=\"$(date -d yesterday +%Y-%m-%d 2>/dev/null || date -v-1d +%Y-%m-%d)T{hms}\""
        ),
    }
}

/// POSIX awk server-side fixed-string filter with O(tail) ring buffer and full scan accounting.
/// Reads filter terms strictly from `ENVIRON[...]` to avoid awk backslash escaping and shell injection.
/// Emits `__CONCH_LOG_META__\tmatched\tret\ttrunc\tfirst_match_ts\tlast_match_ts\tscanned\tfirst_read_ts\tlast_read_ts`.
pub(crate) const DOCKER_LOG_FILTER_AWK: &str = r#"BEGIN{inc_n=ENVIRON["CONCH_INC_N"]+0;exc_n=ENVIRON["CONCH_EXC_N"]+0;any_m=ENVIRON["CONCH_INC_ANY"]+0;ci=ENVIRON["CONCH_CI"]+0;lim=ENVIRON["CONCH_TAIL"]+0;if(lim<1)lim=200;for(i=0;i<inc_n;i++){v=ENVIRON["CONCH_INC_" i];inc[i]=ci?tolower(v):v}for(i=0;i<exc_n;i++){v=ENVIRON["CONCH_EXC_" i];exc[i]=ci?tolower(v):v}scanned=0;matched=0;first_ts="";last_ts="";first_read_ts="";last_read_ts="";err_line="";timeout_err=""}{line=$0;if(index(line,"__CONCH_TIMEOUT__\t")==1){timeout_err=substr(line,19);next}has_ts=match(line,/[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9][T ][0-9][0-9]:[0-9][0-9]:[0-9][0-9](\.[0-9]+)?(Z|[+-][0-9][0-9]:?[0-9][0-9])?/);ts=has_ts?substr(line,RSTART,RLENGTH):"";if(NR<=2&&!has_ts&&(index(line,"Error")==1||index(line,"Cannot connect to the Docker daemon")>0||index(line,"permission denied")>0||index(line,"Permission denied")>0||index(line,"insufficient permissions")>0||index(line,"no such service")>0||index(line,"No such container")>0)){if(err_line=="")err_line=line;next}scanned++;if(ts!=""){if(first_read_ts=="")first_read_ts=ts;last_read_ts=ts}hay=ci?tolower(line):line;ok=1;if(inc_n>0){if(any_m){ok=0;for(i=0;i<inc_n;i++){if(index(hay,inc[i])>0){ok=1;break}}}else{for(i=0;i<inc_n;i++){if(index(hay,inc[i])==0){ok=0;break}}}}if(ok&&exc_n>0){for(i=0;i<exc_n;i++){if(index(hay,exc[i])>0){ok=0;break}}}if(ok){if(first_ts==""&&ts!="")first_ts=ts;if(ts!="")last_ts=ts;buf[matched%lim]=line;matched++}}END{ret=matched<lim?matched:lim;trunc=matched>lim?1:0;printf "__CONCH_LOG_META__\t%d\t%d\t%d\t%s\t%s\t%d\t%s\t%s\n",matched,ret,trunc,first_ts,last_ts,scanned,first_read_ts,last_read_ts;if(timeout_err!=""){printf "__CONCH_DOCKER_ERR__\t%s\n",timeout_err}else if(err_line!=""&&matched==0){printf "__CONCH_DOCKER_ERR__\t%s\n",err_line}start=matched>lim?matched-lim:0;for(j=start;j<matched;j++){print buf[j%lim]}}"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDockerLogOutput {
    pub output: String,
    pub scanned_lines: usize,
    pub matched_count: usize,
    pub returned_count: usize,
    pub truncated: bool,
    pub first_read_time: Option<String>,
    pub last_read_time: Option<String>,
    pub first_match_time: Option<String>,
    pub last_match_time: Option<String>,
    pub docker_error: Option<String>,
}

/// Extract an RFC3339-like timestamp token from a Docker/Compose `--timestamps` log line.
pub fn extract_iso_timestamp(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    for i in 0..=bytes.len().saturating_sub(19) {
        if bytes[i].is_ascii_digit()
            && bytes[i + 4] == b'-'
            && bytes[i + 7] == b'-'
            && bytes[i + 10] == b'T'
            && bytes[i + 13] == b':'
            && bytes[i + 16] == b':'
            && bytes[i..i + 4].iter().all(|b| b.is_ascii_digit())
            && bytes[i + 5..i + 7].iter().all(|b| b.is_ascii_digit())
            && bytes[i + 8..i + 10].iter().all(|b| b.is_ascii_digit())
            && bytes[i + 11..i + 13].iter().all(|b| b.is_ascii_digit())
            && bytes[i + 14..i + 16].iter().all(|b| b.is_ascii_digit())
            && bytes[i + 17..i + 19].iter().all(|b| b.is_ascii_digit())
        {
            let mut end = i + 19;
            while end < bytes.len()
                && (bytes[end].is_ascii_digit()
                    || matches!(bytes[end], b'.' | b'Z' | b'+' | b'-' | b':'))
            {
                end += 1;
            }
            return Some(&line[i..end]);
        }
    }
    None
}

/// Parse server-side filtered Docker log output (`__CONCH_LOG_META__` header) or fall back to
/// summarizing plain `--timestamps` log lines.
pub fn parse_docker_log_output(raw: &str, requested_tail: usize) -> ParsedDockerLogOutput {
    let mut lines = raw.lines();
    if let Some(first_line) = lines.next() {
        if let Some(rest) = first_line.strip_prefix("__CONCH_LOG_META__\t") {
            let cols: Vec<&str> = rest.split('\t').collect();
            let matched_count = cols.first().and_then(|s| s.parse().ok()).unwrap_or(0);
            let returned_count = cols.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            let truncated = cols.get(2).is_some_and(|s| *s == "1");
            let first_match_time = cols
                .get(3)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let last_match_time = cols
                .get(4)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let scanned_lines = cols
                .get(5)
                .and_then(|s| s.parse().ok())
                .unwrap_or(matched_count);
            let first_read_time = cols
                .get(6)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| first_match_time.clone());
            let last_read_time = cols
                .get(7)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| last_match_time.clone());
            let mut body_lines = Vec::new();
            let mut docker_error = None;
            for line in lines {
                if let Some(err) = line.strip_prefix("__CONCH_DOCKER_ERR__\t") {
                    docker_error = Some(err.trim().to_string());
                } else {
                    body_lines.push(line);
                }
            }
            let output = body_lines.join("\n");
            return ParsedDockerLogOutput {
                output,
                scanned_lines,
                matched_count,
                returned_count,
                truncated,
                first_read_time,
                last_read_time,
                first_match_time,
                last_match_time,
                docker_error,
            };
        }
    }
    let non_empty: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut first_ts = None;
    let mut last_ts = None;
    for l in &non_empty {
        if let Some(ts) = extract_iso_timestamp(l) {
            if first_ts.is_none() {
                first_ts = Some(ts.to_string());
            }
            last_ts = Some(ts.to_string());
        }
    }
    let count = non_empty.len();
    ParsedDockerLogOutput {
        output: raw.to_string(),
        scanned_lines: count,
        matched_count: count,
        returned_count: count,
        truncated: count >= requested_tail && requested_tail > 0,
        first_read_time: first_ts.clone(),
        last_read_time: last_ts.clone(),
        first_match_time: first_ts,
        last_match_time: last_ts,
        docker_error: None,
    }
}
pub(crate) fn docker_name(value: &str, what: &str) -> Result<(), String> {
    check(value, what, 256, |c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// POSIX single-quote when the word is not made only of plainly safe characters.
pub fn quote(word: &str) -> String {
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "_./:=@,+-%".contains(c)) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}
fn join(argv: &[String]) -> String {
    argv.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" ")
}
fn s(v: &str) -> String { v.to_string() }

fn parse(arguments: &str) -> Result<serde_json::Map<String, Value>, String> {
    if arguments.len() > 16_384 { return Err("工具参数过长".into()); }
    match serde_json::from_str::<Value>(arguments) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err("工具参数不是 JSON 对象".into()),
    }
}

fn texts(a: &Args) -> Result<(String, String), String> {
    let title = a.str("title")?.unwrap_or("").chars().take(500).collect::<String>();
    let explanation = a.str("explanation")?.unwrap_or("").chars().take(4000).collect::<String>();
    Ok((title, explanation))
}

fn kube_base(a: &Args, allow_all_namespaces: bool) -> Result<(Vec<String>, bool), String> {
    let mut argv = Vec::new();
    let sudo = a.bool("sudo")?;
    match a.str("runtime")?.unwrap_or("kubectl") {
        "kubectl" => {
            if sudo { return Err("sudo 仅用于 runtime=k3s".into()); }
            argv.push(s("kubectl"));
        }
        "k3s" => {
            if sudo { argv.extend([s("sudo"), s("-n")]); }
            argv.extend([s("k3s"), s("kubectl")]);
        }
        other => return Err(format!("不支持的 runtime：{other}")),
    }
    if let Some(ctx) = a.str("context")? { context_name(ctx)?; argv.extend([s("--context"), s(ctx)]); }
    if a.bool("all_namespaces")? {
        if !allow_all_namespaces { return Err("此操作不能跨命名空间".into()); }
        argv.push(s("-A"));
    } else if let Some(ns) = a.str("namespace")? {
        k8s_name(ns, "namespace")?;
        argv.extend([s("-n"), s(ns)]);
    }
    Ok((argv, sudo))
}

fn is_secret(resource: &str) -> bool {
    let kind = resource.split('/').next().unwrap_or_default();
    let kind = kind.split('.').next().unwrap_or_default();
    matches!(kind, "secret" | "secrets")
}

fn render_kube_query(a: &Args) -> Result<(Vec<String>, bool), String> {
    let verb = a.req("verb")?;
    let (mut argv, sudo) = kube_base(a, !matches!(verb, "logs" | "rollout_status" | "rollout_history"))?;
    let resource = a.str("resource")?;
    let name = a.str("name")?;
    if let Some(r) = resource { k8s_ref(r, "resource")?; }
    if let Some(n) = name { k8s_ref(n, "name")?; }
    let sel = a.str("selector")?;
    if let Some(v) = sel { selector(v)?; }
    let with_selector = |argv: &mut Vec<String>| if let Some(v) = sel { argv.extend([s("-l"), s(v)]); };
    match verb {
        "get" => {
            let resource = resource.ok_or("get 需要 resource")?;
            let output = a.str("output")?;
            if let Some(o) = output {
                if !["wide", "yaml", "json", "name"].contains(&o) { return Err(format!("不支持的 output：{o}")); }
                if (is_secret(resource) || name.is_some_and(is_secret)) && o != "name" {
                    return Err("不能以 yaml/json/wide 读取 Secret 内容；可用 describe 查看键名和大小".into());
                }
            }
            argv.extend([s("get"), s(resource)]);
            if let Some(n) = name { argv.push(s(n)); }
            with_selector(&mut argv);
            if let Some(o) = output { argv.extend([s("-o"), s(o)]); }
        }
        "describe" => {
            argv.extend([s("describe"), s(resource.ok_or("describe 需要 resource")?)]);
            if let Some(n) = name { argv.push(s(n)); }
            with_selector(&mut argv);
        }
        "logs" => {
            argv.push(s("logs"));
            match (name, sel) {
                (Some(n), _) => argv.push(match resource { Some(r) if !n.contains('/') && r != "pod" && r != "pods" => format!("{r}/{n}"), _ => s(n) }),
                (None, Some(_)) => with_selector(&mut argv),
                (None, None) => return Err("logs 需要 name 或 selector".into()),
            }
            if let Some(c) = a.str("container")? { k8s_name(c, "container")?; argv.extend([s("-c"), s(c)]); }
            let tail = a.int("tail", 2000)?.unwrap_or(200);
            argv.push(format!("--tail={tail}"));
            if let Some(since) = a.str("since")? { duration(since)?; argv.push(format!("--since={since}")); }
            if a.bool("previous")? { argv.push(s("--previous")); }
            argv.push(s("--timestamps"));
        }
        "events" => {
            argv.extend([s("get"), s("events"), s("--sort-by=.lastTimestamp")]);
            if let Some(n) = name {
                if n.contains('/') { return Err("events 的 name 只写对象名".into()); }
                argv.extend([s("--field-selector"), format!("involvedObject.name={n}")]);
            }
        }
        "top_pods" => { argv.extend([s("top"), s("pods")]); if let Some(n) = name { argv.push(s(n)); } with_selector(&mut argv); }
        "top_nodes" => { argv.extend([s("top"), s("nodes")]); if let Some(n) = name { argv.push(s(n)); } }
        "rollout_status" | "rollout_history" => {
            let target = rollout_target(resource, name)?;
            argv.extend([s("rollout"), s(if verb == "rollout_status" { "status" } else { "history" }), target]);
            if verb == "rollout_status" { argv.push(s("--timeout=30s")); }
        }
        "api_resources" => argv.push(s("api-resources")),
        "version" => argv.push(s("version")),
        "contexts" => { argv.retain(|w| w != "-A"); argv.extend([s("config"), s("get-contexts")]); }
        "can_i" => argv.extend([s("auth"), s("can-i"), s("--list")]),
        other => return Err(format!("不支持的查询：{other}")),
    }
    Ok((argv, sudo))
}

fn rollout_target(resource: Option<&str>, name: Option<&str>) -> Result<String, String> {
    const ALLOWED_ROLLOUT: &[&str] = &[
        "deployment", "deployments", "deploy",
        "statefulset", "statefulsets", "sts",
        "daemonset", "daemonsets", "ds",
    ];
    let name = name.ok_or("需要 name")?;
    if let Some((kind, obj)) = name.split_once('/') {
        if obj.is_empty() || !ALLOWED_ROLLOUT.contains(&kind) {
            return Err("rollout 仅支持 deployment / statefulset / daemonset".into());
        }
        return Ok(name.into());
    }
    let resource = resource.unwrap_or("deployment");
    if !ALLOWED_ROLLOUT.contains(&resource) {
        return Err("rollout 仅支持 deployment / statefulset / daemonset".into());
    }
    Ok(format!("{resource}/{name}"))
}

fn render_kube_change(a: &Args) -> Result<Vec<String>, String> {
    let verb = a.req("verb")?;
    let (mut argv, _) = kube_base(a, false)?;
    let name = a.req("name")?;
    k8s_name(name, "name")?;
    let resource = a.str("resource")?.unwrap_or(if verb == "delete_pod" { "pod" } else { "deployment" });
    match verb {
        "scale" => {
            if !["deployment", "statefulset"].contains(&resource) { return Err("scale 仅支持 deployment / statefulset".into()); }
            let replicas = a.int("replicas", 1000)?.ok_or("scale 需要 replicas")?;
            argv.extend([s("scale"), format!("{resource}/{name}"), format!("--replicas={replicas}")]);
        }
        "rollout_restart" | "rollout_undo" => {
            if !["deployment", "statefulset", "daemonset"].contains(&resource) { return Err("rollout 仅支持 deployment / statefulset / daemonset".into()); }
            argv.extend([s("rollout"), s(if verb == "rollout_restart" { "restart" } else { "undo" }), format!("{resource}/{name}")]);
            if verb == "rollout_undo" { if let Some(rev) = a.int("to_revision", 1_000_000)? { argv.push(format!("--to-revision={rev}")); } }
        }
        "delete_pod" => {
            if resource != "pod" { return Err("delete_pod 只能删除单个 Pod".into()); }
            argv.extend([s("delete"), s("pod"), s(name), s("--wait=false")]);
        }
        other => return Err(format!("不支持的变更：{other}")),
    }
    Ok(argv)
}

fn docker_base(a: &Args) -> Result<(Vec<String>, bool), String> {
    let sudo = a.bool("sudo")?;
    let mut argv = Vec::new();
    if sudo { argv.extend([s("sudo"), s("-n")]); }
    argv.push(s("docker"));
    Ok((argv, sudo))
}

const INSPECT_FORMAT: &str = "{{.Name}} image={{.Config.Image}} state={{json .State}} restarts={{.RestartCount}} ports={{json .NetworkSettings.Ports}} mounts={{json .Mounts}}";

fn render_docker_query(a: &Args) -> Result<(String, bool), String> {
    let verb = a.req("verb")?;
    let (mut argv, sudo) = docker_base(a)?;
    match verb {
        "ps" => {
            argv.push(s("ps"));
            if a.bool("all")? {
                argv.push(s("-a"));
            }
            return Ok((join(&argv), sudo));
        }
        "inspect" => {
            let t = a.req("target")?;
            docker_name(t, "target")?;
            argv.extend([s("inspect"), s("--format"), s(INSPECT_FORMAT), s(t)]);
            return Ok((join(&argv), sudo));
        }
        "stats" => {
            argv.extend([s("stats"), s("--no-stream")]);
            if let Some(t) = a.str("target")? {
                docker_name(t, "target")?;
                argv.push(s(t));
            }
            return Ok((join(&argv), sudo));
        }
        "images" => {
            argv.push(s("images"));
            return Ok((join(&argv), sudo));
        }
        "top" => {
            let t = a.req("target")?;
            docker_name(t, "target")?;
            argv.extend([s("top"), s(t)]);
            return Ok((join(&argv), sudo));
        }
        "compose_ls" => {
            argv.extend([s("compose"), s("ls"), s("-a")]);
            return Ok((join(&argv), sudo));
        }
        "compose_ps" => {
            let p = a.req("project")?;
            docker_name(p, "project")?;
            argv.extend([s("compose"), s("-p"), s(p), s("ps"), s("-a")]);
            return Ok((join(&argv), sudo));
        }
        "logs" | "compose_logs" => {}
        other => return Err(format!("不支持的查询：{other}")),
    }

    let tail_val = a.int("tail", 2000)?.unwrap_or(200).max(1);
    let since_expr = match a.str("since")? {
        Some(v) => Some(parse_docker_time(v, "since")?),
        None => None,
    };
    let until_expr = match a.str("until")? {
        Some(v) => Some(parse_docker_time(v, "until")?),
        None => None,
    };
    let include = a.str_list("include", 8, 200)?;
    let exclude = a.str_list("exclude", 8, 200)?;
    let include_mode = a.str("include_mode")?.unwrap_or("all");
    if !matches!(include_mode, "all" | "any") {
        return Err(format!("include_mode 仅支持 all 或 any：{include_mode}"));
    }
    let case_insensitive = a.bool("case_insensitive")?;
    let has_filter = !include.is_empty() || !exclude.is_empty();

    let mut parts: Vec<String> = argv.iter().map(|w| quote(w)).collect();
    if verb == "compose_logs" {
        let p = a.req("project")?;
        docker_name(p, "project")?;
        parts.extend(["compose".into(), "-p".into(), quote(p), "logs".into()]);
    } else {
        let t = a.req("target")?;
        docker_name(t, "target")?;
        parts.push("logs".into());
    }

    if has_filter {
        if since_expr.is_none() {
            let scan_limit = a.int("scan_limit", 100_000)?.unwrap_or(50_000).max(tail_val);
            parts.push(format!("--tail={scan_limit}"));
        }
    } else {
        parts.push(format!("--tail={tail_val}"));
    }
    if let Some(ref expr) = since_expr {
        parts.push(format_docker_time_flag("--since", expr));
    }
    if let Some(ref expr) = until_expr {
        parts.push(format_docker_time_flag("--until", expr));
    }
    parts.push("--timestamps".into());

    if verb == "compose_logs" {
        if let Some(svc) = a.str("service")? {
            docker_name(svc, "service")?;
            parts.push(quote(svc));
        }
    } else {
        let t = a.req("target")?;
        parts.push(quote(t));
    }

    let base_cmd = parts.join(" ");
    if !has_filter {
        return Ok((base_cmd, sudo));
    }

    let mut env_assigns = vec![
        format!("CONCH_INC_N={}", include.len()),
        format!("CONCH_EXC_N={}", exclude.len()),
        format!("CONCH_INC_ANY={}", if include_mode == "any" { 1 } else { 0 }),
        format!("CONCH_CI={}", if case_insensitive { 1 } else { 0 }),
        format!("CONCH_TAIL={tail_val}"),
    ];
    for (idx, term) in include.iter().enumerate() {
        env_assigns.push(format!("CONCH_INC_{idx}={}", quote(term)));
    }
    for (idx, term) in exclude.iter().enumerate() {
        env_assigns.push(format!("CONCH_EXC_{idx}={}", quote(term)));
    }
    let filtered_cmd = format!(
        "{base_cmd} 2>&1 | {} awk {}",
        env_assigns.join(" "),
        quote(DOCKER_LOG_FILTER_AWK)
    );
    Ok((filtered_cmd, sudo))
}

fn render_docker_change(a: &Args) -> Result<Vec<String>, String> {
    let verb = a.req("verb")?;
    let (mut argv, _) = docker_base(a)?;
    match verb {
        "restart" | "start" | "stop" => { let t = a.req("target")?; docker_name(t, "target")?; argv.extend([s(verb), s(t)]); }
        "compose_restart" => {
            let p = a.req("project")?; docker_name(p, "project")?;
            let svc = a.req("service")?; docker_name(svc, "service")?;
            argv.extend([s("compose"), s("-p"), s(p), s("restart"), s(svc)]);
        }
        other => return Err(format!("不支持的变更：{other}")),
    }
    Ok(argv)
}

/// Validate and render a read-only `kubernetes_query` tool call into raw argv (without sudo).
pub(crate) fn render_kube_query_argv(arguments: &str) -> Result<Vec<String>, String> {
    let map = parse(arguments)?;
    let a = Args(&map);
    let (argv, sudo) = render_kube_query(&a)?;
    if sudo {
        return Err("MCP 只读模式不支持 sudo".into());
    }
    Ok(argv)
}

/// Validate and render a controlled Kubernetes change (`rollout_restart`, `rollout_undo`, `scale`)
/// into raw argv, rejecting `sudo`, `all_namespaces`, unsupported verbs, and invalid k8s names.
pub fn render_kube_change_argv(arguments: &str) -> Result<Vec<String>, String> {
    let map = parse(arguments)?;
    let a = Args(&map);
    if a.bool("sudo")? {
        return Err("MCP 受控变更不支持 sudo".into());
    }
    if a.bool("all_namespaces")? {
        return Err("MCP 受控变更禁止跨命名空间（all_namespaces）".into());
    }
    let verb = a.req("verb")?;
    if !matches!(verb, "rollout_restart" | "rollout_undo" | "scale") {
        return Err(format!(
            "MCP 仅支持 rollout_restart / rollout_undo / scale，不支持：{verb}"
        ));
    }
    render_kube_change(&a)
}

/// Join raw argv into a POSIX-safe shell string for display or remote SSH execution.
pub fn join_argv(argv: &[String]) -> String {
    join(argv)
}

/// Validate and render a structured tool call. `propose_command` is not handled here.
pub fn render(name: &str, arguments: &str) -> Result<Rendered, String> {
    let map = parse(arguments)?;
    let a = Args(&map);
    let (title, explanation) = texts(&a)?;
    let (command, read_only) = match name {
        KUBE_QUERY => {
            let (argv, sudo) = render_kube_query(&a)?;
            (join(&argv), !sudo)
        }
        DOCKER_QUERY => {
            let (cmd, sudo) = render_docker_query(&a)?;
            (cmd, !sudo)
        }
        KUBE_CHANGE => (join(&render_kube_change(&a)?), false),
        DOCKER_CHANGE => (join(&render_docker_change(&a)?), false),
        other => return Err(format!("未知工具：{other}")),
    };
    let title = if title.is_empty() { command.chars().take(80).collect() } else { title };
    let checkpoint = if read_only { None } else { map.get("checkpoint").filter(|v| !v.is_null()).cloned() };
    Ok(Rendered { title, command, explanation, read_only, checkpoint })
}

/// Re-render at approval time; the displayed command must be byte-identical.
pub fn verify(spec: &ToolSpec, command: &str) -> Result<Rendered, String> {
    let rendered = render(&spec.name, &spec.arguments)?;
    if rendered.command != command {
        return Err("结构化工具命令与生成结果不一致，未执行".into());
    }
    Ok(rendered)
}
