//! Helm repository management, default chart values inspection, and server-side
//! dry-run manifest diff previews (supporting both `repo/chart` and `oci://` charts).

use super::{
    aks, context_name,
    helm::{chart_ref, valid_chart_version},
    label, run_cli, run_cli_input, text, Scope,
};
use crate::redact::redact_sensitive;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use tauri::State;

const MAX_VALUES_BYTES: usize = 512 * 1024;
const MAX_DIFF_CHARS: usize = 256 * 1024;
const MAX_LCS_LINES: usize = 2500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HelmRepo {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HelmDiffPreview {
    pub diff: String,
    pub added: usize,
    pub removed: usize,
    pub changed_resources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HelmChartVersion {
    pub name: String,
    pub chart_version: String,
    pub app_version: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HelmChartDetail {
    pub chart_ref: String,
    pub version: String,
    pub app_version: String,
    pub description: String,
    pub readme: String,
    pub default_values: String,
    pub versions: Vec<HelmChartVersion>,
}

pub fn parse_helm_search_versions(raw_json: &str, exact_chart: &str) -> Vec<HelmChartVersion> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw_json) else {
        return Vec::new();
    };
    let needle = exact_chart.trim();
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in items {
        let name = text(&item["name"]).trim().to_string();
        if !needle.is_empty() && !name.eq_ignore_ascii_case(needle) {
            continue;
        }
        let chart_version = text(&item["version"]).trim().to_string();
        if chart_version.is_empty() || !seen.insert(chart_version.clone()) {
            continue;
        }
        out.push(HelmChartVersion {
            name,
            chart_version,
            app_version: text(&item["app_version"]).trim().to_string(),
            description: text(&item["description"]).trim().to_string(),
        });
        if out.len() >= 40 {
            break;
        }
    }
    out
}

pub fn validate_repo_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed.as_bytes()[0].is_ascii_alphanumeric()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err("Helm 仓库名称无效（仅允许字母、数字、-、_、.，且以字母或数字开头）。".into());
    }
    Ok(trimmed.to_owned())
}

pub fn validate_repo_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.len() > 1024
        || trimmed.starts_with('-')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control() || ";|&$`'\"<>(){}\\".contains(c))
    {
        return Err("Helm 仓库地址包含非法字符或过长。".into());
    }
    if let Some(rest) = trimmed.strip_prefix("oci://") {
        let host = rest.split('/').next().unwrap_or("");
        if host.is_empty()
            || host.contains("..")
            || !host.as_bytes()[0].is_ascii_alphanumeric()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
        {
            return Err("OCI 仓库地址无效。".into());
        }
        let valid_rest = rest
            .split('/')
            .skip(1)
            .all(|seg| !seg.is_empty() && seg != "." && seg != ".." && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)));
        if !valid_rest {
            return Err("OCI 仓库路径包含非法字符。".into());
        }
        return Ok(trimmed.to_owned());
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| "请输入有效的 https:// 或 oci:// Helm 仓库地址。".to_string())?;
    let scheme = parsed.scheme();
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let allowed = scheme == "https"
        || (scheme == "http" && matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]"));
    if !allowed || host.is_empty() {
        return Err("仅支持 https://、http://localhost 或 oci:// Helm 仓库地址。".into());
    }
    Ok(trimmed.to_owned())
}

#[tauri::command]
pub async fn helm_repo_list() -> Result<Vec<HelmRepo>, String> {
    let bytes = match run_cli("helm", &["repo", "list", "--output", "json"], 2 * 1024 * 1024, 15, None).await {
        Ok(bytes) => bytes,
        Err(err) if err.to_ascii_lowercase().contains("no repositories to show") => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Vec::new());
    }
    let mut repos: Vec<HelmRepo> =
        serde_json::from_slice(&bytes).map_err(|_| "Helm 仓库列表 JSON 解析失败。".to_string())?;
    repos.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(repos)
}

#[tauri::command]
pub async fn helm_repo_add(name: String, url: String) -> Result<String, String> {
    if crate::enterprise::runtime_config().air_gapped {
        return Err("已开启离线（Air-Gapped）模式，已拦截外部 Helm 仓库添加请求。".into());
    }
    let name = validate_repo_name(&name)?;
    let url = validate_repo_url(&url)?;
    let bytes = run_cli("helm", &["repo", "add", &name, &url], 512 * 1024, 30, None).await?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

#[tauri::command]
pub async fn helm_repo_update() -> Result<String, String> {
    if crate::enterprise::runtime_config().air_gapped {
        return Err("已开启离线（Air-Gapped）模式，已拦截外部 Helm 仓库更新请求。".into());
    }
    let bytes = run_cli("helm", &["repo", "update"], 512 * 1024, 45, None).await?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

#[tauri::command]
pub async fn helm_repo_remove(name: String) -> Result<String, String> {
    let name = validate_repo_name(&name)?;
    let bytes = run_cli("helm", &["repo", "remove", &name], 512 * 1024, 15, None).await?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

#[tauri::command]
pub async fn helm_chart_values(chart: String, version: Option<String>) -> Result<String, String> {
    let chart = chart.trim();
    if !chart_ref(chart) {
        return Err("请输入有效的 repo/chart 或 oci:// Chart 引用。".into());
    }
    let ver = version.as_deref().map(str::trim).filter(|v| !v.is_empty());
    if let Some(v) = ver {
        if !valid_chart_version(v) {
            return Err("请输入有效的 Chart 版本号。".into());
        }
    }
    let mut args = vec!["show", "values", chart];
    if let Some(v) = ver {
        args.extend(["--version", v]);
    }
    let bytes = run_cli("helm", &args, 1024 * 1024, 30, None).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[tauri::command]
pub async fn helm_chart_detail(
    chart_ref: String,
    version: Option<String>,
) -> Result<HelmChartDetail, String> {
    let chart = chart_ref.trim();
    if !super::helm::chart_ref(chart) {
        return Err("请输入有效的 Chart 引用（repo/chart 或 oci://...）。".into());
    }
    let ver = version.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(v) = ver {
        if !valid_chart_version(v) {
            return Err("请输入有效的 Chart 版本号。".into());
        }
    }

    let mut readme_args = vec!["show", "readme", chart];
    let mut chart_args = vec!["show", "chart", chart];
    let mut values_args = vec!["show", "values", chart];
    if let Some(v) = ver {
        readme_args.extend(["--version", v]);
        chart_args.extend(["--version", v]);
        values_args.extend(["--version", v]);
    }
    let is_oci = chart.starts_with("oci://");
    let (readme_res, chart_res, values_res, search_res) = tokio::join!(
        run_cli("helm", &readme_args, 512 * 1024, 25, None),
        run_cli("helm", &chart_args, 128 * 1024, 25, None),
        run_cli("helm", &values_args, 512 * 1024, 25, None),
        async {
            if is_oci {
                Ok(Vec::new())
            } else {
                run_cli("helm", &["search", "repo", chart, "--versions", "-o", "json"], 512 * 1024, 20, None).await
            }
        }
    );

    let readme = readme_res
        .ok()
        .map(|b| redact_sensitive(&String::from_utf8_lossy(&b)))
        .unwrap_or_default();
    let default_values = values_res
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let versions = search_res
        .ok()
        .map(|b| parse_helm_search_versions(&String::from_utf8_lossy(&b), chart))
        .unwrap_or_default();

    let mut resolved_ver = ver.unwrap_or("").to_string();
    let mut app_version = String::new();
    let mut description = String::new();
    if let Ok(chart_bytes) = chart_res {
        if let Ok(doc) = serde_saphyr::from_slice::<Value>(&chart_bytes) {
            if resolved_ver.is_empty() {
                resolved_ver = text(&doc["version"]).trim().to_string();
            }
            app_version = text(&doc["appVersion"]).trim().to_string();
            description = text(&doc["description"]).trim().to_string();
        }
    }
    if resolved_ver.is_empty() {
        if let Some(first) = versions.first() {
            resolved_ver = first.chart_version.clone();
            if app_version.is_empty() {
                app_version = first.app_version.clone();
            }
            if description.is_empty() {
                description = first.description.clone();
            }
        }
    }

    Ok(HelmChartDetail {
        chart_ref: chart.to_string(),
        version: resolved_ver,
        app_version,
        description,
        readme,
        default_values,
        versions,
    })
}

pub fn extract_manifest_from_dry_run(output: &str) -> String {
    let normalized = output.replace("\r\n", "\n");
    let rest = if let Some(after) = normalized.strip_prefix("MANIFEST:\n") {
        after
    } else if let Some(idx) = normalized.find("\nMANIFEST:\n") {
        &normalized[idx + "\nMANIFEST:\n".len()..]
    } else {
        return normalized.trim().to_owned();
    };
    let end = ["\nNOTES:\n", "\nHOOKS:\n"]
        .into_iter()
        .filter_map(|marker| rest.find(marker))
        .min()
        .unwrap_or(rest.len());
    rest[..end].trim().to_owned()
}

fn manifest_resource_map(manifest: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(docs) = serde_saphyr::from_slice_multiple::<Value>(manifest.as_bytes()) else {
        return map;
    };
    for doc in docs {
        if doc.is_null() {
            continue;
        }
        let kind = text(&doc["kind"]);
        let name = text(&doc["metadata"]["name"]);
        if kind.is_empty() || name.is_empty() {
            continue;
        }
        let ns = text(&doc["metadata"]["namespace"]);
        let key = if ns.is_empty() {
            format!("{kind}/{name}")
        } else {
            format!("{kind}/{ns}/{name}")
        };
        let serialized = serde_json::to_string(&doc).unwrap_or_default();
        map.insert(key, serialized);
    }
    map
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffOp {
    Equal,
    Delete,
    Insert,
}

fn diff_lines<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(DiffOp, &'a str)> {
    // Bound DP matrix size to avoid quadratic blowup on massive manifests.
    if old.len().saturating_mul(new.len()) > MAX_LCS_LINES * MAX_LCS_LINES {
        let mut ops = Vec::with_capacity(old.len() + new.len());
        let old_set: BTreeSet<&str> = old.iter().copied().collect();
        let new_set: BTreeSet<&str> = new.iter().copied().collect();
        for &line in old {
            if !new_set.contains(line) {
                ops.push((DiffOp::Delete, line));
            }
        }
        for &line in new {
            if !old_set.contains(line) {
                ops.push((DiffOp::Insert, line));
            }
        }
        return ops;
    }

    let n = old.len();
    let m = new.len();
    let width = m + 1;
    let mut dp = vec![0u32; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * width + j] = if old[i] == new[j] {
                dp[(i + 1) * width + (j + 1)] + 1
            } else {
                dp[(i + 1) * width + j].max(dp[i * width + (j + 1)])
            };
        }
    }
    let mut ops = Vec::with_capacity(n + m);
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if old[i] == new[j] {
            ops.push((DiffOp::Equal, old[i]));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * width + j] >= dp[i * width + (j + 1)] {
            ops.push((DiffOp::Delete, old[i]));
            i += 1;
        } else {
            ops.push((DiffOp::Insert, new[j]));
            j += 1;
        }
    }
    while i < n {
        ops.push((DiffOp::Delete, old[i]));
        i += 1;
    }
    while j < m {
        ops.push((DiffOp::Insert, new[j]));
        j += 1;
    }
    ops
}

pub fn compute_manifest_diff(current: &str, proposed: &str) -> HelmDiffPreview {
    let old_lines: Vec<&str> = if current.trim().is_empty() {
        Vec::new()
    } else {
        current.lines().collect()
    };
    let new_lines: Vec<&str> = if proposed.trim().is_empty() {
        Vec::new()
    } else {
        proposed.lines().collect()
    };

    let ops = diff_lines(&old_lines, &new_lines);
    let mut added = 0_usize;
    let mut removed = 0_usize;
    let mut changed_indices = Vec::new();
    for (idx, (op, _)) in ops.iter().enumerate() {
        match op {
            DiffOp::Insert => {
                added += 1;
                changed_indices.push(idx);
            }
            DiffOp::Delete => {
                removed += 1;
                changed_indices.push(idx);
            }
            DiffOp::Equal => {}
        }
    }

    let mut diff_out = String::new();
    if !changed_indices.is_empty() {
        diff_out.push_str("--- current\n+++ proposed\n");
        const CONTEXT: usize = 3;
        let mut hunks: Vec<(usize, usize)> = Vec::new();
        for idx in changed_indices {
            let start = idx.saturating_sub(CONTEXT);
            let end = (idx + CONTEXT + 1).min(ops.len());
            if let Some(last) = hunks.last_mut() {
                if start <= last.1 {
                    last.1 = last.1.max(end);
                    continue;
                }
            }
            hunks.push((start, end));
        }
        for (start, end) in hunks {
            let old_start = ops[..start].iter().filter(|(o, _)| *o != DiffOp::Insert).count() + 1;
            let new_start = ops[..start].iter().filter(|(o, _)| *o != DiffOp::Delete).count() + 1;
            let old_count = ops[start..end].iter().filter(|(o, _)| *o != DiffOp::Insert).count();
            let new_count = ops[start..end].iter().filter(|(o, _)| *o != DiffOp::Delete).count();
            diff_out.push_str(&format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"));
            for (op, line) in &ops[start..end] {
                let prefix = match op {
                    DiffOp::Equal => ' ',
                    DiffOp::Delete => '-',
                    DiffOp::Insert => '+',
                };
                diff_out.push(prefix);
                diff_out.push_str(line);
                diff_out.push('\n');
                if diff_out.len() >= MAX_DIFF_CHARS {
                    diff_out.push_str("\n... (diff truncated)\n");
                    break;
                }
            }
            if diff_out.len() >= MAX_DIFF_CHARS {
                break;
            }
        }
    }

    let cur_map = manifest_resource_map(current);
    let prop_map = manifest_resource_map(proposed);
    let all_keys: BTreeSet<&String> = cur_map.keys().chain(prop_map.keys()).collect();
    let mut changed_resources = Vec::new();
    for key in all_keys {
        match (cur_map.get(key), prop_map.get(key)) {
            (None, Some(_)) => changed_resources.push(format!("+ {key}")),
            (Some(_), None) => changed_resources.push(format!("- {key}")),
            (Some(a), Some(b)) if a != b => changed_resources.push(format!("~ {key}")),
            _ => {}
        }
    }

    HelmDiffPreview {
        diff: redact_sensitive(&diff_out),
        added,
        removed,
        changed_resources,
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn helm_diff_preview(
    scope: Scope,
    release: String,
    chart: String,
    values_yaml: String,
    version: Option<String>,
    profiles: State<'_, aks::Profiles>,
) -> Result<HelmDiffPreview, String> {
    let scope = scope.bind(&profiles)?;
    let chart = chart.trim();
    if !context_name(&scope.context) || !label(&scope.namespace) || !label(&release) {
        return Err("请选择有效的 Helm 发布与命名空间。".into());
    }
    if !chart_ref(chart) {
        return Err("请输入有效的 repo/chart 或 oci:// Chart 引用。".into());
    }
    let ver = version.as_deref().map(str::trim).filter(|v| !v.is_empty());
    if let Some(v) = ver {
        if !valid_chart_version(v) {
            return Err("请输入有效的 Chart 版本号。".into());
        }
    }
    if values_yaml.len() > MAX_VALUES_BYTES {
        return Err("Helm Values 超过 512 KiB。".into());
    }

    let identity = scope.tool_config().await?;
    let snapshot = scope.snapshot_config(identity)?;
    let config = scope.command_config(&snapshot);
    let context_arg = format!("--kube-context={}", scope.context);
    let ns_arg = format!("--namespace={}", scope.namespace);

    // Fetch current release manifest (empty string if this is a fresh install).
    let current_manifest = match run_cli(
        "helm",
        &[&context_arg, &ns_arg, "get", "manifest", &release],
        8 * 1024 * 1024,
        20,
        config,
    )
    .await
    {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(err) if err.to_ascii_lowercase().contains("release: not found") => String::new(),
        Err(err) => return Err(err),
    };

    let mut upgrade_args = vec![
        context_arg.as_str(),
        ns_arg.as_str(),
        "upgrade",
        "--install",
        &release,
        chart,
        "--values",
        "-",
        "--dry-run=server",
        "--render-subchart-notes",
        "--hide-secret",
    ];
    if let Some(v) = ver {
        upgrade_args.extend(["--version", v]);
    }
    let dry_run_bytes = run_cli_input(
        "helm",
        &upgrade_args,
        8 * 1024 * 1024,
        45,
        config,
        Some(values_yaml.as_bytes()),
    )
    .await?;
    scope.verify_tool_config(identity)?;

    let proposed_manifest = extract_manifest_from_dry_run(&String::from_utf8_lossy(&dry_run_bytes));
    Ok(compute_manifest_diff(&current_manifest, &proposed_manifest))
}
