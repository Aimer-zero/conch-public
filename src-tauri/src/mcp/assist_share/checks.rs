use super::{
    approval::{verify_shared_ssh, Approvals},
    exec, now_epoch_ms, sampling, select, usable_ssh, Endpoint, Resource, CHANGED,
};
use crate::{
    mcp::{BoxFuture, McpBackend, TauriMcpBackend},
    pty::SessionManager,
    sql_client,
    store::{DbConnectionRecord, Store},
};
use conch_assist_proto::ToolSpec;
use conch_probe::SharedDiagnostics;
use futures_util::{stream, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

pub(super) const LIST: &str = "probe_shared_resources";
pub(super) const SSH: &str = "probe_cluster_ssh_ro";
pub(super) const DATABASE: &str = "probe_db_inspect";
pub(super) const JOB: &str = "probe_diagnostic_job";
const INVALID: &str = "Invalid diagnostic parameters / 诊断参数无效";
const VAULT: &str = "无法读取已保存凭据，请检查本机凭据库 / Cannot read the saved credential. Check the local vault.";
const UNAVAILABLE: &str =
    "Connection unavailable or insufficient database permissions / 数据库连接不可用或权限不足";
const DISCONNECTED: &str = "SSH session changed or disconnected / SSH 会话已变更或断开";
const FAILED: &str = "Check failed on this server / 此服务器无法完成检查";

pub(super) struct Diagnostics {
    runner: Arc<Runner>,
    pub(super) revoke: CancellationToken,
    job: Mutex<Option<sampling::Job>>,
    commands: Option<Mutex<Option<sampling::Job>>>,
    approvals: Option<Approvals>,
}

impl std::fmt::Debug for Diagnostics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedDiagnostics")
    }
}

trait Inspector: Send + Sync {
    fn verify_command(&self, resource: &Resource, command: &str) -> Result<(), &'static str>;

    fn inspect<'a>(
        &'a self,
        resource: &'a Resource,
        action: &'a str,
    ) -> BoxFuture<'a, Result<Value, &'static str>>;
}

impl Inspector for AppHandle {
    fn verify_command(&self, resource: &Resource, command: &str) -> Result<(), &'static str> {
        let session = verify_shared_ssh(self, resource)?;
        TauriMcpBackend { app: self.clone() }
            .check_readonly_exec(&session.sid, command)
            .map_err(|_| "Local policy blocked this check / 本机策略已阻止该检查")
    }

    fn inspect<'a>(
        &'a self,
        resource: &'a Resource,
        action: &'a str,
    ) -> BoxFuture<'a, Result<Value, &'static str>> {
        Box::pin(async move {
            match &resource.endpoint {
                Endpoint::Ssh { sid, identity } => ssh(self, sid, identity, action).await,
                Endpoint::Database(record) => database(self, record, action).await,
            }
        })
    }
}

pub(super) struct Runner {
    inspector: Box<dyn Inspector>,
    pub resources: Vec<Resource>,
    checks: Arc<AtomicU64>,
    slots: Semaphore,
    expires_at_ms: u64,
    revoke: CancellationToken,
}

impl Diagnostics {
    pub fn new(
        app: AppHandle,
        resources: Vec<Resource>,
        revoke: CancellationToken,
        checks: Arc<AtomicU64>,
    ) -> Arc<Self> {
        Self::with_grant(app, resources, revoke, checks, false, None, u64::MAX)
    }

    pub(super) fn with_grant(
        app: AppHandle,
        resources: Vec<Resource>,
        revoke: CancellationToken,
        checks: Arc<AtomicU64>,
        allow_commands: bool,
        approvals: Option<Approvals>,
        expires_at_ms: u64,
    ) -> Arc<Self> {
        Self::with_inspector(
            Box::new(app),
            resources,
            revoke,
            checks,
            allow_commands,
            approvals,
            expires_at_ms,
        )
    }

    fn with_inspector(
        inspector: Box<dyn Inspector>,
        resources: Vec<Resource>,
        revoke: CancellationToken,
        checks: Arc<AtomicU64>,
        allow_commands: bool,
        approvals: Option<Approvals>,
        expires_at_ms: u64,
    ) -> Arc<Self> {
        let runner = Arc::new(Runner {
            inspector,
            resources,
            checks,
            slots: Semaphore::new(4),
            expires_at_ms,
            revoke: revoke.clone(),
        });
        Arc::new(Self {
            runner,
            revoke,
            job: Mutex::new(None),
            commands: allow_commands.then(|| Mutex::new(None)),
            approvals,
        })
    }
    pub async fn check_access(&self) -> Value {
        self.runner
            .fanout(self.runner.resources.clone(), "overview")
            .await
    }

    async fn dispatch(&self, tool: &str, args: &Value) -> Result<Value, String> {
        if !self.runner.live() {
            return Err(CHANGED.into());
        }
        let resources = &self.runner.resources;
        match tool {
            LIST if args == &json!({}) => Ok(json!({"resources":resources.iter().map(|r|json!({
                "alias":r.alias, "name":safe_text(&r.name,96),"engine":r.engine, "env":safe_text(&r.env,24)
            })).collect::<Vec<_>>(),"mode":if self.approvals.is_some() { "approval_required" } else { "readonly" },
                "job":sampling::current(&self.job)?})),
            exec::READ if self.commands.is_some() => {
                let request = exec::Read::parse(args)?;
                let selected = exec::targets(resources, &request.targets)?;
                Ok(self.runner.fanout(selected, &request.command).await)
            }
            exec::JOB => sampling::exec_request(
                self.commands.as_ref().ok_or(INVALID)?,
                self.runner.clone(),
                exec::Request::parse(args)?,
            ),
            exec::PROPOSE => self
                .approvals
                .as_ref()
                .ok_or(INVALID)?
                .request(resources, args),
            SSH => {
                conch_probe::tools::validate_cluster_request(args)?;
                let request: SshRequest = decode(args)?;
                let ssh: Vec<_> = resources
                    .iter()
                    .filter(|r| r.engine == "ssh")
                    .cloned()
                    .collect();
                let selected = if let Some(targets) = request.targets {
                    select(&ssh, &targets)?
                } else {
                    ssh
                };
                if selected.is_empty() || command(&request.preset).is_none() {
                    return Err(INVALID.into());
                }
                Ok(self.runner.fanout(selected, &request.preset).await)
            }
            DATABASE => {
                let request: DbRequest = decode(args)?;
                let db = resources
                    .iter()
                    .find(|r| r.alias == request.alias && r.engine != "ssh")
                    .ok_or(INVALID)?;
                let result = self.runner.check(db, &request.action).await;
                if result["ok"] != true {
                    return Err(result["error"].as_str().unwrap_or(FAILED).into());
                }
                Ok(result)
            }
            JOB => sampling::request(&self.job, self.runner.clone(), args),
            _ => Err(INVALID.into()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SshRequest {
    preset: String,
    targets: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DbRequest {
    alias: String,
    action: String,
}

pub(super) fn decode<T: serde::de::DeserializeOwned>(args: &Value) -> Result<T, String> {
    serde_json::from_value(args.clone()).map_err(|_| INVALID.into())
}

fn spec(name: &str, description: &str, properties: Value, required: &[&str]) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        read_only: true,
        input_schema: json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}),
    }
}

impl SharedDiagnostics for Diagnostics {
    fn tools(&self) -> Vec<ToolSpec> {
        let targets = json!({"type":"array","items":{"type":"string"},"uniqueItems":true,"minItems":1,"maxItems":16});
        let mut tools=vec![
            spec(LIST,"List resources explicitly selected by the customer. Use aliases, never addresses.",json!({}),&[]),
            spec(JOB,"Sample approved SSH, MySQL and Redis health in parallel. Start with targets, then poll status or cancel using job_id. Returns the most recent 16 results.",json!({
                "action":{"type":"string","enum":["start","status","cancel"]},"job_id":{"type":"integer"},"targets":targets,
                "samples":{"type":"integer","minimum":1,"maximum":60},"interval_secs":{"type":"integer","minimum":2,"maximum":60}
            }),&["action"]),
        ];
        if self.runner.resources.iter().any(|r| r.engine == "ssh") {
            tools.extend(exec::exec_specs().into_iter().filter(|s| {
                if s.name == exec::PROPOSE {
                    self.approvals.is_some()
                } else {
                    self.commands.is_some()
                }
            }));
            tools.push(spec(SSH,"Read-only checks over selected live SSH sessions. Omit targets for all shared SSH sessions.",json!({
                "targets":targets,"preset":{"type":"string","enum":super::super::assist::SSH_CHECKS}
            }),&["preset"]));
        }
        if self.runner.resources.iter().any(|r| r.engine != "ssh") {
            tools.push(spec(DATABASE,"Fixed diagnostics on customer connections. MySQL: overview, locks, processlist. Redis: overview, memory, slowlog (length only), clients, stats.",json!({
                "alias":{"type":"string"},"action":{"type":"string","enum":["overview","locks","processlist","memory","slowlog","clients","stats"]}
            }),&["alias","action"]));
        }
        tools
    }

    fn run<'a>(&'a self, tool: &'a str, args: &'a Value) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let result = self.dispatch(tool, args).await?.to_string();
            if !self.runner.live() {
                return Err(CHANGED.into());
            }
            if result.len() > 60 * 1024 {
                return Err("Select fewer targets / 请选择更少的资源".into());
            }
            Ok(result)
        })
    }
}

impl Runner {
    pub(super) fn live(&self) -> bool {
        // 休眠期间单调时钟可能暂停，唤醒后还要按实际时间检查授权。
        if now_epoch_ms() >= self.expires_at_ms {
            self.revoke.cancel();
        }
        !self.revoke.is_cancelled()
    }

    // 采样结果可能已缓存较久。按目标重新检查当前权限，保留其他主机仍可查看的结果。
    pub(super) fn filter_results(&self, rows: &mut [Value], command: &str) {
        let mut permitted = std::collections::HashMap::new();
        for row in rows.iter_mut().filter(|row| row["ok"] == true) {
            let alias = row["target"].as_str().unwrap_or_default();
            let allowed = permitted.entry(alias.to_owned()).or_insert_with(|| {
                self.resources
                    .iter()
                    .find(|r| r.alias == alias)
                    .is_some_and(|r| self.inspector.verify_command(r, command).is_ok())
            });
            if !*allowed {
                if let Some(fields) = row.as_object_mut() {
                    fields.remove("output");
                }
                row["ok"] = json!(false);
                row["error"] = json!(CHANGED);
            }
        }
    }

    pub async fn check(&self, resource: &Resource, action: &str) -> Value {
        let start = Instant::now();
        let work = async {
            let _permit = self.slots.acquire().await.map_err(|_| CHANGED)?;
            if !self.live() {
                return Err(CHANGED);
            }
            if resource.engine == "ssh" && command(action).is_none() {
                self.inspector.verify_command(resource, action)?;
            }
            self.checks.fetch_add(1, Ordering::Relaxed);
            self.inspector.inspect(resource, action).await
        };
        let result = tokio::select! {
            biased;
            _=self.revoke.cancelled()=>Err(CHANGED),
            result=tokio::time::timeout(Duration::from_secs(30),work)=>result.unwrap_or(Err("Timed out / 检查超时"))
        };
        let mut row = json!({"target":resource.alias,"engine":resource.engine,"duration_ms":start.elapsed().as_millis(),"ok":result.is_ok()});
        match result {
            Ok(value) => row["output"] = value,
            Err(error) => row["error"] = json!(error),
        }
        row
    }
    async fn fanout(&self, resources: Vec<Resource>, preset: &str) -> Value {
        let mut results: Vec<_> = stream::iter(
            resources
                .iter()
                .map(|r| self.check(r, preset))
                .collect::<Vec<_>>(),
        )
        .buffer_unordered(4)
        .collect()
        .await;
        // 多台主机同时返回长计数器时，保留每个目标和退出状态，不丢弃整次诊断。
        let budget = 48 * 1024 / results.len().max(1);
        for row in &mut results {
            limit_row(row, budget);
        }
        let field = if command(preset).is_none() {
            self.filter_results(&mut results, preset);
            "command"
        } else {
            "preset"
        };
        let succeeded = results.iter().filter(|v| v["ok"] == true).count();
        json!({(field):preset,"total":results.len(),"succeeded":succeeded,"results":results})
    }
}

pub(super) fn limit_row(row: &mut Value, bytes: usize) {
    if !row["output"].is_string() || row.to_string().len() <= bytes {
        return;
    }
    row["truncated"] = json!(true);
    // 考虑控制字符、引号在 JSON 中转义后的长度。
    while row.to_string().len() > bytes {
        let Some(text) = row["output"].as_str().filter(|text| !text.is_empty()) else {
            break;
        };
        row["output"] = json!(&text[..text.floor_char_boundary(text.len() / 2)]);
    }
}

fn safe_text(raw: &str, limit: usize) -> String {
    let text = crate::redact::redact_sensitive(&conch_assist_proto::redact_text(raw));
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .take(limit)
        .collect()
}

// 不接受命令文本、进程参数或容器环境变量。固定命令仍需通过本机的只读和拒绝策略。
fn command(preset: &str) -> Option<&'static str> {
    Some(match preset {
        "overview" | "metrics" => "uptime && free -m && df -h /",
        "disk" => "df -h",
        "docker_ps" => "docker ps -a --format '{{.Names}}  {{.Status}}'",
        "top_procs" => "ps -eo pid,pcpu,pmem,comm --sort=-pcpu | head -n 16",
        "ports" => "ss -s",
        _ => return None,
    })
}

async fn ssh(
    app: &AppHandle,
    sid: &str,
    identity: &Arc<()>,
    preset: &str,
) -> Result<Value, &'static str> {
    let backend = TauriMcpBackend { app: app.clone() };
    let fixed = command(preset);
    let cmd = if let Some(cmd) = fixed {
        if !backend
            .list_sessions()
            .map_err(|_| DISCONNECTED)?
            .iter()
            .any(|s| s.sid == sid && usable_ssh(s))
        {
            return Err(DISCONNECTED);
        }
        backend
            .check_readonly_exec(sid, cmd)
            .map_err(|_| "Local policy blocked this check / 本机策略已阻止该检查")?;
        cmd
    } else {
        // Runner 已在取得并发配额后复核主机与本机策略。此处仍按原文核对命令白名单。
        super::command::validate(preset).map_err(|_| INVALID)?;
        backend.record_audit(
            preset,
            &format!("已授权的远程 SSH 只读诊断 / Shared SSH diagnostic · {sid}"),
            "assist_readonly",
        );
        preset
    };
    let id = super::super::generate_token().map_err(|_| FAILED)?;
    let mgr = app.state::<SessionManager>();
    let result = mgr
        .exec_bound(sid, cmd, 15, &id, Some(identity))
        .await
        .map_err(|_| DISCONNECTED)?;
    if result.interrupted || result.code != Some(0) {
        return Err(FAILED);
    }
    if fixed.is_none() && result.truncated {
        return Err("Output limit exceeded / 诊断结果超出上限");
    }
    Ok(json!(safe_text(
        &result.output,
        if fixed.is_some() { 1200 } else { 64 * 1024 }
    )))
}

fn mysql_statement(action: &str) -> Option<&'static str> {
    match action {
        "overview" => Some(
            "SHOW GLOBAL STATUS
             WHERE Variable_name IN (
                 'Threads_connected', 'Threads_running', 'Slow_queries',
                 'Innodb_row_lock_current_waits', 'Innodb_row_lock_time', 'Uptime'
             )",
        ),
        "processlist" => Some(
            "SELECT COMMAND, COUNT(*) AS connections, MAX(TIME) AS longest_seconds
             FROM information_schema.PROCESSLIST
             GROUP BY COMMAND
             LIMIT 20",
        ),
        "locks" => Some(
            "SELECT COUNT(*) AS waiting_transactions,
                    MAX(TIMESTAMPDIFF(SECOND, trx_wait_started, NOW())) AS longest_wait_seconds
             FROM information_schema.INNODB_TRX
             WHERE trx_wait_started IS NOT NULL",
        ),
        _ => None,
    }
}

fn redis_command(action: &str) -> Option<&'static str> {
    Some(match action {
        "overview" => "INFO",
        "memory" => "INFO memory",
        "stats" => "INFO stats",
        "clients" => "INFO clients",
        "slowlog" => "SLOWLOG LEN",
        _ => return None,
    })
}

// INFO 里还有地址、路径等现场信息。只回传排障需要的数值，慢日志不回传命令参数。
fn redis_summary(action: &str, raw: &str) -> Result<Value, &'static str> {
    if action == "slowlog" {
        let count = raw
            .trim()
            .trim_start_matches("(integer) ")
            .parse::<u64>()
            .map_err(|_| UNAVAILABLE)?;
        return Ok(json!({"slowlog_len":count}));
    }
    let mut out = serde_json::Map::new();
    for (key, value) in raw.lines().filter_map(|s| s.split_once(':')) {
        if matches!(
            key,
            "used_memory"
                | "used_memory_rss"
                | "maxmemory"
                | "mem_fragmentation_ratio"
                | "connected_clients"
                | "blocked_clients"
                | "rejected_connections"
                | "evicted_keys"
                | "instantaneous_ops_per_sec"
                | "keyspace_hits"
                | "keyspace_misses"
                | "expired_keys"
                | "total_commands_processed"
                | "uptime_in_seconds"
        ) {
            if let Ok(number) = value.trim().parse::<serde_json::Number>() {
                out.insert(key.into(), Value::Number(number));
            }
        }
    }
    if out.is_empty() {
        return Err(UNAVAILABLE);
    }
    Ok(Value::Object(out))
}

async fn database(
    app: &AppHandle,
    expected: &DbConnectionRecord,
    action: &str,
) -> Result<Value, &'static str> {
    let store = app.state::<Mutex<Store>>();
    if !super::allowed_db(expected) {
        return Err(CHANGED);
    }
    let redis = expected.db_type == "redis";
    let stmt = if redis {
        redis_command(action)
    } else {
        mysql_statement(action)
    }
    .ok_or(INVALID)?;
    if redis {
        sql_client::readonly_guard::validate_readonly_redis_command(stmt).map_err(|_| INVALID)?;
    } else {
        sql_client::readonly_guard::validate_readonly_sql(stmt).map_err(|_| INVALID)?;
    }
    // 先核对授权时的记录，再用同一份快照连接，避免复用已被修改或替换的目标。
    let snapshot = serde_json::to_value(expected).map_err(|_| CHANGED)?;
    let current = store
        .lock()
        .map_err(|_| CHANGED)?
        .db_connection_get(&expected.id)
        .map_err(|_| CHANGED)?;
    if serde_json::to_value(&current).map_err(|_| CHANGED)? != snapshot {
        return Err(CHANGED);
    }
    crate::secrets::service().map_err(|_| VAULT)?;
    let (record, password) = sql_client::load_conn_and_password_async(&store, &expected.id)
        .await
        .map_err(|_| VAULT)?;
    // 系统凭据库可能需要等待用户确认，等待期间连接配置也可能发生变化。
    let latest = store
        .lock()
        .map_err(|_| CHANGED)?
        .db_connection_get(&expected.id)
        .map_err(|_| CHANGED)?;
    if serde_json::to_value(&record).map_err(|_| CHANGED)? != snapshot
        || serde_json::to_value(&latest).map_err(|_| CHANGED)? != snapshot
    {
        return Err(CHANGED);
    }
    let rec = record.clone();
    if redis {
        let result = sql_client::with_network_stream(&store, &record, move |stream| async move {
            let db = sql_client::redis::parse_db_index(&rec.database_name);
            sql_client::redis::execute_command(stream, &rec, &password, db, stmt).await
        })
        .await
        .map_err(|_| UNAVAILABLE)?;
        if result.is_error {
            return Err(UNAVAILABLE);
        }
        redis_summary(action, &result.output)
    } else {
        let result = sql_client::with_network_stream(&store, &record, move |stream| async move {
            sql_client::mysql::execute_query(stream, &rec, &password, stmt).await
        })
        .await
        .map_err(|_| UNAVAILABLE)?;
        let rows: Vec<Vec<_>> = result
            .rows
            .iter()
            .take(20)
            .map(|row| {
                row.iter()
                    .take(3)
                    .map(|cell| safe_text(cell.as_deref().unwrap_or(""), 50))
                    .collect()
            })
            .collect();
        Ok(
            json!({"columns":result.columns.iter().take(3).map(|v|safe_text(v,48)).collect::<Vec<_>>(),"rows":rows}),
        )
    }
}
