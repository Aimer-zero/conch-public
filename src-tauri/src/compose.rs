//! Read-only inventory of existing Compose containers through a verified SSH session.
use crate::{
    pty::{ExecResult, SessionManager},
    store::Store,
};
use rusqlite::{params, ErrorCode, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tauri::State;

#[path = "compose_release.rs"]
pub mod release;

// shortcut: use runtime labels, add Compose config discovery when undeployed services are needed.
pub(crate) const INVENTORY: &str = concat!(
    "docker info --format '{{json .ID}}' && ",
    "docker ps --all --no-trunc --filter label=com.docker.compose.project --format '",
    r#"{"id":{{json .ID}},"name":{{json .Names}},"image":{{json .Image}},"state":{{json .State}},"status":{{json .Status}},"ports":{{json .Ports}},"service":{{json (.Label "com.docker.compose.service")}},"oneoff":{{json (.Label "com.docker.compose.oneoff")}},"source":{"name":{{json (.Label "com.docker.compose.project")}},"directory":{{json (.Label "com.docker.compose.project.working_dir")}},"files":{{json (.Label "com.docker.compose.project.config_files")}}}}'"#,
);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Source {
    name: String,
    directory: String,
    files: String,
}

impl Source {
    fn normalize(mut self) -> Self {
        // Compose appends this label when the final override is supplied on stdin.
        if let Some(base) = self.files.strip_suffix(",-") {
            self.files = base.to_string();
        }
        self
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    host_id: i64,
    scope: String,
    engine: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Container {
    id: String,
    name: String,
    image: String,
    state: String,
    status: String,
    ports: String,
    service: String,
    #[serde(skip_serializing)]
    oneoff: String,
    #[serde(skip_serializing)]
    source: Source,
}

#[derive(Serialize)]
pub struct Discovery {
    target: Target,
    projects: Vec<Source>,
}

#[derive(Serialize)]
pub struct Deployment {
    id: i64,
    project: String,
    environment: String,
    target: Target,
    source: Source,
}

#[derive(Serialize)]
pub struct Attachment {
    deployment: Deployment,
    containers: Vec<Container>,
}

fn clean(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn container_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn parse_inventory(output: &str) -> Result<(String, Vec<Container>), String> {
    let mut lines = output.lines();
    let invalid =
        || "Docker 返回了无法识别的清单，请检查 Docker CLI 或登录 Shell 的输出。".to_string();
    let engine: String =
        serde_json::from_str(lines.next().ok_or_else(invalid)?).map_err(|_| invalid())?;
    if !clean(&engine, 256) {
        return Err(invalid());
    }
    let mut rows = Vec::new();
    for line in lines.filter(|line| !line.trim().is_empty()) {
        let mut row: Container = serde_json::from_str(line).map_err(|_| invalid())?;
        row.source = row.source.normalize();
        if !container_id(&row.id) {
            return Err(invalid());
        }
        if row.oneoff.eq_ignore_ascii_case("true")
            || !clean(&row.service, 256)
            || !clean(&row.source.name, 256)
            || !row.source.directory.starts_with('/')
            || !clean(&row.source.directory, 4096)
            || !clean(&row.source.files, 8192)
        {
            continue;
        }
        rows.push(row);
    }
    rows.sort_by(|a, b| (&a.service, &a.name).cmp(&(&b.service, &b.name)));
    Ok((engine, rows))
}

struct Connection<'a> {
    manager: &'a SessionManager,
    sid: &'a str,
    host_id: i64,
    scope: String,
    identity: Arc<()>,
}

impl<'a> Connection<'a> {
    fn open(manager: &'a SessionManager, sid: &'a str) -> Result<Self, String> {
        let identity = manager.connection_identity(sid)?;
        let (host_id, _) = manager.ssh_target(sid)?;
        if host_id <= 0 {
            return Err("请使用已保存的 SSH 主机接入项目。".into());
        }
        Ok(Self {
            manager,
            sid,
            host_id,
            scope: manager.persistence_scope(sid)?,
            identity,
        })
    }

    async fn read(&self, command: &str, operation: &str) -> Result<ExecResult, String> {
        let result = self.execute(command, operation, 15).await?;
        if result.interrupted {
            return Err("Docker 查询超时或连接中断，请检查连接后重试。".into());
        }
        match result.code {
            Some(0) => Ok(result),
            Some(127) => Err("此 SSH 登录环境中找不到 Docker CLI。".into()),
            _ => Err("Docker 查询失败，请检查引擎状态、登录账户权限或容器日志驱动。".into()),
        }
    }

    async fn execute(
        &self,
        command: &str,
        operation: &str,
        timeout: u64,
    ) -> Result<ExecResult, String> {
        let result = self
            .manager
            .exec_bound(self.sid, command, timeout, operation, Some(&self.identity))
            .await?;
        if !Arc::ptr_eq(&self.identity, &self.manager.connection_identity(self.sid)?) {
            return Err("SSH 连接已变化，请重新选择并刷新。".into());
        }
        Ok(result)
    }

    fn verify_ssh(&self, target: &Target) -> Result<(), String> {
        if self.host_id != target.host_id || self.scope != target.scope {
            return Err("SSH 主机、账户或指纹与保存的环境不匹配，请重新接入。".into());
        }
        Ok(())
    }

    async fn inventory(
        &self,
        expected: Option<&Target>,
    ) -> Result<(Target, Vec<Container>), String> {
        if let Some(expected) = expected {
            self.verify_ssh(expected)?;
        }
        let result = self.read(INVENTORY, "compose-inventory").await?;
        if result.truncated {
            return Err("Docker 清单超过读取上限，无法核实完整清单。".into());
        }
        let (engine, rows) = parse_inventory(&result.output)?;
        if expected.is_some_and(|expected| expected.engine != engine) {
            return Err("Docker 引擎与保存的环境不匹配，请检查 Docker 上下文。".into());
        }
        Ok((
            Target {
                host_id: self.host_id,
                scope: self.scope.clone(),
                engine,
            },
            rows,
        ))
    }
}

fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<Deployment> {
    fn json<T: serde::de::DeserializeOwned>(
        row: &rusqlite::Row<'_>,
        index: usize,
    ) -> rusqlite::Result<T> {
        serde_json::from_str(&row.get::<_, String>(index)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })
    }
    Ok(Deployment {
        id: row.get(0)?,
        project: row.get(1)?,
        environment: row.get(2)?,
        target: json(row, 3)?,
        source: json::<Source>(row, 4)?.normalize(),
    })
}

fn load(store: &Mutex<Store>, id: i64) -> Result<Deployment, String> {
    store
        .lock()
        .map_err(|error| error.to_string())?
        .conn
        .query_row(
            "SELECT id, project, environment, target, source FROM compose_deployments WHERE id=?1",
            [id],
            decode,
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "这个环境已移除。".into())
}

fn save(
    store: &Store,
    project: String,
    environment: String,
    target: Target,
    source: Source,
) -> Result<Deployment, String> {
    let target_json = serde_json::to_string(&target).map_err(|error| error.to_string())?;
    let source_json = serde_json::to_string(&source).map_err(|error| error.to_string())?;
    store.conn.execute(
        "INSERT INTO compose_deployments(project, environment, target, source) VALUES (?1,?2,?3,?4)",
        params![project, environment, target_json, source_json],
    ).map_err(|error| match error.sqlite_error_code() {
        Some(ErrorCode::ConstraintViolation) => "这个项目环境或 Compose 部署已接入。".into(),
        _ => error.to_string(),
    })?;
    Ok(Deployment {
        id: store.conn.last_insert_rowid(),
        project,
        environment,
        target,
        source,
    })
}

#[tauri::command]
pub fn compose_list(store: State<'_, Mutex<Store>>) -> Result<Vec<Deployment>, String> {
    let store = store.lock().map_err(|error| error.to_string())?;
    let mut statement = store.conn.prepare(
        "SELECT id, project, environment, target, source FROM compose_deployments ORDER BY project, environment",
    ).map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], decode)
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<_, _>>()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn compose_discover(
    manager: State<'_, SessionManager>,
    sid: String,
) -> Result<Discovery, String> {
    let (target, rows) = Connection::open(&manager, &sid)?.inventory(None).await?;
    let projects = rows
        .into_iter()
        .map(|row| row.source)
        .collect::<std::collections::BTreeSet<_>>();
    Ok(Discovery {
        target,
        projects: projects.into_iter().collect(),
    })
}

#[tauri::command]
pub async fn compose_attach(
    manager: State<'_, SessionManager>,
    store: State<'_, Mutex<Store>>,
    sid: String,
    target: Target,
    source: Source,
    project: String,
    environment: String,
) -> Result<Attachment, String> {
    let (project, environment) = (project.trim(), environment.trim());
    if !clean(project, 240) || !clean(environment, 240) {
        return Err("请填写有效的项目名称和环境名称。".into());
    }
    let (target, rows) = Connection::open(&manager, &sid)?
        .inventory(Some(&target))
        .await?;
    let containers: Vec<_> = rows
        .into_iter()
        .filter(|row| row.source == source)
        .collect();
    if containers.is_empty() {
        return Err("该 Compose 部署已变化或没有容器，请重新发现项目。".into());
    }
    let store = store.lock().map_err(|error| error.to_string())?;
    let deployment = save(&store, project.into(), environment.into(), target, source)?;
    Ok(Attachment {
        deployment,
        containers,
    })
}

#[tauri::command]
pub async fn compose_status(
    manager: State<'_, SessionManager>,
    store: State<'_, Mutex<Store>>,
    sid: String,
    id: i64,
) -> Result<Vec<Container>, String> {
    let deployment = load(&store, id)?;
    let (_, rows) = Connection::open(&manager, &sid)?
        .inventory(Some(&deployment.target))
        .await?;
    Ok(rows
        .into_iter()
        .filter(|row| row.source == deployment.source)
        .collect())
}

#[tauri::command]
pub async fn compose_recheck(
    manager: State<'_, SessionManager>,
    store: State<'_, Mutex<Store>>,
    sid: String,
    id: i64,
    check_id: String,
) -> Result<ExecResult, String> {
    let command = crate::batch::command(&check_id)?;
    let deployment = load(&store, id)?;
    let connection = Connection::open(&manager, &sid)?;
    connection.verify_ssh(&deployment.target)?;
    connection.execute(command, "compose-recheck", 30).await
}

#[tauri::command]
pub async fn compose_logs(
    manager: State<'_, SessionManager>,
    store: State<'_, Mutex<Store>>,
    sid: String,
    id: i64,
    container: String,
) -> Result<ExecResult, String> {
    if !container_id(&container) {
        return Err("容器 ID 无效，请刷新服务状态。".into());
    }
    let deployment = load(&store, id)?;
    let connection = Connection::open(&manager, &sid)?;
    let (_, rows) = connection.inventory(Some(&deployment.target)).await?;
    if !rows
        .iter()
        .any(|row| row.id == container && row.source == deployment.source)
    {
        return Err("此容器已变化或不属于当前环境，请刷新服务状态。".into());
    }
    connection
        .read(
            &format!("docker logs --tail 100 --timestamps {container}"),
            "compose-logs",
        )
        .await
}

#[tauri::command]
pub fn compose_remove(
    store: State<'_, Mutex<Store>>,
    epoch: State<'_, crate::batch_ops::OpsEpoch>,
    id: i64,
) -> Result<(), String> {
    let store = store.lock().map_err(|error| error.to_string())?;
    let dispatching: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM compose_releases WHERE deployment_id=?1 AND epoch=?2 AND phase IN ('applying','recovering'))",
        params![id, epoch.0], |row| row.get(0),
    ).map_err(|error| error.to_string())?;
    if dispatching {
        return Err("此环境正在发布或恢复，等待结果后再移除。".into());
    }
    store
        .conn
        .execute("DELETE FROM compose_deployments WHERE id=?1", [id])
        .map_err(|error| error.to_string())?;
    Ok(())
}
