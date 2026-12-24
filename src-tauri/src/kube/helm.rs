use super::{aks, context_name, label, run_cli, run_cli_input, Scope};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    hash::{Hash, Hasher},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use tauri::State;

pub(crate) fn release_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 53 && name.split('.').all(label)
}

async fn helm(
    scope: &Scope,
    release: &str,
    args: &[&str],
    input: Option<&[u8]>,
    seconds: u64,
    approved: Option<u64>,
) -> Result<Vec<u8>, String> {
    if !context_name(&scope.context) || !label(&scope.namespace) || !release_name(release) {
        return Err("请选择有效的 Helm 发布与命名空间。".into());
    }
    let identity = match approved { Some(value) => Some(value), None => scope.tool_config().await? };
    let snapshot = scope.snapshot_config(identity)?;
    let config = scope.command_config(&snapshot);
    let context = format!("--kube-context={}", scope.context);
    let ns = format!("--namespace={}", scope.namespace);
    let mut full = vec![context.as_str(), ns.as_str()];
    full.extend(args);
    let result = run_cli_input(
        "helm",
        &full,
        8 * 1024 * 1024,
        seconds,
        config,
        input,
    )
    .await;
    scope.verify_tool_config(identity)?;
    result
}

fn version_number<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Number {
        Numeric(u64),
        Text(String),
    }
    match Number::deserialize(deserializer)? {
        Number::Numeric(value) => Ok(value),
        Number::Text(value) => value.parse().map_err(serde::de::Error::custom),
    }
}
#[derive(Deserialize, PartialEq, Serialize)]
pub struct Revision {
    #[serde(deserialize_with = "version_number")]
    revision: u64,
    status: String,
    chart: String,
    updated: String,
    description: String,
}
async fn history(scope: &Scope, release: &str, approved: Option<u64>) -> Result<Vec<Revision>, String> {
    let data = helm(
        scope,
        release,
        &["history", release, "--output=json", "--max=256"],
        None,
        20,
        approved,
    )
    .await?;
    let mut rows: Vec<Revision> =
        serde_json::from_slice(&data).map_err(|_| "Helm 修订历史格式错误。")?;
    rows.sort_by_key(|row| std::cmp::Reverse(row.revision));
    Ok(rows)
}
pub(crate) struct ReleaseMetadata {
    pub items: Vec<Value>,
    pub limited: bool,
}

/// Metadata shared with external clients. Helm values, notes and free-form descriptions stay in the desktop.
pub(crate) async fn release_metadata(
    profiles: &aks::Profiles,
    scope: Scope,
    release: Option<&str>,
) -> Result<ReleaseMetadata, String> {
    if scope.connection_id.as_deref().unwrap_or("").is_empty() || !label(&scope.namespace) {
        return Err("请选择已核对的集群连接和命名空间。".into());
    }
    let scope = scope.bind(profiles)?;
    let (rows, limited): (Vec<Value>, bool) = if let Some(release) = release {
        let revisions = history(&scope, release, None).await?;
        let limited = revisions.len() >= 256;
        let rows = revisions.into_iter().map(|r| serde_json::json!({
            "revision": r.revision, "status": r.status, "chart": r.chart, "updated": r.updated,
        })).collect();
        (rows, limited)
    } else {
        use super::resources::{read_helm, Kind};
        let page = read_helm(scope, Kind::HelmReleases).await?;
        let rows = page.items.into_iter().map(|r| {
            let [status, chart, revision] = r.columns;
            serde_json::json!({"name": r.name, "namespace": r.namespace,
                "status": status, "chart": chart, "revision": revision.parse::<u64>().ok()})
        }).collect();
        (rows, page.limited)
    };
    Ok(ReleaseMetadata { items: rows, limited })
}

#[tauri::command]
pub async fn kube_helm_history(
    scope: Scope,
    release: String,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<Revision>, String> {
    history(&scope.bind(&profiles)?, &release, None).await
}
#[tauri::command]
pub async fn kube_helm_values(
    scope: Scope,
    release: String,
    profiles: State<'_, aks::Profiles>,
) -> Result<String, String> {
    let data = helm(
        &scope.bind(&profiles)?,
        &release,
        &["get", "values", &release, "--output=yaml"],
        None,
        20,
        None,
    )
    .await?;
    if data.len() > 512 * 1024 {
        return Err("Helm Values 超过 512 KiB。".into());
    }
    Ok(String::from_utf8_lossy(&data).into())
}

#[tauri::command]
pub async fn kube_helm_revision_values(
    scope: Scope,
    release: String,
    revision: u64,
    profiles: State<'_, aks::Profiles>,
) -> Result<String, String> {
    if revision == 0 {
        return Err("修订版本号必须大于 0。".into());
    }
    let rev = revision.to_string();
    let data = helm(
        &scope.bind(&profiles)?,
        &release,
        &["get", "values", &release, "--revision", &rev, "--output=yaml"],
        None,
        20,
        None,
    )
    .await?;
    if data.len() > 512 * 1024 {
        return Err("Helm Values 超过 512 KiB。".into());
    }
    Ok(String::from_utf8_lossy(&data).into())
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Action {
    Install {
        chart: String,
        version: String,
        values: String,
    },
    Upgrade {
        chart: String,
        version: String,
        values: String,
    },
    Rollback {
        revision: u64,
    },
    Uninstall,
}
enum Change {
    Chart {
        install: bool,
        path: PathBuf,
        _dir: tempfile::TempDir,
        values: String,
    },
    Rollback {
        revision: u64,
    },
    Uninstall {
        rows: Vec<Revision>,
        manifest_fingerprint: u64,
    },
}
struct Plan {
    scope: Scope,
    config_fingerprint: u64,
    release: String,
    expected: u64,
    change: Change,
    expires: Instant,
}
#[derive(Default)]
pub struct Plans {
    next: AtomicU64,
    plan: Mutex<std::collections::HashMap<u64, Plan>>,
}
#[derive(Serialize)]
pub struct Preview {
    id: u64,
    summary: String,
}

fn uninstall_summary(manifest: &[u8]) -> Result<String, String> {
    let documents: Vec<Value> = serde_saphyr::from_slice_multiple(manifest)
        .map_err(|_| "无法解析 Helm 发布清单。")?;
    let mut resources = Vec::new();
    let mut retained = Vec::new();
    for object in documents {
        let kind = super::text(&object["kind"]);
        let name = super::text(&object["metadata"]["name"]);
        if kind.is_empty() || name.is_empty() {
            return Err("发布清单中的资源缺少类型或名称。".into());
        }
        let namespace = super::text(&object["metadata"]["namespace"]);
        let item = if namespace.is_empty() {
            format!("{kind} / {name}")
        } else {
            format!("{kind} / {namespace}/{name}")
        };
        if object["metadata"]["annotations"]["helm.sh/resource-policy"] == "keep" {
            retained.push(item);
        } else {
            resources.push(item);
        }
    }
    Ok(format!(
        "发布清单中待移除的资源（{}）\n{}\n\n保留策略保护的资源（{}）\n{}",
        resources.len(), resources.join("\n"), retained.len(), retained.join("\n"),
    ))
}

fn manifest_fingerprint(manifest: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    manifest.hash(&mut hasher);
    hasher.finish()
}

async fn release_manifest(scope: &Scope, release: &str, fingerprint: u64) -> Result<Vec<u8>, String> {
    helm(scope, release, &["get", "manifest", release], None, 20, Some(fingerprint)).await
}

pub(super) fn chart_ref(value: &str) -> bool {
    if value.is_empty() || value.len() > 256 || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let valid_segment = |part: &str| {
        !part.is_empty()
            && part.len() <= 128
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            && part.as_bytes()[0].is_ascii_alphanumeric()
    };
    if let Some(rest) = value.strip_prefix("oci://") {
        let mut parts = rest.split('/');
        let Some(registry) = parts.next() else {
            return false;
        };
        let valid_registry = !registry.is_empty()
            && registry.len() <= 128
            && !registry.contains("..")
            && registry.as_bytes()[0].is_ascii_alphanumeric()
            && registry
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b));
        if !valid_registry {
            return false;
        }
        let segments: Vec<&str> = parts.collect();
        return !segments.is_empty()
            && segments.len() <= 8
            && segments.into_iter().all(valid_segment);
    }
    value
        .split_once('/')
        .is_some_and(|(repo, name)| valid_segment(repo) && valid_segment(name))
}

pub(super) fn valid_chart_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 80
        && version.as_bytes()[0].is_ascii_digit()
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
}

async fn available(scope: &Scope, release: &str) -> Result<(), String> {
    if release.len() > 53 || !label(release) {
        return Err("请输入最多 53 个字符的 Helm 发布名称。".into());
    }
    let filter = format!("^{release}$");
    let data = helm(
        scope,
        release,
        &["list", "--filter", &filter, "--output=json"],
        None,
        20,
        None,
    )
    .await?;
    if serde_json::from_slice::<Vec<serde_json::Value>>(&data)
        .map_err(|_| "Helm 返回了无效的发布列表。")?
        .is_empty()
    {
        Ok(())
    } else {
        Err("此命名空间已有同名 Helm 发布。".into())
    }
}

async fn prepare(
    scope: Scope,
    release: String,
    expected: u64,
    action: Action,
    plans: &Plans,
) -> Result<Preview, String> {
    let config_fingerprint = scope.preview_config().await?;
    let install = matches!(action, Action::Install { .. });
    let rows = if install {
        available(&scope, &release).await?;
        Vec::new()
    } else {
        history(&scope, &release, Some(config_fingerprint)).await?
    };
    let latest = rows.first();
    if !install
        && !latest.is_some_and(|row| row.revision == expected && !row.status.starts_with("pending"))
    {
        return Err("Helm 发布已变化或正在执行，请刷新历史。".into());
    }
    let (change, summary) = match action {
        Action::Uninstall => {
            if latest.is_some_and(|row| matches!(row.status.as_str(), "uninstalled" | "uninstalling")) {
                return Err("发布已卸载或正在卸载。".into());
            }
            let manifest = release_manifest(&scope, &release, config_fingerprint).await?;
            helm(
                &scope, &release, &["uninstall", &release, "--dry-run", "--keep-history"],
                None, 20, Some(config_fingerprint),
            ).await?;
            let summary = format!("卸载 {}/{} · 修订 {}\n{}\n\n保留发布历史。Helm 可能执行 Chart 的卸载钩子。", scope.namespace, release, expected, uninstall_summary(&manifest)?);
            (Change::Uninstall { rows, manifest_fingerprint: manifest_fingerprint(&manifest) }, summary)
        }
        Action::Rollback { revision } => {
            let previous = rows
                .iter()
                .find(|row| row.revision == revision && revision != expected)
                .ok_or("目标修订不可用。")?;
            (
                Change::Rollback { revision },
                format!(
                    "修订 {} · {} → 修订 {} · {}",
                    expected,
                    latest.expect("rollback history").chart,
                    revision,
                    previous.chart
                ),
            )
        }
        Action::Install {
            chart,
            version,
            values,
        }
        | Action::Upgrade {
            chart,
            version,
            values,
        } => {
            if !chart_ref(&chart)
                || !valid_chart_version(&version)
                || values.len() > 512 * 1024
            {
                return Err(
                    "请输入已配置仓库的 repo/chart 或 oci:// 引用和明确的版本，Values 最多 512 KiB。"
                        .into(),
                );
            }
            let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
            let destination = dir.path().to_str().ok_or("无法读取临时 Chart 目录。")?;
            run_cli(
                "helm",
                &[
                    "pull",
                    &chart,
                    "--version",
                    &version,
                    "--destination",
                    destination,
                ],
                65536,
                45,
                None,
            )
            .await?;
            let mut charts = std::fs::read_dir(dir.path())
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .map(|item| item.path())
                .filter(|path| path.extension().is_some_and(|extension| extension == "tgz"));
            let path = charts.next().ok_or("Helm 未返回 Chart 包。")?;
            if charts.next().is_some() {
                return Err("预览只能使用一个 Chart 包。".into());
            }
            let file = path.to_str().ok_or("无法读取 Chart 路径。")?;
            let mut args = vec![
                if install { "install" } else { "upgrade" },
                &release,
                file,
                "--values",
                "-",
                "--dry-run=server",
                "--hide-secret",
            ];
            if install {
                args.push("--skip-crds");
            } else {
                args.push("--reuse-values");
            }
            helm(&scope, &release, &args, Some(values.as_bytes()), 40, Some(config_fingerprint))
                .await
                .map_err(|_| "Helm 服务端试运行失败，请检查 Chart、Values、命名空间及权限。")?;
            let summary = if let Some(latest) = latest {
                format!(
                    "修订 {} · {} → {chart} {version}。服务端试运行通过。",
                    latest.revision, latest.chart
                )
            } else {
                format!(
                    "在 {} 安装 {release} · {chart} {version}。服务端试运行通过。",
                    scope.namespace
                )
            };
            (
                Change::Chart {
                    install,
                    path,
                    _dir: dir,
                    values,
                },
                summary,
            )
        }
    };
    scope.verify_config(config_fingerprint)?;
    let id = plans.next.fetch_add(1, Ordering::Relaxed) + 1;
    let mut guard = plans.plan.lock().map_err(|e| e.to_string())?;
    guard.retain(|_, plan| plan.expires > Instant::now());
    if guard.len() >= 32 {
        return Err("Helm 预览过多，请稍后重试。".into());
    }
    guard.insert(
        id,
        Plan {
            scope,
            config_fingerprint,
            release,
            expected,
            change,
            expires: Instant::now() + Duration::from_secs(180),
        },
    );
    Ok(Preview { id, summary })
}

#[tauri::command]
pub async fn kube_helm_prepare(
    scope: Scope,
    release: String,
    expected: u64,
    action: Action,
    profiles: State<'_, aks::Profiles>,
    plans: State<'_, Plans>,
) -> Result<Preview, String> {
    prepare(scope.bind(&profiles)?, release, expected, action, &plans).await
}
#[tauri::command]
pub async fn kube_helm_commit(
    id: u64,
    plans: State<'_, Plans>,
    profiles: State<'_, aks::Profiles>,
    store: State<'_, Mutex<crate::store::Store>>,
) -> Result<Vec<Revision>, String> {
    let plan = {
        let mut lock = plans.plan.lock().map_err(|e| e.to_string())?;
        lock.remove(&id)
            .filter(|plan| plan.expires > Instant::now())
            .ok_or("Helm 预览已过期。")?
    };
    plan.scope.verify_source(&profiles)?;
    plan.scope.verify_config(plan.config_fingerprint)?;
    let install = matches!(plan.change, Change::Chart { install: true, .. });
    if install {
        available(&plan.scope, &plan.release).await?;
    } else {
        let latest = history(&plan.scope, &plan.release, Some(plan.config_fingerprint)).await?;
        if !latest
            .first()
            .is_some_and(|row| row.revision == plan.expected && !row.status.starts_with("pending"))
        {
            return Err("Helm 发布状态已变化，请重新预览。".into());
        }
        if let Change::Uninstall { rows, manifest_fingerprint: expected_manifest } = &plan.change {
            if rows != &latest
                || *expected_manifest != manifest_fingerprint(&release_manifest(&plan.scope, &plan.release, plan.config_fingerprint).await?)
            {
                return Err("Helm 发布记录已变化，请重新预览。".into());
            }
        }
    }
    let operation = match plan.change {
        Change::Chart { install: true, .. } => "install",
        Change::Chart { .. } => "upgrade",
        Change::Rollback { .. } => "rollback",
        Change::Uninstall { .. } => "uninstall",
    };
    plan.scope.verify_source(&profiles)?;
    plan.scope.verify_config(plan.config_fingerprint)?;
    let result = match plan.change {
        Change::Uninstall { .. } => {
            helm(
                &plan.scope,
                &plan.release,
                &["uninstall", &plan.release, "--keep-history", "--cascade=foreground", "--wait", "--timeout=90s"],
                None,
                110,
                Some(plan.config_fingerprint),
            )
            .await
        }
        Change::Chart {
            path,
            values,
            _dir,
            install,
        } => {
            let file = path.to_str().ok_or("Chart 路径无效")?;
            let mut args = vec![
                operation,
                &plan.release,
                file,
                "--values",
                "-",
                "--wait",
                "--timeout=90s",
            ];
            if install {
                args.push("--skip-crds");
            } else {
                args.push("--reuse-values");
            }
            helm(
                &plan.scope,
                &plan.release,
                &args,
                Some(values.as_bytes()),
                110,
                Some(plan.config_fingerprint),
            )
            .await
            .map_err(|_| {
                "Helm 变更失败。请刷新发布列表核对结果，并检查集群权限、Values 和资源事件。".into()
            })
        }
        Change::Rollback { revision } => {
            helm(
                &plan.scope,
                &plan.release,
                &[
                    "rollback",
                    &plan.release,
                    &revision.to_string(),
                    "--wait",
                    "--timeout=90s",
                ],
                None,
                110,
                Some(plan.config_fingerprint),
            )
            .await
        }
    };
    crate::ops_activity::record(
        &store,
        "Helm",
        operation,
        &format!(
            "{}/{}/{}",
            plan.scope.context, plan.scope.namespace, plan.release
        ),
        result.is_ok(),
    );
    result?;
    history(&plan.scope, &plan.release, Some(plan.config_fingerprint))
        .await
        .map_err(|e| format!("Helm 变更已提交，读取结果失败。{e}"))
}
