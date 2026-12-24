//! ValidatingAdmissionPolicy CEL expression inspector, static linter, and
//! non-mutating server-side admission dry-run (`?dryRun=All`) evaluator.

use super::{aks, create, json, label, text, Scope};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

const FETCH_LIMIT: usize = 2 * 1024 * 1024;
const CEL_ROOTS: [&str; 7] = [
    "object",
    "oldObject",
    "request",
    "params",
    "authorizer",
    "namespaceObject",
    "variables",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CelLintDiagnostic {
    pub severity: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CelVariableItem {
    pub name: String,
    pub expression: String,
    pub referenced_roots: Vec<String>,
    pub diagnostics: Vec<CelLintDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CelConditionItem {
    pub name: String,
    pub expression: String,
    pub referenced_roots: Vec<String>,
    pub diagnostics: Vec<CelLintDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CelValidationItem {
    pub expression: String,
    pub message: String,
    pub message_expression: String,
    pub reason: String,
    pub referenced_roots: Vec<String>,
    pub diagnostics: Vec<CelLintDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CelPolicyInspection {
    pub name: String,
    pub failure_policy: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param_kind: Option<String>,
    pub resource_rules: Vec<String>,
    pub variables: Vec<CelVariableItem>,
    pub match_conditions: Vec<CelConditionItem>,
    pub validations: Vec<CelValidationItem>,
    pub error_count: usize,
    pub warning_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CelDryRunResult {
    pub admitted: bool,
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub message: String,
}

/// Static CEL syntax & Kubernetes Admission safety analyzer.
pub fn analyze_cel_expression(
    expr: &str,
    has_param_kind: bool,
) -> (Vec<String>, Vec<CelLintDiagnostic>) {
    let trimmed = expr.trim();
    let mut diagnostics = Vec::new();
    let mut roots = Vec::new();

    if trimmed.is_empty() {
        diagnostics.push(CelLintDiagnostic {
            severity: "error".into(),
            message: "CEL expression is empty.".into(),
        });
        return (roots, diagnostics);
    }

    // 1. Check balanced quotes & brackets while skipping string literals and comments
    let mut stack: Vec<char> = Vec::new();
    let mut in_string: Option<char> = None;
    let mut escaped = false;
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(q) = in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_string = None;
            }
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'/') {
            for c in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            in_string = Some(ch);
            continue;
        }
        match ch {
            '(' | '[' | '{' => stack.push(ch),
            ')' => {
                if stack.pop() != Some('(') {
                    diagnostics.push(CelLintDiagnostic {
                        severity: "error".into(),
                        message: "Unmatched closing ')' in CEL expression.".into(),
                    });
                }
            }
            ']' => {
                if stack.pop() != Some('[') {
                    diagnostics.push(CelLintDiagnostic {
                        severity: "error".into(),
                        message: "Unmatched closing ']' in CEL expression.".into(),
                    });
                }
            }
            '}' => {
                if stack.pop() != Some('{') {
                    diagnostics.push(CelLintDiagnostic {
                        severity: "error".into(),
                        message: "Unmatched closing '}' in CEL expression.".into(),
                    });
                }
            }
            _ => {}
        }
    }
    if in_string.is_some() {
        diagnostics.push(CelLintDiagnostic {
            severity: "error".into(),
            message: "Unterminated string literal in CEL expression.".into(),
        });
    }
    if let Some(open) = stack.last() {
        diagnostics.push(CelLintDiagnostic {
            severity: "error".into(),
            message: format!("Unclosed '{open}' delimiter in CEL expression."),
        });
    }

    // 2. Detect referenced Kubernetes CEL roots (token-boundary aware)
    for root in CEL_ROOTS {
        if contains_identifier(trimmed, root) {
            roots.push(root.to_string());
        }
    }

    // 3. Kubernetes Admission safety warnings
    if roots.iter().any(|r| r == "oldObject")
        && !trimmed.contains("oldObject != null")
        && !trimmed.contains("oldObject == null")
        && !trimmed.contains("has(oldObject")
        && !trimmed.contains("UPDATE")
    {
        diagnostics.push(CelLintDiagnostic {
            severity: "warning".into(),
            message: "References `oldObject` without an explicit null/UPDATE guard (null on CREATE)."
                .into(),
        });
    }
    if roots.iter().any(|r| r == "params") && !has_param_kind {
        diagnostics.push(CelLintDiagnostic {
            severity: "warning".into(),
            message: "References `params`, but policy `spec.paramKind` is not configured.".into(),
        });
    }

    (roots, diagnostics)
}

fn contains_identifier(source: &str, ident: &str) -> bool {
    let bytes = source.as_bytes();
    let needle = ident.as_bytes();
    if needle.is_empty() || bytes.len() < needle.len() {
        return false;
    }
    let is_ident_char = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut idx = 0;
    while let Some(pos) = source[idx..].find(ident) {
        let abs = idx + pos;
        let before_ok = abs == 0 || (!is_ident_char(bytes[abs - 1]) && bytes[abs - 1] != b'.');
        let after_pos = abs + needle.len();
        let after_ok = after_pos >= bytes.len() || !is_ident_char(bytes[after_pos]);
        if before_ok && after_ok {
            return true;
        }
        idx = abs + 1;
    }
    false
}

pub fn inspect_policy_value(policy: &Value) -> CelPolicyInspection {
    let name = text(&policy["metadata"]["name"]).to_string();
    let spec = &policy["spec"];
    let failure_policy = {
        let fp = text(&spec["failurePolicy"]);
        if fp.is_empty() {
            "Fail".into()
        } else {
            fp.to_string()
        }
    };
    let param_kind = {
        let pk_ver = text(&spec["paramKind"]["apiVersion"]);
        let pk_kind = text(&spec["paramKind"]["kind"]);
        if pk_kind.is_empty() {
            None
        } else if pk_ver.is_empty() {
            Some(pk_kind.to_string())
        } else {
            Some(format!("{pk_ver}/{pk_kind}"))
        }
    };
    let has_param_kind = param_kind.is_some();

    let resource_rules = spec["matchConstraints"]["resourceRules"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|r| {
                    let groups = r["apiGroups"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(|g| if g.is_empty() { "core" } else { g })
                                .collect::<Vec<_>>()
                                .join(",")
                        })
                        .unwrap_or_else(|| "*".into());
                    let resources = r["resources"]
                        .as_array()
                        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(","))
                        .unwrap_or_else(|| "*".into());
                    let ops = r["operations"]
                        .as_array()
                        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(","))
                        .unwrap_or_else(|| "*".into());
                    format!("{groups}/{resources} ({ops})")
                })
                .collect()
        })
        .unwrap_or_default();

    let mut error_count = 0_usize;
    let mut warning_count = 0_usize;
    let mut count_diags = |diags: &[CelLintDiagnostic]| {
        for d in diags {
            if d.severity == "error" {
                error_count += 1;
            } else {
                warning_count += 1;
            }
        }
    };

    let variables = spec["variables"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|v| {
                    let expr = text(&v["expression"]).to_string();
                    let (roots, diagnostics) = analyze_cel_expression(&expr, has_param_kind);
                    count_diags(&diagnostics);
                    CelVariableItem {
                        name: text(&v["name"]).to_string(),
                        expression: expr,
                        referenced_roots: roots,
                        diagnostics,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let match_conditions = spec["matchConditions"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|mc| {
                    let expr = text(&mc["expression"]).to_string();
                    let (roots, diagnostics) = analyze_cel_expression(&expr, has_param_kind);
                    count_diags(&diagnostics);
                    CelConditionItem {
                        name: text(&mc["name"]).to_string(),
                        expression: expr,
                        referenced_roots: roots,
                        diagnostics,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let mut validations: Vec<CelValidationItem> = spec["validations"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|val| {
                    let expr = text(&val["expression"]).to_string();
                    let (roots, diagnostics) = analyze_cel_expression(&expr, has_param_kind);
                    count_diags(&diagnostics);
                    CelValidationItem {
                        expression: expr,
                        message: text(&val["message"]).to_string(),
                        message_expression: text(&val["messageExpression"]).to_string(),
                        reason: text(&val["reason"]).to_string(),
                        referenced_roots: roots,
                        diagnostics,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    // Also inspect MutatingAdmissionPolicy `spec.mutations[]` CEL expressions!
    if let Some(mutations) = spec["mutations"].as_array() {
        for m in mutations {
            let patch_type = text(&m["patchType"]).to_string();
            let expr = {
                let apply_expr = text(&m["applyConfiguration"]["expression"]);
                let json_expr = text(&m["jsonPatch"]["expression"]);
                if !apply_expr.is_empty() {
                    apply_expr.to_string()
                } else {
                    json_expr.to_string()
                }
            };
            if expr.is_empty() {
                continue;
            }
            let (roots, diagnostics) = analyze_cel_expression(&expr, has_param_kind);
            count_diags(&diagnostics);
            validations.push(CelValidationItem {
                expression: expr,
                message: format!("Mutation ({patch_type})"),
                message_expression: String::new(),
                reason: patch_type,
                referenced_roots: roots,
                diagnostics,
            });
        }
    }

    CelPolicyInspection {
        name,
        failure_policy,
        param_kind,
        resource_rules,
        variables,
        match_conditions,
        validations,
        error_count,
        warning_count,
    }
}

#[tauri::command]
pub async fn kube_cel_inspect_policy(
    scope: Scope,
    name: String,
    mutating: Option<bool>,
    profiles: State<'_, aks::Profiles>,
) -> Result<CelPolicyInspection, String> {
    if !label(&name) {
        return Err("无效的 AdmissionPolicy 名称。".into());
    }
    let bound = scope.bind(&profiles)?;
    let fingerprint = bound.tool_config().await?;
    let bytes = if mutating.unwrap_or(false) {
        let v1beta1 = format!("/apis/admissionregistration.k8s.io/v1beta1/mutatingadmissionpolicies/{name}");
        match bound.raw_api(&v1beta1, FETCH_LIMIT, None, fingerprint).await {
            Ok(b) => b,
            Err(_) => {
                let v1alpha1 = format!("/apis/admissionregistration.k8s.io/v1alpha1/mutatingadmissionpolicies/{name}");
                bound.raw_api(&v1alpha1, FETCH_LIMIT, None, fingerprint).await?
            }
        }
    } else {
        let path = format!("/apis/admissionregistration.k8s.io/v1/validatingadmissionpolicies/{name}");
        bound.raw_api(&path, FETCH_LIMIT, None, fingerprint).await?
    };
    let value = json(&bytes)?;
    Ok(inspect_policy_value(&value))
}

#[tauri::command]
pub async fn kube_cel_dry_run_yaml(
    scope: Scope,
    yaml: String,
    namespace: Option<String>,
    profiles: State<'_, aks::Profiles>,
) -> Result<CelDryRunResult, String> {
    let mut target_scope = scope.bind(&profiles)?;
    if let Some(ns) = namespace.filter(|s| !s.trim().is_empty()) {
        if !label(ns.trim()) {
            return Err("无效的目标命名空间。".into());
        }
        target_scope.namespace = ns.trim().to_string();
    }
    let mut value = create::manifest(&yaml)?;
    let kind = text(&value["kind"]).to_string();
    let name = text(&value["metadata"]["name"]).to_string();
    let api = create::discovery_path(text(&value["apiVersion"]))?;
    let fingerprint = target_scope.tool_config().await?;
    let discovery = json(&target_scope.raw_api(&api, FETCH_LIMIT, None, fingerprint).await?)?;
    let collection_path = create::collection(&discovery, &api, &target_scope, &mut value)?;
    let resolved_ns = text(&value["metadata"]["namespace"]).to_string();
    let payload = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    let dry_run_path = format!("{collection_path}?dryRun=All&fieldValidation=Strict");

    match target_scope
        .raw_request("create", &dry_run_path, FETCH_LIMIT, Some(&payload), fingerprint)
        .await
    {
        Ok(_) => Ok(CelDryRunResult {
            admitted: true,
            kind,
            name,
            namespace: resolved_ns,
            message: "Server-side dry-run admitted (all ValidatingAdmissionPolicy CEL checks passed)."
                .into(),
        }),
        Err(err) => Ok(CelDryRunResult {
            admitted: false,
            kind,
            name,
            namespace: resolved_ns,
            message: err,
        }),
    }
}
