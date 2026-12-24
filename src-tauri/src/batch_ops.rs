//! Fixed, non-interactive service templates. A durable intent precedes every dispatch.
use crate::{
    batch_history,
    pty::{ExecResult, SessionManager},
    store::Store,
};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::State;

pub struct OpsEpoch(pub String);
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub sid: String,
    pub host_id: i64,
    pub label: String,
    #[serde(default)]
    pub scope: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Outcome {
    pub target: Target,
    pub result: Option<ExecResult>,
    pub error: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub created_at: String,
    pub command: String,
    pub action: String,
    pub service: String,
    pub targets: Vec<Target>,
    pub outcomes: Vec<Outcome>,
    pub state: String,
    pub epoch: String,
}
fn template(action: &str, service: &str) -> Result<String, String> {
    if service.is_empty()
        || service.len() > 128
        || !service.as_bytes()[0].is_ascii_alphanumeric()
        || !service
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.@-".contains(&c))
    {
        return Err("服务名仅允许字母、数字、_ . @ -，且须以字母或数字开头".into());
    }
    match action {
        "status" => Ok(format!("systemctl --no-pager status -- '{service}'")),
        "logs" => Ok(format!("journalctl --no-pager --unit '{service}' --lines=100 --output=short-iso")),
        "restart" => Ok(format!(
            "sudo -n -- systemctl restart -- '{service}' && systemctl is-active -- '{service}'"
        )),
        _ => Err("仅支持服务状态、最近日志和重启模板".into()),
    }
}
fn save(s: &Store, p: &Plan) -> Result<(), String> {
    batch_history::save(
        s,
        &p.id,
        "operation",
        &p.title,
        &p.created_at,
        &serde_json::to_value(p).map_err(|e| e.to_string())?,
    )
}
fn load(s: &Store, id: &str) -> Result<Plan, String> {
    serde_json::from_value(batch_history::get(s, id)?).map_err(|e| e.to_string())
}
fn claim(p: &mut Plan, epoch: &str, index: usize, confirmation: &str) -> Result<Target, String> {
    if p.epoch != epoch {
        return Err("此任务属于上次启动，只可查看；请重新创建并确认".into());
    }
    let expected = if index == 0 {
        "执行首台"
    } else {
        "继续执行"
    };
    if confirmation != expected
        || index != p.outcomes.len()
        || index >= p.targets.len()
        || !["ready", "canary_ok"].contains(&p.state.as_str())
    {
        return Err("任务未确认、重复提交、已暂停或状态不允许执行".into());
    }
    p.state = "running".into();
    Ok(p.targets[index].clone())
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn batch_ops_prepare(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    epoch: State<'_, OpsEpoch>,
    id: String,
    sids: Vec<String>,
    action: String,
    service: String,
    created_at: String,
) -> Result<Plan, String> {
    let command = template(&action, &service)?;
    if sids.is_empty()
        || sids.len() > 20
        || id.is_empty()
        || id.len() > 100
        || created_at.len() > 40
    {
        return Err("请选择 1–20 台服务器".into());
    }
    let s = state.lock().map_err(|e| e.to_string())?;
    if batch_history::get(&s, &id).is_ok() {
        return Err("任务 ID 已存在".into());
    }
    let mut targets = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for sid in sids {
        let (host_id, label) = mgr.ssh_target(&sid)?;
        if !seen.insert(host_id) {
            return Err("目标主机重复".into());
        }
        let scope = Some(mgr.persistence_scope(&sid)?);
        targets.push(Target {
            sid,
            host_id,
            label,
            scope,
        });
    }
    let p = Plan {
        id,
        kind: "operation".into(),
        title: format!("{action} {service} · {} 台", targets.len()),
        created_at,
        command,
        action,
        service,
        targets,
        outcomes: vec![],
        state: "ready".into(),
        epoch: epoch.0.clone(),
    };
    save(&s, &p)?;
    Ok(p)
}
#[tauri::command]
pub async fn batch_ops_step(
    state: State<'_, Mutex<Store>>,
    mgr: State<'_, SessionManager>,
    epoch: State<'_, OpsEpoch>,
    id: String,
    index: usize,
    confirmation: String,
) -> Result<Plan, String> {
    let (target, command) = {
        let s = state.lock().map_err(|e| e.to_string())?;
        let mut p = load(&s, &id)?;
        let target = claim(&mut p, &epoch.0, index, &confirmation)?;
        if mgr.ssh_target(&target.sid)? != (target.host_id, target.label.clone()) {
            return Err("会话对应主机已变化".into());
        }
        if target.scope.as_deref() != Some(mgr.persistence_scope(&target.sid)?.as_str()) {
            return Err("已验证的服务器身份已变化或旧计划缺少身份记录，请重新预览任务".into());
        }
        save(&s, &p)?;
        s.audit_add(
            0,
            &p.command,
            "cautious",
            &format!("batch:{id} target:{} index:{index}", target.label),
            "batch_dispatch",
        )?;
        (target, p.command)
    };
    let result = mgr
        .exec_ssh_bound(&target.sid, target.host_id, &target.label, target.scope.as_deref().ok_or("计划缺少服务器身份")?, &command)
        .await;
    let s = state.lock().map_err(|e| e.to_string())?;
    let mut p = load(&s, &id)?;
    let ok = result
        .as_ref()
        .is_ok_and(|r| r.code == Some(0) && !r.interrupted && !r.truncated);
    let outcome = match result {
        Ok(r) => Outcome {
            target,
            result: Some(r),
            error: None,
        },
        Err(e) => Outcome {
            target,
            result: None,
            error: Some(e),
        },
    };
    s.audit_add(
        0,
        &command,
        "cautious",
        &format!(
            "batch:{id} host:{} target:{} index:{index}",
            outcome.target.host_id, outcome.target.label
        ),
        if ok {
            "batch_success"
        } else {
            "batch_failed_or_unknown"
        },
    )?;
    p.outcomes.push(outcome);
    if p.state != "cancelled" {
        p.state = if !ok {
            "paused"
        } else if p.outcomes.len() == p.targets.len() {
            "complete"
        } else {
            "canary_ok"
        }
        .into();
    }
    save(&s, &p)?;
    Ok(p)
}
#[tauri::command]
pub fn batch_ops_stop(state: State<'_, Mutex<Store>>, id: String) -> Result<Plan, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    let mut p = load(&s, &id)?;
    if !["complete", "paused", "cancelled"].contains(&p.state.as_str()) {
        p.state = "cancelled".into();
        save(&s, &p)?;
        s.audit_add(
            0,
            &p.command,
            "cautious",
            &format!("batch:{id}"),
            "batch_stop",
        )?;
    }
    Ok(p)
}
