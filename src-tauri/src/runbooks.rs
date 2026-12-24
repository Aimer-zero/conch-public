//! Structured Multi-Step DAG Runbook Engine & Redacted Postmortem Generator.

use crate::{redact::redact_sensitive, store::Store};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::State;

const SEEDED_SETTING_KEY: &str = "runbooks.starter_seeded.v1";

fn default_true() -> bool {
    true
}
fn default_category() -> String {
    "custom".into()
}
fn default_on_failure() -> String {
    "stop".into()
}
fn default_severity() -> String {
    "SEV2".into()
}
fn default_audit_limit() -> usize {
    10
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn next_runbook_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("rb-{now:x}-{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunbookStep {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub kind: String,
    #[serde(default)]
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_arguments: Option<Value>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default = "default_true")]
    pub read_only: bool,
    #[serde(default)]
    pub require_approval: bool,
    #[serde(default = "default_on_failure")]
    pub on_failure: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "expectContains"
    )]
    pub expected_pattern: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredRunbook {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<Value>,
    pub steps: Vec<RunbookStep>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostmortemStepEntry {
    #[serde(default)]
    pub step_id: String,
    pub title: String,
    pub status: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub timestamp: Option<String>,
    #[serde(default)]
    pub output: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostmortemInput {
    pub title: String,
    #[serde(default = "default_severity")]
    pub severity: String,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub resolved_at: String,
    #[serde(default)]
    pub runbook_name: Option<String>,
    #[serde(default)]
    pub timeline: Vec<PostmortemStepEntry>,
    #[serde(default)]
    pub steps: Vec<PostmortemStepEntry>,
    #[serde(default)]
    pub root_cause: String,
    #[serde(default)]
    pub actions_taken: Vec<String>,
    #[serde(default, alias = "actionItems")]
    pub follow_ups: Vec<String>,
    #[serde(default = "default_audit_limit")]
    pub include_audit_limit: usize,
}

pub fn ensure_schema(store: &Store) -> Result<(), String> {
    store
        .conn
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS structured_runbooks(
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL,
                category TEXT NOT NULL,
                definition_json TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );",
        )
        .map_err(|e| e.to_string())
}

/// Topologically orders runbook steps via Kahn's algorithm, rejecting duplicate IDs,
/// dangling dependencies, and cycles.
pub(crate) fn topo_sort_steps(steps: &[RunbookStep]) -> Result<Vec<RunbookStep>, String> {
    if steps.is_empty() || steps.len() > 100 {
        return Err("Runbook 必须包含 1 到 100 个步骤".into());
    }

    let mut id_to_step: HashMap<&str, &RunbookStep> = HashMap::with_capacity(steps.len());
    for step in steps {
        let sid = step.id.trim();
        if sid.is_empty() || sid.len() > 80 {
            return Err("Runbook 步骤 ID 不能为空且不超过 80 字符".into());
        }
        if id_to_step.insert(sid, step).is_some() {
            return Err(format!("Runbook 步骤 ID「{sid}」重复"));
        }
    }

    let mut in_degree: HashMap<&str, usize> = HashMap::with_capacity(steps.len());
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::with_capacity(steps.len());
    for step in steps {
        let sid = step.id.trim();
        in_degree.insert(sid, 0);
        adj.entry(sid).or_default();
    }
    for step in steps {
        let sid = step.id.trim();
        let mut seen_deps = HashSet::new();
        for dep in &step.depends_on {
            let d = dep.trim();
            if d == sid {
                return Err(format!("步骤「{sid}」不能依赖自身（DAG 循环）"));
            }
            if !id_to_step.contains_key(d) {
                return Err(format!("步骤「{sid}」引用了不存在的前置步骤「{d}」"));
            }
            if seen_deps.insert(d) {
                adj.entry(d).or_default().push(sid);
                *in_degree.entry(sid).or_insert(0) += 1;
            }
        }
    }

    let mut queue: VecDeque<&str> = steps
        .iter()
        .map(|s| s.id.trim())
        .filter(|sid| in_degree.get(sid).copied().unwrap_or(0) == 0)
        .collect();
    let mut ordered = Vec::with_capacity(steps.len());
    while let Some(node) = queue.pop_front() {
        if let Some(st) = id_to_step.get(node) {
            ordered.push((*st).clone());
        }
        if let Some(neighbors) = adj.get(node) {
            for &next in neighbors {
                if let Some(deg) = in_degree.get_mut(next) {
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(next);
                    }
                }
            }
        }
    }
    if ordered.len() != steps.len() {
        return Err("Runbook 步骤依赖存在循环（DAG 校验失败）".into());
    }
    Ok(ordered)
}

/// Validates unique step IDs, valid dependency references, and DAG acyclicity via Kahn's sort.
pub fn validate_runbook_dag(runbook: &StructuredRunbook) -> Result<Vec<String>, String> {
    if runbook.name.trim().is_empty() || runbook.name.len() > 160 {
        return Err("Runbook 名称不能为空且不超过 160 字符".into());
    }
    if runbook.steps.is_empty() || runbook.steps.len() > 100 {
        return Err("Runbook 必须包含 1 到 100 个步骤".into());
    }

    for step in &runbook.steps {
        let sid = step.id.trim();
        if sid.is_empty() || sid.len() > 80 {
            return Err("Runbook 步骤 ID 不能为空且不超过 80 字符".into());
        }
        if step.title.trim().is_empty() {
            return Err(format!("步骤「{sid}」标题不能为空"));
        }
        if !matches!(
            step.kind.trim(),
            "shell" | "k8s" | "docker" | "mcp" | "approval" | "ai_analyze" | "probe" | "assert" | "action" | "verify"
        ) {
            return Err(format!("步骤「{sid}」类型「{}」不受支持", step.kind));
        }
    }

    let ordered = topo_sort_steps(&runbook.steps)?;
    Ok(ordered
        .into_iter()
        .map(|s| s.id.trim().to_string())
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn step(
    id: &str,
    title: &str,
    description: &str,
    kind: &str,
    command: &str,
    depends_on: &[&str],
    read_only: bool,
    require_approval: bool,
) -> RunbookStep {
    RunbookStep {
        id: id.into(),
        title: title.into(),
        description: description.into(),
        kind: kind.into(),
        command: command.into(),
        prompt: None,
        mcp_server_id: None,
        mcp_tool_name: None,
        mcp_arguments: None,
        depends_on: depends_on.iter().map(|s| (*s).into()).collect(),
        read_only,
        require_approval,
        on_failure: "stop".into(),
        expected_pattern: None,
    }
}

pub fn starter_runbooks() -> Vec<StructuredRunbook> {
    let now = now_unix_secs();
    vec![
        StructuredRunbook {
            id: "builtin-k8s-crashloop".into(),
            name: "K8s Pod CrashLoop Investigation".into(),
            description: "只读并行采集异常 Pod 状态、事件与上一次崩溃日志，经 AI 归因并在人工审批后执行受控重启。".into(),
            category: "k8s".into(),
            inputs: vec![],
            steps: vec![
                step("list_pods", "列出非 Running Pod", "扫描集群异常 Pod 与重启次数", "k8s", "kubectl get pods -A --field-selector=status.phase!=Running", &[], true, false),
                step("describe_pod", "采集 Pod Describe 详情", "检查退出码、OOMKilled 与探针失败记录", "k8s", "kubectl describe pod <pod> -n <namespace>", &["list_pods"], true, false),
                step("prev_logs", "抓取上一次容器崩溃日志", "读取 --previous 最近 200 行日志", "k8s", "kubectl logs <pod> -n <namespace> --previous --tail=200", &["list_pods"], true, false),
                step("ns_events", "检查命名空间近期 Warning 事件", "按时间排序拉取事件上下文", "k8s", "kubectl get events -n <namespace> --sort-by=.lastTimestamp", &["list_pods"], true, false),
                step("ai_triage", "AI 综合归因与影响评估", "综合 Describe/日志/事件定位 CrashLoop 根因并给出修复方案", "ai_analyze", "分析上述只读证据，区分 OOMKilled、配置缺失、依赖超时与探针异常。", &["describe_pod", "prev_logs", "ns_events"], true, false),
                step("approval_gate", "人工审批变更闸门", "变更前必须人工确认影响范围与回滚方案", "approval", "确认是否执行滚动重启或回滚", &["ai_triage"], false, true),
                step("rollout_restart", "受控滚动重启 Deployment", "审批通过后滚动重启目标工作负载并验证就绪", "k8s", "kubectl rollout restart deployment/<deployment> -n <namespace>", &["approval_gate"], false, true),
            ],
            created_at: now,
            updated_at: now,
        },
        StructuredRunbook {
            id: "builtin-linux-disk-pressure".into(),
            name: "Linux Disk Pressure Triage".into(),
            description: "只读排查磁盘空间与 Inode 压力、大目录、已删除但仍被进程占用的文件句柄，审批后再执行安全清理。".into(),
            category: "linux".into(),
            inputs: vec![],
            steps: vec![
                step("check_df", "检查文件系统与 Inode 使用率", "定位触发告警的挂载点", "shell", "df -hT && df -ih", &[], true, false),
                step("top_dirs", "定位 /var 与 /tmp 大体积目录", "统计前 20 大目录占用", "shell", "du -xhd 2 /var /tmp 2>/dev/null | sort -hr | head -n 20", &["check_df"], true, false),
                step("deleted_open", "排查已删除未释放文件句柄", "检查被进程占用的 deleted 文件", "shell", "lsof +L1 2>/dev/null | head -n 30", &["check_df"], true, false),
                step("journal_usage", "检查 systemd journal 日志体积", "评估系统日志可回收空间", "shell", "journalctl --disk-usage", &["check_df"], true, false),
                step("ai_triage", "AI 空间归因与清理建议", "汇总可安全释放项并评估服务影响", "ai_analyze", "基于只读排查结果输出风险最低的磁盘释放方案。", &["top_dirs", "deleted_open", "journal_usage"], true, false),
                step("approval_gate", "人工审批清理操作", "确认清理范围不会影响业务数据", "approval", "确认是否执行 journalctl 过期日志回收", &["ai_triage"], false, true),
                step("vacuum_logs", "按时间窗口回收 systemd 日志", "仅保留最近 7 天系统日志", "shell", "journalctl --vacuum-time=7d", &["approval_gate"], false, true),
            ],
            created_at: now,
            updated_at: now,
        },
        StructuredRunbook {
            id: "builtin-service-high-latency".into(),
            name: "Service High-Latency Check".into(),
            description: "只读诊断高延迟服务：并发采集系统负载、TCP 连接态、Top CPU 进程及 HTTP TTFB 耗时，审批后再执行缓解。".into(),
            category: "service".into(),
            inputs: vec![],
            steps: vec![
                step("sys_load", "采集系统负载与 CPU 饱和度", "检查 load average、iowait 与上下文切换", "shell", "uptime && vmstat 1 3", &[], true, false),
                step("socket_stat", "检查 TCP 连接状态与 TIME_WAIT", "识别连接池耗尽或半连接积压", "shell", "ss -s && ss -tan state time-wait | wc -l", &[], true, false),
                step("top_cpu", "定位高 CPU / 内存占用进程", "列出资源消耗前 15 个进程", "shell", "ps aux --sort=-%cpu | head -n 15", &["sys_load"], true, false),
                step("http_timing", "分解探测健康端点阶段耗时", "区分 DNS、TCP、TTFB 与总耗时", "shell", "curl -sS -o /dev/null -w 'dns=%{time_namelookup} connect=%{time_connect} ttfb=%{time_starttransfer} total=%{time_total} code=%{http_code}\n' http://127.0.0.1:8080/healthz", &["socket_stat"], true, false),
                step("ai_triage", "AI 延迟瓶颈定位", "关联主机资源与网络分阶段耗时给出根因假设", "ai_analyze", "分析 CPU/IO、连接数与 TTFB 数据，判断瓶颈位于应用层、下游依赖还是系统资源。", &["top_cpu", "http_timing"], true, false),
                step("approval_gate", "人工审批缓解动作", "执行重启或扩容前须经值班工程师批准", "approval", "确认是否重启或扩容受影响服务", &["ai_triage"], false, true),
                step("mitigate_service", "执行受控服务缓解", "审批通过后平滑重载目标服务并复测延迟", "shell", "systemctl reload-or-restart <service>", &["approval_gate"], false, true),
            ],
            created_at: now,
            updated_at: now,
        },
    ]
}

pub fn store_save_runbook(
    store: &Store,
    mut runbook: StructuredRunbook,
) -> Result<StructuredRunbook, String> {
    validate_runbook_dag(&runbook)?;
    let now = now_unix_secs();
    if runbook.id.trim().is_empty() {
        runbook.id = next_runbook_id();
        runbook.created_at = now;
    } else if runbook.created_at <= 0 {
        runbook.created_at = now;
    }
    runbook.name = runbook.name.trim().to_string();
    runbook.description = runbook.description.trim().to_string();
    runbook.category = runbook.category.trim().to_string();
    if runbook.category.is_empty() {
        runbook.category = "custom".into();
    }
    runbook.updated_at = now;
    let definition_json = if runbook.inputs.is_empty() {
        serde_json::to_string(&runbook.steps).map_err(|e| e.to_string())?
    } else {
        serde_json::to_string(&serde_json::json!({
            "steps": runbook.steps,
            "inputs": runbook.inputs,
        }))
        .map_err(|e| e.to_string())?
    };
    store
        .conn
        .execute(
            "INSERT INTO structured_runbooks(id,name,description,category,definition_json,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(id) DO UPDATE SET
               name=excluded.name,
               description=excluded.description,
               category=excluded.category,
               definition_json=excluded.definition_json,
               updated_at=excluded.updated_at",
            params![
                runbook.id,
                runbook.name,
                runbook.description,
                runbook.category,
                definition_json,
                runbook.created_at,
                runbook.updated_at,
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(runbook)
}

fn parse_definition_json(def_raw: &str) -> (Vec<RunbookStep>, Vec<Value>) {
    match serde_json::from_str::<Value>(def_raw) {
        Ok(Value::Array(arr)) => (
            serde_json::from_value(Value::Array(arr)).unwrap_or_default(),
            Vec::new(),
        ),
        Ok(Value::Object(obj)) => (
            obj.get("steps")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default(),
            obj.get("inputs")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        ),
        _ => (Vec::new(), Vec::new()),
    }
}

fn ensure_starters_seeded(store: &Store) -> Result<(), String> {
    let count: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM structured_runbooks", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if count == 0 && store.setting_get(SEEDED_SETTING_KEY)?.is_none() {
        for rb in starter_runbooks() {
            store_save_runbook(store, rb)?;
        }
        store.setting_set(SEEDED_SETTING_KEY, "1")?;
    }
    Ok(())
}

pub(crate) fn load_runbook_by_id(
    store: &Store,
    id: &str,
) -> Result<Option<StructuredRunbook>, String> {
    use rusqlite::OptionalExtension;
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    ensure_starters_seeded(store)?;
    store
        .conn
        .query_row(
            "SELECT id,name,description,category,definition_json,created_at,updated_at
             FROM structured_runbooks WHERE id=?1",
            [trimmed],
            |r| {
                let def_raw: String = r.get(4)?;
                let (steps, inputs) = parse_definition_json(&def_raw);
                Ok(StructuredRunbook {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    description: r.get(2)?,
                    category: r.get(3)?,
                    inputs,
                    steps,
                    created_at: r.get(5)?,
                    updated_at: r.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())
}

pub fn store_list_runbooks(store: &Store) -> Result<Vec<StructuredRunbook>, String> {
    ensure_starters_seeded(store)?;
    let mut st = store
        .conn
        .prepare(
            "SELECT id,name,description,category,definition_json,created_at,updated_at
             FROM structured_runbooks ORDER BY updated_at DESC, id ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([], |r| {
            let def_raw: String = r.get(4)?;
            let (steps, inputs) = parse_definition_json(&def_raw);
            Ok(StructuredRunbook {
                id: r.get(0)?,
                name: r.get(1)?,
                description: r.get(2)?,
                category: r.get(3)?,
                inputs,
                steps,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

pub fn store_delete_runbook(store: &Store, id: &str) -> Result<(), String> {
    store
        .conn
        .execute("DELETE FROM structured_runbooks WHERE id=?1", [id.trim()])
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn build_postmortem_markdown(store: &Store, input: &PostmortemInput) -> Result<String, String> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err("故障复盘标题不能为空".into());
    }
    let severity = if input.severity.trim().is_empty() {
        "SEV2"
    } else {
        input.severity.trim()
    };
    let generated_at = chrono::Utc::now().to_rfc3339();
    let started = if input.started_at.trim().is_empty() {
        "未指定"
    } else {
        input.started_at.trim()
    };
    let resolved = if input.resolved_at.trim().is_empty() {
        "进行中"
    } else {
        input.resolved_at.trim()
    };

    let mut md = String::new();
    md.push_str(&format!("# Incident Postmortem: {title}\n\n"));
    md.push_str("| Field | Value |\n| --- | --- |\n");
    md.push_str(&format!("| **Severity** | `{severity}` |\n"));
    md.push_str(&format!("| **Timeframe** | `{started}` → `{resolved}` |\n"));
    if let Some(target) = input.target.as_deref().filter(|s| !s.trim().is_empty()) {
        md.push_str(&format!("| **Target** | `{}` |\n", target.trim()));
    }
    if let Some(rb) = input.runbook_name.as_deref().filter(|s| !s.trim().is_empty()) {
        md.push_str(&format!("| **Runbook** | {} |\n", rb.trim()));
    }
    md.push_str(&format!("| **Generated At** | `{generated_at}` |\n\n"));

    if !input.summary.trim().is_empty() {
        md.push_str("## Summary\n\n");
        md.push_str(input.summary.trim());
        md.push_str("\n\n");
    }

    md.push_str("## Root Cause\n\n");
    if input.root_cause.trim().is_empty() {
        md.push_str("_Pending further root cause confirmation._\n\n");
    } else {
        md.push_str(input.root_cause.trim());
        md.push_str("\n\n");
    }

    let entries: &[PostmortemStepEntry] = if !input.timeline.is_empty() {
        &input.timeline
    } else {
        &input.steps
    };
    md.push_str("## Execution Timeline\n\n");
    if entries.is_empty() {
        md.push_str("_No timeline steps recorded._\n\n");
    } else {
        for (idx, item) in entries.iter().enumerate() {
            let ts = item.timestamp.as_deref().unwrap_or("-");
            let label = if !item.step_id.is_empty() {
                item.step_id.as_str()
            } else {
                item.kind.as_deref().unwrap_or("step")
            };
            md.push_str(&format!(
                "{}. **[{}]** `{}` ({}) — {}\n",
                idx + 1,
                item.status.to_uppercase(),
                label,
                ts,
                item.title
            ));
            let excerpt: String = item.output.trim().chars().take(600).collect();
            if !excerpt.is_empty() {
                md.push_str("   ```text\n");
                for line in excerpt.lines() {
                    md.push_str("   ");
                    md.push_str(line);
                    md.push('\n');
                }
                md.push_str("   ```\n");
            }
        }
        md.push('\n');
    }

    md.push_str("## Actions Taken\n\n");
    if input.actions_taken.is_empty() {
        md.push_str("- No remediation actions listed.\n\n");
    } else {
        for act in &input.actions_taken {
            if !act.trim().is_empty() {
                md.push_str(&format!("- {}\n", act.trim()));
            }
        }
        md.push('\n');
    }

    let limit = input.include_audit_limit.min(50) as i64;
    if limit > 0 {
        let mut st = store
            .conn
            .prepare(
                "SELECT created_at, level, action, command, reason
                 FROM audit_log ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let audit_rows: Vec<(String, String, String, String, String)> = st
            .query_map([limit], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        if !audit_rows.is_empty() {
            md.push_str("## Recent Audit Highlights\n\n");
            md.push_str("| Time | Level | Action | Command / Target | Detail |\n| --- | --- | --- | --- | --- |\n");
            for (ts, lvl, act, cmd, reason) in audit_rows {
                let cmd_clean = cmd.replace(['|', '\n', '\r'], " ");
                let reason_clean = reason.replace(['|', '\n', '\r'], " ");
                md.push_str(&format!(
                    "| `{ts}` | `{lvl}` | `{act}` | `{cmd_clean}` | {reason_clean} |\n"
                ));
            }
            md.push('\n');
        }
    }

    if !input.follow_ups.is_empty() {
        md.push_str("## Follow-Up Items\n\n");
        for item in &input.follow_ups {
            if !item.trim().is_empty() {
                md.push_str(&format!("- [ ] {}\n", item.trim()));
            }
        }
        md.push('\n');
    }

    Ok(redact_sensitive(&md))
}

#[tauri::command]
pub fn runbook_list(state: State<'_, Mutex<Store>>) -> Result<Vec<StructuredRunbook>, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store_list_runbooks(&store)
}

#[tauri::command]
pub fn runbook_save(
    state: State<'_, Mutex<Store>>,
    runbook: StructuredRunbook,
) -> Result<StructuredRunbook, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store_save_runbook(&store, runbook)
}

#[tauri::command]
pub fn runbook_delete(state: State<'_, Mutex<Store>>, id: String) -> Result<(), String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store_delete_runbook(&store, &id)
}

#[tauri::command]
pub fn runbook_generate_postmortem(
    state: State<'_, Mutex<Store>>,
    input: PostmortemInput,
) -> Result<String, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    build_postmortem_markdown(&store, &input)
}
