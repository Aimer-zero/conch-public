use super::*;
use crate::kube::{aks, json, text, PodRef, Scope};
use serde::Serialize;
use serde_json::Value;

#[derive(Serialize)]
pub struct ConfigValues {
    pub(super) entries: Vec<(String, String)>,
    pub(super) limited: bool,
}

pub(super) fn require_identity(value: &Value, target: &PodRef) -> Result<(), String> {
    if value["metadata"]["name"] != target.name || value["metadata"]["uid"] != target.uid {
        return Err("资源已被替换，请刷新列表并重新选择。".into());
    }
    Ok(())
}

pub(super) async fn read_config_values(scope: Scope, target: PodRef) -> Result<ConfigValues, String> {
    target
        .validate()
        .map_err(|_| "ConfigMap 标识无效。".to_string())?;
    let value = scope
        .get_json(&format!("configmaps/{}", target.name))
        .await?;
    require_identity(&value, &target)?;
    let mut entries = Vec::new();
    let mut remaining = 64 * 1024;
    let mut limited = false;
    for (key, value) in value["data"].as_object().into_iter().flatten() {
        let content = text(value);
        if entries.len() >= PAGE || remaining < key.len() {
            limited = true;
            break;
        }
        remaining -= key.len();
        let mut end = remaining.min(content.len());
        while !content.is_char_boundary(end) {
            end -= 1;
        }
        remaining -= end;
        entries.push((key.clone(), content[..end].into()));
        if end < content.len() {
            limited = true;
            break;
        }
    }
    Ok(ConfigValues { entries, limited })
}

#[tauri::command]
pub async fn kube_config_values(
    scope: Scope,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<ConfigValues, String> {
    read_config_values(scope.bind(&profiles)?, target).await
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SecretEntry {
    pub(super) key: String,
    pub(super) value: String,
    pub(super) binary: bool,
    pub(super) bytes: usize,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SecretValues {
    pub(super) entries: Vec<SecretEntry>,
    pub(super) limited: bool,
}

pub(super) fn decode_secret_values(value: &Value, target: &PodRef) -> Result<SecretValues, String> {
    use base64::Engine;
    require_identity(value, target)?;
    let mut entries = Vec::new();
    let mut remaining = 64 * 1024;
    let mut limited = false;
    let mut pairs: Vec<(&String, &Value)> = value["data"]
        .as_object()
        .into_iter()
        .flatten()
        .collect();
    pairs.sort_by(|(a, _), (b, _)| a.cmp(b));
    for (key, raw) in pairs {
        if entries.len() >= PAGE || remaining < key.len() {
            limited = true;
            break;
        }
        remaining -= key.len();
        let encoded: String = text(raw).chars().filter(|c| !c.is_whitespace()).collect();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded.as_bytes())
            .map_err(|_| format!("Secret 键 {key} 的 Base64 内容无效。"))?;
        let bytes = decoded.len();
        if let Ok(content) = String::from_utf8(decoded) {
            if content.bytes().any(|b| b == 0) {
                entries.push(SecretEntry {
                    key: key.clone(),
                    value: String::new(),
                    binary: true,
                    bytes,
                });
                continue;
            }
            let mut end = remaining.min(content.len());
            while !content.is_char_boundary(end) {
                end -= 1;
            }
            remaining -= end;
            entries.push(SecretEntry {
                key: key.clone(),
                value: content[..end].into(),
                binary: false,
                bytes,
            });
            if end < content.len() {
                limited = true;
                break;
            }
        } else {
            entries.push(SecretEntry {
                key: key.clone(),
                value: String::new(),
                binary: true,
                bytes,
            });
        }
    }
    Ok(SecretValues { entries, limited })
}

pub(super) async fn read_secret_values(scope: Scope, target: PodRef) -> Result<SecretValues, String> {
    target
        .validate()
        .map_err(|_| "Secret 标识无效。".to_string())?;
    let value = scope
        .get_json(&format!("secrets/{}", target.name))
        .await?;
    decode_secret_values(&value, &target)
}

#[tauri::command]
pub async fn kube_secret_values(
    scope: Scope,
    target: PodRef,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<SecretValues, String> {
    read_secret_values(scope.bind(&profiles)?, target).await
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccessReviewResult {
    pub(super) allowed: bool,
    pub(super) denied: bool,
    pub(super) reason: String,
    pub(super) evaluation_error: String,
}

pub(super) fn build_ssar_payload(
    verb: &str,
    resource: &str,
    group: Option<&str>,
    subresource: Option<&str>,
    namespace: &str,
    name: Option<&str>,
) -> Result<serde_json::Value, String> {
    let verb = verb.trim();
    let raw_resource = resource.trim();
    if verb.is_empty() || raw_resource.is_empty() {
        return Err("请填写要检查的动作（verb）和资源名称（resource）。".into());
    }
    let (res, sub) = if let Some((r, s)) = raw_resource.split_once('/') {
        (r.trim(), Some(s.trim()))
    } else {
        (raw_resource, subresource.map(str::trim).filter(|s| !s.is_empty()))
    };
    let mut attrs = serde_json::json!({
        "verb": verb,
        "resource": res,
        "group": group.map(str::trim).unwrap_or(""),
    });
    if !namespace.trim().is_empty() {
        attrs["namespace"] = serde_json::json!(namespace.trim());
    }
    if let Some(sub) = sub.filter(|s| !s.is_empty()) {
        attrs["subresource"] = serde_json::json!(sub);
    }
    if let Some(name) = name.map(str::trim).filter(|s| !s.is_empty()) {
        attrs["name"] = serde_json::json!(name);
    }
    Ok(serde_json::json!({
        "apiVersion": "authorization.k8s.io/v1",
        "kind": "SelfSubjectAccessReview",
        "spec": { "resourceAttributes": attrs }
    }))
}

pub(super) fn parse_ssar_response(value: &Value) -> AccessReviewResult {
    let status = &value["status"];
    AccessReviewResult {
        allowed: status["allowed"] == true,
        denied: status["denied"] == true,
        reason: text(&status["reason"]).into(),
        evaluation_error: text(&status["evaluationError"]).into(),
    }
}

#[tauri::command]
pub async fn kube_access_review(
    scope: Scope,
    verb: String,
    resource: String,
    group: Option<String>,
    subresource: Option<String>,
    name: Option<String>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<AccessReviewResult, String> {
    let payload = build_ssar_payload(
        &verb,
        &resource,
        group.as_deref(),
        subresource.as_deref(),
        &scope.namespace,
        name.as_deref(),
    )?;
    let body = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let scope = scope.bind(&profiles)?;
    let resp = json(
        &scope
            .raw_request(
                "create",
                "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
                64 * 1024,
                Some(&body),
                None,
            )
            .await?,
    )?;
    Ok(parse_ssar_response(&resp))
}
