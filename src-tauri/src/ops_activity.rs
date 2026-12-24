use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::State;

const SCOPE: i64 = -12;
#[derive(Serialize, Deserialize)]
pub struct Entry {
    id: i64,
    pub(crate) operation: String,
    pub(crate) target: String,
    pub(crate) outcome: String,
    pub(crate) time: String,
}
pub fn record(store: &Mutex<Store>, domain: &str, op: &str, target: &str, success: bool) {
    if let Ok(store) = store.lock() {
        let safe_target = target
            .chars()
            .filter(|c| !c.is_control())
            .take(380)
            .collect::<String>();
        let _ = store.audit_add(
            SCOPE,
            &format!("{domain} {op}"),
            "operation",
            &safe_target,
            if success { "ok" } else { "failed" },
        );
    }
}
pub(crate) fn entry(store: &Store, id: i64) -> Result<Entry, String> {
    store.conn.query_row("SELECT id,command,reason,action,created_at FROM audit_log WHERE session_id=?1 AND id=?2",[SCOPE,id],
        |row| Ok(Entry{id:row.get(0)?,operation:row.get(1)?,target:row.get(2)?,outcome:row.get(3)?,time:row.get(4)?})).map_err(|_|"运维记录不存在。".into())
}
#[tauri::command]
pub fn ops_activity_list(store: State<'_, Mutex<Store>>) -> Result<Vec<Entry>, String> {
    let store = store.lock().map_err(|e| e.to_string())?;
    let mut stmt=store.conn.prepare("SELECT id,command,reason,action,created_at FROM audit_log WHERE session_id=?1 ORDER BY id DESC LIMIT 100")
        .map_err(|e|e.to_string())?;
    let rows = stmt
        .query_map([SCOPE], |row| {
            Ok(Entry {
                id: row.get(0)?,
                operation: row.get(1)?,
                target: row.get(2)?,
                outcome: row.get(3)?,
                time: row.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}
