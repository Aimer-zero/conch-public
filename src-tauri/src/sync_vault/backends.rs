//! Cross-device encrypted vault sync backends (`folder`, `git`, `webdav`) and sync config persistence.
//!
//! Security guarantees:
//! - WebDAV passwords are stored exclusively in OS Keychain under `vault_sync::webdav`, NEVER in SQLite.
//! - Folder and Git writes use atomic temp-file + `sync_all` + rename (`0o600` on Unix).
//! - WebDAV requires `https://` or loopback `http://`, blocks cloud metadata SSRF hosts/IPs,
//!   and disables HTTP redirects.

use super::crypto::MAX_VAULT_BYTES;
use crate::store::Store;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const VAULT_SYNC_CONFIG_KEY: &str = "vault.sync.config.v1";
pub const VAULT_SYNC_DEVICE_ID_KEY: &str = "vault.sync.device_id";
pub const WEBDAV_PASSWORD_SECRET_KEY: &str = "vault_sync::webdav";
pub const VAULT_FILENAME: &str = "conch.conchvault";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultSyncConfig {
    pub backend: String,
    pub folder_path: String,
    pub git_repo_path: String,
    pub git_branch: String,
    pub webdav_url: String,
    pub webdav_username: String,
    pub has_webdav_password: bool,
    pub include_credentials: bool,
    pub last_sync_at: Option<u64>,
    pub last_sync_status: String,
    pub last_device_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultSyncConfigInput {
    pub backend: String,
    #[serde(default)]
    pub folder_path: String,
    #[serde(default)]
    pub git_repo_path: String,
    #[serde(default)]
    pub git_branch: String,
    #[serde(default)]
    pub webdav_url: String,
    #[serde(default)]
    pub webdav_username: String,
    #[serde(default)]
    pub webdav_password: Option<String>,
    #[serde(default)]
    pub clear_webdav_password: bool,
    #[serde(default)]
    pub include_credentials: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredVaultSyncConfig {
    #[serde(default = "default_backend")]
    pub backend: String,
    #[serde(default)]
    pub folder_path: String,
    #[serde(default)]
    pub git_repo_path: String,
    #[serde(default)]
    pub git_branch: String,
    #[serde(default)]
    pub webdav_url: String,
    #[serde(default)]
    pub webdav_username: String,
    #[serde(default)]
    pub include_credentials: bool,
    #[serde(default)]
    pub last_sync_at: Option<u64>,
    #[serde(default)]
    pub last_sync_status: Option<String>,
    #[serde(default)]
    pub last_device_id: Option<String>,
}

fn default_backend() -> String {
    "none".into()
}

impl Default for StoredVaultSyncConfig {
    fn default() -> Self {
        Self {
            backend: default_backend(),
            folder_path: String::new(),
            git_repo_path: String::new(),
            git_branch: String::new(),
            webdav_url: String::new(),
            webdav_username: String::new(),
            include_credentials: false,
            last_sync_at: None,
            last_sync_status: None,
            last_device_id: None,
        }
    }
}

impl StoredVaultSyncConfig {
    pub fn into_public(self, has_webdav_password: bool) -> VaultSyncConfig {
        VaultSyncConfig {
            backend: self.backend,
            folder_path: self.folder_path,
            git_repo_path: self.git_repo_path,
            git_branch: self.git_branch,
            webdav_url: self.webdav_url,
            webdav_username: self.webdav_username,
            has_webdav_password,
            include_credentials: self.include_credentials,
            last_sync_at: self.last_sync_at,
            last_sync_status: self.last_sync_status.unwrap_or_default(),
            last_device_id: self.last_device_id.unwrap_or_default(),
        }
    }
}

pub fn ensure_device_id(store: &Store) -> Result<String, String> {
    if let Some(existing) = store.setting_get(VAULT_SYNC_DEVICE_ID_KEY)? {
        let trimmed = existing.trim();
        if !trimmed.is_empty() && trimmed.len() <= 128 && !trimmed.chars().any(char::is_control) {
            return Ok(trimmed.to_string());
        }
    }
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| format!("无法生成设备 ID：{e}"))?;
    let mut hex = String::with_capacity(16);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    let id = format!("conch-{hex}");
    store.setting_set(VAULT_SYNC_DEVICE_ID_KEY, &id)?;
    Ok(id)
}

pub(crate) fn load_stored_config(store: &Store) -> Result<StoredVaultSyncConfig, String> {
    match store.setting_get(VAULT_SYNC_CONFIG_KEY)? {
        Some(raw) => serde_json::from_str(&raw)
            .map_err(|e| format!("读取同步配置失败：{e}")),
        None => Ok(StoredVaultSyncConfig::default()),
    }
}

pub(crate) fn save_stored_config(
    store: &Store,
    cfg: &StoredVaultSyncConfig,
) -> Result<(), String> {
    let raw = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
    store.setting_set(VAULT_SYNC_CONFIG_KEY, &raw)
}

fn validate_path_field(raw: &str, label: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.is_empty() || clean.len() > 4096 || clean.chars().any(char::is_control) {
        return Err(format!("{label}不能为空且不得包含控制字符。"));
    }
    Ok(clean.to_string())
}

fn validate_git_branch(raw: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.is_empty() {
        return Ok(String::new());
    }
    if clean.len() > 128
        || clean.starts_with('-')
        || clean.contains("..")
        || clean
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
    {
        return Err("Git 分支名格式无效。".into());
    }
    Ok(clean.to_string())
}

fn is_forbidden_ipv4(v4: Ipv4Addr) -> bool {
    let oct = v4.octets();
    v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_multicast()
        || v4.is_broadcast()
        || oct == [100, 100, 100, 200]
}

fn is_forbidden_ipv6(v6: Ipv6Addr) -> bool {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_forbidden_ipv4(mapped);
    }
    let seg0 = v6.segments()[0];
    let is_link_local = (seg0 & 0xffc0) == 0xfe80;
    v6.is_unspecified() || is_link_local || v6.is_multicast()
}

fn is_forbidden_metadata_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => is_forbidden_ipv6(v6),
    }
}

pub fn is_loopback_host(url: &reqwest::Url) -> bool {
    url.host_str()
        .map(str::to_ascii_lowercase)
        .is_some_and(|h| matches!(h.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1"))
}

/// Validate WebDAV endpoint URL and resolve the target `.conchvault` resource URL.
///
/// Security policy:
/// - Allows `https://` for remote hosts; `http://` is strictly limited to loopback (`127.0.0.1`, `localhost`, `[::1]`).
/// - Rejects embedded URL credentials and fragments.
/// - Blocks cloud metadata SSRF hostnames and link-local/unspecified/metadata IP addresses.
pub fn validate_webdav_url(raw: &str) -> Result<reqwest::Url, String> {
    let clean = raw.trim();
    if clean.is_empty() || clean.len() > 2048 || clean.chars().any(char::is_control) {
        return Err("WebDAV 地址无效。".into());
    }
    let mut parsed =
        reqwest::Url::parse(clean).map_err(|_| "WebDAV URL 格式无效。".to_string())?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
        return Err("WebDAV URL 不允许包含嵌入式账号密码或片段（请使用单独的用户名与系统钥匙串密码）。".into());
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "WebDAV URL 缺少有效主机名。".to_string())?;
    let lower_host = host.trim_end_matches('.').to_ascii_lowercase();
    if matches!(
        lower_host.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "metadata.azure.com"
    ) || lower_host.ends_with(".metadata.google.internal")
        || lower_host.starts_with("169.254.")
    {
        return Err("WebDAV 地址拒绝访问云元数据端点（SSRF 防护）。".into());
    }
    if let Ok(ip) = host.trim_matches(&['[', ']'][..]).parse::<IpAddr>() {
        if is_forbidden_metadata_ip(ip) {
            return Err("WebDAV 地址拒绝访问链路本地或云元数据 IP（SSRF 防护）。".into());
        }
    }
    match parsed.scheme() {
        "https" => {}
        "http" if is_loopback_host(&parsed) => {}
        "http" => {
            return Err(
                "远程 WebDAV 必须使用 HTTPS（仅本机回环地址 127.0.0.1 / localhost / [::1] 允许 HTTP）。"
                    .into(),
            );
        }
        _ => return Err("WebDAV URL 仅支持 https://（或本机回环 http://）。".into()),
    }
    if parsed.path().is_empty() || parsed.path().ends_with('/') {
        let base_path = parsed.path().trim_end_matches('/');
        let target_path = format!("{base_path}/{VAULT_FILENAME}");
        parsed.set_path(&target_path);
    }
    Ok(parsed)
}

pub(crate) fn validate_config_input(
    input: &VaultSyncConfigInput,
    existing: &StoredVaultSyncConfig,
) -> Result<StoredVaultSyncConfig, String> {
    let backend = input.backend.trim().to_ascii_lowercase();
    if !matches!(backend.as_str(), "none" | "folder" | "git" | "webdav") {
        return Err(format!(
            "不支持的同步后端「{}」（仅支持 none / folder / git / webdav）。",
            input.backend
        ));
    }
    let folder_path = if backend == "folder" {
        validate_path_field(&input.folder_path, "同步文件夹路径")?
    } else {
        input.folder_path.trim().to_string()
    };
    let git_repo_path = if backend == "git" {
        validate_path_field(&input.git_repo_path, "Git 仓库路径")?
    } else {
        input.git_repo_path.trim().to_string()
    };
    let git_branch = validate_git_branch(&input.git_branch)?;
    let webdav_url = if backend == "webdav" || !input.webdav_url.trim().is_empty() {
        validate_webdav_url(&input.webdav_url)?;
        input.webdav_url.trim().to_string()
    } else {
        String::new()
    };
    let webdav_username = input.webdav_username.trim().to_string();
    if webdav_username.len() > 256 || webdav_username.chars().any(char::is_control) {
        return Err("WebDAV 用户名无效。".into());
    }
    Ok(StoredVaultSyncConfig {
        backend,
        folder_path,
        git_repo_path,
        git_branch,
        webdav_url,
        webdav_username,
        include_credentials: input.include_credentials,
        last_sync_at: existing.last_sync_at,
        last_sync_status: existing.last_sync_status.clone(),
        last_device_id: existing.last_device_id.clone(),
    })
}

/// Atomic temp+sync+rename write of a vault file (`0o600` on Unix).
pub fn atomic_write_vault(target: &Path, vault_json: &str) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "目标保险库路径缺少父目录。".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("无法创建同步目录：{e}"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(
        ".{VAULT_FILENAME}.tmp.{}.{stamp}",
        std::process::id()
    ));
    let write_res = (|| -> Result<(), String> {
        let mut file =
            std::fs::File::create(&tmp).map_err(|e| format!("无法创建临时保险库文件：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        file.write_all(vault_json.as_bytes())
            .map_err(|e| format!("写入保险库文件失败：{e}"))?;
        file.sync_all()
            .map_err(|e| format!("刷新保险库文件到磁盘失败：{e}"))?;
        drop(file);
        std::fs::rename(&tmp, target).map_err(|e| format!("原子替换保险库文件失败：{e}"))?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_res
}

pub fn read_vault_file(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("无法读取保险库文件「{}」：{e}", path.display()))?;
    if !meta.is_file() {
        return Err("目标路径不是普通文件。".into());
    }
    if meta.len() > MAX_VAULT_BYTES as u64 {
        return Err("保险库文件超过 16 MiB 大小限制，已拒绝读取。".into());
    }
    std::fs::read_to_string(path).map_err(|e| format!("读取保险库文件内容失败：{e}"))
}

pub fn folder_push(folder_path: &Path, vault_json: &str) -> Result<PathBuf, String> {
    if folder_path.exists() && !folder_path.is_dir() {
        return Err("同步文件夹路径不是有效目录。".into());
    }
    std::fs::create_dir_all(folder_path).map_err(|e| format!("无法访问同步文件夹：{e}"))?;
    let target = folder_path.join(VAULT_FILENAME);
    atomic_write_vault(&target, vault_json)?;
    Ok(target)
}

pub fn folder_pull(folder_path: &Path) -> Result<String, String> {
    if !folder_path.is_dir() {
        return Err("同步文件夹不存在或不是目录。".into());
    }
    read_vault_file(&folder_path.join(VAULT_FILENAME))
}

fn git_cmd(repo_path: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn ensure_git_worktree(repo_path: &Path) -> Result<(), String> {
    if !repo_path.is_dir() {
        return Err("Git 仓库目录不存在。".into());
    }
    let out = git_cmd(repo_path)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .map_err(|e| format!("无法执行 git（请确认已安装 git）：{e}"))?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "true" {
        return Err("所选目录不是有效的 Git 工作区。".into());
    }
    Ok(())
}

fn first_git_remote(repo_path: &Path) -> Result<Option<String>, String> {
    let out = git_cmd(repo_path)
        .arg("remote")
        .output()
        .map_err(|e| format!("检查 Git 远程仓库失败：{e}"))?;
    if !out.status.success() {
        return Ok(None);
    }
    let remote = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned);
    Ok(remote)
}

pub fn git_push(repo_path: &Path, branch: &str, vault_json: &str) -> Result<String, String> {
    ensure_git_worktree(repo_path)?;
    let branch = validate_git_branch(branch)?;
    let target = repo_path.join(VAULT_FILENAME);
    atomic_write_vault(&target, vault_json)?;

    let add = git_cmd(repo_path)
        .args(["add", "--", VAULT_FILENAME])
        .output()
        .map_err(|e| format!("git add 失败：{e}"))?;
    if !add.status.success() {
        return Err(format!(
            "git add 失败：{}",
            String::from_utf8_lossy(&add.stderr).trim()
        ));
    }

    let diff = git_cmd(repo_path)
        .args(["diff", "--cached", "--quiet", "--", VAULT_FILENAME])
        .status()
        .map_err(|e| format!("检查 Git 暂存变更失败：{e}"))?;

    let mut committed = false;
    if !diff.success() {
        let commit = git_cmd(repo_path)
            .args([
                "commit",
                "-m",
                "chore(conch): sync encrypted vault",
                "--",
                VAULT_FILENAME,
            ])
            .output()
            .map_err(|e| format!("git commit 失败：{e}"))?;
        if !commit.status.success() {
            return Err(format!(
                "git commit 失败：{}",
                String::from_utf8_lossy(&commit.stderr).trim()
            ));
        }
        committed = true;
    }

    if let Some(remote) = first_git_remote(repo_path)? {
        let mut push_cmd = git_cmd(repo_path);
        push_cmd.arg("push");
        if !branch.is_empty() {
            push_cmd.args([remote.as_str(), &format!("HEAD:{branch}")]);
        }
        let push = push_cmd
            .output()
            .map_err(|e| format!("git push 失败：{e}"))?;
        if !push.status.success() {
            return Err(format!(
                "git push 失败：{}",
                String::from_utf8_lossy(&push.stderr).trim()
            ));
        }
        Ok(if committed {
            "已提交并推送加密保险库到 Git 远程仓库。".into()
        } else {
            "加密保险库已是最新并已同步至 Git 远程仓库。".into()
        })
    } else {
        Ok(if committed {
            "已写入并提交加密保险库到本地 Git 仓库（未配置远端）。".into()
        } else {
            "本地 Git 仓库中的加密保险库已是最新。".into()
        })
    }
}

pub fn git_pull(repo_path: &Path, branch: &str) -> Result<String, String> {
    ensure_git_worktree(repo_path)?;
    let branch = validate_git_branch(branch)?;
    if let Some(remote) = first_git_remote(repo_path)? {
        let mut pull_cmd = git_cmd(repo_path);
        pull_cmd.args(["pull", "--rebase", "--autostash"]);
        if !branch.is_empty() {
            pull_cmd.args([remote.as_str(), branch.as_str()]);
        }
        let pull = pull_cmd
            .output()
            .map_err(|e| format!("git pull 失败：{e}"))?;
        if !pull.status.success() {
            return Err(format!(
                "git pull 失败：{}",
                String::from_utf8_lossy(&pull.stderr).trim()
            ));
        }
    }
    read_vault_file(&repo_path.join(VAULT_FILENAME))
}

async fn build_webdav_client(url: &reqwest::Url) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30));
    let builder = if is_loopback_host(url) {
        let mut b = builder.no_proxy();
        for cert in crate::enterprise::load_custom_ca_reqwest_certs(
            &crate::enterprise::runtime_config().custom_ca_paths,
        ) {
            b = b.add_root_certificate(cert);
        }
        b
    } else {
        crate::enterprise::apply_to_reqwest_builder(builder, url.as_str(), None).await?
    };
    builder
        .build()
        .map_err(|e| format!("初始化 WebDAV 客户端失败：{e}"))
}

pub fn resolve_webdav_record_url(base_url_str: &str, record_name: &str) -> Result<reqwest::Url, String> {
    let clean_name = record_name.trim().trim_start_matches('/');
    if clean_name.is_empty()
        || clean_name.contains('/')
        || clean_name.contains('\\')
        || clean_name.contains("..")
        || clean_name.chars().any(char::is_control)
    {
        return Err("无效的 WebDAV 快照文件名。".into());
    }
    let mut url = validate_webdav_url(base_url_str)?;
    let parent = url
        .path()
        .rsplit_once('/')
        .map(|(p, _)| p.to_string())
        .unwrap_or_default();
    url.set_path(&format!("{parent}/{clean_name}"));
    Ok(url)
}

pub async fn webdav_delete_record(
    base_url_str: &str,
    record_name: &str,
    username: &str,
    password: Option<&str>,
) -> Result<(), String> {
    let url = resolve_webdav_record_url(base_url_str, record_name)?;
    let client = build_webdav_client(&url).await?;
    let mut req = client.delete(url);
    if !username.trim().is_empty() || password.is_some() {
        req = req.basic_auth(username.trim(), password);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("删除 WebDAV 快照失败：{e}"))?;
    if resp.status().is_redirection() {
        return Err("WebDAV 响应包含重定向，已出于安全策略拒绝跟随。".into());
    }
    if !resp.status().is_success() && resp.status().as_u16() != 404 {
        return Err(format!("删除 WebDAV 快照失败（HTTP {}）。", resp.status().as_u16()));
    }
    Ok(())
}

pub async fn webdav_push(
    url_str: &str,
    username: &str,
    password: Option<&str>,
    vault_json: &str,
) -> Result<(), String> {
    let url = validate_webdav_url(url_str)?;
    let client = build_webdav_client(&url).await?;
    let mut req = client
        .put(url)
        .header("Content-Type", "application/json; charset=utf-8")
        .body(vault_json.to_string());
    if !username.trim().is_empty() || password.is_some() {
        req = req.basic_auth(username.trim(), password);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("WebDAV 上传失败：{e}"))?;
    if resp.status().is_redirection() {
        return Err("WebDAV 响应包含重定向，已出于安全策略拒绝跟随。".into());
    }
    if !resp.status().is_success() {
        return Err(format!("WebDAV 上传被拒绝（HTTP {}）。", resp.status().as_u16()));
    }
    Ok(())
}

pub async fn webdav_pull(
    url_str: &str,
    username: &str,
    password: Option<&str>,
) -> Result<String, String> {
    let url = validate_webdav_url(url_str)?;
    let client = build_webdav_client(&url).await?;
    let mut req = client.get(url);
    if !username.trim().is_empty() || password.is_some() {
        req = req.basic_auth(username.trim(), password);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("WebDAV 下载失败：{e}"))?;
    if resp.status().is_redirection() {
        return Err("WebDAV 响应包含重定向，已出于安全策略拒绝跟随。".into());
    }
    if !resp.status().is_success() {
        return Err(format!("WebDAV 下载失败（HTTP {}）。", resp.status().as_u16()));
    }
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_VAULT_BYTES as u64)
    {
        return Err("远端 WebDAV 保险库超过 16 MiB 大小限制。".into());
    }
    let mut bytes = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("读取 WebDAV 响应失败：{e}"))?;
        if bytes.len() + chunk.len() > MAX_VAULT_BYTES {
            return Err("远端 WebDAV 保险库超过 16 MiB 大小限制。".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| "远端 WebDAV 保险库不是有效的 UTF-8 JSON。".into())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebdavRecordSummary {
    pub name: String,
    pub href: String,
    pub size_bytes: Option<u64>,
    pub last_modified: Option<String>,
}

pub async fn webdav_test_connection(
    url_str: &str,
    username: &str,
    password: Option<&str>,
) -> Result<String, String> {
    let url = validate_webdav_url(url_str)?;
    let client = build_webdav_client(&url).await?;
    let dir_url = {
        let mut u = url.clone();
        if let Some((parent, _)) = u.path().rsplit_once('/') {
            u.set_path(&format!("{parent}/"));
        }
        u
    };
    let mut req = client.request(reqwest::Method::OPTIONS, dir_url.clone());
    if !username.trim().is_empty() || password.is_some() {
        req = req.basic_auth(username.trim(), password);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("WebDAV 连接测试失败：{e}"))?;
    if resp.status().is_redirection() {
        return Err("WebDAV 响应包含重定向，请检查精确地址。".into());
    }
    if resp.status().as_u16() == 401 || resp.status().as_u16() == 403 {
        return Err(format!("WebDAV 认证失败（HTTP {}），请检查用户名与密码。", resp.status().as_u16()));
    }
    if !resp.status().is_success() {
        return Err(format!("WebDAV 服务器返回异常状态（HTTP {}）。", resp.status().as_u16()));
    }
    let dav_hdr = resp
        .headers()
        .get("dav")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("HTTP");
    Ok(format!("WebDAV 连接成功（HTTP {}, DAV: {dav_hdr}）", resp.status().as_u16()))
}

pub async fn webdav_list_records(
    url_str: &str,
    username: &str,
    password: Option<&str>,
) -> Result<Vec<WebdavRecordSummary>, String> {
    let url = validate_webdav_url(url_str)?;
    let client = build_webdav_client(&url).await?;
    let dir_url = {
        let mut u = url.clone();
        if let Some((parent, _)) = u.path().rsplit_once('/') {
            u.set_path(&format!("{parent}/"));
        }
        u
    };
    let method = reqwest::Method::from_bytes(b"PROPFIND").map_err(|e| e.to_string())?;
    let mut req = client
        .request(method, dir_url)
        .header("Depth", "1")
        .header("Content-Type", "application/xml; charset=utf-8")
        .body(r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:getcontentlength/><d:getlastmodified/></d:prop></d:propfind>"#);
    if !username.trim().is_empty() || password.is_some() {
        req = req.basic_auth(username.trim(), password);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("列举 WebDAV 远端快照失败：{e}"))?;
    if !resp.status().is_success() && resp.status().as_u16() != 207 {
        return Err(format!("WebDAV PROPFIND 失败（HTTP {}）。", resp.status().as_u16()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取 WebDAV 列表响应失败：{e}"))?;
    Ok(parse_webdav_propfind_xml(&body))
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let lower = block.to_ascii_lowercase();
    let open_pat = format!("{tag}>");
    let start_idx = lower.find(&open_pat)? + open_pat.len();
    let after = &block[start_idx..];
    let end_idx = after.find('<')?;
    let val = after[..end_idx].trim();
    if val.is_empty() { None } else { Some(val.to_string()) }
}

pub fn parse_webdav_propfind_xml(xml: &str) -> Vec<WebdavRecordSummary> {
    let mut out = Vec::new();
    for chunk in xml.split("<d:response").chain(xml.split("<D:response")).chain(xml.split("<response")) {
        let Some(href) = extract_xml_tag(chunk, "href") else { continue; };
        let clean = href.trim_end_matches('/');
        let name = clean.rsplit('/').next().unwrap_or(clean).to_string();
        if !name.ends_with(".conchvault") && !name.ends_with(".json") {
            continue;
        }
        if out.iter().any(|r: &WebdavRecordSummary| r.href == href) {
            continue;
        }
        let size_bytes = extract_xml_tag(chunk, "getcontentlength").and_then(|s| s.parse::<u64>().ok());
        let last_modified = extract_xml_tag(chunk, "getlastmodified");
        out.push(WebdavRecordSummary {
            name,
            href,
            size_bytes,
            last_modified,
        });
    }
    out
}
