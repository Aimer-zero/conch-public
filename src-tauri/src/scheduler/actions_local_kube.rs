//! Local read-only command runner (SIGPIPE-safe pipe draining + Unix process-group kill)
//! and multi-source Kubernetes cluster health runner (local kubeconfig + AKS + EKS + GKE).

use super::{evaluate_kube_health, now_unix_secs, ExecOutcome};
use crate::{
    kube,
    store::{NewMetricSnapshot, ScheduledJobRow},
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncRead, AsyncReadExt};

struct KubeHealthTarget {
    name: String,
    alt_name: Option<String>,
    profile: Option<String>,
    connection_id: Option<String>,
}

/// Read up to `cap` bytes from an async stream and keep draining any remaining bytes
/// until EOF so the child process never receives `SIGPIPE` when emitting large output.
pub(crate) async fn read_and_drain_capped<R: AsyncRead + Unpin>(
    stream: Option<R>,
    cap: usize,
) -> Vec<u8> {
    let Some(mut reader) = stream else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut scratch = [0u8; 8192];
    loop {
        match reader.read(&mut scratch).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if out.len() < cap {
                    let take = (cap - out.len()).min(n);
                    out.extend_from_slice(&scratch[..take]);
                }
            }
        }
    }
    out
}

const DEFAULT_MAX_CLUSTERS: usize = 8;

fn select_kube_health_targets(
    all_targets: Vec<KubeHealthTarget>,
    target_ids: &[String],
) -> (Vec<KubeHealthTarget>, Vec<String>) {
    if target_ids.is_empty() || target_ids.iter().any(|t| t == "*") {
        let mut iter = all_targets.into_iter();
        let picked: Vec<_> = iter.by_ref().take(DEFAULT_MAX_CLUSTERS).collect();
        let skipped: Vec<String> = iter.map(|t| t.alt_name.unwrap_or(t.name)).collect();
        (picked, skipped)
    } else {
        let picked: Vec<_> = all_targets
            .into_iter()
            .filter(|t| {
                target_ids.iter().any(|wanted| {
                    wanted == &t.name || t.alt_name.as_deref().is_some_and(|alt| alt == wanted)
                })
            })
            .collect();
        (picked, Vec::new())
    }
}

pub(super) async fn run_kube_health(app: &AppHandle, job: &ScheduledJobRow) -> ExecOutcome {
    let profiles = app.state::<kube::aks::Profiles>();
    let (inventory, aks_profiles, cloud_conns) = tokio::join!(
        kube::local::read_inventory(&profiles),
        kube::aks::list_profiles(&profiles),
        kube::cloud::list_connections(&profiles),
    );

    let mut all_targets: Vec<KubeHealthTarget> = Vec::with_capacity(
        inventory.contexts.len() + aks_profiles.len() + cloud_conns.len(),
    );
    for c in inventory.contexts {
        all_targets.push(KubeHealthTarget {
            name: c.name,
            alt_name: None,
            profile: c.source_id,
            connection_id: Some(c.connection_id),
        });
    }
    for p in aks_profiles {
        if !all_targets.iter().any(|t| t.name == p.id) {
            all_targets.push(KubeHealthTarget {
                name: p.id.clone(),
                alt_name: Some(p.cluster.name),
                profile: Some(p.id),
                connection_id: p.connection_id,
            });
        }
    }
    for c in cloud_conns {
        if !all_targets.iter().any(|t| t.name == c.id) {
            all_targets.push(KubeHealthTarget {
                name: c.id.clone(),
                alt_name: Some(c.cluster.name),
                profile: Some(c.id),
                connection_id: c.connection_id,
            });
        }
    }

    let total_discovered = all_targets.len();
    let (selected, uncovered) = select_kube_health_targets(all_targets, &job.target_ids);

    if selected.is_empty() {
        return ExecOutcome {
            status: "error",
            summary: "未找到匹配的本机或云端 Kubernetes 集群上下文。".into(),
            detail: json!({ "targetIds": job.target_ids }),
            snapshots: Vec::new(),
        };
    }

    let namespace = job
        .action_payload
        .get("namespace")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let score_threshold = job
        .action_payload
        .get("scoreThreshold")
        .and_then(Value::as_u64)
        .unwrap_or(85)
        .clamp(1, 100) as u8;

    let mut anomalies = Vec::new();
    let mut reports = Vec::new();
    let mut snapshots = Vec::new();
    for target in &selected {
        let scope = kube::Scope::from_context(
            target.name.clone(),
            namespace.clone(),
            target.profile.clone(),
            target.connection_id.clone(),
        );
        match kube::health::run_health_report(scope, &profiles).await {
            Ok(report) => {
                let issues = evaluate_kube_health(&target.name, &report, score_threshold);
                snapshots.push(NewMetricSnapshot {
                    job_id: job.id.clone(),
                    target_key: format!("kube:{}", target.name),
                    target_label: target.alt_name.clone().unwrap_or_else(|| target.name.clone()),
                    kind: "kube".to_string(),
                    sampled_at: now_unix_secs(),
                    disk_pct: None,
                    mem_pct: None,
                    load_ratio: None,
                    kube_score: Some(i64::from(report.score)),
                    status: if issues.is_empty() { "ok" } else { "anomaly" }.to_string(),
                });
                anomalies.extend(issues);
                reports.push(json!({
                    "context": target.name,
                    "score": report.score,
                    "counts": report.counts,
                    "findings": report.findings.into_iter().take(20).collect::<Vec<_>>(),
                    "warnings": report.warnings,
                }));
            }
            Err(err) => {
                anomalies.push(format!("{}: 巡检失败 ({err})", target.name));
                reports.push(json!({ "context": target.name, "error": err }));
            }
        }
    }

    let coverage_note = if uncovered.is_empty() {
        String::new()
    } else {
        let sample = uncovered
            .iter()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join("、");
        let more = if uncovered.len() > 4 { " 等" } else { "" };
        format!(
            "（共发现 {total_discovered} 个集群，仅覆盖前 {} 个，未覆盖 {} 个：{sample}{more}）",
            selected.len(),
            uncovered.len()
        )
    };

    if anomalies.is_empty() {
        ExecOutcome {
            status: "ok",
            summary: format!(
                "已巡检 {}/{total_discovered} 个 K8s 集群，已检集群健康评分均达标（≥ {score_threshold}）。{coverage_note}",
                selected.len()
            ),
            detail: json!({
                "clusters": reports,
                "anomalies": [],
                "scannedClusters": selected.len(),
                "totalClusters": total_discovered,
                "uncoveredClusters": uncovered,
            }),
            snapshots,
        }
    } else {
        ExecOutcome {
            status: "anomaly",
            summary: format!(
                "K8s 巡检（{}/{total_discovered} 个集群）发现 {} 项异常：{}{coverage_note}",
                selected.len(),
                anomalies.len(),
                anomalies.iter().take(3).cloned().collect::<Vec<_>>().join("；")
            ),
            detail: json!({
                "clusters": reports,
                "anomalies": anomalies,
                "scannedClusters": selected.len(),
                "totalClusters": total_discovered,
                "uncoveredClusters": uncovered,
            }),
            snapshots,
        }
    }
}

pub(super) async fn run_local_readonly_direct(
    cmd: &str,
    timeout_secs: u64,
) -> Result<(String, Option<i32>, u64), String> {
    let started = Instant::now();
    let mut proc_cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("powershell.exe");
        c.args(["-NoProfile", "-Command", cmd]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        c
    } else {
        let mut c = tokio::process::Command::new("/bin/sh");
        c.args(["-lc", cmd]);
        #[cfg(unix)]
        c.process_group(0);
        #[cfg(target_os = "macos")]
        if let Ok(path) = kube::cli_path() {
            c.env("PATH", path);
        }
        c
    };
    proc_cmd
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let mut child = proc_cmd
        .spawn()
        .map_err(|e| format!("无法启动本机只读巡检进程：{e}"))?;
    let child_pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let res = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        let (out_bytes, err_bytes) = tokio::join!(
            read_and_drain_capped(stdout, 64 * 1024),
            read_and_drain_capped(stderr, 32 * 1024)
        );
        let status = child.wait().await.map_err(|e| e.to_string())?;
        Ok::<_, String>((out_bytes, err_bytes, status.code()))
    })
    .await;

    match res {
        Ok(Ok((out_bytes, err_bytes, code))) => {
            let mut text = String::from_utf8_lossy(&out_bytes).into_owned();
            if !err_bytes.is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&String::from_utf8_lossy(&err_bytes));
            }
            Ok((text, code, started.elapsed().as_millis() as u64))
        }
        Ok(Err(e)) => {
            #[cfg(unix)]
            if let Some(pid) = child_pid {
                crate::pty::kill_local_process_group(pid);
            }
            let _ = child.kill().await;
            Err(e)
        }
        Err(_) => {
            #[cfg(unix)]
            if let Some(pid) = child_pid {
                crate::pty::kill_local_process_group(pid);
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err(format!("本机命令执行超时（>{timeout_secs}s）"))
        }
    }
}
