//! First-class Kubernetes Security Center engine:
//! - Aggregates Trivy Operator `VulnerabilityReport` CRDs across accessible namespaces
//! - Cross-references container images to affected Workloads & Pods
//! - Runs on-demand local `trivy` / `grype` CLI fallback image scanning (zero shell, cached)
//! - Evaluates Pod Security, Resource Hygiene, and RBAC Compliance baseline rules

use super::{aks, json, text, Scope};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{Mutex, OnceLock},
    time::Duration,
};
use tauri::State;

const FETCH_LIMIT: usize = 16 * 1024 * 1024;
const MAX_CVES: usize = 500;
const MAX_COMPLIANCE: usize = 200;
const SCAN_TIMEOUT_SECS: u64 = 60;
const SCAN_OUTPUT_CAP: usize = 8 * 1024 * 1024;
const SCAN_CACHE_CAP: usize = 64;

static IMAGE_SCAN_CACHE: OnceLock<Mutex<HashMap<String, ImageScanResult>>> = OnceLock::new();

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SecuritySeverityCounts {
    pub critical: usize,
    pub high: usize,
    pub medium: usize,
    pub low: usize,
    pub unknown: usize,
}

impl SecuritySeverityCounts {
    fn bump(&mut self, severity: &str) {
        match severity {
            "critical" => self.critical += 1,
            "high" => self.high += 1,
            "medium" => self.medium += 1,
            "low" => self.low += 1,
            _ => self.unknown += 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct AffectedWorkload {
    pub kind: String,
    pub resource_kind: String,
    pub name: String,
    pub namespace: String,
    pub uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CveFinding {
    pub cve_id: String,
    pub severity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    pub package_name: String,
    pub installed_version: String,
    pub fixed_version: String,
    pub title: String,
    pub image: String,
    pub namespace: String,
    pub report_name: String,
    pub affected_workloads: Vec<AffectedWorkload>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImageSummary {
    pub image: String,
    pub namespace: String,
    pub source: String,
    pub counts: SecuritySeverityCounts,
    pub affected_workloads: Vec<AffectedWorkload>,
    pub findings: Vec<CveFinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceFinding {
    pub id: String,
    pub severity: String,
    pub category: String,
    pub rule_code: String,
    pub resource_kind: String,
    pub name: String,
    pub namespace: String,
    pub uid: String,
    pub summary: String,
    pub remediation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CombinedRoleSummary {
    pub id: String,
    /// `"Role" | "ClusterRole"`
    pub kind: String,
    pub resource_kind: String,
    pub name: String,
    pub namespace: String,
    pub uid: String,
    pub rule_count: usize,
    pub subject_count: usize,
    pub subjects: Vec<String>,
    pub risk_level: String,
    pub risk_flags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityCenterReport {
    pub namespace: String,
    pub score: u8,
    pub trivy_operator_detected: bool,
    pub local_scanners: Vec<String>,
    pub cve_counts: SecuritySeverityCounts,
    pub audit_counts: SecuritySeverityCounts,
    pub images: Vec<ImageSummary>,
    pub cves: Vec<CveFinding>,
    pub compliance: Vec<ComplianceFinding>,
    #[serde(default)]
    pub combined_roles: Vec<CombinedRoleSummary>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageScanResult {
    pub image: String,
    pub scanner: String,
    pub cached: bool,
    pub counts: SecuritySeverityCounts,
    pub findings: Vec<CveFinding>,
}

fn normalize_severity(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "critical" => "critical".into(),
        "high" => "high".into(),
        "medium" | "moderate" => "medium".into(),
        "low" | "negligible" => "low".into(),
        _ => "unknown".into(),
    }
}

fn severity_rank(severity: &str) -> u8 {
    match severity {
        "critical" => 0,
        "high" => 1,
        "medium" => 2,
        "low" => 3,
        _ => 4,
    }
}

fn api_list_path(prefix: &str, namespace: &str, resource: &str) -> String {
    if namespace.is_empty() {
        format!("{prefix}/{resource}")
    } else {
        format!("{prefix}/namespaces/{namespace}/{resource}")
    }
}

pub fn validate_image_ref(raw: &str) -> Result<String, String> {
    let image = raw.trim();
    if image.is_empty() || image.len() > 512 {
        return Err("镜像名称不能为空且长度不能超过 512 字符。".into());
    }
    if image.starts_with('-') {
        return Err("镜像名称不能以 '-' 开头。".into());
    }
    if image.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(
                c,
                ';' | '|' | '&' | '$' | '`' | '(' | ')' | '<' | '>' | '\\' | '\'' | '"'
            )
    }) {
        return Err("镜像名称包含非法字符。".into());
    }
    Ok(image.to_string())
}

fn binary_on_path(name: &str) -> bool {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    #[cfg(target_os = "macos")]
    if let Ok(p) = super::cli_path() {
        dirs.extend(std::env::split_paths(&p));
    }
    if let Some(p) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&p));
    }
    #[cfg(windows)]
    let candidates = [format!("{name}.exe"), name.to_string()];
    #[cfg(not(windows))]
    let candidates = [name.to_string()];
    for dir in dirs {
        for cand in &candidates {
            let full = dir.join(cand);
            if Path::new(&full).is_file() {
                return true;
            }
        }
    }
    false
}

pub fn detect_local_scanners() -> Vec<String> {
    let mut found = Vec::new();
    for bin in ["trivy", "grype"] {
        if binary_on_path(bin) {
            found.push(bin.to_string());
        }
    }
    found
}

fn pod_workload_ref(pod: &Value) -> AffectedWorkload {
    let meta = &pod["metadata"];
    let pod_name = text(&meta["name"]).to_string();
    let namespace = text(&meta["namespace"]).to_string();
    let uid = text(&meta["uid"]).to_string();
    if let Some(owner) = meta["ownerReferences"].as_array().and_then(|arr| arr.first()) {
        let owner_kind = text(&owner["kind"]);
        let owner_name = text(&owner["name"]);
        let owner_uid = text(&owner["uid"]);
        if !owner_kind.is_empty() && !owner_name.is_empty() {
            let (kind, resource_kind, name) = match owner_kind {
                "ReplicaSet" => {
                    // Strip trailing ReplicaSet pod-template-hash when present to link to Deployment
                    let dep_name = owner_name
                        .rsplit_once('-')
                        .map(|(prefix, _)| prefix)
                        .unwrap_or(owner_name);
                    ("Deployment", "deployments", dep_name)
                }
                "StatefulSet" => ("StatefulSet", "statefulSets", owner_name),
                "DaemonSet" => ("DaemonSet", "daemonSets", owner_name),
                "Job" => ("Job", "jobs", owner_name),
                _ => (owner_kind, "pods", pod_name.as_str()),
            };
            return AffectedWorkload {
                kind: kind.to_string(),
                resource_kind: resource_kind.to_string(),
                name: name.to_string(),
                namespace,
                uid: if resource_kind == "pods" {
                    uid
                } else {
                    owner_uid.to_string()
                },
            };
        }
    }
    AffectedWorkload {
        kind: "Pod".into(),
        resource_kind: "pods".into(),
        name: pod_name,
        namespace,
        uid,
    }
}

fn image_match_key(image: &str) -> String {
    let no_digest = image.split('@').next().unwrap_or(image);
    no_digest
        .trim()
        .trim_start_matches("docker.io/library/")
        .trim_start_matches("docker.io/")
        .to_ascii_lowercase()
}

#[allow(clippy::too_many_arguments)]
pub fn build_security_center_report(
    namespace: &str,
    trivy_operator_detected: bool,
    local_scanners: Vec<String>,
    vuln_reports: &[Value],
    pods: &[Value],
    cluster_role_bindings: &[Value],
    cluster_roles: &[Value],
    warnings: Vec<String>,
) -> SecurityCenterReport {
    // 1. Index running container images -> affected workloads
    let mut image_workloads: BTreeMap<String, (String, String, Vec<AffectedWorkload>)> =
        BTreeMap::new();
    let mut normalized_index: HashMap<String, Vec<AffectedWorkload>> = HashMap::new();

    for pod in pods {
        let pod_ns = text(&pod["metadata"]["namespace"]).to_string();
        let workload = pod_workload_ref(pod);
        for field in ["containers", "initContainers", "ephemeralContainers"] {
            if let Some(list) = pod["spec"][field].as_array() {
                for container in list {
                    let img = text(&container["image"]).trim();
                    if img.is_empty() {
                        continue;
                    }
                    let entry = image_workloads
                        .entry(img.to_string())
                        .or_insert_with(|| (img.to_string(), pod_ns.clone(), Vec::new()));
                    if !entry.2.contains(&workload) {
                        entry.2.push(workload.clone());
                    }
                    let norm = image_match_key(img);
                    let norm_vec = normalized_index.entry(norm).or_default();
                    if !norm_vec.contains(&workload) {
                        norm_vec.push(workload.clone());
                    }
                }
            }
        }
    }

    // 2. Parse Trivy Operator VulnerabilityReports
    let mut cves: Vec<CveFinding> = Vec::new();
    let mut seen_cve_keys: HashSet<(String, String, String, String)> = HashSet::new();
    let mut image_map: BTreeMap<String, ImageSummary> = BTreeMap::new();

    // Seed with cached local image scans when present
    let cached_scans: HashMap<String, ImageScanResult> = IMAGE_SCAN_CACHE
        .get()
        .and_then(|m| m.lock().ok())
        .map(|g| g.clone())
        .unwrap_or_default();

    for report in vuln_reports {
        let meta = &report["metadata"];
        let rep_name = text(&meta["name"]).to_string();
        let rep_ns = text(&meta["namespace"]).to_string();
        let rep_labels = &meta["labels"];
        let artifact = &report["report"]["artifact"];
        let repo = text(&artifact["repository"]);
        let tag = text(&artifact["tag"]);
        let registry = text(&report["report"]["registry"]["server"]);
        let full_image = if !registry.is_empty() && !repo.starts_with(registry) {
            if tag.is_empty() {
                format!("{registry}/{repo}")
            } else {
                format!("{registry}/{repo}:{tag}")
            }
        } else if tag.is_empty() {
            repo.to_string()
        } else {
            format!("{repo}:{tag}")
        };
        if full_image.trim().is_empty() {
            continue;
        }
        let mut affected = normalized_index
            .get(&image_match_key(&full_image))
            .cloned()
            .unwrap_or_default();
        let res_kind_lbl = text(&rep_labels["trivy-operator.resource.kind"]);
        let res_name_lbl = text(&rep_labels["trivy-operator.resource.name"]);
        if affected.is_empty() && !res_name_lbl.is_empty() {
            let resource_kind = match res_kind_lbl {
                "Deployment" | "ReplicaSet" => "deployments",
                "StatefulSet" => "statefulSets",
                "DaemonSet" => "daemonSets",
                "Job" => "jobs",
                _ => "pods",
            };
            affected.push(AffectedWorkload {
                kind: if res_kind_lbl.is_empty() {
                    "Workload".into()
                } else {
                    res_kind_lbl.into()
                },
                resource_kind: resource_kind.into(),
                name: res_name_lbl.into(),
                namespace: rep_ns.clone(),
                uid: String::new(),
            });
        }

        let summary_entry = image_map
            .entry(full_image.clone())
            .or_insert_with(|| ImageSummary {
                image: full_image.clone(),
                namespace: rep_ns.clone(),
                source: "trivy-operator".into(),
                counts: SecuritySeverityCounts::default(),
                affected_workloads: affected.clone(),
                findings: Vec::new(),
            });

        if let Some(vulns) = report["report"]["vulnerabilities"].as_array() {
            for v in vulns {
                let cve_id = text(&v["vulnerabilityID"]).to_string();
                if cve_id.is_empty() {
                    continue;
                }
                let pkg = text(&v["resource"]).to_string();
                let installed = text(&v["installedVersion"]).to_string();
                let dedup_key = (
                    cve_id.clone(),
                    full_image.clone(),
                    pkg.clone(),
                    installed.clone(),
                );
                if !seen_cve_keys.insert(dedup_key) {
                    continue;
                }
                let severity = normalize_severity(text(&v["severity"]));
                let finding = CveFinding {
                    cve_id,
                    severity: severity.clone(),
                    score: v["score"].as_f64(),
                    package_name: pkg,
                    installed_version: installed,
                    fixed_version: text(&v["fixedVersion"]).to_string(),
                    title: text(&v["title"]).to_string(),
                    image: full_image.clone(),
                    namespace: rep_ns.clone(),
                    report_name: rep_name.clone(),
                    affected_workloads: affected.clone(),
                };
                summary_entry.counts.bump(&severity);
                summary_entry.findings.push(finding.clone());
                cves.push(finding);
            }
        } else if let Some(s) = report["report"]["summary"].as_object() {
            summary_entry.counts.critical +=
                s.get("criticalCount").and_then(Value::as_u64).unwrap_or(0) as usize;
            summary_entry.counts.high +=
                s.get("highCount").and_then(Value::as_u64).unwrap_or(0) as usize;
            summary_entry.counts.medium +=
                s.get("mediumCount").and_then(Value::as_u64).unwrap_or(0) as usize;
            summary_entry.counts.low +=
                s.get("lowCount").and_then(Value::as_u64).unwrap_or(0) as usize;
            summary_entry.counts.unknown +=
                s.get("unknownCount").and_then(Value::as_u64).unwrap_or(0) as usize;
        }
    }

    // 3. Ensure every running Pod image is visible in `images` (using local scan cache if available)
    for (img, (_, ns, workloads)) in image_workloads {
        let already_covered = image_map
            .keys()
            .any(|k| image_match_key(k) == image_match_key(&img));
        if already_covered {
            continue;
        }
        if let Some(scan) = cached_scans.get(&img) {
            let mut findings = scan.findings.clone();
            for f in &mut findings {
                f.namespace = ns.clone();
                f.affected_workloads = workloads.clone();
                cves.push(f.clone());
            }
            image_map.insert(
                img.clone(),
                ImageSummary {
                    image: img,
                    namespace: ns,
                    source: format!("local-{}", scan.scanner),
                    counts: scan.counts.clone(),
                    affected_workloads: workloads,
                    findings,
                },
            );
        } else {
            image_map.insert(
                img.clone(),
                ImageSummary {
                    image: img,
                    namespace: ns,
                    source: "unscanned".into(),
                    counts: SecuritySeverityCounts::default(),
                    affected_workloads: workloads,
                    findings: Vec::new(),
                },
            );
        }
    }

    let mut cve_counts = SecuritySeverityCounts::default();
    for img in image_map.values() {
        cve_counts.critical += img.counts.critical;
        cve_counts.high += img.counts.high;
        cve_counts.medium += img.counts.medium;
        cve_counts.low += img.counts.low;
        cve_counts.unknown += img.counts.unknown;
    }

    cves.sort_by(|a, b| {
        severity_rank(&a.severity)
            .cmp(&severity_rank(&b.severity))
            .then_with(|| a.cve_id.cmp(&b.cve_id))
    });
    cves.truncate(MAX_CVES);

    let mut images: Vec<ImageSummary> = image_map.into_values().collect();
    images.sort_by(|a, b| {
        (b.counts.critical, b.counts.high, b.counts.medium, &a.image).cmp(&(
            a.counts.critical,
            a.counts.high,
            a.counts.medium,
            &b.image,
        ))
    });

    // 4. Configuration & RBAC Baseline Compliance Audit
    let mut compliance: Vec<ComplianceFinding> = Vec::new();
    let mut add_finding = |f: ComplianceFinding| {
        if compliance.len() < MAX_COMPLIANCE {
            compliance.push(f);
        }
    };

    for pod in pods {
        let meta = &pod["metadata"];
        let pod_name = text(&meta["name"]).to_string();
        let pod_ns = text(&meta["namespace"]).to_string();
        let pod_uid = text(&meta["uid"]).to_string();
        let spec = &pod["spec"];
        let pod_sec = &spec["securityContext"];
        let pod_non_root = pod_sec["runAsNonRoot"].as_bool() == Some(true);

        let host_flags: Vec<&str> = [
            ("hostNetwork", spec["hostNetwork"].as_bool() == Some(true)),
            ("hostPID", spec["hostPID"].as_bool() == Some(true)),
            ("hostIPC", spec["hostIPC"].as_bool() == Some(true)),
        ]
        .into_iter()
        .filter_map(|(k, v)| v.then_some(k))
        .collect();
        if !host_flags.is_empty() {
            add_finding(ComplianceFinding {
                id: format!("host-ns/{pod_ns}/{pod_name}"),
                severity: "high".into(),
                category: "pod-security".into(),
                rule_code: "K8S-HOST-NS".into(),
                resource_kind: "pods".into(),
                name: pod_name.clone(),
                namespace: pod_ns.clone(),
                uid: pod_uid.clone(),
                summary: format!("共享宿主机命名空间（{}）", host_flags.join(", ")),
                remediation: "关闭 hostNetwork / hostPID / hostIPC，改用常规 Service 与 Pod 隔离网络。".into(),
            });
        }

        if let Some(containers) = spec["containers"].as_array() {
            for container in containers {
                let cname = text(&container["name"]);
                let sec = &container["securityContext"];
                if sec["privileged"].as_bool() == Some(true) {
                    add_finding(ComplianceFinding {
                        id: format!("priv/{pod_ns}/{pod_name}/{cname}"),
                        severity: "critical".into(),
                        category: "pod-security".into(),
                        rule_code: "K8S-PRIVILEGED".into(),
                        resource_kind: "pods".into(),
                        name: pod_name.clone(),
                        namespace: pod_ns.clone(),
                        uid: pod_uid.clone(),
                        summary: format!("容器 {cname} 以特权模式（privileged: true）运行"),
                        remediation: "移除 privileged: true，仅按需授予最小 Linux capabilities 并设置 drop: [ALL]。".into(),
                    });
                }
                if sec["allowPrivilegeEscalation"].as_bool() == Some(true) {
                    add_finding(ComplianceFinding {
                        id: format!("privesc/{pod_ns}/{pod_name}/{cname}"),
                        severity: "medium".into(),
                        category: "pod-security".into(),
                        rule_code: "K8S-ALLOW-PRIV-ESC".into(),
                        resource_kind: "pods".into(),
                        name: pod_name.clone(),
                        namespace: pod_ns.clone(),
                        uid: pod_uid.clone(),
                        summary: format!("容器 {cname} 显式允许提权（allowPrivilegeEscalation: true）"),
                        remediation: "在 securityContext 中显式设置 allowPrivilegeEscalation: false。".into(),
                    });
                }
                let run_as_zero = sec["runAsUser"].as_i64() == Some(0)
                    || (sec["runAsUser"].is_null() && pod_sec["runAsUser"].as_i64() == Some(0));
                let container_non_root = sec["runAsNonRoot"].as_bool() == Some(true);
                if run_as_zero || (!pod_non_root && !container_non_root) {
                    add_finding(ComplianceFinding {
                        id: format!("root/{pod_ns}/{pod_name}/{cname}"),
                        severity: "medium".into(),
                        category: "pod-security".into(),
                        rule_code: "K8S-RUN-AS-ROOT".into(),
                        resource_kind: "pods".into(),
                        name: pod_name.clone(),
                        namespace: pod_ns.clone(),
                        uid: pod_uid.clone(),
                        summary: if run_as_zero {
                            format!("容器 {cname} 以 UID 0（root）运行")
                        } else {
                            format!("容器 {cname} 未强制设置 runAsNonRoot: true")
                        },
                        remediation: "在 Pod 或容器 securityContext 中配置 runAsNonRoot: true 并指定非零 runAsUser。".into(),
                    });
                }
                let res = &container["resources"];
                let has_req = res["requests"]["cpu"].is_string()
                    && res["requests"]["memory"].is_string();
                let has_lim =
                    res["limits"]["cpu"].is_string() && res["limits"]["memory"].is_string();
                if !has_req || !has_lim {
                    add_finding(ComplianceFinding {
                        id: format!("limits/{pod_ns}/{pod_name}/{cname}"),
                        severity: "low".into(),
                        category: "resources".into(),
                        rule_code: "K8S-NO-LIMITS".into(),
                        resource_kind: "pods".into(),
                        name: pod_name.clone(),
                        namespace: pod_ns.clone(),
                        uid: pod_uid.clone(),
                        summary: format!("容器 {cname} 缺少完整的 CPU/内存 requests 或 limits"),
                        remediation: "补充 resources.requests 与 resources.limits（cpu & memory），防止单容器耗尽节点资源。".into(),
                    });
                }
            }
        }
    }

    // RBAC baseline: non-system cluster-admin bindings
    for crb in cluster_role_bindings {
        let crb_name = text(&crb["metadata"]["name"]);
        let crb_uid = text(&crb["metadata"]["uid"]).to_string();
        if crb_name.starts_with("system:") || crb_name == "cluster-admin" {
            continue;
        }
        if text(&crb["roleRef"]["name"]) == "cluster-admin" {
            let subjects: Vec<String> = crb["subjects"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| {
                            let n = text(&s["name"]);
                            if n.is_empty() || n.starts_with("system:") {
                                None
                            } else {
                                Some(format!("{}:{n}", text(&s["kind"])))
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !subjects.is_empty() {
                add_finding(ComplianceFinding {
                    id: format!("rbac-admin/{crb_name}"),
                    severity: "high".into(),
                    category: "rbac".into(),
                    rule_code: "K8S-RBAC-CLUSTER-ADMIN".into(),
                    resource_kind: "clusterRoleBindings".into(),
                    name: crb_name.to_string(),
                    namespace: String::new(),
                    uid: crb_uid,
                    summary: format!(
                        "ClusterRoleBinding 将 cluster-admin 授予 {}",
                        subjects.join(", ")
                    ),
                    remediation: "遵循最小权限原则，改用命名空间级 RoleBinding 或精细化的自定义 ClusterRole。".into(),
                });
            }
        }
    }

    // RBAC baseline: wildcard ClusterRoles
    for cr in cluster_roles {
        let cr_name = text(&cr["metadata"]["name"]);
        let cr_uid = text(&cr["metadata"]["uid"]).to_string();
        if cr_name.starts_with("system:")
            || matches!(cr_name, "cluster-admin" | "admin" | "edit" | "view")
        {
            continue;
        }
        let has_wildcard = cr["rules"].as_array().is_some_and(|rules| {
            rules.iter().any(|rule| {
                let any_verb = rule["verbs"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|x| x.as_str() == Some("*")));
                let any_res = rule["resources"]
                    .as_array()
                    .is_some_and(|r| r.iter().any(|x| x.as_str() == Some("*")));
                any_verb && any_res
            })
        });
        if has_wildcard {
            add_finding(ComplianceFinding {
                id: format!("rbac-wild/{cr_name}"),
                severity: "high".into(),
                category: "rbac".into(),
                rule_code: "K8S-RBAC-WILDCARD".into(),
                resource_kind: "clusterRoles".into(),
                name: cr_name.to_string(),
                namespace: String::new(),
                uid: cr_uid,
                summary: "自定义 ClusterRole 同时授予 verbs=* 与 resources=* 通配权限".into(),
                remediation: "将通配符拆分为显式允许的 API group、资源与最小动词集合。".into(),
            });
        }
    }

    compliance.sort_by(|a, b| {
        severity_rank(&a.severity)
            .cmp(&severity_rank(&b.severity))
            .then_with(|| a.rule_code.cmp(&b.rule_code))
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut audit_counts = SecuritySeverityCounts::default();
    for item in &compliance {
        audit_counts.bump(&item.severity);
    }

    let penalty = (cve_counts.critical * 12
        + cve_counts.high * 4
        + cve_counts.medium
        + audit_counts.critical * 15
        + audit_counts.high * 8
        + audit_counts.medium * 2
        + audit_counts.low / 2)
        .min(100);
    let score = (100_usize.saturating_sub(penalty)) as u8;

    SecurityCenterReport {
        namespace: namespace.to_string(),
        score,
        trivy_operator_detected,
        local_scanners,
        cve_counts,
        audit_counts,
        images,
        cves,
        compliance,
        combined_roles: build_combined_roles(cluster_roles, cluster_role_bindings, &[], &[]),
        warnings,
    }
}

pub fn build_combined_roles(
    cluster_roles: &[Value],
    cluster_role_bindings: &[Value],
    roles: &[Value],
    role_bindings: &[Value],
) -> Vec<CombinedRoleSummary> {
    let mut subjects_by_role: HashMap<(String, String, String), Vec<String>> = HashMap::new();
    let mut register_binding = |binding: &Value, binding_ns: &str| {
        let role_kind = text(&binding["roleRef"]["kind"]).to_string();
        let role_name = text(&binding["roleRef"]["name"]).to_string();
        if role_name.is_empty() {
            return;
        }
        let role_ns = if role_kind == "Role" {
            binding_ns.to_string()
        } else {
            String::new()
        };
        let entry = subjects_by_role
            .entry((role_kind, role_ns, role_name))
            .or_default();
        if let Some(subs) = binding["subjects"].as_array() {
            for s in subs {
                let sname = text(&s["name"]);
                if sname.is_empty() {
                    continue;
                }
                let skind = text(&s["kind"]);
                let sns = text(&s["namespace"]);
                let formatted = if sns.is_empty() {
                    format!("{skind}:{sname}")
                } else {
                    format!("{skind}:{sns}/{sname}")
                };
                if !entry.contains(&formatted) && entry.len() < 40 {
                    entry.push(formatted);
                }
            }
        }
    };
    for crb in cluster_role_bindings {
        register_binding(crb, "");
    }
    for rb in role_bindings {
        register_binding(rb, text(&rb["metadata"]["namespace"]));
    }

    let mut out = Vec::new();
    let mut inspect_role = |item: &Value, is_cluster: bool| {
        let name = text(&item["metadata"]["name"]).to_string();
        if name.is_empty() || name.starts_with("system:") {
            return;
        }
        let ns = if is_cluster {
            String::new()
        } else {
            text(&item["metadata"]["namespace"]).to_string()
        };
        let uid = text(&item["metadata"]["uid"]).to_string();
        let kind = if is_cluster { "ClusterRole" } else { "Role" };
        let resource_kind = if is_cluster { "clusterRoles" } else { "roles" };
        let rules = item["rules"].as_array();
        let rule_count = rules.map(Vec::len).unwrap_or(0);
        let mut flags: Vec<String> = Vec::new();
        let mut push_flag = |flag: &str| {
            if !flags.iter().any(|f| f == flag) {
                flags.push(flag.to_string());
            }
        };
        if is_cluster && name == "cluster-admin" {
            push_flag("cluster-admin");
        }
        if let Some(rules) = rules {
            for rule in rules {
                let verbs: Vec<&str> = rule["verbs"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let resources: Vec<&str> = rule["resources"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let has_star_verb = verbs.contains(&"*");
                let has_star_res = resources.contains(&"*");
                if has_star_verb && has_star_res {
                    push_flag("wildcard-*/*");
                } else if has_star_verb {
                    push_flag("wildcard-verbs");
                }
                if resources.contains(&"secrets")
                    && (has_star_verb
                        || verbs.iter().any(|v| matches!(*v, "get" | "list" | "watch")))
                {
                    push_flag("secrets-read");
                }
                if resources.contains(&"pods/exec") || resources.contains(&"pods/attach") {
                    push_flag("pods-exec");
                }
                if verbs
                    .iter()
                    .any(|v| matches!(*v, "escalate" | "bind" | "impersonate"))
                {
                    push_flag("privilege-escalation");
                }
            }
        }
        let subjects = subjects_by_role
            .get(&(kind.to_string(), ns.clone(), name.clone()))
            .cloned()
            .unwrap_or_default();
        let risk_level = if flags.iter().any(|f| matches!(f.as_str(), "cluster-admin" | "wildcard-*/*" | "privilege-escalation")) {
            "critical"
        } else if flags.iter().any(|f| matches!(f.as_str(), "secrets-read" | "pods-exec" | "wildcard-verbs")) {
            "high"
        } else if !subjects.is_empty() && rule_count > 10 {
            "medium"
        } else {
            "low"
        };
        out.push(CombinedRoleSummary {
            id: format!("{kind}:{ns}:{name}"),
            kind: kind.to_string(),
            resource_kind: resource_kind.to_string(),
            name,
            namespace: ns,
            uid,
            rule_count,
            subject_count: subjects.len(),
            subjects,
            risk_level: risk_level.to_string(),
            risk_flags: flags,
        });
    };

    for cr in cluster_roles {
        inspect_role(cr, true);
    }
    for r in roles {
        inspect_role(r, false);
    }

    out.sort_by(|a, b| {
        severity_rank(&a.risk_level)
            .cmp(&severity_rank(&b.risk_level))
            .then_with(|| b.subject_count.cmp(&a.subject_count))
            .then_with(|| a.name.cmp(&b.name))
    });
    out.truncate(250);
    out
}

pub fn parse_trivy_json(image: &str, raw: &Value) -> Result<ImageScanResult, String> {
    let mut counts = SecuritySeverityCounts::default();
    let mut findings = Vec::new();
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    if let Some(results) = raw["Results"].as_array() {
        for res in results {
            if let Some(vulns) = res["Vulnerabilities"].as_array() {
                for v in vulns {
                    let cve_id = text(&v["VulnerabilityID"]).to_string();
                    if cve_id.is_empty() {
                        continue;
                    }
                    let pkg = text(&v["PkgName"]).to_string();
                    let installed = text(&v["InstalledVersion"]).to_string();
                    if !seen.insert((cve_id.clone(), pkg.clone(), installed.clone())) {
                        continue;
                    }
                    let severity = normalize_severity(text(&v["Severity"]));
                    counts.bump(&severity);
                    let cvss = v["CVSS"]
                        .as_object()
                        .and_then(|m| m.values().find_map(|entry| entry["V3Score"].as_f64()));
                    findings.push(CveFinding {
                        cve_id,
                        severity,
                        score: cvss,
                        package_name: pkg,
                        installed_version: installed,
                        fixed_version: text(&v["FixedVersion"]).to_string(),
                        title: text(&v["Title"]).to_string(),
                        image: image.to_string(),
                        namespace: String::new(),
                        report_name: "local-trivy".into(),
                        affected_workloads: Vec::new(),
                    });
                }
            }
        }
    }
    findings.sort_by(|a, b| {
        severity_rank(&a.severity)
            .cmp(&severity_rank(&b.severity))
            .then_with(|| a.cve_id.cmp(&b.cve_id))
    });
    findings.truncate(MAX_CVES);
    Ok(ImageScanResult {
        image: image.to_string(),
        scanner: "trivy".into(),
        cached: false,
        counts,
        findings,
    })
}

pub fn parse_grype_json(image: &str, raw: &Value) -> Result<ImageScanResult, String> {
    let mut counts = SecuritySeverityCounts::default();
    let mut findings = Vec::new();
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    if let Some(matches) = raw["matches"].as_array() {
        for m in matches {
            let vuln = &m["vulnerability"];
            let artifact = &m["artifact"];
            let cve_id = text(&vuln["id"]).to_string();
            if cve_id.is_empty() {
                continue;
            }
            let pkg = text(&artifact["name"]).to_string();
            let installed = text(&artifact["version"]).to_string();
            if !seen.insert((cve_id.clone(), pkg.clone(), installed.clone())) {
                continue;
            }
            let severity = normalize_severity(text(&vuln["severity"]));
            counts.bump(&severity);
            let fixed = vuln["fix"]["versions"]
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let score = vuln["cvss"]
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|c| c["metrics"]["baseScore"].as_f64());
            findings.push(CveFinding {
                cve_id,
                severity,
                score,
                package_name: pkg,
                installed_version: installed,
                fixed_version: fixed,
                title: text(&vuln["description"]).chars().take(180).collect(),
                image: image.to_string(),
                namespace: String::new(),
                report_name: "local-grype".into(),
                affected_workloads: Vec::new(),
            });
        }
    }
    findings.sort_by(|a, b| {
        severity_rank(&a.severity)
            .cmp(&severity_rank(&b.severity))
            .then_with(|| a.cve_id.cmp(&b.cve_id))
    });
    findings.truncate(MAX_CVES);
    Ok(ImageScanResult {
        image: image.to_string(),
        scanner: "grype".into(),
        cached: false,
        counts,
        findings,
    })
}

async fn run_scanner_cli(program: &str, args: &[&str]) -> Result<Value, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(target_os = "macos")]
    if let Ok(path) = super::cli_path() {
        cmd.env("PATH", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动本地扫描器 {program}：{e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let res = tokio::time::timeout(Duration::from_secs(SCAN_TIMEOUT_SECS), async {
        let (out_bytes, err_bytes) = tokio::join!(
            crate::scheduler::actions_local_kube::read_and_drain_capped(stdout, SCAN_OUTPUT_CAP),
            crate::scheduler::actions_local_kube::read_and_drain_capped(stderr, 64 * 1024),
        );
        let status = child.wait().await.map_err(|e| e.to_string())?;
        Ok::<_, String>((out_bytes, err_bytes, status.success()))
    })
    .await
    .map_err(|_| format!("{program} 镜像扫描超时（{SCAN_TIMEOUT_SECS}s）。"))??;
    let (out_bytes, err_bytes, ok) = res;
    if !ok && out_bytes.is_empty() {
        let err_text = String::from_utf8_lossy(&err_bytes).trim().to_string();
        return Err(format!("{program} 扫描失败：{err_text}"));
    }
    serde_json::from_slice(&out_bytes)
        .map_err(|e| format!("解析 {program} JSON 输出失败：{e}"))
}

#[tauri::command]
pub async fn kube_security_center_report(
    scope: Scope,
    profiles: State<'_, aks::Profiles>,
) -> Result<SecurityCenterReport, String> {
    let bound = scope.bind(&profiles)?;
    let fingerprint = bound.tool_config().await?;
    let ns = bound.namespace.as_str();

    let vuln_path = api_list_path(
        "/apis/aquasecurity.github.io/v1alpha1",
        ns,
        "vulnerabilityreports?limit=500&resourceVersion=0",
    );
    let pods_path = api_list_path("/api/v1", ns, "pods?limit=500&resourceVersion=0");
    let crb_path = "/apis/rbac.authorization.k8s.io/v1/clusterrolebindings?limit=500&resourceVersion=0";
    let cr_path = "/apis/rbac.authorization.k8s.io/v1/clusterroles?limit=500&resourceVersion=0";
    let roles_path = api_list_path("/apis/rbac.authorization.k8s.io/v1", ns, "roles?limit=500&resourceVersion=0");
    let rb_path = api_list_path("/apis/rbac.authorization.k8s.io/v1", ns, "rolebindings?limit=500&resourceVersion=0");

    let (vuln_res, pods_res, crb_res, cr_res, roles_res, rb_res) = tokio::join!(
        bound.raw_api(&vuln_path, FETCH_LIMIT, None, fingerprint),
        bound.raw_api(&pods_path, FETCH_LIMIT, None, fingerprint),
        bound.raw_api(crb_path, FETCH_LIMIT, None, fingerprint),
        bound.raw_api(cr_path, FETCH_LIMIT, None, fingerprint),
        bound.raw_api(&roles_path, FETCH_LIMIT, None, fingerprint),
        bound.raw_api(&rb_path, FETCH_LIMIT, None, fingerprint),
    );

    let mut warnings = Vec::new();
    let (trivy_operator_detected, vuln_reports) = match vuln_res {
        Ok(bytes) => match json(&bytes) {
            Ok(v) => (true, v["items"].as_array().cloned().unwrap_or_default()),
            Err(e) => {
                warnings.push(format!("VulnerabilityReports: {e}"));
                (false, Vec::new())
            }
        },
        Err(e) => {
            let not_installed =
                e.contains("404") || e.contains("NotFound") || e.contains("the server could not find");
            if !not_installed {
                warnings.push(format!("VulnerabilityReports: {e}"));
            }
            (false, Vec::new())
        }
    };

    let parse_items = |res: Result<Vec<u8>, String>, label: &str, warnings: &mut Vec<String>| match res {
        Ok(bytes) => match json(&bytes) {
            Ok(v) => v["items"].as_array().cloned().unwrap_or_default(),
            Err(e) => {
                warnings.push(format!("{label}: {e}"));
                Vec::new()
            }
        },
        Err(e) => {
            warnings.push(format!("{label}: {e}"));
            Vec::new()
        }
    };

    let pods = parse_items(pods_res, "Pods", &mut warnings);
    let crbs = parse_items(crb_res, "ClusterRoleBindings", &mut warnings);
    let crs = parse_items(cr_res, "ClusterRoles", &mut warnings);
    let roles = parse_items(roles_res, "Roles", &mut warnings);
    let rbs = parse_items(rb_res, "RoleBindings", &mut warnings);
    let local_scanners = detect_local_scanners();

    let mut report = build_security_center_report(
        ns,
        trivy_operator_detected,
        local_scanners,
        &vuln_reports,
        &pods,
        &crbs,
        &crs,
        warnings,
    );
    report.combined_roles = build_combined_roles(&crs, &crbs, &roles, &rbs);
    Ok(report)
}

#[tauri::command]
pub async fn kube_security_scan_image(image: String) -> Result<ImageScanResult, String> {
    let clean = validate_image_ref(&image)?;
    {
        let cache = IMAGE_SCAN_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock() {
            if let Some(hit) = guard.get(&clean) {
                let mut cloned = hit.clone();
                cloned.cached = true;
                return Ok(cloned);
            }
        }
    }
    let scanners = detect_local_scanners();
    let result = if scanners.iter().any(|s| s == "trivy") {
        let val = run_scanner_cli(
            "trivy",
            &["image", "--format", "json", "--quiet", "--scanners", "vuln", "--no-progress", &clean],
        )
        .await?;
        parse_trivy_json(&clean, &val)?
    } else if scanners.iter().any(|s| s == "grype") {
        let val = run_scanner_cli("grype", &[&clean, "-o", "json", "-q"]).await?;
        parse_grype_json(&clean, &val)?
    } else {
        return Err(
            "本机未检测到 trivy 或 grype CLI。请安装 Trivy（brew install trivy）或在集群中部署 Trivy Operator。"
                .into(),
        );
    };

    let cache = IMAGE_SCAN_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= SCAN_CACHE_CAP {
            guard.clear();
        }
        guard.insert(clean, result.clone());
    }
    Ok(result)
}

fn sarif_level(severity: &str) -> &'static str {
    match severity {
        "critical" | "high" => "error",
        "medium" => "warning",
        _ => "note",
    }
}

pub fn build_sarif_v210(report: &SecurityCenterReport) -> String {
    let mut rules_map: BTreeMap<String, Value> = BTreeMap::new();
    let mut results: Vec<Value> = Vec::new();

    for cve in &report.cves {
        rules_map.entry(cve.cve_id.clone()).or_insert_with(|| {
            serde_json::json!({
                "id": cve.cve_id,
                "shortDescription": {
                    "text": if cve.title.is_empty() {
                        format!("{} vulnerability in {}", cve.severity.to_uppercase(), cve.package_name)
                    } else {
                        cve.title.clone()
                    }
                },
                "properties": {
                    "severity": cve.severity,
                    "cvss": cve.score,
                }
            })
        });
        let fix_hint = if cve.fixed_version.is_empty() {
            "no fixed version reported".to_string()
        } else {
            format!("upgrade to {}", cve.fixed_version)
        };
        results.push(serde_json::json!({
            "ruleId": cve.cve_id,
            "level": sarif_level(&cve.severity),
            "message": {
                "text": format!(
                    "{} ({}) in {}@{} inside image {} ({})",
                    cve.cve_id,
                    cve.severity.to_uppercase(),
                    cve.package_name,
                    cve.installed_version,
                    cve.image,
                    fix_hint
                )
            },
            "locations": [{
                "physicalLocation": {
                    "artifactLocation": {
                        "uri": format!("container://{}", cve.image)
                    }
                }
            }]
        }));
    }

    for item in &report.compliance {
        rules_map.entry(item.rule_code.clone()).or_insert_with(|| {
            serde_json::json!({
                "id": item.rule_code,
                "shortDescription": { "text": item.summary },
                "help": { "text": item.remediation },
                "properties": {
                    "category": item.category,
                    "severity": item.severity,
                }
            })
        });
        let uri = if item.namespace.is_empty() {
            format!("k8s://{}/{}", item.resource_kind, item.name)
        } else {
            format!("k8s://{}/{}/{}", item.namespace, item.resource_kind, item.name)
        };
        results.push(serde_json::json!({
            "ruleId": item.rule_code,
            "level": sarif_level(&item.severity),
            "message": {
                "text": format!("{} — {}", item.summary, item.remediation)
            },
            "locations": [{
                "physicalLocation": {
                    "artifactLocation": { "uri": uri }
                }
            }]
        }));
    }

    let rules: Vec<Value> = rules_map.into_values().collect();
    let doc = serde_json::json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "Conch Security Center",
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": "https://github.com/Aimer-zero/conch-public",
                    "rules": rules
                }
            },
            "results": results
        }]
    });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".into())
}

pub fn build_cyclonedx_sbom(report: &SecurityCenterReport) -> String {
    let mut components: Vec<Value> = Vec::new();
    let mut seen_pkgs: HashSet<(String, String)> = HashSet::new();
    let mut vuln_entries: Vec<Value> = Vec::new();

    for img in &report.images {
        let img_ref = format!("pkg:oci/{}", img.image.replace(':', "@"));
        components.push(serde_json::json!({
            "type": "container",
            "bom-ref": img_ref,
            "name": img.image,
            "properties": [
                { "name": "conch:namespace", "value": img.namespace },
                { "name": "conch:scannerSource", "value": img.source },
                { "name": "conch:workloads", "value": img.affected_workloads.iter().map(|w| format!("{}/{}", w.kind, w.name)).collect::<Vec<_>>().join(", ") }
            ]
        }));
    }

    for cve in &report.cves {
        let pkg_key = (cve.package_name.clone(), cve.installed_version.clone());
        let pkg_ref = format!("pkg:generic/{}@{}", cve.package_name, cve.installed_version);
        if !cve.package_name.is_empty() && seen_pkgs.insert(pkg_key) {
            components.push(serde_json::json!({
                "type": "library",
                "bom-ref": pkg_ref,
                "name": cve.package_name,
                "version": cve.installed_version,
                "purl": pkg_ref
            }));
        }
        let mut rating = serde_json::json!({
            "severity": cve.severity
        });
        if let Some(score) = cve.score {
            rating["score"] = serde_json::json!(score);
        }
        vuln_entries.push(serde_json::json!({
            "id": cve.cve_id,
            "description": if cve.title.is_empty() {
                format!("Vulnerability in {}@{}", cve.package_name, cve.installed_version)
            } else {
                cve.title.clone()
            },
            "recommendation": if cve.fixed_version.is_empty() {
                "Monitor upstream vendor advisory".to_string()
            } else {
                format!("Upgrade {} to {}", cve.package_name, cve.fixed_version)
            },
            "ratings": [rating],
            "affects": [{ "ref": pkg_ref }]
        }));
    }

    let doc = serde_json::json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "timestamp": chrono::Utc::now().to_rfc3339(),
            "tools": {
                "components": [{
                    "type": "application",
                    "name": "Conch Security Center",
                    "version": env!("CARGO_PKG_VERSION")
                }]
            },
            "properties": [
                { "name": "conch:namespace", "value": if report.namespace.is_empty() { "all" } else { &report.namespace } },
                { "name": "conch:securityScore", "value": report.score.to_string() }
            ]
        },
        "components": components,
        "vulnerabilities": vuln_entries
    });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".into())
}

pub fn build_compliance_markdown(report: &SecurityCenterReport) -> String {
    let mut lines = vec![
        "# Kubernetes Security & Compliance Report".to_string(),
        String::new(),
        format!(
            "- **Namespace**: `{}`",
            if report.namespace.is_empty() { "All Namespaces" } else { &report.namespace }
        ),
        format!("- **Security Score**: **{}/100**", report.score),
        format!(
            "- **Trivy Operator**: {}",
            if report.trivy_operator_detected { "Detected" } else { "Not detected" }
        ),
        format!(
            "- **CVEs**: Critical {} · High {} · Medium {} · Low {}",
            report.cve_counts.critical,
            report.cve_counts.high,
            report.cve_counts.medium,
            report.cve_counts.low
        ),
        format!(
            "- **Compliance Findings**: Critical {} · High {} · Medium {} · Low {}",
            report.audit_counts.critical,
            report.audit_counts.high,
            report.audit_counts.medium,
            report.audit_counts.low
        ),
        String::new(),
    ];

    if !report.cves.is_empty() {
        lines.push("## Image Vulnerabilities (CVEs)".into());
        lines.push(String::new());
        lines.push("| Severity | CVE | Package | Installed | Fixed | Image |".into());
        lines.push("| --- | --- | --- | --- | --- | --- |".into());
        for c in report.cves.iter().take(100) {
            lines.push(format!(
                "| {} | {} | {} | {} | {} | `{}` |",
                c.severity.to_uppercase(),
                c.cve_id,
                c.package_name,
                c.installed_version,
                if c.fixed_version.is_empty() { "-" } else { &c.fixed_version },
                c.image
            ));
        }
        lines.push(String::new());
    }

    if !report.compliance.is_empty() {
        lines.push("## Compliance & Pod Security Baseline".into());
        lines.push(String::new());
        for item in report.compliance.iter().take(100) {
            let target = if item.namespace.is_empty() {
                item.name.clone()
            } else {
                format!("{}/{}", item.namespace, item.name)
            };
            lines.push(format!(
                "- **[{} · {}]** `{}` — {} ({})",
                item.severity.to_uppercase(),
                item.rule_code,
                target,
                item.summary,
                item.remediation
            ));
        }
        lines.push(String::new());
    }

    if !report.combined_roles.is_empty() {
        lines.push("## RBAC Combined Roles Risk Matrix".into());
        lines.push(String::new());
        lines.push("| Risk | Kind | Role | Namespace | Subjects | Flags |".into());
        lines.push("| --- | --- | --- | --- | --- | --- |".into());
        for r in report.combined_roles.iter().take(100) {
            lines.push(format!(
                "| {} | {} | `{}` | {} | {} | {} |",
                r.risk_level.to_uppercase(),
                r.kind,
                r.name,
                if r.namespace.is_empty() { "-" } else { &r.namespace },
                r.subject_count,
                if r.risk_flags.is_empty() { "-".to_string() } else { r.risk_flags.join(", ") }
            ));
        }
    }

    lines.join("\n")
}

#[tauri::command]
pub fn kube_security_export_sarif(report: SecurityCenterReport) -> Result<String, String> {
    Ok(build_sarif_v210(&report))
}

#[tauri::command]
pub fn kube_security_export_sbom(report: SecurityCenterReport) -> Result<String, String> {
    Ok(build_cyclonedx_sbom(&report))
}

#[tauri::command]
pub fn kube_security_export_markdown(report: SecurityCenterReport) -> Result<String, String> {
    Ok(build_compliance_markdown(&report))
}
