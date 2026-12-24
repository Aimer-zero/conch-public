//! Cross-platform update install readiness & verified atomic helpers (Linux AppImage, Windows staged installer).

#[cfg(any(target_os = "linux", target_os = "windows"))]
use sha2::{Digest, Sha256};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::io::Write;
use std::path::{Path, PathBuf};

#[cfg(target_os = "windows")]
const MSI_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

pub fn install_capability() -> (bool, Option<String>) {
    let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
    install_capability_for(std::env::consts::OS, appimage.as_deref())
}

pub(crate) fn install_capability_for(os: &str, appimage: Option<&Path>) -> (bool, Option<String>) {
    match os {
        "macos" => (true, None),
        "windows" => (true, None),
        "linux" => match appimage {
            Some(path) if is_writable_appimage(path) => (true, None),
            Some(_) => (
                false,
                Some(
                    "当前 AppImage 路径不可写，无法执行原子替换更新。请将其移动到用户可写目录后重试。"
                        .into(),
                ),
            ),
            None => (
                false,
                Some(
                    "Linux 自动替换仅支持可写 AppImage 模式；当前安装方式请使用发行包或手动下载更新。"
                        .into(),
                ),
            ),
        },
        _ => (
            false,
            Some("此平台暂不支持自动安装，请使用发布安装包手动更新。".into()),
        ),
    }
}

fn is_writable_appimage(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.permissions().readonly() {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    std::fs::metadata(parent).is_ok_and(|m| m.is_dir() && !m.permissions().readonly())
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn verify_payload_sha256(bytes: &[u8], expected_hex: &str) -> Result<(), String> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("无效的 SHA-256 校验摘要格式。".into());
    }
    let actual = sha256_hex(bytes);
    if actual != expected {
        return Err("安装包 SHA-256 校验不匹配，已中止安装并保留当前版本。".into());
    }
    Ok(())
}

/// Atomic AppImage replacement:
/// 1. Verify SHA-256 digest (when supplied)
/// 2. Stage to sibling `.new` file, `sync_all`, `chmod +x` (`0o755` on Unix)
/// 3. Move active AppImage to `.prev` backup
/// 4. Atomically rename staged file into `target` (rolling back `.prev` on rename failure)
#[cfg(target_os = "linux")]
pub(crate) fn atomic_replace_appimage(
    target: &Path,
    payload: &[u8],
    expected_sha256: Option<&str>,
) -> Result<PathBuf, String> {
    if payload.is_empty() {
        return Err("更新安装包为空，已中止替换。".into());
    }
    if let Some(expected) = expected_sha256 {
        verify_payload_sha256(payload, expected)?;
    }
    let meta = std::fs::symlink_metadata(target)
        .map_err(|e| format!("无法访问当前 AppImage 路径：{e}"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("拒绝替换符号链接或非普通文件目标。".into());
    }
    let parent = target
        .parent()
        .ok_or_else(|| "AppImage 缺少父目录。".to_string())?;
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "AppImage 文件名无效。".to_string())?;

    let staged = parent.join(format!(".{name}.new.{}", std::process::id()));
    let backup = parent.join(format!("{name}.prev"));

    let stage_res = (|| -> Result<(), String> {
        let mut f = std::fs::File::create(&staged)
            .map_err(|e| format!("创建临时 AppImage 失败：{e}"))?;
        f.write_all(payload)
            .map_err(|e| format!("写入新 AppImage 失败：{e}"))?;
        f.sync_all()
            .map_err(|e| format!("同步新 AppImage 到磁盘失败：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("设置 AppImage 可执行权限失败：{e}"))?;
        }
        Ok(())
    })();
    if let Err(err) = stage_res {
        let _ = std::fs::remove_file(&staged);
        return Err(err);
    }

    if backup.exists() {
        let _ = std::fs::remove_file(&backup);
    }
    if let Err(e) = std::fs::rename(target, &backup) {
        let _ = std::fs::remove_file(&staged);
        return Err(format!("备份旧版 AppImage 失败，原版本保留：{e}"));
    }
    if let Err(e) = std::fs::rename(&staged, target) {
        let _ = std::fs::rename(&backup, target);
        let _ = std::fs::remove_file(&staged);
        return Err(format!("原子替换 AppImage 失败，已恢复原版本：{e}"));
    }
    Ok(backup)
}

/// Detect and stage a verified Windows installer payload (`.exe` NSIS or `.msi`) with `.sha256` receipt.
#[cfg(target_os = "windows")]
pub(crate) fn stage_windows_installer(
    staging_dir: &Path,
    version: &str,
    payload: &[u8],
    expected_sha256: Option<&str>,
) -> Result<PathBuf, String> {
    if payload.len() < 8 {
        return Err("Windows 安装包数据不完整。".into());
    }
    if version.is_empty()
        || version.len() > 80
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+_".contains(&c))
    {
        return Err("更新版本号无效。".into());
    }
    if let Some(expected) = expected_sha256 {
        verify_payload_sha256(payload, expected)?;
    }
    let ext = if payload.starts_with(b"MZ") {
        "exe"
    } else if payload.starts_with(&MSI_MAGIC) {
        "msi"
    } else {
        return Err("不支持的 Windows 安装包格式（仅接受有效签名 .exe 或 .msi）。".into());
    };
    crate::updater::private_dir(staging_dir)?;
    let target = staging_dir.join(format!("conch-setup-{version}.{ext}"));
    let part = staging_dir.join(format!("conch-setup-{version}.{ext}.part"));
    let write_res = (|| -> Result<(), String> {
        let mut f = std::fs::File::create(&part)
            .map_err(|e| format!("创建临时安装程序文件失败：{e}"))?;
        f.write_all(payload)
            .map_err(|e| format!("写入安装程序失败：{e}"))?;
        f.sync_all()
            .map_err(|e| format!("刷新安装程序到磁盘失败：{e}"))?;
        drop(f);
        std::fs::rename(&part, &target)
            .map_err(|e| format!("暂存 Windows 安装程序失败：{e}"))?;
        let digest = sha256_hex(payload);
        let receipt = target.with_extension(format!("{ext}.sha256"));
        std::fs::write(&receipt, format!("{digest}  {}\n", target.file_name().unwrap_or_default().to_string_lossy()))
            .map_err(|e| format!("写入安装校验回执失败：{e}"))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&part);
        return Err(err);
    }
    Ok(target)
}

#[cfg(target_os = "linux")]
pub(crate) fn install_linux_appimage(
    app: &tauri::AppHandle,
    update: &tauri_plugin_updater::Update,
    bytes: Vec<u8>,
) -> Result<(), String> {
    use std::process::{Command, Stdio};
    use tauri::Manager;

    let appimage = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .ok_or_else(|| "当前不是 AppImage 运行环境，请手动使用发布包更新。".to_string())?;
    let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    backup_database_before_update(app, &data_dir, &app.package_info().version.to_string())?;

    let digest = sha256_hex(&bytes);
    atomic_replace_appimage(&appimage, &bytes, Some(&digest))?;

    let result_path = data_dir.join("updates/result.json");
    if let Some(parent) = result_path.parent() {
        let _ = crate::updater::private_dir(parent);
    }
    let _ = crate::updater::atomic_json(
        &result_path,
        &format!("已替换 AppImage 至 {}，正在重启应用", update.version),
    );
    Command::new(&appimage)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("新版本 AppImage 启动失败：{e}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn install_windows_installer(
    app: &tauri::AppHandle,
    update: &tauri_plugin_updater::Update,
    bytes: Vec<u8>,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use tauri::Manager;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    backup_database_before_update(app, &data_dir, &app.package_info().version.to_string())?;

    let digest = sha256_hex(&bytes);
    let staging = data_dir.join("updates").join("staged-installers");
    let installer = stage_windows_installer(&staging, &update.version, &bytes, Some(&digest))?;

    let result_path = data_dir.join("updates/result.json");
    if let Some(parent) = result_path.parent() {
        let _ = crate::updater::private_dir(parent);
    }
    let _ = crate::updater::atomic_json(
        &result_path,
        &format!("已校验并启动 {} 安装程序", update.version),
    );

    if installer.extension().and_then(|e| e.to_str()) == Some("msi") {
        Command::new("msiexec")
            .args(["/i"])
            .arg(&installer)
            .arg("/passive")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动 MSI 安装程序失败：{e}"))?;
    } else {
        Command::new(&installer)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动 Windows 安装程序失败：{e}"))?;
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn backup_database_before_update(
    app: &tauri::AppHandle,
    data_dir: &Path,
    old_version: &str,
) -> Result<(), String> {
    use std::sync::Mutex;
    use tauri::Manager;

    tauri::async_runtime::block_on(async {
        let mcp = app.state::<crate::mcp::McpServerState>();
        let sched = app.state::<crate::scheduler::SchedulerState>();
        tokio::join!(mcp.shutdown(), sched.shutdown());
    });
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let dir = data_dir
        .join("update-backups")
        .join(format!("{old_version}-{stamp}"));
    crate::updater::private_dir(&dir)?;
    let state = app.state::<Mutex<crate::store::Store>>();
    let store = state.lock().map_err(|e| e.to_string())?;
    store
        .conn
        .execute(
            "VACUUM main INTO ?1",
            [dir.join("conch.db").to_string_lossy().as_ref()],
        )
        .map_err(|e| format!("升级前数据库备份失败：{e}"))?;
    Ok(())
}
