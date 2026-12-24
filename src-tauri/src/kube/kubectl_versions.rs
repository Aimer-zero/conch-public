//! Per-cluster `kubectl` multi-version manager.
//!
//! - Detects system `kubectl` version and checks Kubernetes official ±1 minor skew policy.
//! - Downloads official `kubectl` binaries from `https://dl.k8s.io/release/v<X.Y.Z>/...`
//!   with mandatory SHA-256 verification against `.sha256` before installing into
//!   `~/.conch/bin/kubectl/v<X.Y.Z>/kubectl[.exe]`.
//! - Resolves the best matching cached `kubectl` binary for the active cluster's `serverVersion`.

use crate::ai_tools::conch_home_dir;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{OnceLock, RwLock},
    time::Duration,
};
use tokio::process::Command;

const MAX_BINARY_BYTES: usize = 160 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

static ACTIVE_KUBECTL_BIN: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

fn active_bin_lock() -> &'static RwLock<Option<PathBuf>> {
    ACTIVE_KUBECTL_BIN.get_or_init(|| RwLock::new(None))
}

/// Returns the active managed `kubectl` binary path if one is bound and exists on disk.
pub(crate) fn current_managed_kubectl() -> Option<PathBuf> {
    let guard = active_bin_lock().read().ok()?;
    guard.as_ref().filter(|p| p.is_file()).cloned()
}

pub(crate) fn set_active_managed_kubectl(path: Option<PathBuf>) {
    if let Ok(mut guard) = active_bin_lock().write() {
        *guard = path;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CachedKubectlVersion {
    pub version: String,
    pub path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KubectlVersionsStatus {
    pub system_version: Option<String>,
    pub system_path: String,
    pub server_version: Option<String>,
    pub active_version: Option<String>,
    pub active_path: String,
    pub active_source: String, // "managed" | "system" | "missing"
    pub skew_status: String,   // "ok" | "warn" | "unknown"
    pub recommended_download: Option<String>,
    pub cache_dir: String,
    pub cached_versions: Vec<CachedKubectlVersion>,
}

/// Parses Kubernetes versions like `v1.31.2-eks-49a6c0`, `v1.29.4+k3s1`, `1.30.0`.
pub fn parse_kube_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    let patch: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    if major == 0 || major > 9 || minor > 999 || patch > 999 {
        return None;
    }
    Some((major, minor, patch))
}

/// Validates and normalizes an exact version string into `v<major>.<minor>.<patch>`.
pub fn normalize_exact_version(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.len() != 3 || !parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
        return Err(format!("无效的 kubectl 版本号：{raw}（格式应为 v1.31.2）"));
    }
    let major: u32 = parts[0].parse().map_err(|_| format!("无效版本号：{raw}"))?;
    let minor: u32 = parts[1].parse().map_err(|_| format!("无效版本号：{raw}"))?;
    let patch: u32 = parts[2].parse().map_err(|_| format!("无效版本号：{raw}"))?;
    if major != 1 || !(18..=99).contains(&minor) {
        return Err(format!("不支持的 Kubernetes 主次版本：v{major}.{minor}.{patch}"));
    }
    Ok(format!("v{major}.{minor}.{patch}"))
}

/// Evaluates Kubernetes official ±1 minor version skew policy.
pub fn evaluate_version_skew(client_ver: Option<&str>, server_ver: Option<&str>) -> &'static str {
    let (Some(c), Some(s)) = (
        client_ver.and_then(parse_kube_semver),
        server_ver.and_then(parse_kube_semver),
    ) else {
        return "unknown";
    };
    if c.0 != s.0 || c.1.abs_diff(s.1) > 1 {
        "warn"
    } else {
        "ok"
    }
}

pub fn kubectl_cache_dir() -> PathBuf {
    conch_home_dir().join("bin").join("kubectl")
}

fn kubectl_binary_name() -> &'static str {
    if cfg!(windows) {
        "kubectl.exe"
    } else {
        "kubectl"
    }
}

pub fn platform_download_urls(version: &str, os: &str, arch: &str) -> Result<(String, String), String> {
    let ver = normalize_exact_version(version)?;
    let bin = if os == "windows" { "kubectl.exe" } else { "kubectl" };
    let base = format!("https://dl.k8s.io/release/{ver}/bin/{os}/{arch}/{bin}");
    Ok((base.clone(), format!("{base}.sha256")))
}

fn current_platform_pair() -> (&'static str, &'static str) {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "amd64"
    };
    (os, arch)
}

pub fn list_cached_versions_in(root: &Path) -> Vec<CachedKubectlVersion> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let bin_name = kubectl_binary_name();
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(name) = dir.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if normalize_exact_version(name).is_err() {
            continue;
        }
        let bin = dir.join(bin_name);
        if let Ok(meta) = fs::metadata(&bin) {
            if meta.is_file() {
                out.push(CachedKubectlVersion {
                    version: name.to_string(),
                    path: bin.to_string_lossy().to_string(),
                    size_bytes: meta.len(),
                });
            }
        }
    }
    out.sort_by(|a, b| {
        parse_kube_semver(&b.version).cmp(&parse_kube_semver(&a.version))
    });
    out
}

pub fn select_best_cached<'a>(
    cached: &'a [CachedKubectlVersion],
    server_version: Option<&str>,
) -> Option<&'a CachedKubectlVersion> {
    let target = server_version.and_then(parse_kube_semver)?;
    // Prefer exact major.minor match (newest patch), then ±1 minor match.
    if let Some(exact) = cached
        .iter()
        .find(|c| parse_kube_semver(&c.version).is_some_and(|v| v.0 == target.0 && v.1 == target.1))
    {
        return Some(exact);
    }
    cached.iter().find(|c| {
        parse_kube_semver(&c.version)
            .is_some_and(|v| v.0 == target.0 && v.1.abs_diff(target.1) <= 1)
    })
}

pub fn verify_sha256_hex(bytes: &[u8], expected_hex: &str) -> bool {
    let clean = expected_hex.split_whitespace().next().unwrap_or("").trim();
    if clean.len() != 64 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let digest = Sha256::digest(bytes);
    let actual: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    actual.eq_ignore_ascii_case(clean)
}

async fn detect_system_kubectl_version() -> Option<String> {
    let mut cmd = Command::new("kubectl");
    cmd.args(["version", "--client", "-o", "json"]);
    #[cfg(target_os = "macos")]
    if let Ok(path) = super::cli::cli_path() {
        cmd.env("PATH", path);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let out = tokio::time::timeout(Duration::from_secs(5), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    val.pointer("/clientVersion/gitVersion")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
}

pub fn recommended_version_from_server(server_version: Option<&str>) -> Option<String> {
    let (maj, min, patch) = server_version.and_then(parse_kube_semver)?;
    Some(format!("v{maj}.{min}.{patch}"))
}

#[tauri::command]
pub async fn kube_kubectl_versions_status(
    server_version: Option<String>,
) -> Result<KubectlVersionsStatus, String> {
    let cache_dir = kubectl_cache_dir();
    let cached = list_cached_versions_in(&cache_dir);
    let system_version = detect_system_kubectl_version().await;
    let clean_server = server_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let matched_cached = select_best_cached(&cached, clean_server);
    let (active_version, active_path, active_source) = if let Some(c) = matched_cached {
        set_active_managed_kubectl(Some(PathBuf::from(&c.path)));
        (Some(c.version.clone()), c.path.clone(), "managed".into())
    } else if let Some(ref sys_v) = system_version {
        set_active_managed_kubectl(None);
        (Some(sys_v.clone()), "kubectl".into(), "system".into())
    } else if let Some(first) = cached.first() {
        set_active_managed_kubectl(Some(PathBuf::from(&first.path)));
        (
            Some(first.version.clone()),
            first.path.clone(),
            "managed".into(),
        )
    } else {
        set_active_managed_kubectl(None);
        (None, String::new(), "missing".into())
    };

    let skew_status = evaluate_version_skew(active_version.as_deref(), clean_server).to_string();
    let recommended_download =
        if skew_status == "warn" || active_source == "missing" || matched_cached.is_none() {
            recommended_version_from_server(clean_server)
        } else {
            None
        };

    Ok(KubectlVersionsStatus {
        system_version,
        system_path: "kubectl".into(),
        server_version: clean_server.map(ToOwned::to_owned),
        active_version,
        active_path,
        active_source,
        skew_status,
        recommended_download,
        cache_dir: cache_dir.to_string_lossy().to_string(),
        cached_versions: cached,
    })
}

#[tauri::command]
pub async fn kube_kubectl_download_version(
    version: String,
    server_version: Option<String>,
) -> Result<KubectlVersionsStatus, String> {
    let ver = normalize_exact_version(&version)?;
    let (os, arch) = current_platform_pair();
    let (bin_url, sha_url) = platform_download_urls(&ver, os, arch)?;

    let client = reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;

    let (sha_resp, bin_resp) = tokio::try_join!(
        async {
            let r = client
                .get(&sha_url)
                .send()
                .await
                .map_err(|e| format!("下载 kubectl SHA-256 校验和失败：{e}"))?;
            if !r.status().is_success() {
                return Err(format!(
                    "dl.k8s.io 返回状态 {}（版本 {ver} 可能不存在）",
                    r.status()
                ));
            }
            r.text()
                .await
                .map_err(|e| format!("读取 SHA-256 失败：{e}"))
        },
        async {
            let r = client
                .get(&bin_url)
                .send()
                .await
                .map_err(|e| format!("下载 kubectl 二进制失败：{e}"))?;
            if !r.status().is_success() {
                return Err(format!("下载 kubectl {ver} 失败：HTTP {}", r.status()));
            }
            if r.content_length().is_some_and(|n| n as usize > MAX_BINARY_BYTES) {
                return Err("kubectl 二进制体积超过安全上限".into());
            }
            r.bytes()
                .await
                .map_err(|e| format!("读取 kubectl 二进制流失败：{e}"))
        }
    )?;

    if bin_resp.len() > MAX_BINARY_BYTES {
        return Err("kubectl 二进制体积超过安全上限".into());
    }
    if !verify_sha256_hex(&bin_resp, &sha_resp) {
        return Err(format!(
            "kubectl {ver} SHA-256 完整性校验失败，已中止安装。"
        ));
    }

    let target_dir = kubectl_cache_dir().join(&ver);
    fs::create_dir_all(&target_dir).map_err(|e| format!("创建 kubectl 缓存目录失败：{e}"))?;
    let bin_path = target_dir.join(kubectl_binary_name());
    let tmp_path = target_dir.join(format!(".{}.tmp", kubectl_binary_name()));
    fs::write(&tmp_path, &bin_resp).map_err(|e| format!("写入临时文件失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("设置执行权限失败：{e}"))?;
    }
    fs::rename(&tmp_path, &bin_path).map_err(|e| format!("原子落盘 kubectl 失败：{e}"))?;

    set_active_managed_kubectl(Some(bin_path));
    kube_kubectl_versions_status(server_version.or(Some(ver))).await
}

#[tauri::command]
pub async fn kube_kubectl_delete_version(
    version: String,
    server_version: Option<String>,
) -> Result<KubectlVersionsStatus, String> {
    let ver = normalize_exact_version(&version)?;
    let target_dir = kubectl_cache_dir().join(&ver);
    if target_dir.is_dir() {
        let _ = fs::remove_dir_all(&target_dir);
    }
    kube_kubectl_versions_status(server_version).await
}
