use crate::pty::SessionManager;
use serde::Serialize;
use tauri::State;

fn next_cmd_exec_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:x}-{seq}")
}

fn posix_quote_path(path: &str) -> Result<String, String> {
    let p = path.trim();
    if p.is_empty() || p.len() > 4096 || p.contains('\0') || p.contains('\n') || p.contains('\r') {
        return Err("路径无效".into());
    }
    Ok(format!("'{}'", p.replace('\'', "'\\''")))
}

pub(super) fn wrap_for_sftp_user(user: Option<&str>, cmd: &str) -> Result<String, String> {
    let Some(u) = user.filter(|u| !u.trim().is_empty()) else {
        return Ok(cmd.to_string());
    };
    if !u.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) {
        return Err("无效的文件账号名称".into());
    }
    let quoted_user = crate::shell_integration::shell_quote(u);
    let quoted_cmd = crate::shell_integration::shell_quote(cmd);
    Ok(format!("sudo -n -u {quoted_user} -- sh -c {quoted_cmd}"))
}

#[tauri::command(async)]
pub async fn sftp_tail(
    mgr: State<'_, SessionManager>,
    sid: String,
    path: String,
    lines: Option<u32>,
) -> Result<String, String> {
    let clean = path.trim();
    if !clean.starts_with('/') {
        return Err("仅支持查看绝对路径文件".into());
    }
    let count = lines.unwrap_or(200).clamp(1, 500);
    let quoted = posix_quote_path(clean)?;
    let user = mgr.sftp_binding(&sid)?.user;
    let cmd = wrap_for_sftp_user(user.as_deref(), &format!("tail -n {count} -- {quoted}"))?;
    let exec_id = next_cmd_exec_id("sftp-tail");
    let res = mgr.exec(&sid, &cmd, 15, &exec_id).await?;
    if res.code != Some(0) {
        return Err(format!("读取日志尾部失败：{}", res.output.trim()));
    }
    Ok(res.output)
}

#[tauri::command(async)]
pub async fn sftp_chmod(
    mgr: State<'_, SessionManager>,
    sid: String,
    path: String,
    mode: String,
) -> Result<(), String> {
    let m = mode.trim();
    if !(3..=4).contains(&m.len()) || !m.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return Err("权限格式须为 3–4 位八进制数（如 644、755、0600）".into());
    }
    let quoted = posix_quote_path(&path)?;
    let user = mgr.sftp_binding(&sid)?.user;
    let cmd = wrap_for_sftp_user(user.as_deref(), &format!("chmod -- {m} {quoted}"))?;
    let exec_id = next_cmd_exec_id("sftp-chmod");
    let res = mgr.exec(&sid, &cmd, 15, &exec_id).await?;
    if res.code != Some(0) {
        return Err(format!("修改权限失败：{}", res.output.trim()));
    }
    Ok(())
}

#[tauri::command(async)]
pub async fn sftp_archive(
    mgr: State<'_, SessionManager>,
    sid: String,
    path: String,
    action: String,
    op_id: Option<String>,
) -> Result<String, String> {
    let clean = path.trim().trim_end_matches('/');
    if clean.is_empty() || clean == "/" || !clean.starts_with('/') {
        return Err("仅支持对非根目录的绝对路径执行打包或解压".into());
    }
    let (parent, base) = match clean.rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some((dir, name)) => (dir, name),
        None => (".", clean),
    };
    if base.is_empty() || base == "." || base == ".." {
        return Err("目标文件名无效".into());
    }
    let q_parent = posix_quote_path(parent)?;
    let q_base = posix_quote_path(base)?;
    let (cmd, output_name) = match action.as_str() {
        "pack" => {
            let dest_name = format!("{base}.tar.gz");
            let q_dest = posix_quote_path(&format!("{}/{}", parent.trim_end_matches('/'), dest_name))?;
            (format!("tar -czf {q_dest} -C {q_parent} -- {q_base}"), dest_name)
        }
        "pack_zip" => {
            let dest_name = format!("{base}.zip");
            let q_dest = posix_quote_path(&format!("{}/{}", parent.trim_end_matches('/'), dest_name))?;
            (format!("(cd {q_parent} && zip -r -q {q_dest} -- {q_base})"), dest_name)
        }
        "extract" => {
            let q_full = posix_quote_path(clean)?;
            let lower = base.to_lowercase();
            let c = if lower.ends_with(".zip") {
                format!("unzip -o -q {q_full} -d {q_parent}")
            } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") || lower.ends_with(".tar") || lower.ends_with(".tar.bz2") || lower.ends_with(".tar.xz") {
                format!("tar -xf {q_full} -C {q_parent}")
            } else {
                return Err("仅支持解压 .tar.gz / .tgz / .tar / .tar.bz2 / .tar.xz / .zip".into());
            };
            (c, parent.to_string())
        }
        _ => return Err("不支持的归档操作".into()),
    };
    let user = mgr.sftp_binding(&sid)?.user;
    let cmd = wrap_for_sftp_user(user.as_deref(), &cmd)?;
    let exec_id = op_id
        .filter(|s| !s.trim().is_empty() && s.len() <= 128)
        .unwrap_or_else(|| next_cmd_exec_id("sftp-archive"));
    let res = mgr.exec(&sid, &cmd, 120, &exec_id).await?;
    if res.interrupted {
        return Err("归档操作已取消".into());
    }
    if res.code != Some(0) {
        return Err(format!("操作失败：{}", res.output.trim()));
    }
    Ok(output_name)
}

#[tauri::command]
pub fn sftp_archive_cancel(
    mgr: State<'_, SessionManager>,
    sid: String,
    op_id: String,
) -> Result<(), String> {
    mgr.abort_exec(&sid, &op_id)
}

#[tauri::command(async)]
pub async fn sftp_chown(
    mgr: State<'_, SessionManager>,
    sid: String,
    path: String,
    owner: String,
) -> Result<(), String> {
    let clean_owner = owner.trim();
    if clean_owner.is_empty()
        || clean_owner.len() > 128
        || !clean_owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
    {
        return Err("所有者格式无效（示例：root:root 或 www-data:www-data）".into());
    }
    let quoted_path = posix_quote_path(&path)?;
    let quoted_owner = crate::shell_integration::shell_quote(clean_owner);
    let user = mgr.sftp_binding(&sid)?.user;
    let cmd = wrap_for_sftp_user(user.as_deref(), &format!("chown -- {quoted_owner} {quoted_path}"))?;
    let exec_id = next_cmd_exec_id("sftp-chown");
    let res = mgr.exec(&sid, &cmd, 15, &exec_id).await?;
    if res.code != Some(0) {
        return Err(format!("修改所有者失败：{}", res.output.trim()));
    }
    Ok(())
}

#[tauri::command(async)]
pub async fn sftp_symlink(
    mgr: State<'_, SessionManager>,
    sid: String,
    target: String,
    link_path: String,
) -> Result<(), String> {
    let q_target = posix_quote_path(&target)?;
    let q_link = posix_quote_path(&link_path)?;
    let user = mgr.sftp_binding(&sid)?.user;
    let cmd = wrap_for_sftp_user(user.as_deref(), &format!("ln -s -- {q_target} {q_link}"))?;
    let exec_id = next_cmd_exec_id("sftp-symlink");
    let res = mgr.exec(&sid, &cmd, 15, &exec_id).await?;
    if res.code != Some(0) {
        return Err(format!("创建符号链接失败：{}", res.output.trim()));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeFileEntry {
    pub path: String,
    pub size_bytes: u64,
    pub protected: bool,
}

pub fn is_protected_system_path(path: &str) -> bool {
    let p = path.trim();
    if p.is_empty() || p == "/" {
        return true;
    }
    const PROTECTED_PREFIXES: &[&str] = &[
        "/boot/",
        "/bin/",
        "/sbin/",
        "/lib/",
        "/lib64/",
        "/usr/bin/",
        "/usr/sbin/",
        "/usr/lib/",
        "/usr/lib64/",
        "/proc/",
        "/sys/",
        "/dev/",
        "/swap",
        "/vmlinuz",
        "/initrd",
    ];
    const PROTECTED_EXACT: &[&str] = &[
        "/etc/passwd",
        "/etc/shadow",
        "/etc/group",
        "/etc/fstab",
        "/etc/hostname",
        "/etc/hosts",
        "/etc/sudoers",
    ];
    PROTECTED_EXACT.contains(&p) || PROTECTED_PREFIXES.iter().any(|pref| p.starts_with(pref))
}

#[tauri::command(async)]
pub async fn scan_large_files(
    mgr: State<'_, SessionManager>,
    sid: String,
    search_paths: Option<Vec<String>>,
    min_size_mb: Option<u64>,
    top_n: Option<usize>,
) -> Result<Vec<LargeFileEntry>, String> {
    let roots = search_paths
        .unwrap_or_else(|| vec!["/".into()])
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| p.starts_with('/') && !p.contains(['\0', '\n', '\r']))
        .take(8)
        .collect::<Vec<_>>();
    if roots.is_empty() {
        return Err("请至少提供一个有效的绝对扫描路径".into());
    }
    let min_mb = min_size_mb.unwrap_or(50).clamp(1, 10_240);
    let limit = top_n.unwrap_or(50).clamp(1, 500);
    let quoted_roots = roots
        .iter()
        .map(|r| posix_quote_path(r))
        .collect::<Result<Vec<_>, _>>()?
        .join(" ");
    let raw_cmd = format!(
        "LC_ALL=C find {quoted_roots} -maxdepth 5 \\( -path /dev -o -path /proc -o -path /sys -o -path /run \\) -prune -o -type f -size +{min_mb}M -exec du -k {{}} + 2>/dev/null | sort -nr | head -n {limit}"
    );
    let user = mgr.sftp_binding(&sid).ok().and_then(|b| b.user);
    let cmd = wrap_for_sftp_user(user.as_deref(), &raw_cmd)?;
    let exec_id = next_cmd_exec_id("scan-large-files");
    let res = mgr.exec(&sid, &cmd, 35, &exec_id).await?;
    let mut out = Vec::new();
    for line in res.output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, |c: char| c.is_ascii_whitespace());
        let Some(kb_str) = parts.next() else { continue; };
        let Some(path_str) = parts.next().map(str::trim) else { continue; };
        if path_str.is_empty() || !path_str.starts_with('/') {
            continue;
        }
        let Ok(kb) = kb_str.parse::<u64>() else { continue; };
        out.push(LargeFileEntry {
            path: path_str.to_string(),
            size_bytes: kb.saturating_mul(1024),
            protected: is_protected_system_path(path_str),
        });
    }
    Ok(out)
}

#[tauri::command(async)]
pub async fn clean_file(
    mgr: State<'_, SessionManager>,
    sid: String,
    file_path: String,
    action: String,
) -> Result<String, String> {
    let clean = file_path.trim();
    if !clean.starts_with('/') || is_protected_system_path(clean) {
        return Err(format!("拒绝清理受保护的系统关键路径：{clean}"));
    }
    let q = posix_quote_path(clean)?;
    let raw_cmd = match action.trim() {
        "truncate" => format!("(truncate -s 0 -- {q} 2>/dev/null || : > {q}) && echo OK"),
        "delete" => format!("rm -f -- {q} && [ ! -e {q} ] && echo OK"),
        other => return Err(format!("不支持的清理动作：{other}（仅支持 truncate / delete）")),
    };
    let user = mgr.sftp_binding(&sid).ok().and_then(|b| b.user);
    let cmd = wrap_for_sftp_user(user.as_deref(), &raw_cmd)?;
    let exec_id = next_cmd_exec_id("clean-file");
    let res = mgr.exec(&sid, &cmd, 15, &exec_id).await?;
    if res.code != Some(0) || !res.output.contains("OK") {
        return Err(format!("清理失败：{}", res.output.trim()));
    }
    Ok(clean.to_string())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Osc7Diagnosis {
    pub shell: String,
    pub rc_file: String,
    pub installed: bool,
    pub summary: String,
}

#[tauri::command(async)]
pub async fn sftp_osc7_diagnose(
    mgr: State<'_, SessionManager>,
    sid: String,
) -> Result<Osc7Diagnosis, String> {
    let script = r#"
sh_name="$(basename "${SHELL:-sh}")"
case "$sh_name" in
  zsh) rc="$HOME/.zshrc" ;;
  bash) rc="$HOME/.bashrc" ;;
  *) rc="$HOME/.profile" ;;
esac
has=0
if [ -f "$rc" ] && grep -Eq '__osc7_cwd|\\033\]7;|\\e\]7;' "$rc" 2>/dev/null; then
  has=1
fi
printf '%s\t%s\t%s\n' "$sh_name" "$rc" "$has"
"#;
    let exec_id = next_cmd_exec_id("osc7-diag");
    let res = mgr.exec(&sid, script, 10, &exec_id).await?;
    let line = res.output.lines().last().unwrap_or("").trim();
    let parts: Vec<&str> = line.split('\t').collect();
    let shell = parts.first().copied().unwrap_or("sh").to_string();
    let rc_file = parts.get(1).copied().unwrap_or("~/.bashrc").to_string();
    let installed = parts.get(2).copied().unwrap_or("0") == "1";
    let summary = if installed {
        format!("{rc_file} 已配置 OSC 7 目录同步钩子（{shell}）")
    } else {
        format!("{rc_file} 尚未配置 OSC 7 钩子，可一键安全追加（自动备份 .bak）")
    };
    Ok(Osc7Diagnosis {
        shell,
        rc_file,
        installed,
        summary,
    })
}

#[tauri::command(async)]
pub async fn sftp_osc7_install(
    mgr: State<'_, SessionManager>,
    sid: String,
) -> Result<String, String> {
    let script = r#"
sh_name="$(basename "${SHELL:-sh}")"
case "$sh_name" in
  zsh)
    rc="$HOME/.zshrc"
    hook='__osc7_cwd() { printf "\033]7;file://%s%s\033\\" "${HOST:-localhost}" "$PWD"; }
precmd_functions+=(__osc7_cwd)'
    ;;
  bash)
    rc="$HOME/.bashrc"
    hook='__osc7_cwd() { printf "\033]7;file://%s%s\033\\" "${HOSTNAME:-localhost}" "$PWD"; }
PROMPT_COMMAND="__osc7_cwd${PROMPT_COMMAND:+;$PROMPT_COMMAND}"'
    ;;
  *)
    echo "UNSUPPORTED_SHELL:$sh_name" >&2
    exit 2
    ;;
esac
[ -f "$rc" ] && cp "$rc" "${rc}.conch.bak"
if ! grep -q '__osc7_cwd' "$rc" 2>/dev/null; then
  printf '\n# Conch OSC 7 SFTP follow-CWD\n%s\n' "$hook" >> "$rc"
fi
echo "$rc"
"#;
    let exec_id = next_cmd_exec_id("osc7-install");
    let res = mgr.exec(&sid, script, 12, &exec_id).await?;
    if res.code != Some(0) {
        return Err(format!("安装 OSC 7 钩子失败：{}", res.output.trim()));
    }
    Ok(res.output.trim().to_string())
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SftpGrepHit {
    pub path: String,
    pub line: u64,
    pub text: String,
}

fn parse_sftp_grep_line(trimmed: &str) -> Option<SftpGrepHit> {
    // Prefer unambiguous NUL-delimited `<path>\0<line>:<text>` emitted by `grep --null`.
    if let Some((path, rest)) = trimmed.split_once('\0') {
        if path.is_empty() {
            return None;
        }
        let (line_str, text) = rest.split_once(':')?;
        let line = parse_positive_line_number(line_str)?;
        return Some(SftpGrepHit {
            path: path.to_string(),
            line,
            text: text.chars().take(240).collect(),
        });
    }

    // Fallback `<path>:<line>:<text>` when `--null` is unavailable (e.g. BusyBox).
    // Scan colon positions so filenames containing `:` (e.g. `/var/log/app:v2.log:42:msg`)
    // are parsed accurately without breaking on colons inside the matched text.
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while let Some(rel) = bytes[i..].iter().position(|&b| b == b':') {
        let colon1 = i + rel;
        if colon1 > 0 {
            if let Some(rel2) = bytes[colon1 + 1..].iter().position(|&b| b == b':') {
                let colon2 = colon1 + 1 + rel2;
                let line_str = &trimmed[colon1 + 1..colon2];
                if let Some(line) = parse_positive_line_number(line_str) {
                    return Some(SftpGrepHit {
                        path: trimmed[..colon1].to_string(),
                        line,
                        text: trimmed[colon2 + 1..].chars().take(240).collect(),
                    });
                }
            }
        }
        i = colon1 + 1;
    }
    None
}

fn parse_positive_line_number(raw: &str) -> Option<u64> {
    if raw.is_empty()
        || raw.starts_with('0')
        || !raw.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    raw.parse::<u64>().ok().filter(|&n| n > 0)
}

pub(super) fn parse_sftp_grep_output(output: &str) -> Vec<SftpGrepHit> {
    let mut hits = Vec::new();
    for raw in output.lines() {
        let trimmed = raw.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        let Some(hit) = parse_sftp_grep_line(trimmed) else {
            continue;
        };
        hits.push(hit);
        if hits.len() >= 80 {
            break;
        }
    }
    hits
}

/// 在远端 SSH 目录创建空文件或文件夹（不覆盖已有目标）。
#[tauri::command]
pub async fn sftp_create(
    mgr: tauri::State<'_, SessionManager>,
    sid: String,
    dir: String,
    name: String,
    kind: String,
) -> Result<(), String> {
    let clean_dir = dir.trim();
    let clean_name = name.trim();
    if clean_dir.is_empty() || clean_dir.contains('\0') || clean_dir.contains('\n') || clean_dir.contains('\r') {
        return Err("远端目录路径无效".into());
    }
    if clean_name.is_empty()
        || clean_name.len() > 200
        || clean_name == "."
        || clean_name == ".."
        || clean_name.contains('/')
        || clean_name.contains('\\')
        || clean_name.contains('\0')
        || clean_name.contains('\n')
        || clean_name.contains('\r')
    {
        return Err("文件名无效（不能包含路径分隔符或控制字符）".into());
    }
    let full = if clean_dir == "/" {
        format!("/{clean_name}")
    } else {
        format!("{}/{}", clean_dir.trim_end_matches('/'), clean_name)
    };
    let quoted = crate::shell_integration::shell_quote(&full);
    let cmd = match kind.as_str() {
        "directory" => format!("if [ -e {quoted} ]; then echo '目标已存在' >&2; exit 1; fi; mkdir -- {quoted}"),
        "file" => format!("if [ -e {quoted} ]; then echo '目标已存在' >&2; exit 1; fi; : > {quoted}"),
        _ => return Err("无效的创建类型（仅支持 file / directory）".into()),
    };
    let user = mgr.sftp_binding(&sid)?.user;
    let cmd = wrap_for_sftp_user(user.as_deref(), &cmd)?;
    let exec_id = next_cmd_exec_id("sftp-create");
    let res = mgr.exec(&sid, &cmd, 15, &exec_id).await?;
    if res.code != Some(0) {
        return Err(format!("创建失败：{}", res.output.trim()));
    }
    Ok(())
}

/// 在远端 SSH 目录中只读搜索文件内容（grep -rnI -F -m 5，兼容 GNU/BSD/BusyBox，限流 80 条）。
#[tauri::command]
pub async fn sftp_grep(
    mgr: tauri::State<'_, SessionManager>,
    sid: String,
    dir: String,
    query: String,
) -> Result<Vec<SftpGrepHit>, String> {
    let clean_dir = dir.trim();
    let clean_q = query.trim();
    if clean_dir.is_empty() || clean_dir.contains('\0') || clean_dir.contains('\n') || clean_dir.contains('\r') {
        return Err("远端目录路径无效".into());
    }
    if clean_q.is_empty() || clean_q.len() > 200 || clean_q.contains('\0') || clean_q.contains('\n') || clean_q.contains('\r') {
        return Err("搜索关键词无效".into());
    }
    let q_quoted = crate::shell_integration::shell_quote(clean_q);
    let d_quoted = crate::shell_integration::shell_quote(clean_dir);
    let raw_cmd = format!(
        "if [ ! -d {d_quoted} ]; then echo '目标目录不存在' >&2; exit 2; fi; \
         if [ ! -r {d_quoted} ]; then echo '无权读取目标目录' >&2; exit 2; fi; \
         if ! command -v grep >/dev/null 2>&1; then echo '远端未安装 grep' >&2; exit 127; fi; \
         if printf 'a\\n' | grep --null -q 'a' 2>/dev/null; then \
           grep -rnI -F -m 5 --null -- {q_quoted} {d_quoted} 2>/dev/null | head -n 80; \
         else \
           grep -rnI -F -m 5 -- {q_quoted} {d_quoted} 2>/dev/null | head -n 80; \
         fi"
    );
    let user = mgr.sftp_binding(&sid)?.user;
    let cmd = wrap_for_sftp_user(user.as_deref(), &raw_cmd)?;
    let exec_id = next_cmd_exec_id("sftp-grep");
    let res = mgr.exec(&sid, &cmd, 20, &exec_id).await?;
    if res.code != Some(0) {
        return Err(format!("搜索内容失败：{}", res.output.trim()));
    }
    Ok(parse_sftp_grep_output(&res.output))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDirEntry {
    pub name: String,
    pub kind: String,
    pub size: Option<u64>,
    pub modified: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDirSnapshot {
    pub path: String,
    pub entries: Vec<LocalDirEntry>,
}

fn user_home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
}

fn resolve_local_dir_target(raw: &str) -> std::path::PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        if let Some(home) = user_home_dir() {
            return std::fs::canonicalize(&home).unwrap_or(home);
        }
    } else if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        if let Some(home) = user_home_dir() {
            let joined = home.join(rest);
            return std::fs::canonicalize(&joined).unwrap_or(joined);
        }
    } else if trimmed == "." {
        if let Ok(cwd) = std::env::current_dir() {
            // macOS .app bundles launched from Finder start with cwd="/";
            // prefer the user's home directory so breadcrumbs and `..` are useful.
            #[cfg(target_os = "macos")]
            if cwd == std::path::Path::new("/") {
                if let Some(home) = user_home_dir() {
                    return std::fs::canonicalize(&home).unwrap_or(home);
                }
            }
            return std::fs::canonicalize(&cwd).unwrap_or(cwd);
        }
        if let Some(home) = user_home_dir() {
            return std::fs::canonicalize(&home).unwrap_or(home);
        }
    }
    let path = std::path::PathBuf::from(trimmed);
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// 选择或读取本机目录的文件列表（用于 SFTP 本地 ↔ 远端差异对比与增量同步）。
#[tauri::command]
pub async fn local_dir_list(dir: Option<String>) -> Result<Option<LocalDirSnapshot>, String> {
    let target = if let Some(raw) = dir.filter(|s| !s.trim().is_empty()) {
        resolve_local_dir_target(&raw)
    } else {
        let Some(picked) = tokio::task::spawn_blocking(|| rfd::FileDialog::new().pick_folder())
            .await
            .map_err(|_| "打开目录选择框失败。".to_string())?
        else {
            return Ok(None);
        };
        std::fs::canonicalize(&picked).unwrap_or(picked)
    };
    let raw_display = target.to_string_lossy();
    let display_path = raw_display
        .strip_prefix(r"\\?\")
        .unwrap_or(raw_display.as_ref())
        .to_string();
    let entries = tokio::task::spawn_blocking(move || -> Result<Vec<LocalDirEntry>, String> {
        let rd = std::fs::read_dir(&target).map_err(|e| format!("读取本机目录失败：{e}"))?;
        let mut out = Vec::new();
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.is_empty() || name == "." || name == ".." {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let kind = if meta.is_dir() {
                "directory"
            } else if meta.is_file() {
                "file"
            } else {
                "other"
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            out.push(LocalDirEntry {
                name,
                kind: kind.to_string(),
                size: if meta.is_file() { Some(meta.len()) } else { None },
                modified,
            });
            if out.len() >= 500 {
                break;
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    })
    .await
    .map_err(|_| "扫描本机目录失败。".to_string())??;
    Ok(Some(LocalDirSnapshot {
        path: display_path,
        entries,
    }))
}
