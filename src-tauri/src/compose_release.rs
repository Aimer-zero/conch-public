//! Explicit, image-only Compose changes. Persist the dispatch before sending it over SSH.
use super::{clean, container_id, load, Connection, Deployment};
use crate::{batch_ops::OpsEpoch, pty::SessionManager, store::Store};
use rusqlite::{params, ErrorCode, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{Emitter, Manager, State};

const INSPECT: &str = r#"{"id":{{json .Id}},"reference":{{json .Config.Image}},"image":{{json .Image}},"hash":{{json (index .Config.Labels "com.docker.compose.config-hash")}},"running":{{json .State.Running}},"ports":{{json .NetworkSettings.Ports}}}"#;
const STARTED: &str = "CONCH_COMPOSE_CHANGE_STARTED";

pub(crate) const DISPATCH_BUSY: &str = "Compose 正在发布或恢复，请等待核实结果后再关闭 Conch。";

pub struct Dispatch(tokio::sync::Semaphore);

impl Default for Dispatch {
    fn default() -> Self {
        Self(tokio::sync::Semaphore::new(1))
    }
}

impl Dispatch {
    pub(crate) fn active(&self) -> bool {
        !self.0.is_closed() && self.0.available_permits() == 0
    }

    pub(crate) fn block_exit<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>, has_drafts: impl FnOnce() -> bool) -> bool {
        use tokio::sync::TryAcquireError;
        match self.0.try_acquire() {
            Ok(_permit) => {
                if has_drafts() {
                    return true;
                }
                false
            }
            Err(TryAcquireError::Closed) => false,
            Err(TryAcquireError::NoPermits) => {
                let _ = app.emit("compose-close-blocked", DISPATCH_BUSY);
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
                true
            }
        }
    }

    pub(crate) fn shutdown(&self) {
        self.0.close();
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Version {
    id: String,
    reference: String,
    image: String,
    hash: String,
}

#[derive(Deserialize)]
struct Live {
    #[serde(flatten)]
    version: Version,
    running: bool,
    ports: Option<BTreeMap<String, Option<Vec<Port>>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Port {
    #[serde(rename = "HostIp")]
    host_ip: String,
    host_port: String,
}

impl Live {
    fn publishes(&self, port: u16) -> bool {
        self.running
            && self
                .ports
                .iter()
                .flat_map(|ports| ports.iter())
                .any(|(name, values)| {
                    name.ends_with("/tcp")
                        && values.iter().flatten().any(|binding| {
                            matches!(binding.host_ip.as_str(), "127.0.0.1" | "0.0.0.0")
                                && binding.host_port.parse::<u16>().ok() == Some(port)
                        })
                })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    service: String,
    before: Version,
    candidate: String,
    candidate_id: String,
    candidate_hash: String,
    restore_hash: String,
    port: u16,
    path: String,
    observed: Option<Version>,
    message: String,
    #[serde(default)]
    failure: Option<String>,
    updated_at: u64,
}

#[derive(Serialize)]
pub struct Record {
    id: i64,
    phase: String,
    #[serde(flatten)]
    plan: Plan,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    current: Version,
    running: bool,
    health: &'static str,
    http_status: Option<u16>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn name(value: &str) -> bool {
    clean(value, 128)
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn image_id(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(container_id)
}

fn image_reference(value: &str) -> bool {
    clean(value, 255)
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._:/-".contains(&b))
}

fn health_path(value: &str) -> bool {
    value.starts_with('/')
        && clean(value, 1024)
        && !value
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, '?' | '#' | '\\'))
}

fn base(deployment: &Deployment) -> Result<String, String> {
    let source = &deployment.source;
    if !name(&source.name)
        || !source.directory.starts_with('/')
        || !clean(&source.directory, 4096)
        || !clean(&source.files, 8192)
    {
        return Err("发布需要有效的 Compose 项目名和配置文件路径。".into());
    }
    let mut command = format!(
        "docker compose --project-name {} --project-directory {}",
        quote(&source.name),
        quote(&source.directory),
    );
    // shortcut: Compose labels use commas as separators. Support literal commas when paths are stored separately.
    for file in source.files.split(',') {
        if !file.starts_with('/') || !clean(file, 4096) {
            return Err("发布需要 Compose 记录的本机绝对配置路径。".into());
        }
        command.push_str(" -f ");
        command.push_str(&quote(file));
    }
    command.push_str(" -f -");
    Ok(command)
}

fn compose_command(base: &str, service: &str, image: &str, action: &str) -> String {
    // The JSON mapping is a Compose YAML document. It changes only this service's image.
    let override_file = serde_json::json!({"services": {service: {"image": image}}});
    format!(
        "printf '%s\\n' {} | {base} {action} {}",
        quote(&override_file.to_string()),
        quote(service)
    )
}

fn engine_guard(deployment: &Deployment) -> String {
    format!(
        "test \"$(docker info --format '{{{{.ID}}}}')\" = {}",
        quote(&deployment.target.engine)
    )
}

async fn checked_output(
    connection: &Connection<'_>,
    deployment: &Deployment,
    command: &str,
) -> Result<String, String> {
    let result = connection
        .read(
            &format!("{} && {command}", engine_guard(deployment)),
            "compose-release-read",
        )
        .await?;
    if result.truncated {
        return Err("发布预检输出被截断，请核实目标后重试。".into());
    }
    Ok(result.output)
}

async fn live(
    connection: &Connection<'_>,
    deployment: &Deployment,
    service: &str,
) -> Result<Live, String> {
    let (_, rows) = connection.inventory(Some(&deployment.target)).await?;
    let mut matches = rows
        .iter()
        .filter(|row| row.source.name == deployment.source.name && row.service == service);
    let row = matches
        .next()
        .filter(|row| row.source == deployment.source)
        .ok_or("未找到绑定环境的服务容器，请刷新后核实。")?;
    if matches.next().is_some() {
        return Err("当前仅支持单实例服务发布。".into());
    }
    let command = format!(
        "docker container inspect --format {} -- {}",
        quote(INSPECT),
        row.id
    );
    let current: Live =
        serde_json::from_str(&checked_output(connection, deployment, &command).await?)
            .map_err(|_| "无法核实当前容器版本。")?;
    if current.version.id != row.id
        || !image_id(&current.version.image)
        || !image_reference(&current.version.reference)
        || !container_id(&current.version.hash)
    {
        return Err("当前容器缺少可核实的镜像或 Compose 配置标识。".into());
    }
    Ok(current)
}

async fn resolve(
    connection: &Connection<'_>,
    deployment: &Deployment,
    reference: &str,
) -> Result<String, String> {
    let command = format!(
        "docker image inspect --format '{{{{json .Id}}}}' -- {}",
        quote(reference)
    );
    let output = checked_output(connection, deployment, &command)
        .await
        .map_err(|_| "无法找到指定镜像，请确认镜像已存在于该 Docker 引擎。")?;
    serde_json::from_str::<String>(&output)
        .ok()
        .filter(|id| image_id(id))
        .ok_or_else(|| "无法核实镜像 ID。".into())
}

async fn config_hash(
    connection: &Connection<'_>,
    deployment: &Deployment,
    base: &str,
    service: &str,
    image: &str,
) -> Result<String, String> {
    let command = compose_command(base, service, image, "config --hash");
    let output = checked_output(connection, deployment, &command).await?;
    let parts: Vec<_> = output.split_whitespace().collect();
    match parts.as_slice() {
        [name, hash] if *name == service && container_id(hash) => Ok((*hash).into()),
        _ => Err("无法核实 Compose 服务配置，请检查配置文件和 Compose 版本。".into()),
    }
}

async fn healthy(
    connection: &Connection<'_>,
    deployment: &Deployment,
    port: u16,
    path: &str,
) -> bool {
    health(connection, deployment, port, path).await.0 == "passed"
}

async fn health(
    connection: &Connection<'_>,
    deployment: &Deployment,
    port: u16,
    path: &str,
) -> (&'static str, Option<u16>) {
    let url = quote(&format!("http://127.0.0.1:{port}{path}"));
    let command = format!(
        r#"{} && (
            for attempt in 1 2 3 4; do
                code=$(curl -q --noproxy '*' --proto '=http' --globoff --silent --max-time 3 --output /dev/null --write-out '%{{http_code}}' -- {url})
                status=$?
                case "$status:$code" in 0:2[0-9][0-9]) printf '%s\n' "$code"; exit 0;; esac
                [ "$attempt" = 4 ] || sleep 1
            done
            case "$status:$code" in
                0:[1-5][0-9][0-9]) printf '%s\n' "$code"; exit 42;;
                7:000|28:000|52:000|56:000) exit 43;;
                *) exit 44;;
            esac
        )"#,
        engine_guard(deployment),
    );
    let Ok(result) = connection
        .execute(&command, "compose-release-health", 20)
        .await
    else {
        return ("unknown", None);
    };
    if result.interrupted || result.truncated {
        return ("unknown", None);
    }
    let status = result.output.trim().parse::<u16>().ok().filter(|code| (100..=599).contains(code));
    match (result.code, status) {
        (Some(0), Some(code @ 200..=299)) => ("passed", Some(code)),
        (Some(42), Some(code)) => ("failed", Some(code)),
        (Some(43), None) => ("noResponse", None),
        _ => ("unknown", None),
    }
}

fn change_command(
    deployment: &Deployment,
    base: &str,
    service: &str,
    live: &Version,
    destination: &str,
    hash: &str,
) -> String {
    let project = quote(&format!(
        "label=com.docker.compose.project={}",
        deployment.source.name
    ));
    let label = quote(&format!("label=com.docker.compose.service={service}"));
    let container = quote(&live.id);
    let current = quote(&format!("{} {}", live.image, live.hash));
    let config = compose_command(base, service, destination, "config --hash");
    let expected = quote(&format!("{service} {hash}"));
    let up = compose_command(
        base,
        service,
        destination,
        &format!(
            "up --detach --no-deps --no-build --pull never --scale {}",
            quote(&format!("{service}=1"))
        ),
    );
    format!(
        "{} && test \"$(docker ps --all --quiet --no-trunc --filter {project} --filter {label})\" = {container} && test \"$(docker container inspect --format '{{{{.Image}}}} {{{{index .Config.Labels \"com.docker.compose.config-hash\"}}}}' -- {container})\" = {current} && test \"$({config})\" = {expected} && printf '%s\\n' {STARTED} && {up}",
        engine_guard(deployment),
    )
}

fn expire(store: &Store, epoch: &str) -> Result<(), String> {
    store.conn.execute(
        "UPDATE compose_releases SET phase='unknown' WHERE epoch<>?1 AND phase IN ('applying','recovering')",
        [epoch],
    ).map_err(|error| error.to_string())?;
    Ok(())
}

fn record(id: i64, phase: String, data: String) -> Result<Record, String> {
    let mut plan: Plan = serde_json::from_str(&data).map_err(|_| "无法读取发布记录。")?;
    if phase == "unknown" {
        plan.observed = None;
        plan.message = "未确认远端执行结果，请刷新容器状态并核实现场。".into();
    }
    Ok(Record { id, phase, plan })
}

fn transition(
    store: &Store,
    release: &Record,
    previous: &str,
    deployment: i64,
    epoch: &str,
) -> Result<(), String> {
    let data = serde_json::to_string(&release.plan).map_err(|error| error.to_string())?;
    let changed = store.conn.execute(
        "UPDATE compose_releases SET phase=?1, data=?2, epoch=?3 WHERE id=?4 AND deployment_id=?5 AND phase=?6",
        params![release.phase, data, epoch, release.id, deployment, previous],
    ).map_err(|error| match error.sqlite_error_code() {
        Some(ErrorCode::ConstraintViolation) => "此环境已有变更在执行。".into(),
        _ => error.to_string(),
    })?;
    if changed != 1 {
        return Err("发布记录已变化，请重新打开并核实。".into());
    }
    Ok(())
}

#[tauri::command]
pub fn compose_release_history(
    store: State<'_, Mutex<Store>>,
    epoch: State<'_, OpsEpoch>,
    id: i64,
) -> Result<Vec<Record>, String> {
    let store = store.lock().map_err(|error| error.to_string())?;
    expire(&store, &epoch.0)?;
    let mut query = store.conn.prepare(
        "SELECT id, phase, data FROM compose_releases WHERE deployment_id=?1 AND phase<>'prepared' ORDER BY id DESC LIMIT 20",
    ).map_err(|error| error.to_string())?;
    let rows = query
        .query_map([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(|error| error.to_string())?;
    rows.map(|row| {
        let (id, phase, data) = row.map_err(|error| error.to_string())?;
        record(id, phase, data)
    })
    .collect()
}

#[tauri::command]
pub async fn compose_release_observe(
    manager: State<'_, SessionManager>,
    store: State<'_, Mutex<Store>>,
    sid: String,
    id: i64,
    release_id: i64,
) -> Result<Observation, String> {
    let release = {
        let store = store.lock().map_err(|error| error.to_string())?;
        let row: Option<(String, String)> = store.conn.query_row(
            "SELECT phase, data FROM compose_releases WHERE id=?1 AND deployment_id=?2 AND phase IN ('unknown','failed','recoveryFailed')",
            params![release_id, id], |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional().map_err(|error| error.to_string())?;
        let (phase, data) = row.ok_or("此发布记录不可复查，请重新读取记录。")?;
        record(release_id, phase, data)?
    };
    let plan = release.plan;
    if !name(&plan.service) || plan.port == 0 || !health_path(&plan.path) {
        return Err("发布记录中的复查参数无效。".into());
    }
    let deployment = load(&store, id)?;
    let connection = Connection::open(&manager, &sid)?;
    let current = live(&connection, &deployment, &plan.service).await?;
    let (health, http_status) = if current.publishes(plan.port) {
        let health = health(&connection, &deployment, plan.port, &plan.path).await;
        let latest = live(&connection, &deployment, &plan.service).await?;
        if latest.version != current.version || !latest.publishes(plan.port) {
            return Err("复查期间服务状态已变化，请重新核实。".into());
        }
        health
    } else {
        ("unavailable", None)
    };
    Ok(Observation {
        current: current.version,
        running: current.running,
        health,
        http_status,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn compose_release_prepare(
    manager: State<'_, SessionManager>,
    store: State<'_, Mutex<Store>>,
    epoch: State<'_, OpsEpoch>,
    sid: String,
    id: i64,
    service: String,
    image: String,
    port: u16,
    path: String,
) -> Result<Record, String> {
    let image = image.trim();
    if !name(&service) || !image_reference(image) || port == 0 || !health_path(&path) {
        return Err("请填写有效的服务、镜像、宿主机端口和 HTTP 健康检查路径。".into());
    }
    let deployment = load(&store, id)?;
    let base = base(&deployment)?;
    let connection = Connection::open(&manager, &sid)?;
    let current = live(&connection, &deployment, &service).await?;
    if !current.publishes(port) {
        return Err("健康检查端口必须由当前运行的服务发布到宿主机 IPv4。".into());
    }
    let before = current.version;
    let candidate_id = resolve(&connection, &deployment, image).await?;
    if candidate_id == before.image {
        return Err("指定镜像与当前运行镜像相同。".into());
    }
    if config_hash(&connection, &deployment, &base, &service, &before.reference).await?
        != before.hash
    {
        return Err("Compose 配置与运行中容器不同，无法执行仅更换镜像的发布。".into());
    }
    let candidate_hash =
        config_hash(&connection, &deployment, &base, &service, &candidate_id).await?;
    let restore_hash =
        config_hash(&connection, &deployment, &base, &service, &before.image).await?;
    if resolve(&connection, &deployment, &before.image).await? != before.image
        || !healthy(&connection, &deployment, port, &path).await
    {
        return Err("旧镜像或当前服务的 HTTP 健康检查未通过，无法确认恢复点。".into());
    }
    let plan = Plan {
        service,
        before,
        candidate: image.into(),
        candidate_id,
        candidate_hash,
        restore_hash,
        port,
        path,
        observed: None,
        message: String::new(),
        failure: None,
        updated_at: now(),
    };
    let data = serde_json::to_string(&plan).map_err(|error| error.to_string())?;
    let mut store = store.lock().map_err(|error| error.to_string())?;
    expire(&store, &epoch.0)?;
    let transaction = store
        .conn
        .transaction()
        .map_err(|error| error.to_string())?;
    let eligible: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM compose_deployments WHERE id=?1) AND NOT EXISTS(SELECT 1 FROM compose_releases WHERE deployment_id=?1 AND phase IN ('applying','recovering'))",
        [id], |row| row.get(0),
    ).map_err(|error| error.to_string())?;
    if !eligible {
        return Err("环境已移除，或已有变更在执行。".into());
    }
    transaction
        .execute(
            "DELETE FROM compose_releases WHERE deployment_id=?1 AND phase='prepared'",
            [id],
        )
        .map_err(|error| error.to_string())?;
    transaction.execute(
        "INSERT INTO compose_releases(deployment_id, epoch, phase, data) VALUES (?1,?2,'prepared',?3)",
        params![id, epoch.0, data],
    ).map_err(|error| error.to_string())?;
    let release_id = transaction.last_insert_rowid();
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(Record {
        id: release_id,
        phase: "prepared".into(),
        plan,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn compose_release_run(
    manager: State<'_, SessionManager>,
    store: State<'_, Mutex<Store>>,
    epoch: State<'_, OpsEpoch>,
    dispatch: State<'_, Dispatch>,
    updates: State<'_, crate::updater::Updates>,
    sid: String,
    id: i64,
    release_id: i64,
    confirmation: String,
) -> Result<Record, String> {
    let recovering = match confirmation.as_str() {
        "确认发布" => false,
        "确认恢复" => true,
        _ => return Err("请先确认发布或恢复预览。".into()),
    };
    let _update = updates.connections.try_read().map_err(|_| "正在安装更新，请稍后操作。")?;
    let _change = dispatch.0.try_acquire().map_err(|error| match error {
        tokio::sync::TryAcquireError::Closed => "Conch 正在退出。",
        tokio::sync::TryAcquireError::NoPermits => "已有 Compose 变更在执行，请稍后重试。",
    })?;
    let previous = if recovering { "failed" } else { "prepared" };
    let running = if recovering { "recovering" } else { "applying" };
    let mut release = {
        let store = store.lock().map_err(|error| error.to_string())?;
        expire(&store, &epoch.0)?;
        let row: Option<(String, String)> = store.conn.query_row(
            "SELECT epoch, data FROM compose_releases WHERE id=?1 AND deployment_id=?2 AND phase=?3",
            params![release_id, id, previous], |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional().map_err(|error| error.to_string())?;
        let (saved_epoch, data) = row.ok_or("该发布记录已变化，请重新核实。")?;
        if !recovering && saved_epoch != epoch.0 {
            return Err("发布预览已过期，请重新预检。".into());
        }
        record(release_id, previous.into(), data)?
    };
    let deployment = load(&store, id)?;
    let base = base(&deployment)?;
    let connection = Connection::open(&manager, &sid)?;
    let plan = &release.plan;
    let expected = if recovering {
        plan.observed
            .as_ref()
            .ok_or("此记录缺少可核实的新容器，需人工核查。")?
    } else {
        &plan.before
    };
    let current = live(&connection, &deployment, &plan.service).await?;
    if &current.version != expected || (!recovering && !current.publishes(plan.port)) {
        return Err("服务在确认前已变化，请刷新状态后重新核实。".into());
    }
    let (destination, hash) = if recovering {
        (&plan.before.image, &plan.restore_hash)
    } else {
        (&plan.candidate_id, &plan.candidate_hash)
    };
    if resolve(&connection, &deployment, destination).await? != *destination
        || config_hash(
            &connection,
            &deployment,
            &base,
            &plan.service,
            &current.version.reference,
        )
        .await?
            != current.version.hash
        || config_hash(&connection, &deployment, &base, &plan.service, destination).await? != *hash
    {
        return Err("镜像或 Compose 配置在确认前已变化，请重新预检。".into());
    }
    let command = change_command(
        &deployment,
        &base,
        &plan.service,
        expected,
        destination,
        hash,
    );
    let destination = destination.clone();
    let hash = hash.clone();
    release.phase = running.into();
    release.plan.updated_at = now();
    {
        let store = store.lock().map_err(|error| error.to_string())?;
        let exists: bool = store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM compose_deployments WHERE id=?1)",
                [id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !exists {
            return Err("这个环境已移除。".into());
        }
        transition(&store, &release, previous, id, &epoch.0)?;
    }
    let result = connection
        .execute(&command, "compose-release-change", 90)
        .await;
    let failed = if recovering {
        "recoveryFailed"
    } else {
        "failed"
    };
    release.plan.observed = None;
    match result {
        Ok(result) if !result.interrupted && result.code.is_some() => {
            release.phase = failed.into();
            release.plan.message = "执行前的最后检查未通过，请刷新容器状态。".into();
            if result.output.lines().any(|line| line == STARTED) {
                release.plan.message = "Compose 已执行，但未确认目标容器与预期镜像。".into();
                if let Ok(current) = live(&connection, &deployment, &release.plan.service).await {
                    if current.version.image == destination && current.version.hash == hash {
                        let version = current.version.clone();
                        let verified = result.code == Some(0)
                            && current.publishes(release.plan.port)
                            && healthy(
                                &connection,
                                &deployment,
                                release.plan.port,
                                &release.plan.path,
                            )
                            .await
                            && live(&connection, &deployment, &release.plan.service)
                                .await
                                .is_ok_and(|live| {
                                    live.version == version && live.publishes(release.plan.port)
                                });
                        if verified {
                            release.phase =
                                if recovering { "recovered" } else { "verified" }.into();
                            release.plan.message =
                                "镜像 ID、容器状态与 HTTP 健康检查已通过。".into();
                        } else {
                            release.plan.message =
                                "已核实目标容器，Compose 或 HTTP 健康检查未通过。".into();
                            if !recovering {
                                release.plan.observed = Some(version);
                            }
                        }
                    }
                }
            }
        }
        _ => {
            release.phase = "unknown".into();
            release.plan.message = "未确认远端执行结果，请刷新容器状态并核实现场。".into();
        }
    }
    if !recovering && release.phase == "failed" {
        release.plan.failure = Some(release.plan.message.clone());
    }
    release.plan.updated_at = now();
    {
        let store = store.lock().map_err(|error| error.to_string())?;
        transition(&store, &release, running, id, &epoch.0)
            .map_err(|error| format!("变更结果未能保存，请先核实远端状态。{error}"))?;
    }
    crate::ops_activity::record(
        &store,
        "Compose",
        if recovering { "recover" } else { "release" },
        &format!(
            "{}/{}/{}",
            deployment.project, deployment.environment, release.plan.service
        ),
        matches!(release.phase.as_str(), "verified" | "recovered"),
    );
    Ok(release)
}
