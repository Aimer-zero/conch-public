//! Lightweight Declarative UI Extension Platform + Safe Mode + Crash Auto-Disable.
//!
//! Extensions live in `~/.conch/extensions/<dir>/manifest.json` and declaratively contribute:
//! - Extra columns on Kubernetes tables via safe JSONPath / dot-path extraction
//! - Extra key-value sections on Kubernetes resource Details panels
//! - Custom Command Palette entries (opening a `conch://` deep-link or external URL)
//!
//! Extensions are declarative and cannot run arbitrary code in the renderer.

use crate::ai_tools::conch_home_dir;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::State;

pub const EXTENSIONS_STATE_KEY: &str = "extensions.state.v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionTableColumn {
    pub id: String,
    /// e.g. `"pods" | "deployments" | "nodes" | "services" | "*"`
    pub table_kind: String,
    pub header: String,
    /// Safe dot-path into row details or metadata, e.g. `"details.Image"` or `"namespace"`
    pub field_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionDetailsField {
    pub label: String,
    pub field_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionDetailsSection {
    pub id: String,
    pub resource_kind: String,
    pub title: String,
    #[serde(default)]
    pub fields: Vec<ExtensionDetailsField>,
}

const MAX_PAGE_HTML_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionCommand {
    pub id: String,
    pub title: String,
    /// Must be `conch://...` or `https://...`
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionPage {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// Relative `.html` entry file inside the extension directory (e.g. `"index.html"` or `"pages/slo.html"`).
    pub entry_html: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionRowAction {
    pub id: String,
    /// e.g. `"pods" | "deployments" | "services" | "ingresses" | "*"`
    pub resource_kind: String,
    pub label: String,
    /// Must start with `conch://` or `https://`; supports `{cluster}`, `{namespace}`, `{name}`, `{kind}`.
    pub target_template: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub table_columns: Vec<ExtensionTableColumn>,
    #[serde(default)]
    pub details_sections: Vec<ExtensionDetailsSection>,
    #[serde(default)]
    pub commands: Vec<ExtensionCommand>,
    #[serde(default)]
    pub pages: Vec<ExtensionPage>,
    #[serde(default)]
    pub row_actions: Vec<ExtensionRowAction>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

const ALLOWED_BRIDGE_PERMISSIONS: &[&str] = &[
    "kube:read:pods",
    "kube:read:deployments",
    "kube:read:nodes",
    "kube:read:services",
    "kube:read:events",
    "kube:read:ingresses",
    "kube:read:namespaces",
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionCatalogItem {
    pub manifest: ExtensionManifest,
    pub category: String,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ExtensionOverrideState {
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    crash_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledExtension {
    pub manifest: ExtensionManifest,
    pub path: String,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crash_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionsOverview {
    pub safe_mode: bool,
    pub extensions_dir: String,
    pub extensions: Vec<InstalledExtension>,
}

pub fn is_safe_mode() -> bool {
    std::env::var("CONCH_SAFE_MODE").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        || std::env::args().any(|a| a == "--safe-mode")
}

pub fn extensions_root_dir() -> PathBuf {
    conch_home_dir().join("extensions")
}

fn load_overrides(store: &Store) -> HashMap<String, ExtensionOverrideState> {
    store
        .setting_get(EXTENSIONS_STATE_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_overrides(
    store: &Store,
    map: &HashMap<String, ExtensionOverrideState>,
) -> Result<(), String> {
    let raw = serde_json::to_string(map).map_err(|e| e.to_string())?;
    store.setting_set(EXTENSIONS_STATE_KEY, &raw)
}

fn valid_relative_html_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty()
        || trimmed.len() > 160
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.contains("..")
        || trimmed.contains('\\')
        || !trimmed.ends_with(".html")
    {
        return false;
    }
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
}

pub fn validate_manifest(m: &ExtensionManifest) -> Result<(), String> {
    if m.id.trim().is_empty()
        || m.id.len() > 80
        || !m
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err("扩展 ID 格式无效（仅允许字母、数字、-、_、.）。".into());
    }
    if m.name.trim().is_empty() || m.name.len() > 100 {
        return Err("扩展名称无效。".into());
    }
    if m.version.trim().is_empty() || m.version.len() > 40 {
        return Err("扩展版本号无效。".into());
    }
    for cmd in &m.commands {
        let t = cmd.target.trim();
        if !t.starts_with("conch://") && !t.starts_with("https://") {
            return Err(format!(
                "扩展命令 `{}` 的目标只允许 conch:// 或 https:// 协议。",
                cmd.id
            ));
        }
    }
    for page in &m.pages {
        if page.id.trim().is_empty() || page.title.trim().is_empty() {
            return Err("扩展页面缺少 id 或 title。".into());
        }
        if !valid_relative_html_path(&page.entry_html) {
            return Err(format!(
                "扩展页面 `{}` 的 entryHtml 必须是相对 .html 路径且不得包含路径穿越。",
                page.id
            ));
        }
    }
    for act in &m.row_actions {
        let t = act.target_template.trim();
        if !t.starts_with("conch://") && !t.starts_with("https://") {
            return Err(format!(
                "扩展行操作 `{}` 的目标模板只允许 conch:// 或 https:// 协议。",
                act.id
            ));
        }
    }
    for perm in &m.permissions {
        if !ALLOWED_BRIDGE_PERMISSIONS.contains(&perm.as_str()) {
            return Err(format!(
                "扩展权限 `{perm}` 不在安全只读 K8s Bridge 白名单内。"
            ));
        }
    }
    Ok(())
}

fn scan_extensions_dir(
    root: &Path,
    overrides: &HashMap<String, ExtensionOverrideState>,
    safe_mode: bool,
) -> Vec<InstalledExtension> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join("manifest.json");
        let Ok(raw) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<ExtensionManifest>(&raw) else {
            continue;
        };
        if validate_manifest(&manifest).is_err() {
            continue;
        }
        let ov = overrides.get(&manifest.id);
        let enabled = !safe_mode && ov.map(|s| s.enabled).unwrap_or(true);
        out.push(InstalledExtension {
            path: dir.to_string_lossy().to_string(),
            enabled,
            crash_reason: ov.and_then(|s| s.crash_reason.clone()),
            manifest,
        });
    }
    out.sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name));
    out
}

#[tauri::command]
pub fn extensions_list(store: State<'_, Mutex<Store>>) -> Result<ExtensionsOverview, String> {
    let root = extensions_root_dir();
    let safe_mode = is_safe_mode();
    let s = store.lock().map_err(|e| e.to_string())?;
    let overrides = load_overrides(&s);
    let extensions = scan_extensions_dir(&root, &overrides, safe_mode);
    Ok(ExtensionsOverview {
        safe_mode,
        extensions_dir: root.to_string_lossy().to_string(),
        extensions,
    })
}

#[tauri::command]
pub fn extensions_install_folder(
    store: State<'_, Mutex<Store>>,
    folder_path: String,
) -> Result<ExtensionsOverview, String> {
    let src = PathBuf::from(folder_path.trim());
    let manifest_file = src.join("manifest.json");
    if !manifest_file.is_file() {
        return Err("所选目录缺少 `manifest.json`。".into());
    }
    let raw = fs::read_to_string(&manifest_file).map_err(|e| format!("读取 manifest.json 失败：{e}"))?;
    let manifest: ExtensionManifest =
        serde_json::from_str(&raw).map_err(|e| format!("manifest.json 解析失败：{e}"))?;
    validate_manifest(&manifest)?;

    let root = extensions_root_dir();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let dest = root.join(&manifest.id);
    fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    fs::write(dest.join("manifest.json"), &raw).map_err(|e| e.to_string())?;
    for page in &manifest.pages {
        let src_html = src.join(&page.entry_html);
        if src_html.is_file() {
            let html_bytes = fs::read(&src_html)
                .map_err(|e| format!("读取扩展页面 `{}` 失败：{e}", page.entry_html))?;
            if html_bytes.len() > MAX_PAGE_HTML_BYTES {
                return Err(format!(
                    "扩展页面 `{}` 超过 512 KiB 安全上限。",
                    page.entry_html
                ));
            }
            let dst_html = dest.join(&page.entry_html);
            if let Some(parent) = dst_html.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&dst_html, &html_bytes).map_err(|e| e.to_string())?;
        }
    }

    {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut overrides = load_overrides(&s);
        overrides.insert(
            manifest.id.clone(),
            ExtensionOverrideState {
                enabled: true,
                crash_reason: None,
            },
        );
        save_overrides(&s, &overrides)?;
    }
    extensions_list(store)
}

#[tauri::command]
pub fn extensions_toggle(
    store: State<'_, Mutex<Store>>,
    extension_id: String,
    enabled: bool,
) -> Result<ExtensionsOverview, String> {
    {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut overrides = load_overrides(&s);
        let entry = overrides.entry(extension_id).or_default();
        entry.enabled = enabled;
        if enabled {
            entry.crash_reason = None;
        }
        save_overrides(&s, &overrides)?;
    }
    extensions_list(store)
}

#[tauri::command]
pub fn extensions_report_crash(
    store: State<'_, Mutex<Store>>,
    extension_id: String,
    reason: String,
) -> Result<ExtensionsOverview, String> {
    {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut overrides = load_overrides(&s);
        overrides.insert(
            extension_id,
            ExtensionOverrideState {
                enabled: false,
                crash_reason: Some(reason.chars().take(400).collect()),
            },
        );
        save_overrides(&s, &overrides)?;
    }
    extensions_list(store)
}

#[tauri::command]
pub fn extensions_remove(
    store: State<'_, Mutex<Store>>,
    extension_id: String,
) -> Result<ExtensionsOverview, String> {
    let clean = extension_id.trim();
    if clean.is_empty()
        || clean.contains("..")
        || clean.contains('/')
        || clean.contains('\\')
    {
        return Err("无效的扩展 ID。".into());
    }
    let target = extensions_root_dir().join(clean);
    if target.is_dir() {
        fs::remove_dir_all(&target).map_err(|e| format!("移除扩展目录失败：{e}"))?;
    }
    {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut overrides = load_overrides(&s);
        overrides.remove(clean);
        save_overrides(&s, &overrides)?;
    }
    extensions_list(store)
}

struct BuiltinExtensionBundle {
    category: &'static str,
    manifest: ExtensionManifest,
    pages_html: Vec<(&'static str, &'static str)>,
}

const FINOPS_PAGE_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><style>
body{margin:0;padding:18px;font-family:-apple-system,BlinkMacSystemFont,'Inter',sans-serif;background:var(--conch-bg,#0e0e10);color:var(--conch-text,#e5e5e7);font-size:12px}
.card{background:var(--conch-panel,#151518);border:1px solid var(--conch-edge,#232328);border-radius:10px;padding:14px;margin-bottom:12px}
h2{margin:0 0 6px;font-size:14px;font-weight:600}
p{margin:0 0 10px;color:var(--conch-weak,#a1a1aa);line-height:1.5}
.grid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:10px;margin-top:10px}
label{display:flex;flex-direction:column;gap:4px;color:var(--conch-weak,#a1a1aa)}
input{background:var(--conch-bg,#0e0e10);border:1px solid var(--conch-edge,#232328);border-radius:6px;padding:6px 8px;color:var(--conch-text,#e5e5e7);font-family:ui-monospace,monospace}
.kpi{font-family:ui-monospace,monospace;font-size:20px;font-weight:600;color:var(--conch-ok,#4cc38a);margin-top:6px}
.row{display:flex;gap:8px;flex-wrap:wrap;margin-top:10px}
button{background:var(--conch-bg,#0e0e10);border:1px solid var(--conch-edge,#232328);color:var(--conch-text,#e5e5e7);border-radius:6px;padding:6px 10px;cursor:pointer;font-size:11px}
button:hover{border-color:#52525b}
.badge{display:inline-block;padding:2px 6px;border-radius:4px;background:rgba(255,255,255,.06);font-family:ui-monospace,monospace;font-size:10px}
</style></head>
<body>
<div class="card">
  <h2>FinOps Cost Estimator &amp; Governance <span id="ctx" class="badge">cluster</span></h2>
  <p>Sandboxed Conch Extension Page · Estimate monthly workload spend and jump directly to high-cost views without granting Node/shell permissions.</p>
  <div class="grid">
    <label>Replicas<input id="rep" type="number" min="1" value="6"></label>
    <label>CPU Request (cores)<input id="cpu" type="number" step="0.1" min="0.1" value="0.5"></label>
    <label>Memory Request (GiB)<input id="mem" type="number" step="0.5" min="0.25" value="1"></label>
  </div>
  <div class="kpi" id="total">$0 / mo</div>
  <div class="row">
    <button onclick="nav('cost')">Open Cost Analysis</button>
    <button onclick="nav('deployments')">Inspect Deployments</button>
    <button onclick="nav('nodes')">Inspect Nodes</button>
  </div>
</div>
<script>
let cluster = '';
function calc(){
  const r = Number(document.getElementById('rep').value)||0;
  const c = Number(document.getElementById('cpu').value)||0;
  const m = Number(document.getElementById('mem').value)||0;
  const monthly = r * (c * 24.5 + m * 3.2);
  document.getElementById('total').textContent = '$' + monthly.toFixed(2) + ' / mo (est. on-demand)';
}
function nav(section){
  const q = new URLSearchParams({section});
  if(cluster) q.set('cluster', cluster);
  window.parent.postMessage({type:'conch:navigate', url:'conch://app/view?' + q.toString()}, '*');
}
['rep','cpu','mem'].forEach(id => document.getElementById(id).addEventListener('input', calc));
window.addEventListener('message', (e) => {
  if(e.data && e.data.type === 'conch:context'){
    cluster = e.data.cluster || '';
    document.getElementById('ctx').textContent = (cluster || 'active cluster') + (e.data.namespace ? ' / ' + e.data.namespace : '');
  }
});
calc();
</script></body></html>"#;

const SLO_PAGE_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><style>
body{margin:0;padding:18px;font-family:-apple-system,BlinkMacSystemFont,'Inter',sans-serif;background:var(--conch-bg,#0e0e10);color:var(--conch-text,#e5e5e7);font-size:12px}
.card{background:var(--conch-panel,#151518);border:1px solid var(--conch-edge,#232328);border-radius:10px;padding:14px;margin-bottom:12px}
h2{margin:0 0 6px;font-size:14px;font-weight:600}
p{margin:0 0 10px;color:var(--conch-weak,#a1a1aa)}
.grid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:10px}
label{display:flex;flex-direction:column;gap:4px;color:var(--conch-weak,#a1a1aa)}
input,select{background:var(--conch-bg,#0e0e10);border:1px solid var(--conch-edge,#232328);border-radius:6px;padding:6px 8px;color:var(--conch-text,#e5e5e7);font-family:ui-monospace,monospace}
.stat{margin-top:12px;font-family:ui-monospace,monospace;font-size:18px;color:var(--conch-warn,#d99b52)}
.row{display:flex;gap:8px;flex-wrap:wrap;margin-top:12px}
button{background:var(--conch-bg,#0e0e10);border:1px solid var(--conch-edge,#232328);color:var(--conch-text,#e5e5e7);border-radius:6px;padding:6px 10px;cursor:pointer;font-size:11px}
</style></head>
<body>
<div class="card">
  <h2>SLO Error Budget &amp; Gateway Triage</h2>
  <p>Compute 30-day error budgets and jump directly into Services, Ingresses, and Gateway API routes.</p>
  <div class="grid">
    <label>SLO Target (%)<input id="slo" type="number" step="0.01" min="90" max="99.999" value="99.9"></label>
    <label>Window (Days)<input id="days" type="number" min="1" max="365" value="30"></label>
  </div>
  <div class="stat" id="budget">43.2 min allowed downtime</div>
  <div class="row">
    <button onclick="nav('ingresses')">Open Ingresses</button>
    <button onclick="nav('gateways')">Open Gateways</button>
    <button onclick="nav('httpRoutes')">Open HTTPRoutes</button>
    <button onclick="nav('services')">Open Services</button>
  </div>
</div>
<script>
let cluster = '';
function update(){
  const slo = Math.min(99.999, Math.max(90, Number(document.getElementById('slo').value)||99.9));
  const days = Math.max(1, Number(document.getElementById('days').value)||30);
  const mins = days * 1440 * (1 - slo / 100);
  document.getElementById('budget').textContent = mins.toFixed(2) + ' min allowed downtime / ' + days + 'd';
}
function nav(section){
  const q = new URLSearchParams({section});
  if(cluster) q.set('cluster', cluster);
  window.parent.postMessage({type:'conch:navigate', url:'conch://app/view?' + q.toString()}, '*');
}
['slo','days'].forEach(id => document.getElementById(id).addEventListener('input', update));
window.addEventListener('message', (e) => { if(e.data?.type==='conch:context') cluster = e.data.cluster || ''; });
update();
</script></body></html>"#;

const RUNBOOK_PAGE_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><style>
body{margin:0;padding:18px;font-family:-apple-system,BlinkMacSystemFont,'Inter',sans-serif;background:var(--conch-bg,#0e0e10);color:var(--conch-text,#e5e5e7);font-size:12px}
.card{background:var(--conch-panel,#151518);border:1px solid var(--conch-edge,#232328);border-radius:10px;padding:14px}
h2{margin:0 0 8px;font-size:14px;font-weight:600}
.item{display:flex;align-items:center;justify-content:space-between;gap:10px;padding:8px 0;border-top:1px solid var(--conch-edge,#232328)}
label{display:flex;align-items:center;gap:8px;cursor:pointer}
button{background:var(--conch-bg,#0e0e10);border:1px solid var(--conch-edge,#232328);color:var(--conch-text,#e5e5e7);border-radius:6px;padding:4px 10px;cursor:pointer;font-size:11px}
</style></head>
<body>
<div class="card">
  <h2>SRE On-Call Triage Runbook</h2>
  <div class="item"><label><input type="checkbox"> 1. Inspect Overview &amp; Active Cluster Issues</label><button onclick="nav('overview')">Open Overview</button></div>
  <div class="item"><label><input type="checkbox"> 2. Check Warning Events &amp; CrashLoopBackOff Pods</label><button onclick="nav('events')">Open Events</button></div>
  <div class="item"><label><input type="checkbox"> 3. Verify Node Pressure &amp; Allocatable Capacity</label><button onclick="nav('nodes')">Open Nodes</button></div>
  <div class="item"><label><input type="checkbox"> 4. Audit RBAC Combined Roles &amp; CVEs</label><button onclick="nav('securityCenter')">Security Center</button></div>
  <div class="item"><label><input type="checkbox"> 5. Verify Applications &amp; GitOps Sync</label><button onclick="nav('applications')">Applications</button></div>
</div>
<script>
let cluster = '';
function nav(section){
  const q = new URLSearchParams({section});
  if(cluster) q.set('cluster', cluster);
  window.parent.postMessage({type:'conch:navigate', url:'conch://app/view?' + q.toString()}, '*');
}
window.addEventListener('message', (e) => { if(e.data?.type==='conch:context') cluster = e.data.cluster || ''; });
</script></body></html>"#;

fn builtin_catalog_bundles() -> Vec<BuiltinExtensionBundle> {
    vec![
        BuiltinExtensionBundle {
            category: "FinOps",
            manifest: ExtensionManifest {
                id: "conch.finops-cost-owner".into(),
                name: "FinOps Cost & Owner".into(),
                version: "1.0.0".into(),
                description: "Injects Owner/Cost metadata columns on Deployments & Services plus a sandboxed FinOps Cost Estimator page.".into(),
                author: "Conch Open Catalog".into(),
                table_columns: vec![
                    ExtensionTableColumn {
                        id: "owner".into(),
                        table_kind: "services".into(),
                        header: "Owner".into(),
                        field_path: "details.Owner".into(),
                    },
                    ExtensionTableColumn {
                        id: "ns-cost".into(),
                        table_kind: "deployments".into(),
                        header: "Cost Owner".into(),
                        field_path: "details.Owner".into(),
                    },
                ],
                details_sections: vec![ExtensionDetailsSection {
                    id: "finops-ownership".into(),
                    resource_kind: "*".into(),
                    title: "FinOps Ownership".into(),
                    fields: vec![
                        ExtensionDetailsField {
                            label: "Owner".into(),
                            field_path: "details.Owner".into(),
                        },
                        ExtensionDetailsField {
                            label: "Cost Center".into(),
                            field_path: "details.Cost Center".into(),
                        },
                    ],
                }],
                commands: vec![ExtensionCommand {
                    id: "open-cost".into(),
                    title: "FinOps · Open Cost Analysis".into(),
                    target: "conch://app/view?section=cost".into(),
                }],
                pages: vec![ExtensionPage {
                    id: "finops-estimator".into(),
                    title: "FinOps Estimator".into(),
                    description: "Interactive monthly workload spend calculator".into(),
                    entry_html: "finops.html".into(),
                }],
                row_actions: vec![ExtensionRowAction {
                    id: "open-cost-view".into(),
                    resource_kind: "deployments".into(),
                    label: "FinOps Cost".into(),
                    target_template: "conch://app/view?cluster={cluster}&section=cost".into(),
                }],
                permissions: vec![
                    "kube:read:deployments".into(),
                    "kube:read:pods".into(),
                    "kube:read:nodes".into(),
                ],
            },
            pages_html: vec![("finops.html", FINOPS_PAGE_HTML)],
        },
        BuiltinExtensionBundle {
            category: "Reliability",
            manifest: ExtensionManifest {
                id: "conch.slo-ingress-monitor".into(),
                name: "SLO & Gateway Health".into(),
                version: "1.0.0".into(),
                description: "Adds an interactive SLO Error Budget calculator page and quick Gateway/Ingress inspection actions.".into(),
                author: "Conch Open Catalog".into(),
                table_columns: vec![],
                details_sections: vec![],
                commands: vec![ExtensionCommand {
                    id: "open-gateways".into(),
                    title: "SLO · Open Gateways".into(),
                    target: "conch://app/view?section=gateways".into(),
                }],
                pages: vec![ExtensionPage {
                    id: "slo-budget".into(),
                    title: "SLO Budget".into(),
                    description: "30-day SLO downtime budget & Gateway shortcuts".into(),
                    entry_html: "slo.html".into(),
                }],
                row_actions: vec![ExtensionRowAction {
                    id: "inspect-events".into(),
                    resource_kind: "services".into(),
                    label: "Service Events".into(),
                    target_template: "conch://app/view?cluster={cluster}&section=events".into(),
                }],
                permissions: vec!["kube:read:services".into(), "kube:read:ingresses".into()],
            },
            pages_html: vec![("slo.html", SLO_PAGE_HTML)],
        },
        BuiltinExtensionBundle {
            category: "Security",
            manifest: ExtensionManifest {
                id: "conch.pod-security-quicklinks".into(),
                name: "Pod Security Quick-Links".into(),
                version: "1.0.0".into(),
                description: "Adds quick Security Center & RBAC Combined Roles jump actions directly on resource drawers.".into(),
                author: "Conch Open Catalog".into(),
                table_columns: vec![ExtensionTableColumn {
                    id: "sec-status".into(),
                    table_kind: "pods".into(),
                    header: "Attention".into(),
                    field_path: "attention".into(),
                }],
                details_sections: vec![],
                commands: vec![ExtensionCommand {
                    id: "open-sec".into(),
                    title: "Security · Open Security Center".into(),
                    target: "conch://app/view?section=securityCenter".into(),
                }],
                pages: vec![],
                row_actions: vec![ExtensionRowAction {
                    id: "audit-sec".into(),
                    resource_kind: "*".into(),
                    label: "Security Center".into(),
                    target_template: "conch://app/view?cluster={cluster}&section=securityCenter".into(),
                }],
                permissions: vec!["kube:read:pods".into()],
            },
            pages_html: vec![],
        },
        BuiltinExtensionBundle {
            category: "SRE",
            manifest: ExtensionManifest {
                id: "conch.sre-runbook-hub".into(),
                name: "SRE On-Call Runbook Hub".into(),
                version: "1.0.0".into(),
                description: "Interactive sandboxed On-Call incident triage checklist with direct conch:// navigation.".into(),
                author: "Conch Open Catalog".into(),
                table_columns: vec![],
                details_sections: vec![],
                commands: vec![ExtensionCommand {
                    id: "open-apps".into(),
                    title: "Runbook · Open Applications".into(),
                    target: "conch://app/view?section=applications".into(),
                }],
                pages: vec![ExtensionPage {
                    id: "oncall-runbook".into(),
                    title: "SRE Runbook".into(),
                    description: "Interactive on-call triage checklist".into(),
                    entry_html: "runbook.html".into(),
                }],
                row_actions: vec![],
                permissions: vec!["kube:read:events".into(), "kube:read:pods".into(), "kube:read:nodes".into()],
            },
            pages_html: vec![("runbook.html", RUNBOOK_PAGE_HTML)],
        },
        BuiltinExtensionBundle {
            category: "GitOps",
            manifest: ExtensionManifest {
                id: "conch.gitops-drift-monitor".into(),
                name: "GitOps Drift Monitor".into(),
                version: "1.0.0".into(),
                description: "Surfaces Argo CD & Flux sync drift indicators on workloads with 1-click GitOps navigation.".into(),
                author: "Conch Open Catalog".into(),
                table_columns: vec![ExtensionTableColumn {
                    id: "gitops-sync".into(),
                    table_kind: "deployments".into(),
                    header: "GitOps".into(),
                    field_path: "argoTracking".into(),
                }],
                details_sections: vec![],
                commands: vec![
                    ExtensionCommand {
                        id: "open-argo".into(),
                        title: "GitOps · Open Argo CD Overview".into(),
                        target: "conch://app/view?section=argoOverview".into(),
                    },
                    ExtensionCommand {
                        id: "open-flux".into(),
                        title: "GitOps · Open Flux Overview".into(),
                        target: "conch://app/view?section=fluxOverview".into(),
                    },
                ],
                pages: vec![],
                row_actions: vec![ExtensionRowAction {
                    id: "open-argo-apps".into(),
                    resource_kind: "deployments".into(),
                    label: "GitOps Diff".into(),
                    target_template: "conch://app/view?cluster={cluster}&section=argoApplications".into(),
                }],
                permissions: vec!["kube:read:deployments".into()],
            },
            pages_html: vec![],
        },
        BuiltinExtensionBundle {
            category: "AI / GPU",
            manifest: ExtensionManifest {
                id: "conch.gpu-mig-monitor".into(),
                name: "GPU & MIG Node Inspector".into(),
                version: "1.0.0".into(),
                description: "Adds GPU / MIG capacity highlights on Nodes and quick navigation into device resource quotas.".into(),
                author: "Conch Open Catalog".into(),
                table_columns: vec![ExtensionTableColumn {
                    id: "node-gpu".into(),
                    table_kind: "nodes".into(),
                    header: "GPU / MIG".into(),
                    field_path: "details.GPU".into(),
                }],
                details_sections: vec![ExtensionDetailsSection {
                    id: "gpu-alloc".into(),
                    resource_kind: "nodes".into(),
                    title: "GPU & MIG Allocation".into(),
                    fields: vec![
                        ExtensionDetailsField {
                            label: "Accelerator".into(),
                            field_path: "details.GPU".into(),
                        },
                        ExtensionDetailsField {
                            label: "Runtime".into(),
                            field_path: "details.Container Runtime".into(),
                        },
                    ],
                }],
                commands: vec![ExtensionCommand {
                    id: "open-gpu-nodes".into(),
                    title: "GPU · Inspect Cluster Nodes".into(),
                    target: "conch://app/view?section=nodes".into(),
                }],
                pages: vec![],
                row_actions: vec![],
                permissions: vec!["kube:read:nodes".into()],
            },
            pages_html: vec![],
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteExtensionItem {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub min_conch_version: String,
    #[serde(default)]
    pub compatible: bool,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRegistryResult {
    pub registry_url: String,
    pub fetched_at: String,
    pub items: Vec<RemoteExtensionItem>,
}

fn parse_semver_triplet(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches('v');
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn semver_ge(current: &str, required: &str) -> bool {
    let req = required.trim();
    if req.is_empty() {
        return true;
    }
    match (parse_semver_triplet(current), parse_semver_triplet(req)) {
        (Some(cur), Some(min)) => cur >= min,
        _ => true,
    }
}

pub fn validate_registry_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    if url.is_empty() || url.len() > 512 || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("扩展源 URL 格式无效。".into());
    }
    let lower = url.to_ascii_lowercase();
    let allowed = lower.starts_with("https://")
        || lower.starts_with("http://localhost")
        || lower.starts_with("http://127.0.0.1");
    if !allowed {
        return Err("远程扩展源仅支持 HTTPS 或本机 localhost URL。".into());
    }
    Ok(url.to_string())
}

pub fn parse_remote_registry_index(
    raw: &str,
    current_version: &str,
    installed_ids: &std::collections::HashSet<String>,
) -> Result<Vec<RemoteExtensionItem>, String> {
    let doc: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("扩展源索引 JSON 解析失败：{e}"))?;
    let list = doc
        .as_array()
        .or_else(|| doc.get("items").and_then(serde_json::Value::as_array))
        .or_else(|| doc.get("extensions").and_then(serde_json::Value::as_array))
        .ok_or("扩展源索引缺少 items 数组。")?;
    let mut out = Vec::new();
    for entry in list.iter().take(200) {
        let id = entry
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim();
        let name = entry
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim();
        if id.is_empty() || name.is_empty() || id.len() > 80 {
            continue;
        }
        let version = entry
            .get("version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("1.0.0")
            .trim();
        let author = entry
            .get("author")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Community")
            .trim();
        let category = entry
            .get("category")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("General")
            .trim();
        let description = entry
            .get("description")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim();
        let min_ver = entry
            .get("minConchVersion")
            .or_else(|| entry.get("min_conch_version"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("2.5.0")
            .trim();
        let verified = entry
            .get("verified")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        out.push(RemoteExtensionItem {
            id: id.to_string(),
            name: name.to_string(),
            version: version.to_string(),
            author: author.to_string(),
            category: category.to_string(),
            description: description.to_string(),
            min_conch_version: min_ver.to_string(),
            compatible: semver_ge(current_version, min_ver),
            installed: installed_ids.contains(id),
            verified,
            source: "remote".into(),
        });
    }
    Ok(out)
}

#[tauri::command]
pub async fn extensions_fetch_registry(
    store: State<'_, Mutex<Store>>,
    registry_url: Option<String>,
) -> Result<RemoteRegistryResult, String> {
    let current_ver = env!("CARGO_PKG_VERSION");
    let installed_ids: std::collections::HashSet<String> = {
        let root = extensions_root_dir();
        let s = store.lock().map_err(|e| e.to_string())?;
        let overrides = load_overrides(&s);
        scan_extensions_dir(&root, &overrides, is_safe_mode())
            .into_iter()
            .map(|e| e.manifest.id)
            .collect()
    };
    let fetched_at = chrono::Utc::now().to_rfc3339();
    let custom_url = registry_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(raw_url) = custom_url {
        let valid_url = validate_registry_url(raw_url)?;
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(12))
            .user_agent(format!("Conch/{current_ver}"))
            .build()
            .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;
        let resp = client
            .get(&valid_url)
            .send()
            .await
            .map_err(|e| format!("拉取远程扩展源失败：{e}"))?;
        if !resp.status().is_success() {
            return Err(format!("远程扩展源返回 HTTP {}。", resp.status().as_u16()));
        }
        let body = resp
            .text()
            .await
            .map_err(|e| format!("读取远程扩展源响应失败：{e}"))?;
        if body.len() > 1024 * 1024 {
            return Err("远程扩展源索引超过 1 MiB 安全上限。".into());
        }
        let items = parse_remote_registry_index(&body, current_ver, &installed_ids)?;
        return Ok(RemoteRegistryResult {
            registry_url: valid_url,
            fetched_at,
            items,
        });
    }

    let items = builtin_catalog_bundles()
        .into_iter()
        .map(|b| RemoteExtensionItem {
            id: b.manifest.id.clone(),
            name: b.manifest.name,
            version: b.manifest.version,
            author: b.manifest.author,
            category: b.category.to_string(),
            description: b.manifest.description,
            min_conch_version: "2.5.0".into(),
            compatible: semver_ge(current_ver, "2.5.0"),
            installed: installed_ids.contains(&b.manifest.id),
            verified: true,
            source: "builtin".into(),
        })
        .collect();

    Ok(RemoteRegistryResult {
        registry_url: "conch://official-catalog".into(),
        fetched_at,
        items,
    })
}

#[tauri::command]
pub fn extensions_catalog(store: State<'_, Mutex<Store>>) -> Result<Vec<ExtensionCatalogItem>, String> {
    let installed_ids: std::collections::HashSet<String> = {
        let root = extensions_root_dir();
        let s = store.lock().map_err(|e| e.to_string())?;
        let overrides = load_overrides(&s);
        scan_extensions_dir(&root, &overrides, is_safe_mode())
            .into_iter()
            .map(|e| e.manifest.id)
            .collect()
    };
    Ok(builtin_catalog_bundles()
        .into_iter()
        .map(|b| ExtensionCatalogItem {
            installed: installed_ids.contains(&b.manifest.id),
            category: b.category.into(),
            manifest: b.manifest,
        })
        .collect())
}

#[tauri::command]
pub fn extensions_install_catalog_item(
    store: State<'_, Mutex<Store>>,
    catalog_id: String,
) -> Result<ExtensionsOverview, String> {
    let bundle = builtin_catalog_bundles()
        .into_iter()
        .find(|b| b.manifest.id == catalog_id.trim())
        .ok_or_else(|| format!("扩展目录中未找到 `{catalog_id}`。"))?;
    validate_manifest(&bundle.manifest)?;
    let root = extensions_root_dir();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let dest = root.join(&bundle.manifest.id);
    fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    let raw_manifest = serde_json::to_string_pretty(&bundle.manifest).map_err(|e| e.to_string())?;
    fs::write(dest.join("manifest.json"), raw_manifest).map_err(|e| e.to_string())?;
    for (rel, html) in bundle.pages_html {
        let p = dest.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&p, html).map_err(|e| e.to_string())?;
    }
    {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut overrides = load_overrides(&s);
        overrides.insert(
            bundle.manifest.id,
            ExtensionOverrideState {
                enabled: true,
                crash_reason: None,
            },
        );
        save_overrides(&s, &overrides)?;
    }
    extensions_list(store)
}

#[tauri::command]
pub fn extensions_read_page_html(
    extension_id: String,
    page_id: String,
) -> Result<String, String> {
    let clean_id = extension_id.trim();
    if clean_id.is_empty()
        || clean_id.contains("..")
        || clean_id.contains('/')
        || clean_id.contains('\\')
    {
        return Err("无效的扩展 ID。".into());
    }
    let ext_dir = extensions_root_dir().join(clean_id);
    let raw_manifest = fs::read_to_string(ext_dir.join("manifest.json"))
        .map_err(|e| format!("读取扩展 manifest.json 失败：{e}"))?;
    let manifest: ExtensionManifest =
        serde_json::from_str(&raw_manifest).map_err(|e| format!("解析扩展 manifest.json 失败：{e}"))?;
    validate_manifest(&manifest)?;
    let page = manifest
        .pages
        .iter()
        .find(|p| p.id == page_id.trim())
        .ok_or("未找到指定的扩展页面。")?;
    let canonical_root = ext_dir
        .canonicalize()
        .map_err(|e| format!("无法解析扩展目录：{e}"))?;
    let target_file = ext_dir
        .join(&page.entry_html)
        .canonicalize()
        .map_err(|e| format!("找不到扩展页面文件 `{}`：{e}", page.entry_html))?;
    if !target_file.starts_with(&canonical_root) {
        return Err("安全拒绝：扩展页面文件越界。".into());
    }
    let bytes = fs::read(&target_file).map_err(|e| format!("读取扩展页面失败：{e}"))?;
    if bytes.len() > MAX_PAGE_HTML_BYTES {
        return Err("扩展页面超过 512 KiB 安全上限。".into());
    }
    String::from_utf8(bytes).map_err(|_| "扩展页面必须是有效的 UTF-8 HTML 文档。".into())
}

pub fn resolve_extension_manifest_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("扩展源地址格式无效。".into());
    }
    if let Some(gh) = trimmed.strip_prefix("github:") {
        let (repo_path, branch) = match gh.split_once('@') {
            Some((r, b)) if !b.is_empty() => (r, b),
            _ => (gh, "main"),
        };
        let parts: Vec<&str> = repo_path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() != 2
            || !parts
                .iter()
                .all(|seg| seg.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
            || !branch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
            || branch.contains("..")
        {
            return Err("GitHub 扩展缩写需为 github:owner/repo 或 github:owner/repo@branch。".into());
        }
        return Ok(format!(
            "https://raw.githubusercontent.com/{}/{}/{}/manifest.json",
            parts[0], parts[1], branch
        ));
    }
    let validated = validate_registry_url(trimmed)?;
    if validated.ends_with(".json") {
        Ok(validated)
    } else {
        Ok(format!("{}/manifest.json", validated.trim_end_matches('/')))
    }
}

#[tauri::command]
pub async fn extensions_install_url(
    store: State<'_, Mutex<Store>>,
    manifest_url: String,
) -> Result<ExtensionsOverview, String> {
    if crate::enterprise::runtime_config().air_gapped {
        return Err("已开启离线（Air-Gapped）模式，请使用本地目录安装扩展。".into());
    }
    let resolved_url = resolve_extension_manifest_url(&manifest_url)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(format!("Conch/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;

    let resp = client
        .get(&resolved_url)
        .send()
        .await
        .map_err(|e| format!("拉取扩展 manifest.json 失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("扩展地址返回 HTTP {}。", resp.status().as_u16()));
    }
    let raw_manifest = resp
        .text()
        .await
        .map_err(|e| format!("读取 manifest.json 失败：{e}"))?;
    if raw_manifest.len() > 128 * 1024 {
        return Err("manifest.json 超过 128 KiB 安全上限。".into());
    }
    let manifest: ExtensionManifest =
        serde_json::from_str(&raw_manifest).map_err(|e| format!("manifest.json 解析失败：{e}"))?;
    validate_manifest(&manifest)?;

    let base_url = resolved_url
        .rsplit_once('/')
        .map(|(prefix, _)| prefix)
        .unwrap_or(&resolved_url);

    let mut downloaded_pages: Vec<(String, Vec<u8>)> = Vec::new();
    for page in &manifest.pages {
        let page_url = format!("{base_url}/{}", page.entry_html.trim_start_matches('/'));
        let page_resp = client
            .get(&page_url)
            .send()
            .await
            .map_err(|e| format!("拉取扩展页面 `{}` 失败：{e}", page.entry_html))?;
        if !page_resp.status().is_success() {
            return Err(format!(
                "扩展页面 `{}` 返回 HTTP {}。",
                page.entry_html,
                page_resp.status().as_u16()
            ));
        }
        let bytes = page_resp
            .bytes()
            .await
            .map_err(|e| format!("读取扩展页面 `{}` 失败：{e}", page.entry_html))?;
        if bytes.len() > MAX_PAGE_HTML_BYTES {
            return Err(format!(
                "扩展页面 `{}` 超过 512 KiB 安全上限。",
                page.entry_html
            ));
        }
        downloaded_pages.push((page.entry_html.clone(), bytes.to_vec()));
    }

    let root = extensions_root_dir();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let dest = root.join(&manifest.id);
    fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    fs::write(dest.join("manifest.json"), &raw_manifest).map_err(|e| e.to_string())?;
    for (rel, bytes) in downloaded_pages {
        let p = dest.join(&rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&p, &bytes).map_err(|e| e.to_string())?;
    }

    {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut overrides = load_overrides(&s);
        overrides.insert(
            manifest.id,
            ExtensionOverrideState {
                enabled: true,
                crash_reason: None,
            },
        );
        save_overrides(&s, &overrides)?;
    }
    extensions_list(store)
}
