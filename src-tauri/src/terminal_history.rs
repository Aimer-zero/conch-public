use crate::{pty::SessionManager, store::Store};
use rusqlite::params;
use std::sync::{LazyLock, Mutex};
use tauri::State;

static SENSITIVE_CMD_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)password|passwd|token|secret|credential|authorization|bearer|api.key|private.key|\bexport\b",
    )
    .expect("valid sensitive history regex")
});

fn record(store: &Store, scope: &str, command: &str) -> Result<(), String> {
    // A leading space opts out, as with HISTCONTROL=ignorespace. Filtering cannot identify every secret.
    if command.trim().is_empty() || command.starts_with(char::is_whitespace) || command.len() > 16_384
        || command.chars().count() > 4096 || command.chars().any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
        || SENSITIVE_CMD_RE.is_match(command) { return Ok(()); }
    let tx = store.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute("INSERT OR REPLACE INTO terminal_history(scope, command) VALUES (?1, ?2)", params![scope, command]).map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM terminal_history WHERE scope=?1 AND id NOT IN (SELECT id FROM terminal_history WHERE scope=?1 ORDER BY id DESC LIMIT 200)", [scope]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn list(store: &Store, scope: &str) -> Result<Vec<String>, String> {
    let mut query = store.conn.prepare("SELECT command FROM terminal_history WHERE scope=?1 ORDER BY id DESC LIMIT 200").map_err(|e| e.to_string())?;
    let rows = query.query_map([scope], |r| r.get(0)).map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn terminal_history_list(mgr: State<'_, SessionManager>, state: State<'_, Mutex<Store>>, sid: String) -> Result<Vec<String>, String> {
    let scope = mgr.persistence_scope(&sid)?;
    let store = state.lock().map_err(|e| e.to_string())?;
    list(&store, &scope)
}
#[tauri::command(async)]
pub fn terminal_history_add(mgr: State<'_, SessionManager>, state: State<'_, Mutex<Store>>, sid: String, command: String) -> Result<(), String> {
    let scope = mgr.persistence_scope(&sid)?;
    let store = state.lock().map_err(|e| e.to_string())?;
    record(&store, &scope, &command)
}
#[tauri::command(async)]
pub fn terminal_history_clear(mgr: State<'_, SessionManager>, state: State<'_, Mutex<Store>>, sid: String) -> Result<(), String> {
    let scope = mgr.persistence_scope(&sid)?;
    state.lock().map_err(|e| e.to_string())?.conn.execute("DELETE FROM terminal_history WHERE scope=?1", [scope]).map_err(|e| e.to_string())?;
    Ok(())
}
