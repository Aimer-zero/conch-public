//! Telemetry-free redacted diagnostics export and crash panic log hook.
//!
//! All diagnostics stay strictly on local disk and are only exported when the user
//! explicitly picks a destination path. Panic summaries are scrubbed of secrets and
//! user home directory paths and capped at the last 10 files under `<app_data_dir>/panics/`.

use crate::store::Store;
use chrono::Utc;
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    time::Duration,
};
use tauri::{Manager, State};

pub const MAX_PANIC_FILES: usize = 10;
const MAX_PANIC_BYTES: usize = 4 * 1024;
const MAX_EVENTS: usize = 100;
const TOOLCHAIN_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

static PANIC_HOOK_INSTALLED: OnceLock<()> = OnceLock::new();
static PANIC_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanicLogEntry {
    pub file: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolProbe {
    pub available: bool,
    pub version: Option<String>,
}

/// Scrub sensitive secrets and local user home paths from diagnostic text.
pub fn redact_diagnostic_text(raw: &str) -> String {
    let mut text = crate::redact::redact_sensitive(raw);
    for var in ["HOME", "USERPROFILE"] {
        if let Ok(home) = std::env::var(var) {
            let trimmed = home.trim_end_matches(['/', '\\']);
            if trimmed.len() >= 3 {
                text = text.replace(trimmed, "~");
            }
        }
    }
    text
}

fn is_sensitive_json_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "api_key",
        "apikey",
        "authorization",
        "private_key",
        "privatekey",
        "client_key",
        "client_secret",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Recursively redact secrets and home directory paths from a JSON value while
/// preserving valid JSON structure.
pub fn redact_json_value(value: Value) -> Value {
    match value {
        Value::String(s) => Value::String(redact_diagnostic_text(&s)),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_json_value).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if is_sensitive_json_key(&k) && !matches!(v, Value::Bool(_) | Value::Null) {
                    out.insert(k, Value::String("[REDACTED]".into()));
                } else {
                    out.insert(k, redact_json_value(v));
                }
            }
            Value::Object(out)
        }
        other => other,
    }
}

pub fn format_panic_summary(
    timestamp: &str,
    thread: &str,
    message: &str,
    location: Option<&str>,
) -> String {
    let safe_thread = redact_diagnostic_text(thread);
    let safe_msg = redact_diagnostic_text(message);
    let safe_loc = location
        .map(redact_diagnostic_text)
        .unwrap_or_else(|| "unknown".into());
    format!(
        "timestamp: {timestamp}\nversion: {}\nrevision: {}\nos: {}/{}\nthread: {safe_thread}\nlocation: {safe_loc}\nmessage: {safe_msg}\n",
        env!("CARGO_PKG_VERSION"),
        env!("CONCH_BUILD_REVISION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

/// Write a redacted panic summary under `panics_dir` and prune older panic logs
/// so at most `max_files` newest files remain.
pub fn write_panic_report(
    panics_dir: &Path,
    summary: &str,
    max_files: usize,
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(panics_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(panics_dir, std::fs::Permissions::from_mode(0o700));
    }
    let millis = Utc::now().timestamp_millis();
    let seq = PANIC_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = format!("panic-{millis:016}-{seq:06}-{pid}.log");
    let path = panics_dir.join(file_name);
    let redacted = redact_diagnostic_text(summary);
    let capped: String = redacted.chars().take(MAX_PANIC_BYTES).collect();
    std::fs::write(&path, capped.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    let _ = prune_panic_reports(panics_dir, max_files);
    Ok(path)
}

fn sorted_panic_files(panics_dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(panics_dir) else {
        return Vec::new();
    };
    let mut files: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let name = entry.file_name().to_str()?.to_string();
            if name.starts_with("panic-") && name.ends_with(".log") {
                Some((name, path))
            } else {
                None
            }
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files.into_iter().map(|(_, p)| p).collect()
}

pub fn prune_panic_reports(panics_dir: &Path, max_files: usize) -> std::io::Result<()> {
    let files = sorted_panic_files(panics_dir);
    if files.len() <= max_files {
        return Ok(());
    }
    let remove_count = files.len() - max_files;
    for path in files.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

pub fn read_recent_panics(panics_dir: &Path, max_files: usize) -> Vec<PanicLogEntry> {
    let files = sorted_panic_files(panics_dir);
    let skip = files.len().saturating_sub(max_files);
    files
        .into_iter()
        .skip(skip)
        .filter_map(|path| {
            let file = path.file_name()?.to_str()?.to_string();
            let raw = std::fs::read(&path).ok()?;
            let bounded = if raw.len() > MAX_PANIC_BYTES {
                &raw[..MAX_PANIC_BYTES]
            } else {
                &raw
            };
            let content = redact_diagnostic_text(&String::from_utf8_lossy(bounded));
            Some(PanicLogEntry { file, content })
        })
        .collect()
}

/// Install a lightweight process-wide panic hook that writes redacted panic summaries
/// into `<app_data_dir>/panics/` capped at the last 10 files, then chains the previous hook.
pub fn install_panic_hook(app_data_dir: PathBuf) {
    PANIC_HOOK_INSTALLED.get_or_init(|| {
        let panics_dir = app_data_dir.join("panics");
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".to_string()
            };
            let thread = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_string();
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
            let timestamp = Utc::now().to_rfc3339();
            let summary = format_panic_summary(&timestamp, &thread, &message, location.as_deref());
            let _ = write_panic_report(&panics_dir, &summary, MAX_PANIC_FILES);
            previous(info);
        }));
    });
}

pub fn collect_sqlite_health(store: &Store) -> Value {
    let integrity_rows: Vec<String> = store
        .conn
        .prepare("PRAGMA integrity_check")
        .and_then(|mut stmt| {
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.take(10).collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_else(|e| vec![format!("error: {e}")]);
    let integrity_ok = integrity_rows.len() == 1 && integrity_rows[0] == "ok";
    let journal_mode = store
        .conn
        .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
        .unwrap_or_else(|_| "unknown".into());
    let foreign_keys = store
        .conn
        .query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))
        .map(|v| v != 0)
        .unwrap_or(false);
    let page_count = store
        .conn
        .query_row("PRAGMA page_count", [], |r| r.get::<_, i64>(0))
        .unwrap_or(0);
    let page_size = store
        .conn
        .query_row("PRAGMA page_size", [], |r| r.get::<_, i64>(0))
        .unwrap_or(0);

    json!({
        "integrity": if integrity_ok { "ok" } else { "error" },
        "integrityMessages": integrity_rows.into_iter().map(|s| redact_diagnostic_text(&s)).collect::<Vec<_>>(),
        "journalMode": journal_mode,
        "foreignKeys": foreign_keys,
        "pageCount": page_count,
        "pageSize": page_size,
    })
}

async fn probe_tool_version(program: &str, args: &[&str]) -> ToolProbe {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "macos")]
    if let Ok(path) = crate::kube::cli_path() {
        cmd.env("PATH", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(output) = tokio::time::timeout(TOOLCHAIN_PROBE_TIMEOUT, cmd.output()).await else {
        return ToolProbe {
            available: false,
            version: None,
        };
    };
    let Ok(output) = output else {
        return ToolProbe {
            available: false,
            version: None,
        };
    };
    if !output.status.success() {
        return ToolProbe {
            available: false,
            version: None,
        };
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(160)
        .collect::<String>();
    ToolProbe {
        available: true,
        version: (!first_line.is_empty()).then(|| redact_diagnostic_text(&first_line)),
    }
}

pub async fn probe_toolchain() -> Value {
    let (kubectl, helm, docker) = tokio::join!(
        probe_tool_version("kubectl", &["version", "--client=true"]),
        probe_tool_version("helm", &["version", "--short"]),
        probe_tool_version("docker", &["--version"]),
    );
    json!({
        "kubectl": kubectl,
        "helm": helm,
        "docker": docker,
    })
}

pub fn build_diagnostics_payload(
    sqlite: Value,
    kube_backend: crate::kube::client_pool::KubeBackendStatus,
    toolchain: Value,
    recent_panics: Vec<PanicLogEntry>,
    events: Vec<Value>,
    responsiveness: Option<Value>,
) -> Value {
    let raw = json!({
        "schema": 2,
        "exportedAt": Utc::now().to_rfc3339(),
        "version": env!("CARGO_PKG_VERSION"),
        "revision": env!("CONCH_BUILD_REVISION"),
        "buildTime": env!("CONCH_BUILD_TIME"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "credentialBackend": crate::secrets::backend(),
        "sqlite": sqlite,
        "kubeBackend": kube_backend,
        "toolchain": toolchain,
        "recentPanics": recent_panics,
        "events": events,
        "responsiveness": responsiveness,
    });
    redact_json_value(raw)
}

#[tauri::command]
pub async fn diagnostics_export(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    state: State<'_, Mutex<Store>>,
    events: Vec<Value>,
    responsiveness: Option<Value>,
) -> Result<Option<String>, String> {
    if events.len() > MAX_EVENTS {
        return Err("诊断事件过多".into());
    }
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .set_file_name("conch-diagnostics.json")
        .add_filter("JSON", &["json"])
        .save_file()
        .await
    else {
        return Ok(None);
    };

    let sqlite = {
        let store = state.lock().map_err(|e| e.to_string())?;
        collect_sqlite_health(&store)
    };
    let kube_backend = crate::kube::client_pool::status_snapshot();
    let panics_dir = app
        .path()
        .app_data_dir()
        .map(|d| d.join("panics"))
        .unwrap_or_else(|_| PathBuf::from("panics"));
    let (toolchain, recent_panics) = tokio::join!(
        probe_toolchain(),
        async move {
            tokio::task::spawn_blocking(move || read_recent_panics(&panics_dir, MAX_PANIC_FILES))
                .await
                .unwrap_or_default()
        }
    );

    let payload = build_diagnostics_payload(
        sqlite,
        kube_backend,
        toolchain,
        recent_panics,
        events,
        responsiveness,
    );
    let data = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;
    tokio::fs::write(file.path(), data)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some(file.path().display().to_string()))
}

/// Formats a zero-telemetry, secret-redacted Markdown environment summary
/// suitable for copying into a bug report or GitHub Issue without sending any data automatically.
pub fn format_redacted_summary(
    sqlite: &Value,
    kube_backend: &crate::kube::client_pool::KubeBackendStatus,
    toolchain: &Value,
    recent_panic_count: usize,
    event_count: usize,
) -> String {
    let tool_line = |name: &str| {
        let entry = &toolchain[name];
        if entry["available"].as_bool().unwrap_or(false) {
            let ver = entry["version"]
                .as_str()
                .map(|v| redact_diagnostic_text(v.lines().next().unwrap_or(v).trim()))
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "available".into());
            format!("- `{name}`: {ver}")
        } else {
            format!("- `{name}`: not installed")
        }
    };
    let sqlite_ok = sqlite["integrity"].as_str().unwrap_or("unknown");
    let sqlite_mode = sqlite["journalMode"].as_str().unwrap_or("unknown");
    format!(
        "### Conch Environment Summary (Zero-Telemetry / Redacted)\n\
         - **Conch Version**: `{}`\n\
         - **OS / Arch**: `{} / {}`\n\
         - **SQLite**: integrity=`{sqlite_ok}`, journal=`{sqlite_mode}`\n\
         - **Kubernetes Backend**: mode=`{}`, native={}, fallback={}\n\
         - **Recent Crash Reports**: {recent_panic_count}\n\
         - **Client Events Sampled**: {event_count}\n\n\
         #### Toolchain\n{}\n{}\n{}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        kube_backend.mode,
        kube_backend.native_requests,
        kube_backend.cli_fallbacks,
        tool_line("kubectl"),
        tool_line("helm"),
        tool_line("docker"),
    )
}

#[tauri::command]
pub async fn diagnostics_summary(
    app: tauri::AppHandle,
    state: State<'_, Mutex<Store>>,
    event_count: Option<usize>,
) -> Result<String, String> {
    let sqlite = {
        let store = state.lock().map_err(|e| e.to_string())?;
        collect_sqlite_health(&store)
    };
    let kube_backend = crate::kube::client_pool::status_snapshot();
    let panics_dir = app
        .path()
        .app_data_dir()
        .map(|d| d.join("panics"))
        .unwrap_or_else(|_| PathBuf::from("panics"));
    let (toolchain, recent_panics) = tokio::join!(
        probe_toolchain(),
        async move {
            tokio::task::spawn_blocking(move || read_recent_panics(&panics_dir, MAX_PANIC_FILES))
                .await
                .unwrap_or_default()
        }
    );
    Ok(format_redacted_summary(
        &sqlite,
        &kube_backend,
        &toolchain,
        recent_panics.len(),
        event_count.unwrap_or(0),
    ))
}
