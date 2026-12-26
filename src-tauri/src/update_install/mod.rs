//! A copy of the old executable supervises the new app, independently of its UI.
pub mod platform;
pub use platform::install_capability;

use crate::updater::{atomic_json, private_dir};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::Manager;

#[derive(Clone, Serialize, Deserialize)]
struct Transaction {
    destination: PathBuf,
    data_dir: PathBuf,
    identifier: String,
    version: String,
    previous_version: String,
    parent: u32,
    nonce: String,
}
#[cfg(target_os = "macos")]
struct FrozenDatabase {
    app: tauri::AppHandle,
    keep_readonly: bool,
    active: PathBuf,
    restart_scheduler: bool,
}
#[cfg(target_os = "macos")]
impl Drop for FrozenDatabase {
    fn drop(&mut self) {
        if !self.keep_readonly {
            let _ = std::fs::remove_file(&self.active);
            if let Ok(store) = self.app.state::<Mutex<crate::store::Store>>().lock() {
                let _ = store.conn.pragma_update(None, "query_only", false);
            }
            if self.restart_scheduler {
                self.app
                    .state::<crate::scheduler::SchedulerState>()
                    .start(self.app.clone());
            }
        }
    }
}
fn bundle(executable: &Path) -> Result<PathBuf, String> {
    executable
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
        .ok_or("请从已安装的应用更新".into())
}
fn copy(from: &Path, to: &Path) -> Result<(), String> {
    let status = Command::new("/usr/bin/ditto")
        .arg(from)
        .arg(to)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("复制应用失败，原版本保留".into())
    }
}
fn plist(path: &Path, field: &str) -> Result<String, String> {
    let output = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", &format!("Print {field}")])
        .arg(path.join("Contents/Info.plist"))
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("无法读取应用身份".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}
fn validate_bundle(path: &Path, identifier: &str, version: &str) -> Result<(), String> {
    if std::fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_symlink()
        || plist(path, "CFBundleIdentifier")? != identifier
        || plist(path, "CFBundleShortVersionString")? != version
        || plist(path, "CFBundleExecutable")? != "conch"
    {
        return Err("安装包身份或版本不匹配，已停止更新".into());
    }
    if !Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(path)
        .status()
        .map_err(|e| e.to_string())?
        .success()
    {
        return Err("应用资源签名无效".into());
    }
    Ok(())
}
fn read_transaction(path: &Path) -> Result<Transaction, String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > 16384 {
        return Err("更新事务信息无效".into());
    }
    let transaction: Transaction =
        serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let dir = path.parent().ok_or("更新目录无效")?;
    if dir.parent() != Some(transaction.data_dir.join("update-backups").as_path())
        || transaction
            .destination
            .extension()
            .is_none_or(|e| e != "app")
        || transaction.nonce.len() < 16
        || transaction.data_dir.file_name().and_then(|s| s.to_str())
            != Some(&transaction.identifier)
        || transaction.destination.parent().is_none()
    {
        return Err("更新事务路径或身份无效".into());
    }
    Ok(transaction)
}
#[cfg(target_os = "macos")]
fn enough_space(destination: &Path, data: &Path, package_size: u64) -> Result<(), String> {
    let size = Command::new("/usr/bin/du")
        .args(["-skA"])
        .arg(destination)
        .output()
        .map_err(|e| e.to_string())?;
    if !size.status.success() {
        return Err("无法计算更新所需空间，当前版本未变更".into());
    }
    let bundle_size = String::from_utf8_lossy(&size.stdout)
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or("无法计算更新所需空间")?
        .saturating_mul(1024);
    // A WAL-mode database can keep most recent data outside the main file.
    let mut database_size = 0u64;
    for name in ["conch.db", "conch.db-wal", "conch.db-shm"] {
        match std::fs::metadata(data.join(name)) {
            Ok(metadata) if metadata.is_file() => {
                database_size = database_size.saturating_add(metadata.len());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err("无法计算数据库备份空间，当前版本未变更".into()),
        }
    }
    let required = bundle_size
        .saturating_mul(2)
        .saturating_add(package_size.saturating_mul(4))
        .saturating_add(database_size.saturating_mul(3))
        .saturating_add(64 * 1024 * 1024);
    for path in [destination, data] {
        let output = Command::new("/bin/df")
            .arg("-k")
            .arg(path)
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err("无法检查剩余磁盘空间，当前版本未变更".into());
        }
        let available = String::from_utf8_lossy(&output.stdout)
            .lines()
            .last()
            .and_then(|s| s.split_whitespace().nth(3))
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or("无法检查剩余磁盘空间")?
            .saturating_mul(1024);
        if available < required {
            return Err(format!(
                "更新空间不足，请至少保留 {} MiB 后重试；下载包已保留",
                required.div_ceil(1048576)
            ));
        }
    }
    Ok(())
}

pub fn install(
    app: &tauri::AppHandle,
    update: &tauri_plugin_updater::Update,
    bytes: Vec<u8>,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        platform::install_linux_appimage(app, update, bytes)
    }
    #[cfg(target_os = "windows")]
    {
        platform::install_windows_installer(app, update, bytes)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (app, update, bytes);
        Err("此平台暂不支持自动安装，请使用发布安装包。".into())
    }
    #[cfg(target_os = "macos")]
    {
        let destination = bundle(&std::env::current_exe().map_err(|e| e.to_string())?)?;
        let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
        let identifier = app.config().identifier.clone();
        let old = app.package_info().version.to_string();
        validate_bundle(&destination, &identifier, &old)?;
        for writable in [&destination, destination.parent().ok_or("安装目录无效")?] {
            if !Command::new("/bin/test")
                .arg("-w")
                .arg(writable)
                .status()
                .map_err(|e| e.to_string())?
                .success()
            {
                return Err(
                    "此安装位置需要管理员权限，无法保证自动回退。请先用安装包手动更新。".into(),
                );
            }
        }
        enough_space(&destination, &data_dir, bytes.len() as u64)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let dir = data_dir
            .join("update-backups")
            .join(format!("{old}-{stamp}"));
        private_dir(&dir)?;
        let transaction = Transaction {
            destination,
            data_dir,
            identifier,
            version: update.version.clone(),
            previous_version: old,
            parent: std::process::id(),
            nonce: format!("{stamp:x}-{:x}", std::process::id()),
        };
        let path = dir.join("transaction.json");
        let active = transaction.data_dir.join("updates/active.json");
        if let Some(parent) = active.parent() {
            private_dir(parent)?;
        }
        // Stop background writers (MCP + Scheduler) before snapshotting and setting query_only = true.
        tauri::async_runtime::block_on(async {
            let mcp = app.state::<crate::mcp::McpServerState>();
            let sched = app.state::<crate::scheduler::SchedulerState>();
            tokio::join!(mcp.shutdown(), sched.shutdown());
        });
        {
            let state = app.state::<Mutex<crate::store::Store>>();
            let store = state.lock().map_err(|e| e.to_string())?;
            store
                .conn
                .execute(
                    "VACUUM main INTO ?1",
                    [dir.join("conch.db").to_string_lossy().as_ref()],
                )
                .map_err(|e| format!("升级前数据库备份失败：{e}"))?;
            // No late write may fall between the rollback snapshot and process exit.
            store
                .conn
                .pragma_update(None, "query_only", true)
                .map_err(|e| e.to_string())?;
        }
        let mut frozen = FrozenDatabase {
            app: app.clone(),
            keep_readonly: false,
            active: active.clone(),
            restart_scheduler: true,
        };
        copy(&transaction.destination, &dir.join("previous.bundle"))?;
        atomic_json(&path, &transaction)?;
        atomic_json(&active, &path)?;
        let log = std::fs::File::create(dir.join("helper.log")).map_err(|e| e.to_string())?;
        let mut helper = Command::new(dir.join("previous.bundle/Contents/MacOS/conch"))
            .arg("--conch-update-helper")
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log)
            .spawn()
            .map_err(|e| format!("恢复助手启动失败：{e}"))?;
        let started = Instant::now();
        while !dir.join("helper-ready").exists() {
            if helper.try_wait().map_err(|e| e.to_string())?.is_some()
                || started.elapsed() > Duration::from_secs(5)
            {
                let _ = helper.kill();
                let _ = helper.wait();
                return Err("恢复助手未就绪，当前版本未替换".into());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        frozen.keep_readonly = true;
        if let Err(error) = update.install(bytes) {
            // An installer can fail after replacement; let the helper restore after we exit.
            let _ = atomic_json(&dir.join("install-failed.json"), &error.to_string());
            return Ok(());
        }
        // Once replacement happened, the helper must recover even if this receipt cannot be written.
        let _ = atomic_json(&dir.join("installed"), &transaction.nonce);
        Ok(())
    }
}

pub fn helper_mode() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--conch-update-helper")) {
        return None;
    }
    let result = args
        .next()
        .ok_or("缺少更新事务".into())
        .and_then(|path| supervise(Path::new(&path)));
    match result {
        Ok(()) => Some(0),
        Err(error) => {
            eprintln!("更新恢复失败：{error}");
            Some(1)
        }
    }
}
fn parent_running(transaction: &Transaction) -> Result<bool, String> {
    let output = Command::new("/bin/ps")
        .args(["-p", &transaction.parent.to_string(), "-o", "comm="])
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.code() == Some(1) {
        return Ok(false);
    }
    if !output.status.success() {
        return Err("无法确认旧程序是否退出，保留恢复材料".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim()
        == transaction
            .destination
            .join("Contents/MacOS/conch")
            .to_string_lossy())
}
fn launch(
    transaction: &Transaction,
    receipt: Option<&Path>,
    log: &Path,
) -> Result<std::process::Child, String> {
    let file = std::fs::File::create(log).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(transaction.destination.join("Contents/MacOS/conch"));
    cmd.stdin(Stdio::null())
        .stdout(file.try_clone().map_err(|e| e.to_string())?)
        .stderr(file);
    cmd.env_remove("CONCH_UPDATE_TRANSACTION")
        .env_remove("CONCH_UPDATE_NONCE")
        .env_remove("CONCH_UPDATE_ATTEMPT");
    if let Some(path) = receipt {
        cmd.env("CONCH_UPDATE_TRANSACTION", path)
            .env("CONCH_UPDATE_NONCE", &transaction.nonce)
            .env(
                "CONCH_UPDATE_ATTEMPT",
                read_receipt(&path.parent().ok_or("更新目录无效")?.join("attempt.json"))
                    .ok_or("启动尝试标记缺失")?,
            );
    }
    cmd.spawn().map_err(|e| e.to_string())
}
fn restore_previous(transaction: &Transaction, dir: &Path) -> Result<(), String> {
    let _exclusive = recovery_lock(&transaction.data_dir, Duration::from_secs(45))?;
    validate_bundle(
        &dir.join("previous.bundle"),
        &transaction.identifier,
        &transaction.previous_version,
    )?;
    let staged = transaction.data_dir.join("conch.db.restore");
    std::fs::copy(dir.join("conch.db"), &staged).map_err(|e| e.to_string())?;
    let database =
        rusqlite::Connection::open_with_flags(&staged, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
    let check: String = database
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if check != "ok" {
        return Err("升级前数据库备份校验失败，已保留现场".into());
    }
    drop(database);
    std::fs::File::open(&staged)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    let failed_data = dir.join("failed-data");
    private_dir(&failed_data)?;
    for name in ["conch.db", "conch.db-wal", "conch.db-shm"] {
        let source = transaction.data_dir.join(name);
        if source.exists() && !failed_data.join(name).exists() {
            std::fs::copy(source, failed_data.join(name)).map_err(|e| e.to_string())?;
        }
    }
    let stage = transaction
        .destination
        .with_extension(format!("conch-recovery-{}", transaction.nonce));
    let failed = transaction
        .destination
        .with_extension(format!("conch-failed-{}", transaction.nonce));
    let already_restored = validate_bundle(
        &transaction.destination,
        &transaction.identifier,
        &transaction.previous_version,
    )
    .is_ok();
    if !already_restored {
        if stage.exists()
            && validate_bundle(
                &stage,
                &transaction.identifier,
                &transaction.previous_version,
            )
            .is_err()
        {
            std::fs::remove_dir_all(&stage).map_err(|e| e.to_string())?;
        }
        if !stage.exists() {
            copy(&dir.join("previous.bundle"), &stage)?;
        }
        validate_bundle(
            &stage,
            &transaction.identifier,
            &transaction.previous_version,
        )?;
        if transaction.destination.exists() {
            if failed.exists() {
                return Err("安装位置在恢复期间改变，保留现场以便检查".into());
            }
            std::fs::rename(&transaction.destination, &failed).map_err(|e| e.to_string())?;
        }
        if let Err(error) = std::fs::rename(&stage, &transaction.destination) {
            if failed.exists() {
                std::fs::rename(&failed, &transaction.destination)
                    .map_err(|e| format!("恢复失败：{error}；还原安装位置失败：{e}"))?;
            }
            return Err(error.to_string());
        }
    }
    let _ = atomic_json(&dir.join("failed-application.json"), &failed);
    // New app is already stopped. Never mix its WAL with the pre-upgrade database.
    for name in ["conch.db-wal", "conch.db-shm"] {
        let path = transaction.data_dir.join(name);
        if path.exists() {
            std::fs::remove_file(path).map_err(|e| e.to_string())?;
        }
    }
    std::fs::rename(staged, transaction.data_dir.join("conch.db")).map_err(|e| e.to_string())
}
fn prune_successful(data_dir: &Path, current: &Path) {
    let Ok(entries) = std::fs::read_dir(data_dir.join("update-backups")) else {
        return;
    };
    let mut good: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| !p.is_symlink() && p.join("success.json").is_file())
        .collect();
    good.sort_by_key(|p| {
        std::fs::metadata(p.join("success.json"))
            .and_then(|m| m.modified())
            .ok()
    });
    let remove = good.len().saturating_sub(2);
    for path in good.into_iter().take(remove) {
        if path != current {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}
fn supervise(path: &Path) -> Result<(), String> {
    let transaction = read_transaction(path)?;
    let dir = path.parent().ok_or("事务目录无效")?;
    let expected = dir.join("previous.bundle/Contents/MacOS/conch");
    if std::env::current_exe()
        .map_err(|e| e.to_string())?
        .canonicalize()
        .map_err(|e| e.to_string())?
        != expected.canonicalize().map_err(|e| e.to_string())?
    {
        return Err("恢复助手必须从本次备份运行".into());
    }
    let _exclusive = transaction_lock(&transaction.data_dir)?
        .ok_or("更新恢复助手正在工作，请等待应用重新打开")?;
    if active_transaction(&transaction.data_dir)?.as_deref() != Some(path) {
        return Err("更新事务已结束".into());
    }
    supervise_transaction(path, &transaction)
}
fn supervise_transaction(path: &Path, transaction: &Transaction) -> Result<(), String> {
    let dir = path.parent().ok_or("事务目录无效")?;
    atomic_json(&dir.join("helper-ready"), &transaction.nonce)?;
    while parent_running(transaction)? {
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut launched = None;
    let result: Result<(), String> = (|| {
        if std::fs::read(dir.join("installed"))
            .ok()
            .and_then(|b| serde_json::from_slice::<String>(&b).ok())
            .as_deref()
            != Some(&transaction.nonce)
        {
            return Err("安装过程意外中断".into());
        }
        validate_bundle(
            &transaction.destination,
            &transaction.identifier,
            &transaction.version,
        )?;
        let attempt = format!(
            "{}-{}",
            transaction.nonce,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_nanos()
        );
        atomic_json(&dir.join("attempt.json"), &attempt)?;
        let child = launched.insert(launch(transaction, Some(path), &dir.join("startup.log"))?);
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(30) {
            if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                return Err("新版本在启动确认前退出".into());
            }
            if std::fs::read_to_string(dir.join("ui-ready.json"))
                .ok()
                .and_then(|s| serde_json::from_str::<String>(&s).ok())
                .as_deref()
                == Some(attempt.as_str())
            {
                std::thread::sleep(Duration::from_millis(750));
                if child.try_wait().map_err(|e| e.to_string())?.is_none() {
                    atomic_json(&dir.join("success.json"), &attempt)?;
                    return Ok(());
                }
                return Err("新版本启动后退出".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("新版本未完成数据库与窗口启动检查".into())
    })();
    let result_path = transaction.data_dir.join("updates/result.json");
    if let Some(parent) = result_path.parent() {
        let _ = private_dir(parent);
    }
    match result {
        Ok(()) => {
            let _ = std::fs::remove_file(transaction.data_dir.join("updates/active.json"));
            let _ = atomic_json(
                &result_path,
                &format!("已更新至 {}，启动检查通过", transaction.version),
            );
            prune_successful(&transaction.data_dir, dir);
            Ok(())
        }
        Err(error) => {
            if let Some(mut child) = launched {
                if child.try_wait().map_err(|e| e.to_string())?.is_none() {
                    child.kill().map_err(|e| e.to_string())?;
                }
                child.wait().map_err(|e| e.to_string())?;
            }
            restore_previous(transaction, dir)?;
            let _ = atomic_json(&dir.join("failed.json"), &error);
            let _ = std::fs::remove_file(transaction.data_dir.join("updates/active.json"));
            let _ = atomic_json(
                &result_path,
                &format!(
                    "更新未完成，已恢复 {}：{error}",
                    transaction.previous_version
                ),
            );
            launch(transaction, None, &dir.join("rollback-startup.log"))?;
            Ok(())
        }
    }
}

fn active_transaction(data: &Path) -> Result<Option<PathBuf>, String> {
    let path = data.join("updates/active.json");
    if !path.exists() {
        return Ok(None);
    }
    if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > 16384 {
        return Err("更新事务标记无效".into());
    }
    serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
        .map(Some)
        .map_err(|e| e.to_string())
}
fn transaction_lock(data: &Path) -> Result<Option<std::fs::File>, String> {
    let dir = data.join("updates");
    private_dir(&dir)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("install.lock"))
        .map_err(|e| format!("无法打开更新恢复锁：{e}"))?;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(Some(lock)),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(error))
                if error.kind() == std::io::ErrorKind::Interrupted =>
            {
                continue
            }
            Err(error) => return Err(format!("无法读取更新恢复锁：{error}")),
        }
    }
}
pub struct DatabaseLease(pub std::fs::File);
fn database_lock_file(data: &Path) -> Result<std::fs::File, String> {
    let dir = data.join("updates");
    private_dir(&dir)?;
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("data.lock"))
        .map_err(|e| e.to_string())
}
pub fn database_lease(data: &Path) -> Result<DatabaseLease, String> {
    let file = database_lock_file(data)?;
    file.try_lock_shared()
        .map_err(|_| "升级数据正在恢复，请等待应用重新打开")?;
    Ok(DatabaseLease(file))
}
fn recovery_lock(data: &Path, timeout: Duration) -> Result<std::fs::File, String> {
    let file = database_lock_file(data)?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(error) => {
                return Err(format!(
                    "应用仍占用数据或无法取得恢复锁，未替换数据库：{error}"
                ))
            }
        }
    }
}
// Runs before the single-instance plugin and before any database is opened.
pub fn startup_gate(app: &tauri::AppHandle) -> Result<(), String> {
    let data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    startup_gate_for(
        &data,
        &app.config().identifier,
        &app.package_info().version.to_string(),
        std::env::var_os("CONCH_UPDATE_TRANSACTION")
            .as_deref()
            .map(Path::new),
        std::env::var("CONCH_UPDATE_NONCE").ok().as_deref(),
    )
}
fn startup_gate_for(
    data: &Path,
    identifier: &str,
    version: &str,
    receipt: Option<&Path>,
    nonce: Option<&str>,
) -> Result<(), String> {
    let Some(path) = active_transaction(data)? else {
        return Ok(());
    };
    let transaction = read_transaction(&path)?;
    let dir = path.parent().ok_or("更新目录无效")?;
    if transaction.data_dir != data || transaction.identifier != identifier {
        return Err("更新事务身份不匹配".into());
    }
    let attempt = read_receipt(&dir.join("attempt.json"));
    let committed = attempt.is_some()
        && read_receipt(&dir.join("success.json")) == attempt
        && transaction.version == version;
    let rolled_back = dir.join("failed.json").is_file() && transaction.previous_version == version;
    if committed || rolled_back {
        let _ = std::fs::remove_file(data.join("updates/active.json"));
        return Ok(());
    }
    if receipt == Some(path.as_path()) && nonce == Some(transaction.nonce.as_str()) {
        if transaction.version != version {
            return Err("升级启动版本与更新事务不匹配".into());
        }
        if transaction_lock(data)?.is_some() {
            return Err("恢复助手不在运行，停止升级启动".into());
        }
        return Ok(());
    }
    // A fresh Dock launch must never steal the singleton while the helper checks startup.
    if let Some(lock) = transaction_lock(data)? {
        validate_bundle(
            &dir.join("previous.bundle"),
            &transaction.identifier,
            &transaction.previous_version,
        )?;
        drop(lock);
        Command::new(dir.join("previous.bundle/Contents/MacOS/conch"))
            .arg("--conch-update-helper")
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Err("正在完成更新或恢复，请等待应用自动重新打开".into())
}

pub fn prepare_startup(app: &tauri::AppHandle) -> Result<(), String> {
    let Some(path) = std::env::var_os("CONCH_UPDATE_TRANSACTION") else {
        return Ok(());
    };
    let transaction = read_transaction(Path::new(&path))?;
    if transaction.data_dir != app.path().app_data_dir().map_err(|e| e.to_string())?
        || transaction.identifier != app.config().identifier
        || transaction.version != app.package_info().version.to_string()
        || std::env::var("CONCH_UPDATE_NONCE").ok().as_deref() != Some(&transaction.nonce)
        || bundle(&std::env::current_exe().map_err(|e| e.to_string())?)? != transaction.destination
    {
        return Err("升级启动检查身份不匹配".into());
    }
    let attempt = std::env::var("CONCH_UPDATE_ATTEMPT").map_err(|_| "缺少启动尝试身份")?;
    if read_receipt(
        &Path::new(&path)
            .parent()
            .ok_or("更新目录无效")?
            .join("attempt.json"),
    )
    .as_deref()
        != Some(&attempt)
    {
        return Err("启动尝试已失效".into());
    }
    let check: String = app
        .state::<Mutex<crate::store::Store>>()
        .lock()
        .map_err(|e| e.to_string())?
        .conn
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if check != "ok" {
        return Err("升级后的数据库检查失败".into());
    }
    let application = app.clone();
    let receipt = PathBuf::from(path);
    let Some(dir) = receipt.parent().map(Path::to_path_buf) else {
        return Err("安装回执路径无效".into());
    };
    tauri::async_runtime::spawn(async move {
        for _ in 0..350 {
            if read_receipt(&dir.join("success.json")).as_deref() == Some(&attempt) {
                return;
            }
            if !matches!(transaction_lock(&transaction.data_dir), Ok(None))
                || read_receipt(&dir.join("attempt.json")).as_deref() != Some(&attempt)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // This watchdog also runs if the webview never manages to acknowledge startup.
        application.exit(1);
    });
    Ok(())
}
fn read_receipt(path: &Path) -> Option<String> {
    if std::fs::metadata(path).ok()?.len() > 16384 {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
pub async fn ui_ready(app: &tauri::AppHandle) -> Result<(), String> {
    let Some(path) = std::env::var_os("CONCH_UPDATE_TRANSACTION") else {
        return Ok(());
    };
    let path = PathBuf::from(path);
    let transaction = read_transaction(&path)?;
    let dir = path.parent().ok_or("更新目录无效")?;
    let attempt = std::env::var("CONCH_UPDATE_ATTEMPT").map_err(|_| "缺少启动尝试身份")?;
    if std::env::var("CONCH_UPDATE_NONCE").ok().as_deref() != Some(&transaction.nonce)
        || read_receipt(&dir.join("attempt.json")).as_deref() != Some(&attempt)
    {
        return Err("本次启动确认已失效".into());
    }
    atomic_json(&dir.join("ui-ready.json"), &attempt)?;
    for _ in 0..300 {
        if read_receipt(&dir.join("success.json")).as_deref() == Some(&attempt) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    app.exit(1);
    Err("更新启动确认超时，等待恢复助手".into())
}
