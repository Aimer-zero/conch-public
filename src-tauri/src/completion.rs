use crate::pty::SessionManager;
use serde::Serialize;
use tauri::State;
#[derive(Serialize)]
pub struct Candidate { name: String, directory: bool }
fn clean(s: &str) -> bool { !s.is_empty() && s.len()<=4096 && !s.chars().any(char::is_control) }
fn catalog(kind: &str) -> Option<&'static str> {
    match kind {
        "containers" => Some("docker ps -a --format '{{.Names}}'"),
        "services" => Some("systemctl list-unit-files --type=service --no-legend --no-pager"),
        "compose" => Some("docker compose config --services"),
        _ => None,
    }
}
#[tauri::command]
pub async fn session_complete(mgr: State<'_, SessionManager>, sid: String, kind: String, directory: String) -> Result<Vec<Candidate>,String> {
    if !clean(&directory) || !(directory.starts_with('/') || directory=="~" || directory.starts_with("~/")) { return Err("补全目录无效".into()); }
    mgr.execution_target(&sid)?;
    let work = async {
        let mut out=Vec::new();
        if kind=="files" {
            if mgr.ssh_handle(&sid).is_ok() {
                let result=crate::sftp::list_login_dir(&mgr,&sid,&directory).await?;
                out=result.entries.into_iter().filter(|e|clean(&e.name)).take(2000).map(|e|Candidate{name:e.name,directory:e.kind=="directory"}).collect();
            } else {
                let path=if let Some(rest) = directory.strip_prefix('~') { format!("{}{rest}",std::env::var("HOME").map_err(|e|e.to_string())?) } else { directory.clone() };
                let mut entries=tokio::fs::read_dir(path).await.map_err(|e|e.to_string())?;
                while out.len()<2000 {
                    let Some(e)=entries.next_entry().await.map_err(|e|e.to_string())? else { break; };
                    let name=e.file_name().to_string_lossy().into_owned();
                    if clean(&name) { out.push(Candidate{name,directory:e.metadata().await.map(|m|m.is_dir()).unwrap_or(false)}); }
                }
            }
        } else {
            let command=catalog(&kind).ok_or("未知补全类型")?;
            let command=crate::exec_context::in_directory(command,&directory,false)?;
            let id=format!("complete-{}",std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
            let result=mgr.exec(&sid,&command,3,&id).await?;
            if result.code!=Some(0)||result.interrupted||result.truncated{return Err("动态候选暂不可用".into());}
            out=result.output.lines().filter_map(|l|l.split_whitespace().next()).filter(|v|clean(v)&&v.chars().all(|c|c.is_alphanumeric()||"_.@:-".contains(c))).take(2000).map(|name|Candidate{name:name.into(),directory:false}).collect();
        }
        out.sort_by(|a,b|a.name.cmp(&b.name)); Ok(out)
    };
    if kind=="files" {tokio::time::timeout(std::time::Duration::from_secs(4),work).await.map_err(|_|"补全查询超时".to_owned())?} else {work.await}
}
