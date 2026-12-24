//! Findings aggregation, authorized DB/Observability log catalog probing, and actionable blockers.

use super::types::{
    DiscoveredInstanceItem, DiscoveredSourceEntry, IncompleteHostItem, SearchLogBlocker,
    SearchLogFinding, SearchLogMatch, SearchLogSourceCoverage,
};
use super::super::auth::CallerAuthContext;
use crate::{
    redact::redact_sensitive,
    store::{Host, Store},
};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Mutex,
    time::Duration,
};

fn classify_likely_cause(msg: &str) -> &'static str {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("outofmemory") || lower.contains("oomkilled") || lower.contains("out of memory") {
        "内存耗尽 / OOM"
    } else if lower.contains("econnrefused") || lower.contains("connection refused") {
        "下游连接被拒绝 (Connection Refused)"
    } else if lower.contains("timed out") || lower.contains("timeout") || lower.contains("504") {
        "请求或下游调用超时 (Timeout / 504)"
    } else if lower.contains("502") || lower.contains("bad gateway") {
        "上游网关异常 (502 Bad Gateway)"
    } else if lower.contains("503") || lower.contains("service unavailable") {
        "上游服务不可用 (503)"
    } else if lower.contains("deadlock") || lower.contains("lock wait") || lower.contains("too many connections") {
        "数据库锁等待或连接池耗尽"
    } else if lower.contains("no space left") || lower.contains("disk full") {
        "磁盘空间不足"
    } else if lower.contains("permission denied") || lower.contains("unauthorized") || lower.contains("403") {
        "权限不足 / 认证拒绝"
    } else if lower.contains("nullpointer") || lower.contains("panic") || lower.contains("traceback") {
        "应用运行时异常 / 崩溃堆栈"
    } else if lower.contains("exception") || lower.contains("error") || lower.contains("fatal") {
        "应用报错 (ERROR / Exception)"
    } else {
        "日志关键词命中"
    }
}

pub(super) fn build_findings(matches: &[SearchLogMatch]) -> Vec<SearchLogFinding> {
    let mut grouped: HashMap<(String, String, String), SearchLogFinding> = HashMap::new();
    for m in matches {
        let cause = classify_likely_cause(&m.message);
        let key = (m.host.clone(), m.service.clone(), cause.to_string());
        grouped
            .entry(key)
            .and_modify(|f| {
                f.count += 1;
                if let Some(ref ts) = m.timestamp {
                    if f.first_seen.as_deref().is_none_or(|cur| ts.as_str() < cur) {
                        f.first_seen = Some(ts.clone());
                    }
                    if f.last_seen.as_deref().is_none_or(|cur| ts.as_str() > cur) {
                        f.last_seen = Some(ts.clone());
                    }
                }
            })
            .or_insert_with(|| SearchLogFinding {
                first_seen: m.timestamp.clone(),
                last_seen: m.timestamp.clone(),
                host: m.host.clone(),
                service: m.service.clone(),
                source_type: m.source_type.clone(),
                count: 1,
                likely_cause: cause.into(),
                sample_message: m.message.chars().take(260).collect(),
            });
    }
    let mut out: Vec<SearchLogFinding> = grouped.into_values().collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then(a.service.cmp(&b.service)));
    out.truncate(15);
    out
}

fn looks_like_log_collection(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    [
        "log", "err", "error", "exception", "audit", "trace", "event", "request", "msg",
        "message", "api", "interface", "fail", "record", "history", "alert",
    ]
    .iter()
    .any(|kw| l.contains(kw))
}

fn canonical_db_kind(raw: &str) -> String {
    let l = raw.to_ascii_lowercase();
    if l.contains("mongo") {
        "mongodb".into()
    } else if l.contains("mysql") || l.contains("mariadb") {
        "mysql".into()
    } else if l.contains("postgres") {
        "postgresql".into()
    } else if l.contains("clickhouse") {
        "clickhouse".into()
    } else if l.contains("elastic") || l.contains("opensearch") {
        "elasticsearch".into()
    } else if l.contains("redis") {
        "redis".into()
    } else if l.contains("sqlite") {
        "sqlite".into()
    } else {
        l
    }
}

/// Probe matched authorized DB/Observability connections and assemble the unified source catalog
/// without ever conflating "service discovered" with "read permission granted".
pub(super) async fn build_source_catalog_and_blockers(
    store: &Mutex<Store>,
    auth: &CallerAuthContext,
    group_hosts: &[Host],
    resolved_group: Option<&str>,
    all_sources: &[SearchLogSourceCoverage],
    discovered_instances: &[DiscoveredInstanceItem],
    incomplete_hosts: &[IncompleteHostItem],
) -> (Vec<DiscoveredSourceEntry>, Vec<SearchLogBlocker>) {
    let mut catalog: Vec<DiscoveredSourceEntry> = Vec::new();
    let mut blockers: Vec<SearchLogBlocker> = Vec::new();

    // 1. Add every scanned host/K8s/mounted-file source into the unified catalog
    for src in all_sources {
        let (kind, tool) = match src.source_type.as_str() {
            "docker" => ("docker_container", "conch_docker_query"),
            "systemd" => ("systemd_service", "conch_exec_readonly"),
            "file" => ("mounted_log_file", "conch_sftp_read_head"),
            "kubernetes" => ("kube_pod", "conch_kube_workload_logs"),
            other => (other, "conch_search_logs"),
        };
        let readable = matches!(
            src.read_status.as_str(),
            "complete" | "empty_window" | "partial_window"
        );
        let reachable = match src.read_status.as_str() {
            "host_unreachable" | "timeout" => Some(false),
            "complete" | "empty_window" | "window_not_covered" | "partial_window" => Some(true),
            _ => None,
        };
        let access_status = match src.read_status.as_str() {
            "complete" => "readable",
            other => other,
        };
        catalog.push(DiscoveredSourceEntry {
            host: src.host.clone(),
            service: src.service.clone(),
            kind: kind.into(),
            instance_reachable: reachable,
            has_readonly_connection: None,
            readable,
            access_status: access_status.into(),
            recommended_tool: tool.into(),
            connection_id: None,
            covered_from: src.first_read_time.clone(),
            covered_to: src.last_read_time.clone(),
            visible_collections: Vec::new(),
            note: src.status_detail.clone(),
        });

        match src.read_status.as_str() {
            "window_not_covered" | "partial_window" => blockers.push(SearchLogBlocker {
                step: "log_coverage".into(),
                target: format!("{} / {}", src.host, src.service),
                reason: src.status_detail.clone(),
                action: "当前容器/Pod 在查询时段内或之后发生过重启/重建，请核查 historicalSourcesChecked 中列出的已退出容器、挂载日志文件或业务日志库。".into(),
            }),
            "timeout" if src.service != "(host-scan)" && src.service != "(host-discovery)" => {
                blockers.push(SearchLogBlocker {
                    step: "log_read".into(),
                    target: format!("{} / {}", src.host, src.service),
                    reason: src.status_detail.clone(),
                    action: "单个高吞吐日志来源扫描超时，已自动跳过以保障其余服务扫描完成；可缩小时间窗口或用 services 单独检索该服务。".into(),
                })
            }
            "permission_denied" => blockers.push(SearchLogBlocker {
                step: "log_read".into(),
                target: format!("{} / {}", src.host, src.service),
                reason: src.status_detail.clone(),
                action: "请检查目标主机的 SSH 登录用户是否具备 docker 组或目标日志文件只读权限。".into(),
            }),
            _ => {}
        }
    }

    // 2. Record explicit step-level blockers for every incomplete / denied / Keychain-locked host
    for inc in incomplete_hosts {
        let (step, action) = if inc.status == "denied" {
            (
                "scope_auth",
                "目标主机不在当前 MCP 允许的环境或主机白名单内；请在 Conch「设置 → MCP」勾选对应环境或在启动参数调整 --envs / --hosts。".to_string(),
            )
        } else if inc.status == "auth_required"
            || crate::mcp::desktop_bridge::is_keychain_error(&inc.reason)
        {
            (
                "credential_unlock",
                crate::secrets::macos_keychain_remediation_hint(),
            )
        } else if inc.status == "timeout" {
            (
                "ssh_connect",
                "目标主机响应或日志扫描超时，请检查网络/VPN 连通性，或缩小时间范围 / 增大 timeout_secs 重试。".to_string(),
            )
        } else if inc.status == "unreachable" {
            (
                "ssh_connect",
                "目标主机 SSH 不可达，请确认 VPN/跳板机状态与主机在线情况。".to_string(),
            )
        } else {
            (
                "log_read",
                "目标主机部分日志来源读取失败，请查看 sources 中的逐项状态详情。".to_string(),
            )
        };
        blockers.push(SearchLogBlocker {
            step: step.into(),
            target: format!("{} ({})", inc.alias, inc.host),
            reason: inc.reason.clone(),
            action,
        });
    }

    // 3. Cross-match discovered DB/middleware instances with Conch saved DB & Observability connections
    let group_host_ids: BTreeSet<i64> = group_hosts.iter().map(|h| h.id).collect();
    let group_host_ips: BTreeSet<String> = group_hosts
        .iter()
        .map(|h| h.host.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let (all_db_conns, all_obs_conns) = {
        match store.lock() {
            Ok(s) => {
                let dbs: Vec<(
                    crate::store::DbConnectionRecord,
                    crate::mcp::db::McpDbConnectionInfo,
                )> = s
                    .db_connection_list()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|c| {
                        let info = crate::mcp::db::build_db_connection_info(&s, &c);
                        (c, info)
                    })
                    .collect();
                let obs = s.infra_connection_list(Some("observability")).unwrap_or_default();
                (dbs, obs)
            }
            Err(_) => (Vec::new(), Vec::new()),
        }
    };

    let mut matched_db_ids: BTreeSet<String> = BTreeSet::new();
    let matches_group_db = |c: &crate::store::DbConnectionRecord| -> bool {
        let h_lower = c.host.trim().to_ascii_lowercase();
        (!h_lower.is_empty() && group_host_ips.contains(&h_lower))
            || c.ssh_host_id.is_some_and(|hid| group_host_ids.contains(&hid))
            || resolved_group.is_some_and(|g| {
                !g.is_empty() && c.name.to_ascii_lowercase().contains(&g.to_ascii_lowercase())
            })
    };

    // Helper: probe an authorized read-only DB connection for visible log collections/tables (bounded 5s)
    async fn probe_db_entry(
        store: &Mutex<Store>,
        c: &crate::store::DbConnectionRecord,
        info: &crate::mcp::db::McpDbConnectionInfo,
        host_label: String,
        service_label: String,
    ) -> (DiscoveredSourceEntry, Option<SearchLogBlocker>) {
        let kind = canonical_db_kind(&c.db_type);
        let probe = tokio::time::timeout(Duration::from_secs(5), async {
            if !c.database_name.trim().is_empty() {
                let tables = crate::sql_client::list_tables_from_store(
                    store,
                    &c.id,
                    Some(c.database_name.clone()),
                )
                .await?;
                Ok::<Vec<String>, String>(
                    tables
                        .into_iter()
                        .map(|t| format!("{}.{t}", c.database_name.trim()))
                        .collect(),
                )
            } else {
                let dbs = crate::sql_client::list_databases_from_store(store, &c.id).await?;
                let mut cols = Vec::new();
                for db in dbs
                    .iter()
                    .filter(|d| !matches!(d.as_str(), "admin" | "local" | "config" | "information_schema" | "performance_schema" | "mysql" | "sys"))
                    .take(3)
                {
                    if let Ok(ts) = crate::sql_client::list_tables_from_store(store, &c.id, Some(db.clone())).await {
                        for t in ts {
                            cols.push(format!("{db}.{t}"));
                        }
                    }
                }
                if cols.is_empty() {
                    cols = dbs;
                }
                Ok(cols)
            }
        })
        .await;

        match probe {
            Ok(Ok(mut all_cols)) => {
                // Prioritize log/error/audit/trace/interface collections first
                all_cols.sort_by_key(|name| (!looks_like_log_collection(name), name.clone()));
                let total_cols = all_cols.len();
                all_cols.truncate(24);
                let log_cols_count = all_cols.iter().filter(|n| looks_like_log_collection(n)).count();
                let entry = DiscoveredSourceEntry {
                    host: host_label,
                    service: service_label,
                    kind,
                    instance_reachable: Some(true),
                    has_readonly_connection: Some(true),
                    readable: true,
                    access_status: "readable".into(),
                    recommended_tool: "conch_db_query".into(),
                    connection_id: Some(c.id.clone()),
                    covered_from: None,
                    covered_to: None,
                    visible_collections: all_cols,
                    note: format!(
                        "已匹配只读数据库连接「{}」（env={}），实例可达；可见 {total_cols} 个集合/表（其中 {log_cols_count} 个疑似日志/异常表），可用 conch_db_query(connection_id=\"{}\") 只读查询。",
                        info.name, info.env, c.id
                    ),
                };
                (entry, None)
            }
            Ok(Err(err)) => {
                let clean = redact_sensitive(&err);
                let is_kc = crate::mcp::desktop_bridge::is_keychain_error(&clean);
                let entry = DiscoveredSourceEntry {
                    host: host_label.clone(),
                    service: service_label.clone(),
                    kind,
                    instance_reachable: if is_kc { None } else { Some(false) },
                    has_readonly_connection: Some(true),
                    readable: false,
                    access_status: if is_kc { "credentials_unavailable" } else { "error" }.into(),
                    recommended_tool: "conch_db_query".into(),
                    connection_id: Some(c.id.clone()),
                    covered_from: None,
                    covered_to: None,
                    visible_collections: Vec::new(),
                    note: if is_kc {
                        format!("已匹配只读连接「{}」，但当前系统凭据/钥匙串不可用，暂时无法读取集合：{clean}", info.name)
                    } else {
                        format!("已匹配只读连接「{}」，但实例连接或列举集合失败：{clean}", info.name)
                    },
                };
                let blocker = SearchLogBlocker {
                    step: if is_kc { "credential_unlock" } else { "data_source_config" }.into(),
                    target: format!("{host_label} / {service_label} (db:{})", info.name),
                    reason: clean,
                    action: if is_kc {
                        crate::secrets::macos_keychain_remediation_hint()
                    } else {
                        format!("请检查 Conch「数据库」中连接「{}」的地址、网络/SSH 隧道及只读账号权限。", info.name)
                    },
                };
                (entry, Some(blocker))
            }
            Err(_) => {
                let entry = DiscoveredSourceEntry {
                    host: host_label.clone(),
                    service: service_label.clone(),
                    kind,
                    instance_reachable: Some(false),
                    has_readonly_connection: Some(true),
                    readable: false,
                    access_status: "timeout".into(),
                    recommended_tool: "conch_db_query".into(),
                    connection_id: Some(c.id.clone()),
                    covered_from: None,
                    covered_to: None,
                    visible_collections: Vec::new(),
                    note: format!("已匹配只读连接「{}」，但探测集合列表超时（>5s）。", info.name),
                };
                let blocker = SearchLogBlocker {
                    step: "log_read".into(),
                    target: format!("{host_label} / {service_label} (db:{})", info.name),
                    reason: "数据库连接探测超时（>5s）".into(),
                    action: format!("请确认数据库「{}」网络或 SSH 隧道连通性后重试。", info.name),
                };
                (entry, Some(blocker))
            }
        }
    }

    // 3a. Evaluate every DB instance discovered on group hosts via Docker
    for inst in discovered_instances {
        if inst.host.starts_with("topology:") {
            continue;
        }
        let inst_kind = canonical_db_kind(&inst.kind);
        let host_ip = inst
            .host
            .rsplit_once('(')
            .and_then(|(_, r)| r.strip_suffix(')'))
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let matching_conns: Vec<&(
            crate::store::DbConnectionRecord,
            crate::mcp::db::McpDbConnectionInfo,
        )> = all_db_conns
            .iter()
            .filter(|(c, _)| {
                let ck = canonical_db_kind(&c.db_type);
                let kind_match = ck == inst_kind || (inst_kind == "mysql" && ck == "mariadb");
                let host_match = (!host_ip.is_empty() && c.host.trim().eq_ignore_ascii_case(&host_ip))
                    || matches_group_db(c);
                kind_match && host_match
            })
            .collect();

        if let Some((c, info)) = matching_conns
            .iter()
            .find(|(_, info)| auth.is_db_allowed(&info.env, &info.mcp_access))
        {
            matched_db_ids.insert(c.id.clone());
            if inst_kind == "redis" {
                catalog.push(DiscoveredSourceEntry {
                    host: inst.host.clone(),
                    service: inst.name.clone(),
                    kind: inst_kind,
                    instance_reachable: Some(inst.state == "running"),
                    has_readonly_connection: Some(true),
                    readable: true,
                    access_status: "readable".into(),
                    recommended_tool: "conch_redis_query".into(),
                    connection_id: Some(c.id.clone()),
                    covered_from: None,
                    covered_to: None,
                    visible_collections: Vec::new(),
                    note: format!("已匹配 Redis 只读连接「{}」，可用 conch_redis_scan_keys / conch_redis_query 排查。", info.name),
                });
            } else {
                let (entry, blk) = probe_db_entry(store, c, info, inst.host.clone(), inst.name.clone()).await;
                catalog.push(entry);
                if let Some(b) = blk {
                    blockers.push(b);
                }
            }
        } else if let Some((c, info)) = matching_conns.first() {
            matched_db_ids.insert(c.id.clone());
            let reason = format!(
                "已发现 {} 实例「{}」且 Conch 中存在连接「{}」（env={}, mcpAccess={}），但被当前 MCP 权限策略拦截",
                inst.kind, inst.name, info.name, info.env, info.mcp_access
            );
            catalog.push(DiscoveredSourceEntry {
                host: inst.host.clone(),
                service: inst.name.clone(),
                kind: inst_kind,
                instance_reachable: Some(inst.state == "running"),
                has_readonly_connection: Some(true),
                readable: false,
                access_status: "filtered_by_scope".into(),
                recommended_tool: "conch_db_connections".into(),
                connection_id: Some(c.id.clone()),
                covered_from: None,
                covered_to: None,
                visible_collections: Vec::new(),
                note: reason.clone(),
            });
            blockers.push(SearchLogBlocker {
                step: "scope_auth".into(),
                target: format!("{} / {}", inst.host, inst.name),
                reason,
                action: "请在 Conch「数据库」工作台将该连接的「MCP 访问」设为只读允许，或在「设置 → MCP」开放对应环境。".into(),
            });
        } else {
            let reason = format!(
                "在 {} 上发现了 {} 实例「{}」（状态：{}），但 Conch 尚未配置指向该实例的只读数据库连接，当前无权读取其业务/日志集合（已发现服务 ≠ 有权读日志）",
                inst.host, inst.kind, inst.name, inst.status
            );
            catalog.push(DiscoveredSourceEntry {
                host: inst.host.clone(),
                service: inst.name.clone(),
                kind: inst_kind,
                instance_reachable: Some(inst.state == "running"),
                has_readonly_connection: Some(false),
                readable: false,
                access_status: "no_readonly_connection".into(),
                recommended_tool: "conch_db_connections".into(),
                connection_id: None,
                covered_from: None,
                covered_to: None,
                visible_collections: Vec::new(),
                note: reason.clone(),
            });
            blockers.push(SearchLogBlocker {
                step: "data_source_config".into(),
                target: format!("{} / {}", inst.host, inst.name),
                reason,
                action: "如需检索该数据库中的业务/接口日志，请在 Conch「数据库」工作台新增只读连接并开启 MCP 只读访问。".into(),
            });
        }
    }

    // 3b. Also include any saved DB connection directly associated with this group's hosts/name
    //     (especially useful when SSH hosts were blocked by Keychain, yet a direct MongoDB/SQL RO connection works!)
    for (c, info) in &all_db_conns {
        if matched_db_ids.contains(&c.id) || !matches_group_db(c) {
            continue;
        }
        let host_label = if c.host.trim().is_empty() {
            format!("db:{}", info.name)
        } else {
            format!("{}:{}", c.host, c.port)
        };
        if auth.is_db_allowed(&info.env, &info.mcp_access) {
            let kind = canonical_db_kind(&c.db_type);
            if kind == "redis" {
                catalog.push(DiscoveredSourceEntry {
                    host: host_label,
                    service: info.name.clone(),
                    kind,
                    instance_reachable: None,
                    has_readonly_connection: Some(true),
                    readable: true,
                    access_status: "readable".into(),
                    recommended_tool: "conch_redis_query".into(),
                    connection_id: Some(c.id.clone()),
                    covered_from: None,
                    covered_to: None,
                    visible_collections: Vec::new(),
                    note: format!("已关联只读 Redis 连接「{}」，可直接调用 conch_redis_query。", info.name),
                });
            } else {
                let (entry, blk) = probe_db_entry(store, c, info, host_label, info.name.clone()).await;
                catalog.push(entry);
                if let Some(b) = blk {
                    blockers.push(b);
                }
            }
        } else {
            let reason = format!(
                "组内已配置数据库连接「{}」（{}，env={}，mcpAccess={}），但被当前 MCP 策略过滤",
                info.name, c.db_type, info.env, info.mcp_access
            );
            catalog.push(DiscoveredSourceEntry {
                host: host_label,
                service: info.name.clone(),
                kind: canonical_db_kind(&c.db_type),
                instance_reachable: None,
                has_readonly_connection: Some(true),
                readable: false,
                access_status: "filtered_by_scope".into(),
                recommended_tool: "conch_db_connections".into(),
                connection_id: Some(c.id.clone()),
                covered_from: None,
                covered_to: None,
                visible_collections: Vec::new(),
                note: reason.clone(),
            });
            blockers.push(SearchLogBlocker {
                step: "scope_auth".into(),
                target: format!("db:{}", info.name),
                reason,
                action: "请在 Conch「数据库」工作台开启该连接的 MCP 只读访问，或在「设置 → MCP」开放对应环境。".into(),
            });
        }
    }

    // 3c. Surface observability sources (Elasticsearch / Prometheus / Loki) matched or configured
    let mut matched_obs = 0usize;
    for obs in &all_obs_conns {
        let endpoint_lower = obs.endpoint.to_ascii_lowercase();
        let belongs = group_host_ips.iter().any(|ip| endpoint_lower.contains(ip))
            || resolved_group.is_some_and(|g| {
                !g.is_empty() && obs.name.to_ascii_lowercase().contains(&g.to_ascii_lowercase())
            });
        if !belongs {
            continue;
        }
        matched_obs += 1;
        let allowed = auth.is_infra_allowed(&obs.env_tag);
        catalog.push(DiscoveredSourceEntry {
            host: obs.endpoint.clone(),
            service: obs.name.clone(),
            kind: obs.kind.to_ascii_lowercase(),
            instance_reachable: None,
            has_readonly_connection: Some(true),
            readable: allowed,
            access_status: if allowed { "readable" } else { "filtered_by_scope" }.into(),
            recommended_tool: "conch_obs_query".into(),
            connection_id: Some(obs.id.clone()),
            covered_from: None,
            covered_to: None,
            visible_collections: Vec::new(),
            note: if allowed {
                format!(
                    "已关联可观测数据源「{}」（{}），可用 conch_obs_query(connection_id=\"{}\") 查询。",
                    obs.name, obs.kind, obs.id
                )
            } else {
                format!(
                    "已关联可观测数据源「{}」（env={}），但被当前 MCP 环境策略过滤。",
                    obs.name, obs.env_tag
                )
            },
        });
    }
    if all_obs_conns.is_empty() && matched_obs == 0 && all_db_conns.is_empty() {
        // Record factual unconfigured note only when caller has zero external data sources configured
        // (kept in sourceCatalog? No, keep blockers strictly actionable — discovery_boundaries already notes it).
    }

    (catalog, blockers)
}
