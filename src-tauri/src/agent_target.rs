use crate::pty::SessionManager;
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tauri::State;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub id: String,
    pub label: String,
    pub user: String,
    pub generation: u64,
}
struct Selected {
    identity: Weak<()>,
    target: Target,
}
#[derive(Default)]
pub struct Targets(Mutex<HashMap<String, Selected>>);
fn container_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
impl Target {
    pub fn project_scope(&self,scope:&str)->String{
        if self.id=="host"{scope.into()}else{serde_json::json!(["container",scope,self.id,self.user]).to_string()}
    }
    pub fn wrap(&self, command: &str) -> Result<String, String> {
        if self.id == "host" {
            return Ok(command.into());
        }
        if !container_id(&self.id)
            || self.user.is_empty()
            || self.user.len() > 256
            || self.user.chars().any(char::is_control)
        {
            return Err("容器目标身份无效".into());
        }
        Ok(format!(
            "docker exec --user {} {} sh -c {}",
            literal(&self.user),
            self.id,
            literal(command)
        ))
    }
}
impl Targets {
    pub fn expected(&self, mgr: &SessionManager, sid: &str, expected: Option<&str>) -> Result<Target, String> {
        let target = self.current(mgr, sid)?;
        if expected.is_some_and(|id| id != target.id) {
            return Err("Agent 执行目标尚未核实，未回退到宿主机；请重新选择目标".into());
        }
        Ok(target)
    }

    pub fn current(&self, mgr: &SessionManager, sid: &str) -> Result<Target, String> {
        let identity = mgr.connection_identity(sid)?;
        match self.0.lock().map_err(|e| e.to_string())?.get(sid) {
            Some(selected)
                if selected
                    .identity
                    .upgrade()
                    .is_some_and(|old| Arc::ptr_eq(&identity, &old)) =>
            {
                Ok(selected.target.clone())
            }
            Some(_) => Err("连接已改变，请重新选择并核实 Agent 执行目标".into()),
            None => Ok(Target {
                id: "host".into(),
                label: mgr.execution_target(sid)?,
                user: String::new(),
                generation: 0,
            }),
        }
    }
    pub(crate) fn select(
        &self,
        sid: String,
        identity: Arc<()>,
        mut target: Target,
    ) -> Result<Target, String> {
        let mut map = self.0.lock().map_err(|e| e.to_string())?;
        map.retain(|_, entry| entry.identity.strong_count() > 0);
        if map.len() >= 500 && !map.contains_key(&sid) {
            return Err("目标记录过多，请重新打开应用".into());
        }
        target.generation = map
            .get(&sid)
            .map_or(1, |s| s.target.generation.saturating_add(1));
        map.insert(
            sid,
            Selected {
                identity: Arc::downgrade(&identity),
                target: target.clone(),
            },
        );
        Ok(target)
    }
}
#[derive(Serialize)]
pub struct Container {
    id: String,
    name: String,
}
#[tauri::command]
pub async fn agent_containers(
    mgr: State<'_, SessionManager>,
    sid: String,
) -> Result<Vec<Container>, String> {
    let identity = mgr.connection_identity(&sid)?;
    let result = mgr
        .exec_bound(
            &sid,
            "docker ps --no-trunc --format '{{.ID}}\t{{.Names}}'",
            5,
            "agent-container-list",
            Some(&identity),
        )
        .await?;
    if result.code != Some(0) || result.interrupted || result.truncated {
        return Err("无法列出 Docker 容器，请确认当前登录账户有 Docker 权限".into());
    }
    Ok(result
        .output
        .lines()
        .filter_map(|line| {
            let (id, name) = line.split_once('\t')?;
            if !container_id(id)
                || name.is_empty()
                || name.len() > 256
                || name.chars().any(char::is_control)
            {
                return None;
            }
            Some(Container {
                id: id.into(),
                name: name.into(),
            })
        })
        .take(500)
        .collect())
}
#[tauri::command]
pub async fn agent_target_select(
    mgr: State<'_, SessionManager>,
    targets: State<'_, Targets>,
    sid: String,
    id: String,
) -> Result<Target, String> {
    select_verified(&mgr, &targets, sid, id).await
}
pub async fn select_verified(
    mgr: &SessionManager,
    targets: &Targets,
    sid: String,
    id: String,
) -> Result<Target, String> {
    let identity = mgr.connection_identity(&sid)?;
    let host = mgr.execution_target(&sid)?;
    let target = if id == "host" {
        Target {
            id,
            label: host,
            user: String::new(),
            generation: 0,
        }
    } else {
        if !container_id(&id) {
            return Err("请选择已核实的完整容器 ID".into());
        }
        let command=format!("docker inspect --format '{{{{.Id}}}}\t{{{{.State.Running}}}}\t{{{{.Config.User}}}}' {id}");
        let result = mgr
            .exec_bound(&sid, &command, 5, "agent-container-target", Some(&identity))
            .await?;
        let parts: Vec<_> = result
            .output
            .trim_end_matches(['\n', '\r'])
            .split('\t')
            .collect();
        if result.code != Some(0)
            || result.interrupted
            || result.truncated
            || parts.len() != 3
            || parts[0] != id
            || parts[1] != "true"
        {
            return Err("容器已停止、被替换或无法核实；Agent 不会改在宿主机执行".into());
        }
        let user = if parts[2].is_empty() {
            "root"
        } else {
            parts[2]
        };
        if user.len() > 256 || user.chars().any(char::is_control) {
            return Err("容器用户无法确认".into());
        }
        Target {
            id: id.clone(),
            label: format!("{host} · Docker {} · 用户 {user}", &id[..12]),
            user: user.into(),
            generation: 0,
        }
    };
    if !Arc::ptr_eq(&identity, &mgr.connection_identity(&sid)?) {
        return Err("查询期间连接已改变，请重新选择目标".into());
    }
    targets.select(sid, identity, target)
}
