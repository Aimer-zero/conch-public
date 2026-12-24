//! Multi-host configuration & runtime diff engine (`conch_compare`).
//! Compares 2..=10 saved hosts side-by-side across CPU/Memory/Disk, Docker containers,
//! systemd services, Keepalived/VIP state, listening TCP ports, and optional read-only command.

use super::{
    auth::{resolve_host_targets, CallerAuthContext, DeniedTarget, HostTargetFilter},
    runner::{run_parallel_readonly, HostExecOutcome, OpsRuntime, DEFAULT_CONCURRENCY},
    triage::{
        disambiguated_host_keys, parse_triage_probe, split_probe_sections, truncate_chars,
        TRIAGE_PROBE_CMD,
    },
};
use crate::{agent_policy, store::Store};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

const COMPARE_EXTRA_PROBE: &str = concat!(
    "; printf '@@PORTS@@\\n'; (ss -lntH 2>/dev/null | awk '{print $4}' | sed 's/.*://' | sort -nu | head -n 30) || true",
    "; printf '@@KEEPALIVED@@\\n'; (command -v systemctl >/dev/null 2>&1 && systemctl is-active keepalived 2>/dev/null || true); ",
    "(ip -o addr show 2>/dev/null | grep -E 'secondary|vip' | awk '{print $4}' | head -n 5 || true)",
    "; printf '@@OS@@\\n'; (grep -E '^(PRETTY_NAME|VERSION_ID)=' /etc/os-release 2>/dev/null | head -n 2 || uname -sr)"
);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareHostHeader {
    pub key: String,
    pub host_id: i64,
    pub alias: String,
    pub host: String,
    pub env: String,
    pub group_name: String,
    pub reachable: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareRow {
    pub metric: String,
    pub category: String,
    pub values: BTreeMap<String, String>,
    /// `"ok" | "diff" | "critical"`
    pub status: String,
    pub judgment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareReport {
    pub elapsed_ms: u64,
    pub hosts: Vec<CompareHostHeader>,
    pub rows: Vec<CompareRow>,
    pub critical_diffs: usize,
    pub warning_diffs: usize,
    pub denied: Vec<DeniedTarget>,
    pub unresolved: Vec<String>,
    pub gaps: Vec<String>,
}

fn docker_map(raw: &str) -> BTreeMap<String, (String, String)> {
    let sec = split_probe_sections(raw);
    let mut map = BTreeMap::new();
    if let Some(lines) = sec.get("DOCKER") {
        for line in lines {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3 {
                map.insert(
                    parts[0].trim().to_string(),
                    (parts[1].trim().to_string(), parts[2].trim().to_string()),
                );
            } else if parts.len() == 2 {
                map.insert(
                    parts[0].trim().to_string(),
                    (parts[1].trim().to_string(), String::new()),
                );
            }
        }
    }
    map
}

pub async fn run_compare<R: OpsRuntime>(
    store: &std::sync::Mutex<Store>,
    runtime: &R,
    auth: &CallerAuthContext,
    filter: &HostTargetFilter,
    custom_command: Option<&str>,
    timeout_secs: u64,
    cancel: CancellationToken,
) -> Result<CompareReport, String> {
    let custom_cmd = custom_command.map(str::trim).filter(|s| !s.is_empty());
    if let Some(cmd) = custom_cmd {
        if agent_policy::is_sensitive_command(cmd) {
            return Err("自定义对比命令涉及敏感凭据或受保护路径，已拒绝执行。".into());
        }
        if !agent_policy::is_session_readonly_inspect(cmd) {
            return Err("自定义对比命令不在 Conch 只读白名单内。".into());
        }
    }

    let started = Instant::now();
    let hosts = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.host_list()?
    };
    let mut clamped_filter = filter.clone();
    clamped_filter.max_hosts = clamped_filter.max_hosts.clamp(2, 10);
    let resolved = resolve_host_targets(&hosts, auth, &clamped_filter);
    if resolved.authorized.len() < 2 {
        return Err(format!(
            "主机对比至少需要 2 台已授权主机（当前匹配 {} 台，被策略拦截 {} 台，未找到 {} 个）。",
            resolved.authorized.len(),
            resolved.denied.len(),
            resolved.unresolved.len()
        ));
    }

    let probe_cmd = format!("{TRIAGE_PROBE_CMD}{COMPARE_EXTRA_PROBE}");
    let base_outcomes = run_parallel_readonly(
        runtime,
        &resolved.authorized,
        &probe_cmd,
        timeout_secs.clamp(8, 60),
        DEFAULT_CONCURRENCY,
        cancel.clone(),
    )
    .await;

    let custom_outcomes: Option<Vec<HostExecOutcome>> = if let Some(cmd) = custom_cmd {
        Some(
            run_parallel_readonly(
                runtime,
                &resolved.authorized,
                cmd,
                timeout_secs.clamp(5, 60),
                DEFAULT_CONCURRENCY,
                cancel,
            )
            .await,
        )
    } else {
        None
    };

    let host_keys = disambiguated_host_keys(&base_outcomes);
    let headers: Vec<CompareHostHeader> = base_outcomes
        .iter()
        .enumerate()
        .map(|(idx, o)| CompareHostHeader {
            key: host_keys[idx].clone(),
            host_id: o.host_id,
            alias: o.alias.clone(),
            host: o.host.clone(),
            env: o.env.clone(),
            group_name: o.group_name.clone(),
            reachable: o.error.is_none(),
            duration_ms: o.duration_ms,
        })
        .collect();

    let parsed: Vec<_> = base_outcomes.iter().map(parse_triage_probe).collect();
    let mut rows = Vec::new();

    // 1. Connectivity
    {
        let mut vals = BTreeMap::new();
        let mut any_down = false;
        for (idx, o) in base_outcomes.iter().enumerate() {
            if let Some(err) = &o.error {
                any_down = true;
                vals.insert(host_keys[idx].clone(), format!("失败: {err}"));
            } else {
                vals.insert(host_keys[idx].clone(), format!("在线 ({}ms)", o.duration_ms));
            }
        }
        rows.push(CompareRow {
            metric: "SSH 连通性".into(),
            category: "connectivity".into(),
            values: vals,
            status: if any_down { "critical" } else { "ok" }.into(),
            judgment: if any_down {
                "存在不可达节点".into()
            } else {
                "全部可达".into()
            },
        });
    }

    // 2. CPU Load
    {
        let mut vals = BTreeMap::new();
        let mut worst = "ok";
        for (idx, n) in parsed.iter().enumerate() {
            let txt = match (n.metrics.load_1m, n.metrics.cpu_cores) {
                (Some(l), Some(c)) => {
                    let r = l / f64::from(c);
                    if r >= 2.0 {
                        worst = "critical";
                    } else if r >= 1.2 && worst == "ok" {
                        worst = "diff";
                    }
                    format!("{l:.2} / {c}C")
                }
                _ => "-".into(),
            };
            vals.insert(host_keys[idx].clone(), txt);
        }
        rows.push(CompareRow {
            metric: "CPU 负载 (1m/核数)".into(),
            category: "resource".into(),
            values: vals,
            status: worst.into(),
            judgment: match worst {
                "critical" => "存在高负载异常节点".into(),
                "diff" => "存在负载偏高节点".into(),
                _ => "正常".into(),
            },
        });
    }

    // 3. Memory
    {
        let mut vals = BTreeMap::new();
        let mut worst = "ok";
        for (idx, n) in parsed.iter().enumerate() {
            let txt = match n.metrics.mem_used_pct {
                Some(p) => {
                    if p >= 92 {
                        worst = "critical";
                    } else if p >= 82 && worst == "ok" {
                        worst = "diff";
                    }
                    format!("{p}%")
                }
                None => "-".into(),
            };
            vals.insert(host_keys[idx].clone(), txt);
        }
        rows.push(CompareRow {
            metric: "内存使用率".into(),
            category: "resource".into(),
            values: vals,
            status: worst.into(),
            judgment: match worst {
                "critical" => "存在内存临界节点".into(),
                "diff" => "存在内存偏高节点".into(),
                _ => "正常".into(),
            },
        });
    }

    // 4. Max Disk
    {
        let mut vals = BTreeMap::new();
        let mut worst = "ok";
        for (idx, n) in parsed.iter().enumerate() {
            let txt = match (n.metrics.max_disk_pct, &n.metrics.max_disk_mount) {
                (Some(p), Some(m)) => {
                    if p >= 90 {
                        worst = "critical";
                    } else if p >= 80 && worst == "ok" {
                        worst = "diff";
                    }
                    format!("{p}% ({m})")
                }
                _ => "-".into(),
            };
            vals.insert(host_keys[idx].clone(), txt);
        }
        rows.push(CompareRow {
            metric: "最高磁盘使用率".into(),
            category: "resource".into(),
            values: vals,
            status: worst.into(),
            judgment: match worst {
                "critical" => "存在磁盘空间告急节点 (≥90%)".into(),
                "diff" => "存在磁盘偏高节点 (≥80%)".into(),
                _ => "正常".into(),
            },
        });
    }

    // 5. Docker count & container-by-container presence/image/state diff
    {
        type HostDockerMap = (String, BTreeMap<String, (String, String)>);
        let dmaps: Vec<HostDockerMap> = base_outcomes
            .iter()
            .enumerate()
            .map(|(idx, o)| (host_keys[idx].clone(), docker_map(&o.output)))
            .collect();
        let all_containers: BTreeSet<String> = dmaps
            .iter()
            .flat_map(|(_, m)| m.keys().cloned())
            .collect();

        if !all_containers.is_empty() {
            let mut count_vals = BTreeMap::new();
            let mut counts = BTreeSet::new();
            for (col_key, m) in &dmaps {
                counts.insert(m.len());
                count_vals.insert(col_key.clone(), format!("{} 个容器", m.len()));
            }
            rows.push(CompareRow {
                metric: "Docker 容器总数".into(),
                category: "docker".into(),
                values: count_vals,
                status: if counts.len() > 1 { "diff" } else { "ok" }.into(),
                judgment: if counts.len() > 1 {
                    "节点容器数量不一致".into()
                } else {
                    "数量一致".into()
                },
            });

            // Highlight every container that is missing, unhealthy, or running a different image tag!
            for cname in all_containers {
                let mut vals = BTreeMap::new();
                let mut images = BTreeSet::new();
                let mut missing = false;
                let mut unhealthy = false;
                for (col_key, m) in &dmaps {
                    if let Some((st, img)) = m.get(&cname) {
                        let low = st.to_ascii_lowercase();
                        if low.starts_with("exited")
                            || low.starts_with("restarting")
                            || low.starts_with("dead")
                            || low.contains("unhealthy")
                        {
                            unhealthy = true;
                        }
                        if !img.is_empty() {
                            images.insert(img.clone());
                        }
                        vals.insert(
                            col_key.clone(),
                            if img.is_empty() {
                                st.clone()
                            } else {
                                format!("{st} · {img}")
                            },
                        );
                    } else {
                        missing = true;
                        vals.insert(col_key.clone(), "缺失".into());
                    }
                }
                if missing || unhealthy || images.len() > 1 {
                    let (status, judgment) = if missing || unhealthy {
                        (
                            "critical",
                            if missing {
                                "部分节点缺失该容器"
                            } else {
                                "存在非健康/退出容器"
                            },
                        )
                    } else {
                        ("diff", "镜像版本不一致")
                    };
                    rows.push(CompareRow {
                        metric: format!("容器: {cname}"),
                        category: "docker".into(),
                        values: vals,
                        status: status.into(),
                        judgment: judgment.into(),
                    });
                }
            }
        }
    }

    // 6. Failed systemd services
    {
        let mut vals = BTreeMap::new();
        let mut any_failed = false;
        for (idx, n) in parsed.iter().enumerate() {
            if n.metrics.failed_services.is_empty() {
                vals.insert(host_keys[idx].clone(), "0 个异常".into());
            } else {
                any_failed = true;
                vals.insert(
                    host_keys[idx].clone(),
                    n.metrics
                        .failed_services
                        .iter()
                        .take(4)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
        }
        rows.push(CompareRow {
            metric: "异常 systemd 服务".into(),
            category: "systemd".into(),
            values: vals,
            status: if any_failed { "critical" } else { "ok" }.into(),
            judgment: if any_failed {
                "存在失败的系统服务".into()
            } else {
                "全部正常".into()
            },
        });
    }

    // 7. Keepalived / VIP + Listening ports
    {
        let mut ka_vals = BTreeMap::new();
        let mut has_ka = false;
        let mut port_sets: Vec<(String, BTreeSet<String>)> = Vec::new();
        for (idx, o) in base_outcomes.iter().enumerate() {
            let sec = split_probe_sections(&o.output);
            let ka_lines = sec.get("KEEPALIVED").cloned().unwrap_or_default();
            if !ka_lines.is_empty() {
                has_ka = true;
                ka_vals.insert(host_keys[idx].clone(), ka_lines.join(" · "));
            } else {
                ka_vals.insert(host_keys[idx].clone(), "-".into());
            }
            let ports: BTreeSet<String> = sec
                .get("PORTS")
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .collect();
            port_sets.push((host_keys[idx].clone(), ports));
        }
        if has_ka {
            let is_split = ka_vals.values().collect::<BTreeSet<_>>().len() > 1;
            rows.push(CompareRow {
                metric: "Keepalived / VIP".into(),
                category: "ha".into(),
                values: ka_vals,
                status: if is_split { "ok" } else { "diff" }.into(),
                judgment: if is_split {
                    "主备角色/VIP 分布不同（核实是否符合主备预期）".into()
                } else {
                    "各节点状态相同".into()
                },
            });
        }
        let all_ports: BTreeSet<String> = port_sets.iter().flat_map(|(_, s)| s.iter().cloned()).collect();
        let common_ports: BTreeSet<String> = port_sets
            .iter()
            .map(|(_, s)| s)
            .fold(all_ports.clone(), |acc, s| {
                acc.intersection(s).cloned().collect()
            });
        let diff_ports: Vec<String> = all_ports.difference(&common_ports).cloned().collect();
        if !diff_ports.is_empty() {
            let mut vals = BTreeMap::new();
            for (col_key, s) in &port_sets {
                let present: Vec<String> = diff_ports
                    .iter()
                    .filter(|p| s.contains(*p))
                    .cloned()
                    .collect();
                vals.insert(
                    col_key.clone(),
                    if present.is_empty() {
                        "无独有端口".into()
                    } else {
                        present.join(", ")
                    },
                );
            }
            rows.push(CompareRow {
                metric: "差异监听 TCP 端口".into(),
                category: "network".into(),
                values: vals,
                status: "diff".into(),
                judgment: format!("{} 个端口未在所有节点同时监听", diff_ports.len()),
            });
        }
    }

    // 8. Optional custom read-only command diff
    if let (Some(cmd), Some(outs)) = (custom_cmd, custom_outcomes) {
        let mut vals = BTreeMap::new();
        let mut uniq = BTreeSet::new();
        for (idx, o) in outs.iter().enumerate() {
            let txt = if let Some(err) = &o.error {
                format!("失败: {err}")
            } else {
                let t = o.output.trim();
                if t.is_empty() {
                    "(空输出)".into()
                } else {
                    truncate_chars(t, 240)
                }
            };
            uniq.insert(txt.clone());
            vals.insert(host_keys[idx].clone(), txt);
        }
        rows.push(CompareRow {
            metric: format!("自定义检查: {cmd}"),
            category: "custom".into(),
            values: vals,
            status: if uniq.len() > 1 { "diff" } else { "ok" }.into(),
            judgment: if uniq.len() > 1 {
                "节点输出存在差异".into()
            } else {
                "各节点输出一致".into()
            },
        });
    }

    let critical_diffs = rows.iter().filter(|r| r.status == "critical").count();
    let warning_diffs = rows.iter().filter(|r| r.status == "diff").count();

    let mut gaps = Vec::new();
    if !resolved.denied.is_empty() {
        gaps.push(format!(
            "{} 台目标主机因环境权限策略未参与对比。",
            resolved.denied.len()
        ));
    }
    if !resolved.unresolved.is_empty() {
        gaps.push(format!(
            "未在已保存主机中找到：{}",
            resolved.unresolved.join(", ")
        ));
    }

    runtime.record_audit(
        &headers
            .iter()
            .map(|h| h.alias.as_str())
            .collect::<Vec<_>>()
            .join(","),
        "ops:compare",
        &format!("crit={critical_diffs} diff={warning_diffs}"),
    );

    Ok(CompareReport {
        elapsed_ms: started.elapsed().as_millis() as u64,
        hosts: headers,
        rows,
        critical_diffs,
        warning_diffs,
        denied: resolved.denied,
        unresolved: resolved.unresolved,
        gaps,
    })
}
