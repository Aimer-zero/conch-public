mod agent_exec;
mod export;
mod hosts;
mod host_test_draft;
mod sessions;
mod sftp_ops;
mod sftp_sync;
mod shell_entities;

pub use agent_exec::*;
pub use export::*;
pub use hosts::*;
pub use host_test_draft::*;
pub use sessions::*;
pub use sftp_ops::*;
pub use sftp_sync::*;
pub use shell_entities::*;

use serde::Serialize;
use tauri::{Manager, State};
use crate::store::Store;

pub(super) type StoreState<'a> = State<'a, std::sync::Mutex<Store>>;

pub(super) fn with_store<T>(
    state: StoreState<'_>,
    f: impl FnOnce(&Store) -> Result<T, String>,
) -> Result<T, String> {
    let guard = state.lock().map_err(|e| e.to_string())?;
    f(&guard)
}

/// Runs a read-only query against the concurrent SQLite WAL read pool when managed,
/// falling back seamlessly to the writer `Mutex<Store>`.
pub(super) fn with_store_read<R: tauri::Runtime, T>(
    app: &tauri::AppHandle<R>,
    state: StoreState<'_>,
    f: impl FnOnce(&Store) -> Result<T, String>,
) -> Result<T, String> {
    if let Some(reader) = app.try_state::<crate::store::StoreReader>() {
        return reader.read(f);
    }
    with_store(state, f)
}

#[derive(Serialize)]
pub struct AppMeta {
    pub name: String,
    pub version: String,
    pub os: String,
    pub build_time: String,
    pub revision: String,
    pub executable: String,
    pub credential_backend: String,
}

#[tauri::command]
pub fn app_meta() -> AppMeta {
    AppMeta {
        name: env!("CARGO_PKG_NAME").to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        build_time: env!("CONCH_BUILD_TIME").to_string(),
        revision: env!("CONCH_BUILD_REVISION").to_string(),
        credential_backend: crate::secrets::backend().into(),
        executable: std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
    }
}

/// 前端挂载完成即调用：打印「ui-ready」耗时（M2 验收口径，中位 < 2000ms）。
#[tauri::command]
pub async fn ui_ready(app: tauri::AppHandle, state: tauri::State<'_, crate::StartTime>) -> Result<(), String> {
    println!("[conch] ui-ready in {:?}", state.0.elapsed());
    crate::update_install::ui_ready(&app).await?;
    if let Err(error) = crate::kube::windows::restore(&app).await {
        eprintln!("[conch] Kubernetes window restore: {error}");
    }
    if let Err(error) = crate::kube::discovery::start(&app) {
        eprintln!("[conch] Kubernetes cloud discovery: {error}");
    }
    Ok(())
}
