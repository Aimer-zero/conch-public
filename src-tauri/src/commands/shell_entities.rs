//! Tauri IPC commands for v8 shell entities:
//! - Reusable Credentials library (`credential_*`, secrets stored in OS Keychain)
//! - Hierarchical multi-line Snippets (`snippet_group_*`, `snippet_item_*`)
//! - Nested Host/Workspace Notes (`note_group_*`, `note_*`)
//! - Connection Diagnostics (`ssh_diagnostic_report`, `connection_diagnostic_*`)
//! - Host ICMP/TCP Ping (`ping_host`)

use super::{with_store, with_store_read, StoreState};
use crate::session_diagnostics::{ConnectionDiagnosticReport, SessionDiagnostics};
use crate::store::{
    credential_passphrase_key, credential_password_key, CredentialInput, CredentialRecord,
    NoteGroup, NoteGroupInput, NoteInput, NoteRecord, SnippetGroup, SnippetGroupInput, SnippetItem,
    SnippetItemInput, Store,
};
use serde::Serialize;
use tauri::State;

// ---------------------------------------------------------------------------
// Reusable Credentials Library
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn credential_list(
    app: tauri::AppHandle,
    state: StoreState<'_>,
) -> Result<Vec<CredentialRecord>, String> {
    with_store_read(&app, state, Store::credential_list)
}

#[tauri::command]
pub async fn credential_save(
    state: StoreState<'_>,
    input: CredentialInput,
) -> Result<CredentialRecord, String> {
    let pw = input.password.clone().filter(|s| !s.is_empty());
    let pp = input.passphrase.clone().filter(|s| !s.is_empty());
    let saved = with_store(state, |s| s.credential_save(&input))?;
    let id_for_keychain = saved.id.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(p) = pw {
            crate::secrets::set(&credential_password_key(&id_for_keychain), &p)?;
        }
        if let Some(p) = pp {
            crate::secrets::set(&credential_passphrase_key(&id_for_keychain), &p)?;
        }
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(saved)
}

#[tauri::command]
pub async fn credential_delete(state: StoreState<'_>, id: String) -> Result<bool, String> {
    let deleted = with_store(state, |s| s.credential_delete(&id))?;
    if deleted {
        let id_clean = id.trim().to_string();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = crate::secrets::delete(&credential_password_key(&id_clean));
            let _ = crate::secrets::delete(&credential_passphrase_key(&id_clean));
        })
        .await;
    }
    Ok(deleted)
}

// ---------------------------------------------------------------------------
// Hierarchical Snippets (with one-time migration from legacy `terminal.snippets`)
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn snippet_group_list(
    app: tauri::AppHandle,
    state: StoreState<'_>,
) -> Result<Vec<SnippetGroup>, String> {
    with_store_read(&app, state, Store::snippet_group_list)
}

#[tauri::command]
pub fn snippet_group_save(
    state: StoreState<'_>,
    input: SnippetGroupInput,
) -> Result<SnippetGroup, String> {
    with_store(state, |s| s.snippet_group_save(&input))
}

#[tauri::command]
pub fn snippet_group_delete(state: StoreState<'_>, id: String) -> Result<bool, String> {
    with_store(state, |s| s.snippet_group_delete(&id))
}

#[tauri::command]
pub fn snippet_item_list(state: StoreState<'_>) -> Result<Vec<SnippetItem>, String> {
    with_store(state, |s| {
        let items = s.snippet_item_list()?;
        if !items.is_empty() {
            return Ok(items);
        }
        // One-time non-destructive migration of legacy `terminal.snippets`
        if s.setting_get("terminal.snippets.migrated_v8")?.is_none() {
            if let Some(raw) = s.setting_get("terminal.snippets")? {
                if let Ok(legacy) = serde_json::from_str::<Vec<crate::snippets::Snippet>>(&raw) {
                    for snip in legacy {
                        let _ = s.snippet_item_save(&SnippetItemInput {
                            id: None,
                            name: snip.name,
                            content: snip.command,
                            description: String::new(),
                            group_id: String::new(),
                            tags: Vec::new(),
                            params: Vec::new(),
                        });
                    }
                }
            }
            let _ = s.setting_set("terminal.snippets.migrated_v8", "1");
            return s.snippet_item_list();
        }
        Ok(items)
    })
}

#[tauri::command]
pub fn snippet_item_save(
    state: StoreState<'_>,
    input: SnippetItemInput,
) -> Result<SnippetItem, String> {
    with_store(state, |s| s.snippet_item_save(&input))
}

#[tauri::command]
pub fn snippet_item_delete(state: StoreState<'_>, id: String) -> Result<bool, String> {
    with_store(state, |s| s.snippet_item_delete(&id))
}

// ---------------------------------------------------------------------------
// Nested Notes
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn note_group_list(
    app: tauri::AppHandle,
    state: StoreState<'_>,
) -> Result<Vec<NoteGroup>, String> {
    with_store_read(&app, state, Store::note_group_list)
}

#[tauri::command]
pub fn note_group_save(
    state: StoreState<'_>,
    input: NoteGroupInput,
) -> Result<NoteGroup, String> {
    with_store(state, |s| s.note_group_save(&input))
}

#[tauri::command]
pub fn note_group_delete(state: StoreState<'_>, id: String) -> Result<bool, String> {
    with_store(state, |s| s.note_group_delete(&id))
}

#[tauri::command]
pub fn note_list(
    app: tauri::AppHandle,
    state: StoreState<'_>,
    host_id: Option<i64>,
) -> Result<Vec<NoteRecord>, String> {
    with_store_read(&app, state, |s| s.note_list(host_id))
}

#[tauri::command]
pub fn note_save(state: StoreState<'_>, input: NoteInput) -> Result<NoteRecord, String> {
    with_store(state, |s| s.note_save(&input))
}

#[tauri::command]
pub fn note_delete(state: StoreState<'_>, id: String) -> Result<bool, String> {
    with_store(state, |s| s.note_delete(&id))
}

// ---------------------------------------------------------------------------
// Known Hosts Manager CRUD (v9)
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn known_host_list(state: StoreState<'_>) -> Result<Vec<crate::store::KnownHostEntry>, String> {
    with_store(state, |s| s.known_host_list())
}

#[tauri::command]
pub fn known_host_delete(state: StoreState<'_>, host: String, port: u16) -> Result<bool, String> {
    with_store(state, |s| s.known_host_delete(&host, port))
}

#[tauri::command]
pub fn known_host_clear(state: StoreState<'_>) -> Result<usize, String> {
    with_store(state, |s| s.known_host_clear())
}

// ---------------------------------------------------------------------------
// Per-Session Connection Diagnostics
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn ssh_diagnostic_report(
    diag: State<'_, SessionDiagnostics>,
    sid: String,
) -> Option<ConnectionDiagnosticReport> {
    diag.report(&sid)
}

#[tauri::command]
pub fn connection_diagnostic_record(
    diag: State<'_, SessionDiagnostics>,
    sid: String,
    level: String,
    phase: String,
    message: String,
    details: Option<String>,
) {
    diag.record(&sid, &level, &phase, message, details);
}

#[tauri::command]
pub fn connection_diagnostic_finish(
    diag: State<'_, SessionDiagnostics>,
    sid: String,
    outcome: String,
    reason: Option<String>,
) {
    diag.finish(&sid, &outcome, reason);
}

// ---------------------------------------------------------------------------
// Host Latency Probe (`ping_host` — TCP port probe fallback + ICMP ping)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PingHostResult {
    pub host: String,
    pub reachable: bool,
    pub latency_ms: Option<f64>,
    pub method: String,
    pub message: String,
}

#[tauri::command]
pub async fn ping_host(host: String, port: Option<u16>) -> Result<PingHostResult, String> {
    let clean = host.trim();
    if clean.is_empty()
        || clean.len() > 256
        || clean.chars().any(|c| c.is_control() || c.is_whitespace())
        || clean.starts_with('-')
    {
        return Err("无效的主机地址".into());
    }
    // Prefer direct TCP handshake latency probe when port is given (works even when ICMP is firewalled).
    if let Some(p) = port.filter(|&p| p > 0) {
        let start = std::time::Instant::now();
        match tokio::time::timeout(
            std::time::Duration::from_secs(3),
            tokio::net::TcpStream::connect((clean, p)),
        )
        .await
        {
            Ok(Ok(_stream)) => {
                let ms = (start.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
                return Ok(PingHostResult {
                    host: clean.to_string(),
                    reachable: true,
                    latency_ms: Some(ms),
                    method: format!("tcp:{p}"),
                    message: format!("{ms:.1} ms"),
                });
            }
            Ok(Err(_)) | Err(_) => {
                // Fall through to ICMP ping to distinguish host-up/port-closed vs host-down.
            }
        }
    }

    #[cfg(target_os = "macos")]
    let args = ["-c", "1", "-t", "2", clean];
    #[cfg(target_os = "linux")]
    let args = ["-c", "1", "-W", "2", clean];
    #[cfg(target_os = "windows")]
    let args = ["-n", "1", "-w", "2000", clean];

    let out = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        tokio::process::Command::new("ping")
            .args(args)
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await
    .map_err(|_| "Ping 超时".to_string())?
    .map_err(|e| format!("无法执行 ping：{e}"))?;

    let text = String::from_utf8_lossy(&out.stdout);
    let latency = parse_ping_latency_ms(&text);
    if out.status.success() {
        Ok(PingHostResult {
            host: clean.to_string(),
            reachable: true,
            latency_ms: latency,
            method: "icmp".into(),
            message: latency
                .map(|ms| format!("{ms:.1} ms"))
                .unwrap_or_else(|| "reachable".into()),
        })
    } else {
        Ok(PingHostResult {
            host: clean.to_string(),
            reachable: false,
            latency_ms: None,
            method: "icmp".into(),
            message: "不可达 / 超时".into(),
        })
    }
}

fn parse_ping_latency_ms(stdout: &str) -> Option<f64> {
    // Matches "time=12.3 ms" or "time<1ms"
    for token in stdout.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("time=") {
            let num = rest.trim_end_matches("ms");
            if let Ok(v) = num.parse::<f64>() {
                return Some((v * 10.0).round() / 10.0);
            }
        }
    }
    None
}
