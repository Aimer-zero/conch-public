//! Native save-file dialog helper for exporting UTF-8 text/JSON artifacts.

use std::io::Write;
use std::path::Path;

const DEFAULT_EXPORT_NAME: &str = "conch-export.json";

/// Strip directory traversal, separators, control characters, leading dots,
/// and Windows reserved device names, falling back to `conch-export.json`.
pub(crate) fn sanitize_export_filename(raw: &str) -> String {
    let leaf = raw
        .trim()
        .rsplit(['/', '\\'])
        .find(|seg| !seg.trim().is_empty())
        .unwrap_or("");
    let cleaned: String = leaf
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        .collect();
    let trimmed = cleaned
        .trim_start_matches(['.', ' '])
        .trim_end_matches(['.', ' ']);
    let bounded: String = trimmed.chars().take(128).collect();
    let stem = bounded
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    let is_windows_reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if bounded.is_empty()
        || is_windows_reserved
        || !bounded.chars().any(|c| c.is_alphanumeric())
    {
        DEFAULT_EXPORT_NAME.to_string()
    } else {
        bounded
    }
}

pub(crate) async fn write_text_file_atomic(path: &Path, content: &str) -> Result<(), String> {
    let target = path.to_path_buf();
    let bytes = content.as_bytes().to_vec();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
            let mut tmp = tempfile::NamedTempFile::new_in(parent)
                .map_err(|e| format!("无法创建临时导出文件：{e}"))?;
            tmp.write_all(&bytes)
                .map_err(|e| format!("写入导出文件失败：{e}"))?;
            tmp.flush()
                .map_err(|e| format!("刷新导出文件失败：{e}"))?;
            let _ = tmp.as_file().sync_all();
            tmp.persist(&target)
                .map_err(|e| format!("保存导出文件失败：{}", e.error))?;
            Ok(())
        } else {
            std::fs::write(&target, &bytes).map_err(|e| format!("写入导出文件失败：{e}"))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn export_text_file(
    default_name: String,
    content: String,
) -> Result<Option<String>, String> {
    let safe_name = sanitize_export_filename(&default_name);
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_file_name(&safe_name)
        .save_file()
        .await
    else {
        return Ok(None);
    };
    write_text_file_atomic(file.path(), &content).await?;
    Ok(Some(file.path().display().to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProbeBundleSpec {
    resource_rel: &'static str,
    missing_err: &'static str,
    standalone_name: &'static str,
    standalone_filter: Option<(&'static str, &'static [&'static str])>,
    zip_name: &'static str,
    zip_bin_name: &'static str,
    unix_executable: bool,
    include_macos_launcher: bool,
}

fn probe_bundle_spec(target_os: Option<&str>) -> Result<ProbeBundleSpec, String> {
    match target_os.unwrap_or("windows") {
        "windows" => Ok(ProbeBundleSpec {
            resource_rel: "assist/conch-probe-windows-x64.exe",
            missing_err: "Windows x64 helper is missing from this build",
            standalone_name: "conch-probe.exe",
            standalone_filter: Some(("EXE", &["exe"])),
            zip_name: "Conch-Windows-x64.zip",
            zip_bin_name: "conch-probe.exe",
            unix_executable: false,
            include_macos_launcher: false,
        }),
        "macos" => Ok(ProbeBundleSpec {
            resource_rel: "assist/conch-probe-macos-arm64",
            missing_err: "macOS arm64 helper is missing from this build",
            standalone_name: "conch-probe",
            standalone_filter: None,
            zip_name: "Conch-macOS-arm64.zip",
            zip_bin_name: "conch-probe",
            unix_executable: true,
            include_macos_launcher: true,
        }),
        "linux" => Ok(ProbeBundleSpec {
            resource_rel: "assist/conch-probe-linux-x64",
            missing_err: "Linux x64 helper is missing from this build",
            standalone_name: "conch-probe",
            standalone_filter: None,
            zip_name: "Conch-Linux-x64.zip",
            zip_bin_name: "conch-probe",
            unix_executable: true,
            include_macos_launcher: false,
        }),
        other => Err(format!("Unsupported target OS: {other}")),
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BundledProbes {
    pub windows: bool,
    pub macos: bool,
    pub linux: bool,
}

#[tauri::command]
pub fn remote_assist_bundled_probes(app: tauri::AppHandle) -> Result<BundledProbes, String> {
    use tauri::Manager;
    let dir = app.path().resource_dir().map_err(|e| e.to_string())?;
    Ok(BundledProbes {
        windows: dir.join("assist/conch-probe-windows-x64.exe").is_file(),
        macos: dir.join("assist/conch-probe-macos-arm64").is_file(),
        linux: dir.join("assist/conch-probe-linux-x64").is_file(),
    })
}

const MACOS_LAUNCHER_SCRIPT: &[u8] = b"#!/bin/sh\ncd \"$(dirname \"$0\")\"\nchmod +x ./conch-probe\nexec ./conch-probe\n";

#[tauri::command]
pub async fn export_windows_assist_invitation(
    app: tauri::AppHandle,
    invitation: Option<conch_assist_proto::Invitation>,
    target_os: Option<String>,
) -> Result<Option<String>, String> {
    use tauri::Manager;
    let spec = probe_bundle_spec(target_os.as_deref())?;
    let json = if let Some(invitation) = invitation {
        invitation.validate(chrono::Utc::now().timestamp_millis() as u64)?;
        let bytes = serde_json::to_vec_pretty(&invitation).map_err(|e| e.to_string())?;
        if bytes.len() > 32768 { return Err("Invitation exceeds 32 KiB".into()); }
        Some(bytes)
    } else {
        None
    };
    let exe = app.path().resource_dir().map_err(|e| e.to_string())?.join(spec.resource_rel);
    let binary = tokio::fs::read(exe).await.map_err(|_| spec.missing_err)?;
    let dialog = rfd::AsyncFileDialog::new();
    let dialog = if json.is_some() {
        dialog.set_file_name(spec.zip_name).add_filter("ZIP", &["zip"])
    } else if let Some((label, exts)) = spec.standalone_filter {
        dialog.set_file_name(spec.standalone_name).add_filter(label, exts)
    } else {
        dialog.set_file_name(spec.standalone_name)
    };
    let Some(target) = dialog.save_file().await else { return Ok(None) };
    let path = target.path().to_owned();
    tokio::task::spawn_blocking(move || -> Result<Option<String>, String> {
        let parent = path.parent().ok_or("Invalid destination")?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        if let Some(json) = json {
            let mut archive = zip::ZipWriter::new(tmp.as_file_mut());
            let base_file = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            let bin_opts = if spec.unix_executable {
                base_file.unix_permissions(0o755)
            } else {
                base_file
            };
            archive.start_file(spec.zip_bin_name, bin_opts).map_err(|e| e.to_string())?;
            archive.write_all(&binary).map_err(|e| e.to_string())?;
            archive.start_file("conch-invite.json", base_file).map_err(|e| e.to_string())?;
            archive.write_all(&json).map_err(|e| e.to_string())?;
            if spec.include_macos_launcher {
                archive
                    .start_file("start-assist.command", base_file.unix_permissions(0o755))
                    .map_err(|e| e.to_string())?;
                archive.write_all(MACOS_LAUNCHER_SCRIPT).map_err(|e| e.to_string())?;
            }
            archive.finish().map_err(|e| e.to_string())?;
        } else {
            tmp.write_all(&binary).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            if spec.unix_executable {
                use std::os::unix::fs::PermissionsExt;
                tmp.as_file()
                    .set_permissions(std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| e.to_string())?;
            }
        }
        tmp.as_file().sync_all().map_err(|e| e.to_string())?;
        tmp.persist(&path).map_err(|e| e.to_string())?;
        Ok(Some(path.display().to_string()))
    }).await.map_err(|e| e.to_string())?
}
