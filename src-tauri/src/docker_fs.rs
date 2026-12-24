//! Docker-over-SSH (and local Docker) Container Filesystem Manager.
//! Executes POSIX `sh` commands via `docker exec` through `docker_tools::docker`,
//! supporting both local Docker contexts and remote `ssh:<sid>` contexts with zero
//! daemon port exposure (no TCP 2375 needed).

use crate::docker_tools::docker;
use crate::pty::SessionManager;
use crate::shell_integration::shell_quote;
use base64::Engine;
use serde::Serialize;
use tauri::State;

const MAX_READ_BYTES: usize = 2 * 1024 * 1024;
const MAX_UPLOAD_BYTES: usize = 16 * 1024 * 1024;
const WRITE_B64_CHUNK: usize = 32 * 1024;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContainerFsEntry {
    pub name: String,
    pub path: String,
    pub kind: String, // "dir" | "file" | "other"
    pub size: u64,
    pub mtime: i64,
    pub permissions: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerFileContent {
    pub path: String,
    pub data_base64: String,
    pub text: Option<String>,
    pub truncated: bool,
    pub size: usize,
}

pub(crate) fn validate_container_ref(raw: &str) -> Result<&str, String> {
    let clean = raw.trim();
    if clean.is_empty()
        || clean.len() > 128
        || !clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        || clean.starts_with('-')
    {
        return Err("无效的容器 ID 或名称".into());
    }
    Ok(clean)
}

pub(crate) fn validate_container_path(raw: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.is_empty()
        || clean.len() > 4096
        || !clean.starts_with('/')
        || clean.contains(['\0', '\n', '\r'])
    {
        return Err("容器路径必须是以 / 开头的有效绝对路径".into());
    }
    Ok(clean.to_string())
}

pub(crate) fn validate_octal_permissions(raw: &str) -> Result<&str, String> {
    let m = raw.trim();
    if !(3..=4).contains(&m.len()) || !m.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return Err("权限必须为 3–4 位八进制数字（如 644、755、0600）".into());
    }
    Ok(m)
}

fn join_container_path(dir: &str, name: &str) -> String {
    if dir == "/" {
        format!("/{name}")
    } else {
        format!("{}/{name}", dir.trim_end_matches('/'))
    }
}

pub(crate) fn parse_container_dir_listing(dir: &str, output: &str) -> Vec<ContainerFsEntry> {
    let mut entries = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.splitn(5, '\t').collect();
        if parts.len() < 5 {
            continue;
        }
        let kind = match parts[0].trim() {
            "d" | "folder" | "dir" => "dir",
            "f" | "file" => "file",
            _ => "other",
        };
        let size = parts[1].trim().parse::<u64>().unwrap_or(0);
        let mtime = parts[2].trim().parse::<i64>().unwrap_or(0);
        let permissions = parts[3].trim().to_string();
        let name = parts[4].trim().to_string();
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        entries.push(ContainerFsEntry {
            path: join_container_path(dir, &name),
            name,
            kind: kind.to_string(),
            size,
            mtime,
            permissions,
        });
    }
    entries.sort_by(|a, b| {
        let a_dir = a.kind == "dir";
        let b_dir = b.kind == "dir";
        b_dir
            .cmp(&a_dir)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries
}

#[tauri::command]
pub async fn docker_container_list_dir(
    sessions: State<'_, SessionManager>,
    context: String,
    container: String,
    path: String,
) -> Result<Vec<ContainerFsEntry>, String> {
    let cref = validate_container_ref(&container)?;
    let dir = validate_container_path(&path)?;
    let script = r#"
dir="$1"
if [ ! -d "$dir" ]; then echo "NOT_A_DIRECTORY" >&2; exit 2; fi
for item in "$dir"/* "$dir"/.[!.]* "$dir"/..?*; do
  [ -e "$item" ] || [ -L "$item" ] || continue
  base="${item##*/}"
  if [ -d "$item" ]; then k="dir"; elif [ -f "$item" ]; then k="file"; else k="other"; fi
  sz="$(stat -c %s "$item" 2>/dev/null || stat -f %z "$item" 2>/dev/null || echo 0)"
  mt="$(stat -c %Y "$item" 2>/dev/null || stat -f %m "$item" 2>/dev/null || echo 0)"
  pm="$(stat -c %a "$item" 2>/dev/null || stat -f %Lp "$item" 2>/dev/null || echo "")"
  printf '%s\t%s\t%s\t%s\t%s\n' "$k" "$sz" "$mt" "$pm" "$base"
done
"#;
    let out = docker(
        Some(&sessions),
        &context,
        &["exec", cref, "sh", "-c", script, "conch-fs", &dir],
        20,
    )
    .await?;
    Ok(parse_container_dir_listing(&dir, &String::from_utf8_lossy(&out)))
}

#[tauri::command]
pub async fn docker_container_read_file(
    sessions: State<'_, SessionManager>,
    context: String,
    container: String,
    path: String,
    max_bytes: Option<usize>,
) -> Result<ContainerFileContent, String> {
    let cref = validate_container_ref(&container)?;
    let target = validate_container_path(&path)?;
    let limit = max_bytes.unwrap_or(MAX_READ_BYTES).clamp(1024, MAX_READ_BYTES);
    let limit_str = limit.to_string();
    let script = r#"
p="$1"; max="$2"
if [ ! -f "$p" ]; then echo "FILE_NOT_FOUND" >&2; exit 2; fi
sz="$(wc -c < "$p" 2>/dev/null | tr -d ' ')"
if [ -n "$sz" ] && [ "$sz" -gt "$max" ]; then
  head -c "$max" "$p" | base64 | tr -d '\n\r'
  printf '\n__CONCH_TRUNCATED__:1\n'
else
  base64 "$p" | tr -d '\n\r'
  printf '\n__CONCH_TRUNCATED__:0\n'
fi
"#;
    let out = docker(
        Some(&sessions),
        &context,
        &["exec", cref, "sh", "-c", script, "conch-read", &target, &limit_str],
        30,
    )
    .await?;
    let raw = String::from_utf8_lossy(&out);
    let (b64_part, truncated) = if let Some((head, flag)) = raw.rsplit_once("__CONCH_TRUNCATED__:") {
        (head.trim().replace(['\n', '\r'], ""), flag.trim().starts_with('1'))
    } else {
        (raw.trim().replace(['\n', '\r'], ""), false)
    };
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&b64_part)
        .map_err(|e| format!("解析容器文件内容失败：{e}"))?;
    let text = std::str::from_utf8(&decoded).ok().map(str::to_owned);
    Ok(ContainerFileContent {
        path: target,
        size: decoded.len(),
        data_base64: b64_part,
        text,
        truncated,
    })
}

async fn write_base64_into_container(
    sessions: &SessionManager,
    context: &str,
    cref: &str,
    target: &str,
    data_base64: &str,
) -> Result<(), String> {
    let clean_b64: String = data_base64
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    // Validate base64 before touching container file
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&clean_b64)
        .map_err(|e| format!("无效的 Base64 数据：{e}"))?;
    if decoded.len() > MAX_UPLOAD_BYTES {
        return Err("写入容器的文件超过 16 MiB 上限".into());
    }
    let init_script = r#"
p="$1"
dir="$(dirname "$p")"
mkdir -p "$dir" && : > "$p"
"#;
    docker(
        Some(sessions),
        context,
        &["exec", cref, "sh", "-c", init_script, "conch-winit", target],
        20,
    )
    .await?;

    let append_script = r#"
p="$1"; chunk="$2"
printf '%s' "$chunk" | base64 -d >> "$p"
"#;
    for chunk in clean_b64.as_bytes().chunks(WRITE_B64_CHUNK) {
        let chunk_str = std::str::from_utf8(chunk).map_err(|e| e.to_string())?;
        docker(
            Some(sessions),
            context,
            &["exec", cref, "sh", "-c", append_script, "conch-wchunk", target, chunk_str],
            30,
        )
        .await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn docker_container_write_file(
    sessions: State<'_, SessionManager>,
    context: String,
    container: String,
    path: String,
    data_base64: String,
) -> Result<(), String> {
    let cref = validate_container_ref(&container)?;
    let target = validate_container_path(&path)?;
    write_base64_into_container(&sessions, &context, cref, &target, &data_base64).await
}

#[tauri::command]
pub async fn docker_container_create_file(
    sessions: State<'_, SessionManager>,
    context: String,
    container: String,
    path: String,
) -> Result<(), String> {
    let cref = validate_container_ref(&container)?;
    let target = validate_container_path(&path)?;
    let script = r#"dir="$(dirname "$1")"; mkdir -p "$dir" && : > "$1""#;
    docker(
        Some(&sessions),
        &context,
        &["exec", cref, "sh", "-c", script, "conch-touch", &target],
        15,
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn docker_container_mkdir(
    sessions: State<'_, SessionManager>,
    context: String,
    container: String,
    path: String,
) -> Result<(), String> {
    let cref = validate_container_ref(&container)?;
    let target = validate_container_path(&path)?;
    docker(
        Some(&sessions),
        &context,
        &["exec", cref, "mkdir", "-p", &target],
        15,
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn docker_container_rename_path(
    sessions: State<'_, SessionManager>,
    context: String,
    container: String,
    from: String,
    to: String,
) -> Result<(), String> {
    let cref = validate_container_ref(&container)?;
    let src = validate_container_path(&from)?;
    let dst = validate_container_path(&to)?;
    if src == "/" || dst == "/" {
        return Err("禁止重命名根目录".into());
    }
    docker(
        Some(&sessions),
        &context,
        &["exec", cref, "mv", "--", &src, &dst],
        15,
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn docker_container_remove_path(
    sessions: State<'_, SessionManager>,
    context: String,
    container: String,
    path: String,
) -> Result<(), String> {
    let cref = validate_container_ref(&container)?;
    let target = validate_container_path(&path)?;
    if target == "/" || target.trim_end_matches('/').is_empty() {
        return Err("禁止删除容器根目录".into());
    }
    docker(
        Some(&sessions),
        &context,
        &["exec", cref, "rm", "-rf", "--", &target],
        20,
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn docker_container_set_permissions(
    sessions: State<'_, SessionManager>,
    context: String,
    container: String,
    path: String,
    permissions: String,
) -> Result<(), String> {
    let cref = validate_container_ref(&container)?;
    let target = validate_container_path(&path)?;
    let perms = validate_octal_permissions(&permissions)?;
    docker(
        Some(&sessions),
        &context,
        &["exec", cref, "chmod", "--", perms, &target],
        15,
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn docker_container_upload_file(
    sessions: State<'_, SessionManager>,
    context: String,
    container: String,
    local_path: String,
    container_path: String,
) -> Result<usize, String> {
    let cref = validate_container_ref(&container)?;
    let target = validate_container_path(&container_path)?;
    let local = local_path.trim().to_string();
    let bytes = tokio::fs::read(&local)
        .await
        .map_err(|e| format!("读取本地文件失败：{e}"))?;
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err("上传文件超过 16 MiB 上限".into());
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    write_base64_into_container(&sessions, &context, cref, &target, &b64).await?;
    Ok(bytes.len())
}

#[tauri::command]
pub async fn docker_container_download_file(
    sessions: State<'_, SessionManager>,
    context: String,
    container: String,
    container_path: String,
    local_path: String,
) -> Result<usize, String> {
    let cref = validate_container_ref(&container)?;
    let src = validate_container_path(&container_path)?;
    let max_str = MAX_UPLOAD_BYTES.to_string();
    let script = format!(
        "p={}; if [ ! -f \"$p\" ]; then echo FILE_NOT_FOUND >&2; exit 2; fi; sz=\"$(wc -c < \"$p\" | tr -d ' ')\"; if [ \"$sz\" -gt {max_str} ]; then echo FILE_TOO_LARGE >&2; exit 3; fi; base64 \"$p\" | tr -d '\\n\\r'",
        shell_quote(&src)
    );
    let out = docker(
        Some(&sessions),
        &context,
        &["exec", cref, "sh", "-c", &script],
        60,
    )
    .await?;
    let clean_b64: String = String::from_utf8_lossy(&out)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&clean_b64)
        .map_err(|e| format!("解码容器文件失败：{e}"))?;
    let dest = local_path.trim();
    if dest.is_empty() {
        return Err("本地保存路径不能为空".into());
    }
    tokio::fs::write(dest, &decoded)
        .await
        .map_err(|e| format!("写入本地文件失败：{e}"))?;
    Ok(decoded.len())
}

#[tauri::command]
pub async fn docker_container_download_with_dialog(
    sessions: State<'_, SessionManager>,
    context: String,
    engine: Option<String>,
    container_id: String,
    remote_path: String,
) -> Result<Option<String>, String> {
    if let Some(expected) = engine.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        crate::docker_tools::require_engine(Some(&sessions), &context, expected).await?;
    }
    let cref = validate_container_ref(&container_id)?;
    let src = validate_container_path(&remote_path)?;
    let suggested = src.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("download.bin");
    let Some(handle) = rfd::AsyncFileDialog::new()
        .set_file_name(suggested)
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let dest_path = handle.path().to_string_lossy().to_string();
    let _ = docker_container_download_file(
        sessions,
        context,
        cref.to_string(),
        src,
        dest_path.clone(),
    )
    .await?;
    Ok(Some(dest_path))
}

#[tauri::command]
pub async fn docker_container_upload_with_dialog(
    sessions: State<'_, SessionManager>,
    context: String,
    engine: Option<String>,
    container_id: String,
    remote_dir: String,
) -> Result<Option<String>, String> {
    if let Some(expected) = engine.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        crate::docker_tools::require_engine(Some(&sessions), &context, expected).await?;
    }
    let cref = validate_container_ref(&container_id)?;
    let dir = validate_container_path(&remote_dir)?;
    let Some(handle) = rfd::AsyncFileDialog::new().pick_file().await else {
        return Ok(None);
    };
    let file_name = handle
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "无法读取选中文件名".to_string())?;
    let target = if dir == "/" {
        format!("/{file_name}")
    } else {
        format!("{}/{file_name}", dir.trim_end_matches('/'))
    };
    let local = handle.path().to_string_lossy().to_string();
    let _ = docker_container_upload_file(
        sessions,
        context,
        cref.to_string(),
        local,
        target.clone(),
    )
    .await?;
    Ok(Some(target))
}
