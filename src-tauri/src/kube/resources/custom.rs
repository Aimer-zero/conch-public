use super::*;
use crate::kube::{aks, json, text, Page, PodRef, Scope, PAGE};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_CUSTOM_COLUMNS: usize = 6;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomColumnSpec {
    pub name: String,
    #[serde(rename = "jsonPath")]
    pub json_path: String,
}

#[derive(Serialize)]
pub struct CustomPage {
    #[serde(flatten)]
    pub(super) page: Page<Row>,
    #[serde(rename = "columnLabels", skip_serializing_if = "Option::is_none")]
    pub(super) column_labels: Option<Vec<String>>,
    #[serde(rename = "defaultColumnSpecs", skip_serializing_if = "Option::is_none")]
    pub(super) default_column_specs: Option<Vec<CustomColumnSpec>>,
}

impl std::ops::Deref for CustomPage {
    type Target = Page<Row>;
    fn deref(&self) -> &Self::Target {
        &self.page
    }
}

#[derive(Clone, Debug)]
pub(super) struct PrinterColumn {
    pub(super) name: String,
    pub(super) json_path: String,
    pub(super) priority: i64,
}

pub(super) fn normalize_custom_columns(
    cols: Option<Vec<CustomColumnSpec>>,
) -> Result<Vec<PrinterColumn>, String> {
    let Some(cols) = cols else {
        return Ok(Vec::new());
    };
    if cols.len() > MAX_CUSTOM_COLUMNS {
        return Err(format!("自定义列最多支持 {MAX_CUSTOM_COLUMNS} 列。"));
    }
    let mut out = Vec::with_capacity(cols.len());
    for col in cols {
        let name = col.name.trim().to_owned();
        let json_path = col.json_path.trim().to_owned();
        if name.is_empty() || json_path.is_empty() {
            return Err("自定义列的名称与 JSONPath 均不能为空。".into());
        }
        if name.chars().count() > 64 || json_path.chars().count() > 256 {
            return Err("自定义列名称或 JSONPath 过长。".into());
        }
        if name.chars().any(char::is_control) || json_path.chars().any(char::is_control) {
            return Err("自定义列包含非法控制字符。".into());
        }
        out.push(PrinterColumn {
            name,
            json_path,
            priority: 0,
        });
    }
    Ok(out)
}

pub(super) fn extract_printer_columns(version: &Value) -> Vec<PrinterColumn> {
    let mut cols: Vec<PrinterColumn> = objects(&version["additionalPrinterColumns"])
        .filter_map(|col| {
            let name = text(&col["name"]).trim().to_owned();
            let json_path = text(&col["jsonPath"]).trim().to_owned();
            if name.is_empty() || json_path.is_empty() {
                return None;
            }
            Some(PrinterColumn {
                name,
                json_path,
                priority: col["priority"].as_i64().unwrap_or(0),
            })
        })
        .collect();
    cols.sort_by_key(|col| col.priority != 0);
    cols
}

pub(super) fn format_jsonpath_value(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "true" } else { "false" }.into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(format_jsonpath_value)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(_) => serde_json::to_string(val).unwrap_or_default(),
    }
}

pub(super) fn eval_crd_jsonpath(root: &Value, expr: &str) -> String {
    let mut current: Vec<&Value> = vec![root];
    let trimmed = expr.trim();
    let expr = trimmed.strip_prefix('$').unwrap_or(trimmed);
    let bytes = expr.as_bytes();
    let mut i = 0;
    while i < bytes.len() && !current.is_empty() {
        match bytes[i] {
            b'.' => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                let mut key = String::new();
                while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'[' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 1;
                    }
                    key.push(bytes[i] as char);
                    i += 1;
                }
                if key == "*" {
                    current = current
                        .into_iter()
                        .flat_map(|v| match v {
                            Value::Object(map) => map.values().collect::<Vec<_>>(),
                            Value::Array(arr) => arr.iter().collect::<Vec<_>>(),
                            _ => Vec::new(),
                        })
                        .collect();
                } else if !key.is_empty() {
                    current = current
                        .into_iter()
                        .filter_map(|v| v.as_object().and_then(|map| map.get(&key)))
                        .collect();
                }
            }
            b'[' => {
                let start = i + 1;
                let mut depth = 1usize;
                let mut quote: Option<u8> = None;
                let mut j = start;
                while j < bytes.len() && depth > 0 {
                    let c = bytes[j];
                    if let Some(q) = quote {
                        if c == b'\\' && j + 1 < bytes.len() {
                            j += 2;
                            continue;
                        }
                        if c == q {
                            quote = None;
                        }
                    } else if c == b'\'' || c == b'"' {
                        quote = Some(c);
                    } else if c == b'[' {
                        depth += 1;
                    } else if c == b']' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    j += 1;
                }
                let inner = expr[start..j].trim();
                i = if j < bytes.len() { j + 1 } else { bytes.len() };
                if inner == "*" {
                    current = current
                        .into_iter()
                        .flat_map(|v| v.as_array().into_iter().flatten())
                        .collect();
                } else if let Ok(index) = inner.parse::<usize>() {
                    current = current
                        .into_iter()
                        .filter_map(|v| v.as_array().and_then(|arr| arr.get(index)))
                        .collect();
                } else if (inner.starts_with('\'') && inner.ends_with('\''))
                    || (inner.starts_with('"') && inner.ends_with('"'))
                {
                    let key = &inner[1..inner.len().saturating_sub(1)];
                    current = current
                        .into_iter()
                        .filter_map(|v| v.as_object().and_then(|map| map.get(key)))
                        .collect();
                } else if let Some(filter) = inner
                    .strip_prefix("?(")
                    .and_then(|s| s.strip_suffix(')'))
                    .map(str::trim)
                {
                    if let Some((lhs, rhs)) = filter.split_once("==") {
                        let field_path = lhs.trim().strip_prefix('@').unwrap_or(lhs.trim());
                        let expected = rhs.trim().trim_matches(|c| c == '"' || c == '\'');
                        current = current
                            .into_iter()
                            .flat_map(|v| v.as_array().into_iter().flatten())
                            .filter(|item| eval_crd_jsonpath(item, field_path) == expected)
                            .collect();
                    } else {
                        current.clear();
                    }
                } else {
                    current.clear();
                }
            }
            _ => {
                // Handle leading key without dot
                let mut key = String::new();
                while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'[' {
                    key.push(bytes[i] as char);
                    i += 1;
                }
                if !key.is_empty() {
                    current = current
                        .into_iter()
                        .filter_map(|v| v.as_object().and_then(|map| map.get(&key)))
                        .collect();
                }
            }
        }
    }
    current
        .into_iter()
        .map(format_jsonpath_value)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn apply_printer_columns(row: &mut Row, raw: &Value, cols: &[PrinterColumn]) {
    if cols.is_empty() {
        return;
    }
    for (idx, col) in cols.iter().take(3).enumerate() {
        row.columns[idx] = eval_crd_jsonpath(raw, &col.json_path);
    }
    if cols.len() > 3 {
        let extra = cols[3..]
            .iter()
            .map(|col| format!("{}: {}", col.name, eval_crd_jsonpath(raw, &col.json_path)))
            .collect::<Vec<_>>()
            .join("\n");
        row.details.push(("扩展列", extra));
    }
}

pub(super) fn printer_column_labels(cols: &[PrinterColumn]) -> Option<Vec<String>> {
    if cols.is_empty() {
        return None;
    }
    let defaults = ["阶段", "标签数", "创建时间"];
    let mut labels = Vec::with_capacity(3);
    for (idx, default) in defaults.iter().enumerate() {
        if let Some(col) = cols.get(idx) {
            labels.push(col.name.clone());
        } else {
            labels.push((*default).to_owned());
        }
    }
    Some(labels)
}

#[derive(Clone)]
struct CachedCrdMeta {
    group: String,
    plural: String,
    version: String,
    scope_kind: String,
    default_cols: Vec<PrinterColumn>,
    cached_at: std::time::Instant,
}

static CRD_META_CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, CachedCrdMeta>>> =
    std::sync::OnceLock::new();

fn crd_meta_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, CachedCrdMeta>> {
    CRD_META_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub(in crate::kube) async fn read_custom_instances(
    scope: Scope,
    target: PodRef,
    custom_columns: Option<Vec<CustomColumnSpec>>,
) -> Result<CustomPage, String> {
    target.validate()?;
    let user_cols = normalize_custom_columns(custom_columns)?;
    let cache_key = format!(
        "{}::{}::{}::{}",
        scope.connection_id.as_deref().unwrap_or(""),
        scope.profile.as_deref().unwrap_or(""),
        scope.context,
        target.uid
    );
    let cached = crd_meta_cache()
        .lock()
        .ok()
        .and_then(|guard| guard.get(&cache_key).cloned())
        .filter(|entry| entry.cached_at.elapsed() < std::time::Duration::from_secs(300));
    let meta = if let Some(hit) = cached {
        hit
    } else {
        let path = format!("{DEFINITIONS}/{}", target.name);
        let definition = json(&scope.get_api(&path, 16 * 1024 * 1024).await?)?;
        require_identity(&definition, &target)?;
        let spec = &definition["spec"];
        let group = text(&spec["group"]).to_owned();
        let plural = text(&spec["names"]["plural"]).to_owned();
        let version_obj = objects(&spec["versions"])
            .filter(|version| version["served"] == true)
            .max_by_key(|version| version["storage"] == true);
        let version = version_obj
            .map(|version| text(&version["name"]).to_owned())
            .unwrap_or_default();
        if group.len() > 253 || !group.split('.').all(label) || !label(&plural) || !label(&version) {
            return Err("该自定义资源没有可用的 API 版本。".into());
        }
        let default_cols = version_obj.map(extract_printer_columns).unwrap_or_default();
        let entry = CachedCrdMeta {
            group,
            plural,
            version,
            scope_kind: text(&spec["scope"]).to_owned(),
            default_cols,
            cached_at: std::time::Instant::now(),
        };
        if let Ok(mut guard) = crd_meta_cache().lock() {
            if guard.len() >= 256 {
                guard.retain(|_, v| v.cached_at.elapsed() < std::time::Duration::from_secs(300));
                if guard.len() >= 256 {
                    guard.clear();
                }
            }
            guard.insert(cache_key, entry.clone());
        }
        entry
    };
    let default_column_specs = if meta.default_cols.is_empty() {
        None
    } else {
        Some(
            meta.default_cols
                .iter()
                .take(MAX_CUSTOM_COLUMNS)
                .map(|c| CustomColumnSpec {
                    name: c.name.clone(),
                    json_path: c.json_path.clone(),
                })
                .collect(),
        )
    };
    let active_cols = if user_cols.is_empty() {
        &meta.default_cols
    } else {
        &user_cols
    };
    let api = format!("/apis/{}/{}", meta.group, meta.version);
    let resource = format!("{}?limit={PAGE}", meta.plural);
    let route = match meta.scope_kind.as_str() {
        "Namespaced" => scope.collection_path(&api, &resource)?,
        "Cluster" => format!("{api}/{resource}"),
        _ => return Err("自定义资源的作用域无效。".into()),
    };
    let value = scope.list_pages(&route).await?;
    let mut items = Vec::new();
    for raw in list(&value)? {
        let mut item = row(Kind::CustomInstances, raw)?;
        apply_printer_columns(&mut item, raw, active_cols);
        items.push(item);
    }
    let page = Page {
        items,
        limited: crate::kube::continuation(&value).is_some(),
        cursor: None,
        resource_version: crate::kube::resource_version(&value),
    };
    Ok(CustomPage {
        page,
        column_labels: printer_column_labels(active_cols),
        default_column_specs,
    })
}

#[tauri::command]
pub async fn kube_custom_instances(
    scope: Scope,
    target: PodRef,
    custom_columns: Option<Vec<CustomColumnSpec>>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<CustomPage, String> {
    read_custom_instances(scope.bind(&profiles)?, target, custom_columns).await
}

// ── Live CRD OpenAPI v3 Schema Extraction (for YAML Autocomplete & Hover Docs) ──

const SCHEMA_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(300);
const MAX_SCHEMA_CACHE: usize = 64;
const MAX_SCHEMA_DEPTH: usize = 6;
const MAX_SCHEMA_FIELDS: usize = 500;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KubeCrdSchemaField {
    pub key: String,
    pub field_type: String,
    pub description: String,
    pub enum_values: Vec<String>,
    pub required: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubeCrdSchemaResponse {
    pub crd_name: String,
    pub api_version: String,
    pub kind: String,
    pub paths: std::collections::BTreeMap<String, Vec<KubeCrdSchemaField>>,
    pub field_count: usize,
    pub cached: bool,
}

static CRD_SCHEMA_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, (KubeCrdSchemaResponse, std::time::Instant)>>,
> = std::sync::OnceLock::new();

fn crd_schema_cache() -> &'static std::sync::Mutex<
    std::collections::HashMap<String, (KubeCrdSchemaResponse, std::time::Instant)>,
> {
    CRD_SCHEMA_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn summarize_openapi_type(prop: &Value) -> String {
    let base = prop.get("type").and_then(Value::as_str).unwrap_or("");
    if base == "array" {
        let item_t = prop
            .get("items")
            .and_then(|it| it.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("any");
        return format!("{item_t}[]");
    }
    if !base.is_empty() {
        return base.to_string();
    }
    if prop.get("x-kubernetes-int-or-string").and_then(Value::as_bool) == Some(true) {
        return "int|string".to_string();
    }
    if prop.get("x-kubernetes-preserve-unknown-fields").and_then(Value::as_bool) == Some(true) {
        return "any".to_string();
    }
    if prop.get("properties").is_some() {
        return "object".to_string();
    }
    "any".to_string()
}

fn truncate_doc(raw: &str) -> String {
    let clean: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() <= 220 {
        clean
    } else {
        let mut s: String = clean.chars().take(217).collect();
        s.push_str("...");
        s
    }
}

pub(super) fn extract_openapi_schema_paths(
    node: &Value,
    prefix: &str,
    depth: usize,
    out: &mut std::collections::BTreeMap<String, Vec<KubeCrdSchemaField>>,
    total: &mut usize,
) {
    if depth > MAX_SCHEMA_DEPTH || *total >= MAX_SCHEMA_FIELDS {
        return;
    }
    let Some(props) = node.get("properties").and_then(Value::as_object) else {
        return;
    };
    let required_set: std::collections::HashSet<&str> = node
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();

    let mut fields = Vec::new();
    for (key, prop) in props {
        if *total >= MAX_SCHEMA_FIELDS {
            break;
        }
        // Skip noisy read-only status subtree at root level to save budget for editable spec fields
        if prefix.is_empty() && key == "status" {
            continue;
        }
        let field_type = summarize_openapi_type(prop);
        let description = prop
            .get("description")
            .and_then(Value::as_str)
            .map(truncate_doc)
            .unwrap_or_default();
        let enum_values: Vec<String> = prop
            .get("enum")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(b.to_string()),
                _ => None,
            })
            .take(24)
            .collect();
        let required = required_set.contains(key.as_str());
        fields.push(KubeCrdSchemaField {
            key: key.clone(),
            field_type,
            description,
            enum_values,
            required,
        });
        *total += 1;

        let child_prefix = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        if prop.get("properties").is_some() {
            extract_openapi_schema_paths(prop, &child_prefix, depth + 1, out, total);
        } else if let Some(items) = prop.get("items") {
            if items.get("properties").is_some() {
                extract_openapi_schema_paths(items, &child_prefix, depth + 1, out, total);
            }
        }
    }
    if !fields.is_empty() {
        fields.sort_by(|a, b| b.required.cmp(&a.required).then_with(|| a.key.cmp(&b.key)));
        out.insert(prefix.to_string(), fields);
    }
}

pub(super) fn parse_crd_schema_value(
    definition: &Value,
    requested_version: Option<&str>,
) -> Result<KubeCrdSchemaResponse, String> {
    let crd_name = text(&definition["metadata"]["name"]).to_owned();
    let spec = &definition["spec"];
    let group = text(&spec["group"]).to_owned();
    let kind = text(&spec["names"]["kind"]).to_owned();
    let versions: Vec<&Value> = objects(&spec["versions"]).collect();
    let chosen = requested_version
        .and_then(|rv| versions.iter().copied().find(|v| text(&v["name"]) == rv))
        .or_else(|| {
            versions
                .iter()
                .copied()
                .filter(|v| v["served"] == true)
                .max_by_key(|v| v["storage"] == true)
        })
        .or_else(|| versions.first().copied())
        .ok_or_else(|| "CRD 未包含任何可用版本。".to_string())?;
    let ver_name = text(&chosen["name"]).to_owned();
    let api_version = if group.is_empty() {
        ver_name
    } else {
        format!("{group}/{ver_name}")
    };
    let root_schema = &chosen["schema"]["openAPIV3Schema"];
    let mut paths = std::collections::BTreeMap::new();
    let mut field_count = 0usize;
    extract_openapi_schema_paths(root_schema, "", 0, &mut paths, &mut field_count);
    Ok(KubeCrdSchemaResponse {
        crd_name,
        api_version,
        kind,
        paths,
        field_count,
        cached: false,
    })
}

fn is_builtin_k8s_group(group: &str) -> bool {
    group.is_empty()
        || matches!(
            group,
            "apps"
                | "batch"
                | "policy"
                | "autoscaling"
                | "networking.k8s.io"
                | "rbac.authorization.k8s.io"
                | "storage.k8s.io"
                | "admissionregistration.k8s.io"
                | "coordination.k8s.io"
                | "discovery.k8s.io"
                | "node.k8s.io"
                | "scheduling.k8s.io"
                | "certificates.k8s.io"
        )
}

#[tauri::command]
pub async fn kube_crd_schema(
    scope: Scope,
    crd_name: Option<String>,
    api_version: Option<String>,
    kind: Option<String>,
    profiles: tauri::State<'_, aks::Profiles>,
) -> Result<KubeCrdSchemaResponse, String> {
    let bound = scope.bind(&profiles)?;
    let explicit_name = crd_name.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let av = api_version.as_deref().map(str::trim).unwrap_or("");
    let knd = kind.as_deref().map(str::trim).unwrap_or("");
    let (group, req_ver) = match av.split_once('/') {
        Some((g, v)) => (g.trim(), Some(v.trim()).filter(|s| !s.is_empty())),
        None => ("", None),
    };

    if explicit_name.is_none() && (is_builtin_k8s_group(group) || knd.is_empty()) {
        return Ok(KubeCrdSchemaResponse {
            crd_name: String::new(),
            api_version: av.to_string(),
            kind: knd.to_string(),
            paths: std::collections::BTreeMap::new(),
            field_count: 0,
            cached: true,
        });
    }

    let cache_key = format!(
        "{}::{}::{}::{}",
        bound.connection_id.as_deref().unwrap_or(""),
        bound.context,
        explicit_name.unwrap_or(""),
        format_args!("{av}|{knd}")
    );
    if let Some((mut hit, at)) = crd_schema_cache()
        .lock()
        .ok()
        .and_then(|g| g.get(&cache_key).cloned())
    {
        if at.elapsed() < SCHEMA_CACHE_TTL {
            hit.cached = true;
            return Ok(hit);
        }
    }

    let resolved_name = if let Some(name) = explicit_name {
        name.to_string()
    } else {
        // Resolve CRD metadata name by matching `(spec.group, spec.names.kind)` cleanly
        let list_bytes = bound
            .get_api(&format!("{DEFINITIONS}?limit={PAGE}&resourceVersion=0"), 32 * 1024 * 1024)
            .await?;
        #[derive(Deserialize)]
        struct MinList {
            #[serde(default)]
            items: Vec<MinCrd>,
        }
        #[derive(Deserialize)]
        struct MinCrd {
            #[serde(default)]
            metadata: MinMeta,
            #[serde(default)]
            spec: MinSpec,
        }
        #[derive(Default, Deserialize)]
        struct MinMeta {
            #[serde(default)]
            name: String,
        }
        #[derive(Default, Deserialize)]
        struct MinSpec {
            #[serde(default)]
            group: String,
            #[serde(default)]
            names: MinNames,
        }
        #[derive(Default, Deserialize)]
        struct MinNames {
            #[serde(default)]
            kind: String,
        }
        let parsed: MinList = serde_json::from_slice(&list_bytes)
            .map_err(|_| "Kubernetes 返回了无效的 CRD 列表".to_string())?;
        let found = parsed
            .items
            .into_iter()
            .find(|c| c.spec.group.eq_ignore_ascii_case(group) && c.spec.names.kind.eq_ignore_ascii_case(knd));
        match found {
            Some(c) if !c.metadata.name.is_empty() => c.metadata.name,
            _ => {
                return Ok(KubeCrdSchemaResponse {
                    crd_name: String::new(),
                    api_version: av.to_string(),
                    kind: knd.to_string(),
                    paths: std::collections::BTreeMap::new(),
                    field_count: 0,
                    cached: false,
                });
            }
        }
    };

    if resolved_name.len() > 253 || !resolved_name.split('.').all(label) {
        return Err("无效的 CRD 名称。".into());
    }
    let path = format!("{DEFINITIONS}/{resolved_name}");
    let definition = json(&bound.get_api(&path, 16 * 1024 * 1024).await?)?;
    let resp = parse_crd_schema_value(&definition, req_ver)?;

    if let Ok(mut guard) = crd_schema_cache().lock() {
        if guard.len() >= MAX_SCHEMA_CACHE {
            guard.retain(|_, (_, at)| at.elapsed() < SCHEMA_CACHE_TTL);
            if guard.len() >= MAX_SCHEMA_CACHE {
                guard.clear();
            }
        }
        guard.insert(cache_key, (resp.clone(), std::time::Instant::now()));
    }
    Ok(resp)
}
