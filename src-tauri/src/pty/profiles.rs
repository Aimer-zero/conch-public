//! Local shell profile discovery (macOS/Linux shells + Windows PowerShell/CMD/Git Bash/WSL2)
//! and validated profile launch for `session_open_local` / `session_open`.

use crate::commands::OpenAck;
use crate::pty::SessionManager;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tauri::{Manager, State};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalShellProfile {
    pub id: String,
    pub name: String,
    pub shell_path: String,
    pub args: Vec<String>,
    pub kind: String,
    pub available: bool,
    pub is_default: bool,
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

fn find_on_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn shell_display_name(shell_path: &str) -> (String, String) {
    let base = Path::new(shell_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(shell_path)
        .to_ascii_lowercase();
    match base.as_str() {
        "zsh" => ("zsh".into(), "Zsh".into()),
        "bash" => ("bash".into(), "Bash".into()),
        "fish" => ("fish".into(), "Fish".into()),
        "nu" => ("nu".into(), "Nushell".into()),
        "sh" => ("sh".into(), "POSIX sh".into()),
        "pwsh.exe" | "pwsh" => ("pwsh".into(), "PowerShell 7".into()),
        "powershell.exe" | "powershell" => ("powershell".into(), "Windows PowerShell".into()),
        "cmd.exe" | "cmd" => ("cmd".into(), "Command Prompt".into()),
        "bash.exe" => ("git-bash".into(), "Git Bash".into()),
        other => (other.to_string(), other.to_string()),
    }
}

#[cfg(unix)]
pub fn discover_local_shell_profiles() -> Vec<LocalShellProfile> {
    let mut profiles = Vec::new();
    let mut seen_canonical: HashSet<PathBuf> = HashSet::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    let mut push_candidate = |candidate: PathBuf, is_default: bool| {
        if !is_executable_file(&candidate) {
            return;
        }
        let canon = std::fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
        if !seen_canonical.insert(canon) {
            return;
        }
        let shell_str = candidate.to_string_lossy().to_string();
        let (base_id, name) = shell_display_name(&shell_str);
        let kind = base_id.clone();
        let id = if seen_ids.insert(base_id.clone()) {
            base_id
        } else {
            format!("{base_id}-{}", profiles.len() + 1)
        };
        profiles.push(LocalShellProfile {
            id,
            name,
            shell_path: shell_str,
            args: Vec::new(),
            kind,
            available: true,
            is_default,
        });
    };

    if let Ok(env_shell) = std::env::var("SHELL") {
        let trimmed = env_shell.trim();
        if !trimmed.is_empty() {
            push_candidate(PathBuf::from(trimmed), true);
        }
    }

    for fixed in [
        "/bin/zsh",
        "/usr/bin/zsh",
        "/bin/bash",
        "/usr/bin/bash",
        "/opt/homebrew/bin/bash",
        "/opt/homebrew/bin/fish",
        "/usr/local/bin/fish",
        "/usr/bin/fish",
        "/opt/homebrew/bin/nu",
        "/usr/local/bin/nu",
        "/usr/bin/nu",
    ] {
        push_candidate(PathBuf::from(fixed), false);
    }

    if let Some(nu_path) = find_on_path("nu") {
        push_candidate(nu_path, false);
    }
    if let Some(fish_path) = find_on_path("fish") {
        push_candidate(fish_path, false);
    }
    push_candidate(PathBuf::from("/bin/sh"), false);

    if !profiles.is_empty() && !profiles.iter().any(|p| p.is_default) {
        profiles[0].is_default = true;
    }
    profiles
}

#[cfg(windows)]
pub fn discover_local_shell_profiles() -> Vec<LocalShellProfile> {
    use std::os::windows::process::CommandExt;
    let mut profiles = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (id, name, bin) in [
        ("pwsh", "PowerShell 7", "pwsh.exe"),
        ("powershell", "Windows PowerShell", "powershell.exe"),
        ("cmd", "Command Prompt", "cmd.exe"),
    ] {
        if let Some(found) = find_on_path(bin) {
            let shell = found.to_string_lossy().to_string();
            if seen.insert(id.to_string()) {
                profiles.push(LocalShellProfile {
                    id: id.into(),
                    name: name.into(),
                    shell_path: shell,
                    args: Vec::new(),
                    kind: id.into(),
                    available: true,
                    is_default: profiles.is_empty(),
                });
            }
        }
    }

    for git_bash in [
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Program Files (x86)\Git\bin\bash.exe",
    ] {
        let p = Path::new(git_bash);
        if is_executable_file(p) && seen.insert("git-bash".into()) {
            profiles.push(LocalShellProfile {
                id: "git-bash".into(),
                name: "Git Bash".into(),
                shell_path: git_bash.into(),
                args: vec!["--login".into(), "-i".into()],
                kind: "git-bash".into(),
                available: true,
                is_default: false,
            });
            break;
        }
    }

    if let Some(wsl) = find_on_path("wsl.exe") {
        if let Ok(out) = std::process::Command::new(&wsl)
            .args(["-l", "-q"])
            .creation_flags(0x08000000)
            .output()
        {
            if out.status.success() {
                let text = decode_wsl_output(&out.stdout);
                for line in text.lines() {
                    let distro = line.trim().trim_matches('\0');
                    if distro.is_empty() || distro.chars().any(char::is_control) {
                        continue;
                    }
                    let id = format!("wsl:{distro}");
                    if seen.insert(id.clone()) {
                        profiles.push(LocalShellProfile {
                            id,
                            name: format!("WSL · {distro}"),
                            shell_path: wsl.to_string_lossy().to_string(),
                            args: vec!["-d".into(), distro.into()],
                            kind: "wsl".into(),
                            available: true,
                            is_default: false,
                        });
                    }
                }
            }
        }
    }
    profiles
}

#[cfg(windows)]
pub(crate) fn decode_wsl_output(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes.len().is_multiple_of(2) && bytes.iter().skip(1).step_by(2).any(|&b| b == 0) {
        let u16s: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
            .trim_start_matches('\u{feff}')
            .to_string()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Validate a requested local shell profile (`shell`, `args`, optional `cwd`) before spawning a PTY.
pub fn validate_shell_profile(
    profile_shell: &str,
    profile_args: &[String],
    cwd: Option<&str>,
) -> Result<(String, Vec<String>, Option<PathBuf>), String> {
    let raw = profile_shell.trim();
    if raw.is_empty() || raw.len() > 1024 || raw.chars().any(char::is_control) {
        return Err("无效的本地 Shell 路径".into());
    }
    let resolved_shell = if raw.contains('/') || raw.contains('\\') {
        let p = Path::new(raw);
        if !is_executable_file(p) {
            return Err(format!("本地 Shell 不存在或不可执行：{raw}"));
        }
        raw.to_string()
    } else {
        let known = [
            "zsh",
            "bash",
            "fish",
            "nu",
            "sh",
            "pwsh",
            "pwsh.exe",
            "powershell.exe",
            "cmd.exe",
            "wsl.exe",
        ];
        if !known.contains(&raw) {
            return Err(format!("不支持的 Shell 名称：{raw}"));
        }
        find_on_path(raw)
            .map(|p| p.to_string_lossy().to_string())
            .ok_or_else(|| format!("系统中未找到本地 Shell：{raw}"))?
    };

    if profile_args.len() > 16 {
        return Err("Shell 启动参数数量超过上限（16）".into());
    }
    let mut clean_args = Vec::with_capacity(profile_args.len());
    for arg in profile_args {
        if arg.len() > 256 || arg.chars().any(char::is_control) {
            return Err("Shell 启动参数无效".into());
        }
        clean_args.push(arg.clone());
    }

    let resolved_cwd = match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dir_str) => {
            if dir_str.len() > 4096 || dir_str.chars().any(char::is_control) {
                return Err("初始工作目录路径无效".into());
            }
            let expanded = PathBuf::from(crate::ssh::expand_tilde(dir_str));
            if !expanded.is_dir() {
                return Err(format!("初始工作目录不存在：{}", expanded.display()));
            }
            Some(expanded)
        }
        None => None,
    };

    Ok((resolved_shell, clean_args, resolved_cwd))
}

#[tauri::command]
pub async fn local_shell_profiles() -> Result<Vec<LocalShellProfile>, String> {
    tokio::task::spawn_blocking(discover_local_shell_profiles)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn session_open_local(
    updates: State<'_, crate::updater::Updates>,
    app: tauri::AppHandle,
    sid: String,
    profile_shell: Option<String>,
    profile_args: Option<Vec<String>>,
    cwd: Option<String>,
) -> Result<OpenAck, String> {
    let _gate = updates
        .connections
        .try_read()
        .map_err(|_| "正在安装更新，请稍后连接")?;
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<SessionManager>().open_local_with_profile(
            &app,
            &sid,
            profile_shell.as_deref(),
            profile_args.as_deref(),
            cwd.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(OpenAck {
        status: "ok".into(),
        fingerprint: None,
        persistent: None,
        transport: None,
        single_pty: None,
    })
}
