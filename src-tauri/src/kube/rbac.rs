//! Effective RBAC permission matrix resolver for ServiceAccount / User / Group subjects.

use super::{aks, json, label, text, Scope};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use tauri::State;

const FETCH_LIMIT: usize = 16 * 1024 * 1024;
const RBAC_PREFIX: &str = "/apis/rbac.authorization.k8s.io/v1";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RbacPermissionRow {
    pub scope: String,
    pub namespace: String,
    pub api_group: String,
    pub resource: String,
    pub verbs: Vec<String>,
    pub via_role: String,
    pub via_binding: String,
}

fn validate_subject(
    subject_kind: &str,
    subject_name: &str,
    subject_namespace: Option<&str>,
) -> Result<(String, String, Option<String>), String> {
    let kind = subject_kind.trim();
    if !matches!(kind, "ServiceAccount" | "User" | "Group") {
        return Err("主体类型仅支持 ServiceAccount、User 或 Group。".into());
    }
    let name = subject_name.trim();
    if name.is_empty() || name.len() > 253 || name.chars().any(char::is_control) {
        return Err("请输入有效的主体名称。".into());
    }
    let ns = match subject_namespace.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => {
            if !label(v) {
                return Err("主体命名空间格式无效。".into());
            }
            Some(v.to_owned())
        }
        None => None,
    };
    Ok((kind.to_owned(), name.to_owned(), ns))
}

fn subject_matches(
    subject: &Value,
    target_kind: &str,
    target_name: &str,
    target_ns: Option<&str>,
    binding_ns: &str,
) -> bool {
    if text(&subject["kind"]) != target_kind || text(&subject["name"]) != target_name {
        return false;
    }
    if target_kind == "ServiceAccount" {
        let effective_ns = subject["namespace"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(binding_ns);
        if let Some(expected_ns) = target_ns {
            return effective_ns == expected_ns;
        }
    }
    true
}

fn expand_role_rules(
    role: &Value,
    scope_label: &str,
    namespace: &str,
    via_role: &str,
    via_binding: &str,
    out: &mut Vec<RbacPermissionRow>,
) {
    let Some(rules) = role["rules"].as_array() else {
        return;
    };
    for rule in rules {
        let mut verbs: Vec<String> = rule["verbs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        verbs.sort_unstable();
        verbs.dedup();
        if verbs.is_empty() {
            continue;
        }

        let api_groups: Vec<String> = rule["apiGroups"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let resources: Vec<String> = rule["resources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();

        if !resources.is_empty() {
            let groups = if api_groups.is_empty() {
                vec![String::new()]
            } else {
                api_groups
            };
            for group in &groups {
                for res in &resources {
                    out.push(RbacPermissionRow {
                        scope: scope_label.to_owned(),
                        namespace: namespace.to_owned(),
                        api_group: if group.is_empty() { "core".into() } else { group.clone() },
                        resource: res.clone(),
                        verbs: verbs.clone(),
                        via_role: via_role.to_owned(),
                        via_binding: via_binding.to_owned(),
                    });
                }
            }
        }

        // Also capture ClusterRole nonResourceURLs (e.g. /metrics, /healthz).
        if let Some(urls) = rule["nonResourceURLs"].as_array() {
            for url in urls.iter().filter_map(Value::as_str) {
                out.push(RbacPermissionRow {
                    scope: scope_label.to_owned(),
                    namespace: namespace.to_owned(),
                    api_group: "nonResourceURL".into(),
                    resource: url.to_owned(),
                    verbs: verbs.clone(),
                    via_role: via_role.to_owned(),
                    via_binding: via_binding.to_owned(),
                });
            }
        }
    }
}

pub fn compute_effective_rbac(
    subject_kind: &str,
    subject_name: &str,
    subject_namespace: Option<&str>,
    roles: &[Value],
    role_bindings: &[Value],
    cluster_roles: &[Value],
    cluster_role_bindings: &[Value],
) -> Vec<RbacPermissionRow> {
    let mut role_map: HashMap<(&str, &str), &Value> = HashMap::new();
    for role in roles {
        let ns = text(&role["metadata"]["namespace"]);
        let name = text(&role["metadata"]["name"]);
        if !ns.is_empty() && !name.is_empty() {
            role_map.insert((ns, name), role);
        }
    }
    let mut cluster_role_map: HashMap<&str, &Value> = HashMap::new();
    for cr in cluster_roles {
        let name = text(&cr["metadata"]["name"]);
        if !name.is_empty() {
            cluster_role_map.insert(name, cr);
        }
    }

    let mut rows = Vec::new();

    for rb in role_bindings {
        let binding_ns = text(&rb["metadata"]["namespace"]);
        let binding_name = text(&rb["metadata"]["name"]);
        let matched = rb["subjects"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|s| subject_matches(s, subject_kind, subject_name, subject_namespace, binding_ns));
        if !matched {
            continue;
        }
        let ref_kind = text(&rb["roleRef"]["kind"]);
        let ref_name = text(&rb["roleRef"]["name"]);
        let via_binding = format!("RoleBinding/{binding_ns}/{binding_name}");
        match ref_kind {
            "Role" => {
                if let Some(role) = role_map.get(&(binding_ns, ref_name)) {
                    let via_role = format!("Role/{binding_ns}/{ref_name}");
                    expand_role_rules(role, "namespace", binding_ns, &via_role, &via_binding, &mut rows);
                }
            }
            "ClusterRole" => {
                if let Some(cr) = cluster_role_map.get(ref_name) {
                    let via_role = format!("ClusterRole/{ref_name}");
                    expand_role_rules(cr, "namespace", binding_ns, &via_role, &via_binding, &mut rows);
                }
            }
            _ => {}
        }
    }

    for crb in cluster_role_bindings {
        let binding_name = text(&crb["metadata"]["name"]);
        let matched = crb["subjects"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|s| subject_matches(s, subject_kind, subject_name, subject_namespace, ""));
        if !matched {
            continue;
        }
        let ref_kind = text(&crb["roleRef"]["kind"]);
        let ref_name = text(&crb["roleRef"]["name"]);
        if ref_kind == "ClusterRole" {
            if let Some(cr) = cluster_role_map.get(ref_name) {
                let via_role = format!("ClusterRole/{ref_name}");
                let via_binding = format!("ClusterRoleBinding/{binding_name}");
                expand_role_rules(cr, "cluster", "", &via_role, &via_binding, &mut rows);
            }
        }
    }

    rows.sort_by(|a, b| {
        a.scope
            .cmp(&b.scope)
            .then_with(|| a.namespace.cmp(&b.namespace))
            .then_with(|| a.api_group.cmp(&b.api_group))
            .then_with(|| a.resource.cmp(&b.resource))
            .then_with(|| a.via_role.cmp(&b.via_role))
            .then_with(|| a.via_binding.cmp(&b.via_binding))
    });
    rows.dedup();
    rows
}

async fn fetch_rbac_items(
    scope: &Scope,
    path: &str,
    fingerprint: Option<u64>,
) -> Result<Vec<Value>, String> {
    match scope.raw_api(path, FETCH_LIMIT, None, fingerprint).await {
        Ok(bytes) => {
            let val = json(&bytes)?;
            Ok(val["items"].as_array().cloned().unwrap_or_default())
        }
        Err(err) if err.to_ascii_lowercase().contains("forbidden") => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}

#[tauri::command]
pub async fn kube_rbac_effective(
    scope: Scope,
    subject_kind: String,
    subject_name: String,
    subject_namespace: Option<String>,
    profiles: State<'_, aks::Profiles>,
) -> Result<Vec<RbacPermissionRow>, String> {
    let (kind, name, subj_ns) =
        validate_subject(&subject_kind, &subject_name, subject_namespace.as_deref())?;
    let scope = scope.bind(&profiles)?;
    let fingerprint = scope.tool_config().await?;

    let roles_path = if scope.namespace.is_empty() {
        format!("{RBAC_PREFIX}/roles?resourceVersion=0")
    } else if label(&scope.namespace) {
        format!("{RBAC_PREFIX}/namespaces/{}/roles?resourceVersion=0", scope.namespace)
    } else {
        return Err("请选择有效的命名空间。".into());
    };
    let rb_path = if scope.namespace.is_empty() {
        format!("{RBAC_PREFIX}/rolebindings?resourceVersion=0")
    } else {
        format!(
            "{RBAC_PREFIX}/namespaces/{}/rolebindings?resourceVersion=0",
            scope.namespace
        )
    };
    let cr_path = format!("{RBAC_PREFIX}/clusterroles?resourceVersion=0");
    let crb_path = format!("{RBAC_PREFIX}/clusterrolebindings?resourceVersion=0");

    let (roles_res, rb_res, cr_res, crb_res) = tokio::join!(
        fetch_rbac_items(&scope, &roles_path, fingerprint),
        fetch_rbac_items(&scope, &rb_path, fingerprint),
        fetch_rbac_items(&scope, &cr_path, fingerprint),
        fetch_rbac_items(&scope, &crb_path, fingerprint),
    );

    let roles = roles_res?;
    let role_bindings = rb_res?;
    let cluster_roles = cr_res?;
    let cluster_role_bindings = crb_res?;

    Ok(compute_effective_rbac(
        &kind,
        &name,
        subj_ns.as_deref(),
        &roles,
        &role_bindings,
        &cluster_roles,
        &cluster_role_bindings,
    ))
}
