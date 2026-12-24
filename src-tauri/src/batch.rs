//! Batch inspection accepts catalog IDs, never model-generated shell text.
use crate::pty::{ExecResult, SessionManager};
use serde::Serialize;
use tauri::State;

#[derive(Serialize)]
pub struct Check {
    pub id: &'static str,
    pub title: &'static str,
    pub command: &'static str,
}
const CHECKS: &[Check] = &[
    Check {
        id: "system",
        title: "系统版本",
        command: "uname -a",
    },
    Check {
        id: "load",
        title: "负载与运行时间",
        command: "uptime",
    },
    Check {
        id: "disk",
        title: "磁盘空间",
        command: "df -h",
    },
    Check {
        id: "memory",
        title: "内存（Linux）",
        command: "free -m",
    },
    Check {
        id: "docker",
        title: "Docker 容器状态",
        command: "docker ps -a",
    },
];
pub(crate) fn command(id: &str) -> Result<&'static str, String> {
    CHECKS
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.command)
        .ok_or_else(|| "不支持的巡检项；批量执行仅允许内置只读命令".into())
}
#[tauri::command]
pub fn batch_checks() -> &'static [Check] {
    CHECKS
}
#[tauri::command]
pub async fn batch_check(
    mgr: State<'_, SessionManager>,
    sid: String,
    check_id: String,
    execution_id: String,
) -> Result<ExecResult, String> {
    let cmd = command(&check_id)?;
    // Only authenticated SSH sessions; never fall back to the local machine.
    mgr.ssh_handle(&sid)
        .map_err(|_| "巡检需要已连接并验证指纹的 SSH 会话".to_string())?;
    mgr.exec(&sid, cmd, 30, &execution_id).await
}
