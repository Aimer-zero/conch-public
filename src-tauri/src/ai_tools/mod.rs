//! External Coding Agent CLI orchestration, Ask AI session workspaces,
//! background structured Ask AI (`askAiForAnswer`), and the local Ask AI Functions
//! & CLI control Unix socket (`~/.conch/cli.sock`).

pub mod background;
pub mod functions_socket;

use crate::store::Store;
use chrono::Utc;
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, State};

pub const AI_TOOLS_CONFIG_KEY: &str = "ai.tools.config.v1";
pub const AI_TOOLS_SESSIONS_KEY: &str = "ai.tools.sessions.v1";
const MAX_SAVED_SESSIONS: usize = 40;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ShellFamily {
    Posix,
    Fish,
    Cmd,
    PowerShell,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAiTool {
    pub id: String,
    pub name: String,
    pub binary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub interactive_args: Vec<String>,
    #[serde(default)]
    pub headless_args: Vec<String>,
    #[serde(default)]
    pub resume_args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AiToolsStoredConfig {
    #[serde(default)]
    pub selected_id: String,
    #[serde(default)]
    pub custom_tools: Vec<CustomAiTool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedAiTool {
    pub id: String,
    pub name: String,
    pub binary: String,
    pub description: String,
    pub install_url: String,
    pub installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_path: Option<String>,
    pub supports_headless: bool,
    pub supports_resume: bool,
    pub custom: bool,
    pub interactive_args: Vec<String>,
    pub headless_args: Vec<String>,
    pub resume_args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiToolSessionRecord {
    pub session_id: String,
    pub tool_id: String,
    pub tool_name: String,
    pub cwd: String,
    #[serde(default)]
    pub cluster_context: Option<String>,
    #[serde(default)]
    pub cluster_label: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub prompt: String,
    pub created_at: String,
    pub last_resumed_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiToolsOverview {
    pub selected_id: String,
    pub tools: Vec<DetectedAiTool>,
    pub sessions: Vec<AiToolSessionRecord>,
    pub socket_path: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchAiSessionRequest {
    #[serde(default)]
    pub tool_id: Option<String>,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub cluster_context: Option<String>,
    #[serde(default)]
    pub cluster_profile: Option<String>,
    #[serde(default)]
    pub cluster_label: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
    /// `"pty"` (in-app terminal) or `"external"` (returns command preview only)
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub resume: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchAiSessionResult {
    pub session_id: String,
    pub pty_session_id: Option<String>,
    pub tool_id: String,
    pub tool_name: String,
    pub cwd: String,
    pub command_preview: String,
    pub kubeconfig_injected: bool,
    pub skills_count: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClusterShellRequest {
    pub context: String,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
    /// `"shell"` | `"k9s"`
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub sid: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClusterShellResult {
    pub sid: String,
    pub kind: String,
    pub context: String,
    pub kubeconfig_injected: bool,
}

struct BuiltinToolSpec {
    id: &'static str,
    name: &'static str,
    binary: &'static str,
    description: &'static str,
    install_url: &'static str,
    interactive_args: &'static [&'static str],
    headless_args: &'static [&'static str],
    resume_args: &'static [&'static str],
}

const BUILTIN_TOOLS: &[BuiltinToolSpec] = &[
    BuiltinToolSpec {
        id: "claude",
        name: "Claude Code",
        binary: "claude",
        description: "Anthropic Claude Code CLI with native .claude/skills & session resume",
        install_url: "https://docs.anthropic.com/en/docs/claude-code",
        interactive_args: &[],
        headless_args: &["-p", "{prompt}"],
        resume_args: &["--continue"],
    },
    BuiltinToolSpec {
        id: "codex",
        name: "Codex CLI",
        binary: "codex",
        description: "OpenAI Codex CLI with .agents/skills & non-interactive exec mode",
        install_url: "https://github.com/openai/codex",
        interactive_args: &[],
        headless_args: &["exec", "{prompt}"],
        resume_args: &["resume", "--last"],
    },
    BuiltinToolSpec {
        id: "gemini",
        name: "Gemini CLI",
        binary: "gemini",
        description: "Google Gemini CLI with AGENTS.md context & headless prompt mode",
        install_url: "https://github.com/google-gemini/gemini-cli",
        interactive_args: &[],
        headless_args: &["-p", "{prompt}"],
        resume_args: &["--resume", "latest"],
    },
    BuiltinToolSpec {
        id: "opencode",
        name: "OpenCode",
        binary: "opencode",
        description: "Open-source terminal coding agent supporting multi-provider models",
        install_url: "https://opencode.ai",
        interactive_args: &[],
        headless_args: &["run", "{prompt}"],
        resume_args: &["--continue"],
    },
    BuiltinToolSpec {
        id: "copilot",
        name: "GitHub Copilot CLI",
        binary: "copilot",
        description: "GitHub Copilot CLI coding assistant",
        install_url: "https://docs.github.com/en/copilot",
        interactive_args: &[],
        headless_args: &["-p", "{prompt}"],
        resume_args: &["--continue"],
    },
    BuiltinToolSpec {
        id: "antigravity",
        name: "Antigravity CLI",
        binary: "agy",
        description: "Google Antigravity agent CLI",
        install_url: "https://antigravity.google",
        interactive_args: &[],
        headless_args: &["-p", "{prompt}"],
        resume_args: &[],
    },
];

/// Safe cross-shell argument quoting for POSIX shells, Fish, Windows cmd, and PowerShell.
pub fn quote_for_shell(family: ShellFamily, arg: &str) -> String {
    match family {
        ShellFamily::Posix => {
            if !arg.is_empty()
                && arg.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || b"@%+=:,./-_".contains(&b)
                })
            {
                arg.to_string()
            } else {
                format!("'{}'", arg.replace('\'', "'\"'\"'"))
            }
        }
        ShellFamily::Fish => {
            if !arg.is_empty()
                && arg.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || b"@%+=:,./-_".contains(&b)
                })
            {
                arg.to_string()
            } else {
                format!(
                    "'{}'",
                    arg.replace('\\', "\\\\").replace('\'', "\\'")
                )
            }
        }
        ShellFamily::PowerShell => {
            format!("'{}'", arg.replace('\'', "''"))
        }
        ShellFamily::Cmd => {
            let escaped = arg.replace('"', "\"\"");
            format!("\"{escaped}\"")
        }
    }
}

pub fn conch_home_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".conch");
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join(".conch");
    }
    std::env::temp_dir().join("conch")
}

pub fn cli_socket_path() -> PathBuf {
    #[cfg(unix)]
    {
        conch_home_dir().join("cli.sock")
    }
    #[cfg(windows)]
    {
        conch_home_dir().join("cli.port")
    }
}

fn candidate_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let p = PathBuf::from(extra);
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let h = PathBuf::from(&home);
        for rel in [
            ".local/bin",
            ".cargo/bin",
            ".bun/bin",
            ".npm-global/bin",
            ".volta/bin",
            ".asdf/shims",
            ".mise/shims",
        ] {
            let p = h.join(rel);
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        }
        // Scan installed nvm node binaries cleanly without spawning a shell.
        let nvm_versions = h.join(".nvm/versions/node");
        if let Ok(entries) = fs::read_dir(&nvm_versions) {
            let mut bins: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path().join("bin"))
                .filter(|p| p.is_dir())
                .collect();
            bins.sort();
            bins.reverse();
            for p in bins {
                if !dirs.contains(&p) {
                    dirs.push(p);
                }
            }
        }
    }
    dirs
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub fn detect_binary_in_paths(binary: &str) -> Option<PathBuf> {
    let clean = binary.trim();
    if clean.is_empty() || clean.chars().any(char::is_control) {
        return None;
    }
    let candidate_path = Path::new(clean);
    if candidate_path.is_absolute() || clean.contains(std::path::MAIN_SEPARATOR) {
        return is_executable_file(candidate_path).then(|| candidate_path.to_path_buf());
    }
    for dir in candidate_search_dirs() {
        let direct = dir.join(clean);
        if is_executable_file(&direct) {
            return Some(direct);
        }
        #[cfg(windows)]
        for ext in [".exe", ".cmd", ".bat"] {
            let with_ext = dir.join(format!("{clean}{ext}"));
            if is_executable_file(&with_ext) {
                return Some(with_ext);
            }
        }
    }
    None
}

pub fn load_stored_config(store: &Store) -> AiToolsStoredConfig {
    store
        .setting_get(AI_TOOLS_CONFIG_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<AiToolsStoredConfig>(&raw).ok())
        .unwrap_or_default()
}

pub fn save_stored_config(store: &Store, cfg: &AiToolsStoredConfig) -> Result<(), String> {
    let raw = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
    store.setting_set(AI_TOOLS_CONFIG_KEY, &raw)
}

pub fn load_saved_sessions(store: &Store) -> Vec<AiToolSessionRecord> {
    store
        .setting_get(AI_TOOLS_SESSIONS_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Vec<AiToolSessionRecord>>(&raw).ok())
        .unwrap_or_default()
}

pub fn save_sessions(store: &Store, sessions: &[AiToolSessionRecord]) -> Result<(), String> {
    let trimmed: Vec<&AiToolSessionRecord> = sessions.iter().take(MAX_SAVED_SESSIONS).collect();
    let raw = serde_json::to_string(&trimmed).map_err(|e| e.to_string())?;
    store.setting_set(AI_TOOLS_SESSIONS_KEY, &raw)
}

pub fn detect_all_tools(cfg: &AiToolsStoredConfig) -> Vec<DetectedAiTool> {
    let mut list: Vec<DetectedAiTool> = BUILTIN_TOOLS
        .iter()
        .map(|spec| {
            let resolved = detect_binary_in_paths(spec.binary);
            DetectedAiTool {
                id: spec.id.to_string(),
                name: spec.name.to_string(),
                binary: spec.binary.to_string(),
                description: spec.description.to_string(),
                install_url: spec.install_url.to_string(),
                installed: resolved.is_some(),
                resolved_path: resolved.map(|p| p.to_string_lossy().to_string()),
                supports_headless: !spec.headless_args.is_empty(),
                supports_resume: !spec.resume_args.is_empty(),
                custom: false,
                interactive_args: spec.interactive_args.iter().map(|s| s.to_string()).collect(),
                headless_args: spec.headless_args.iter().map(|s| s.to_string()).collect(),
                resume_args: spec.resume_args.iter().map(|s| s.to_string()).collect(),
            }
        })
        .collect();

    for custom in &cfg.custom_tools {
        let resolved = detect_binary_in_paths(&custom.binary);
        list.push(DetectedAiTool {
            id: custom.id.clone(),
            name: custom.name.clone(),
            binary: custom.binary.clone(),
            description: custom.description.clone(),
            install_url: String::new(),
            installed: resolved.is_some(),
            resolved_path: resolved.map(|p| p.to_string_lossy().to_string()),
            supports_headless: !custom.headless_args.is_empty(),
            supports_resume: !custom.resume_args.is_empty(),
            custom: true,
            interactive_args: custom.interactive_args.clone(),
            headless_args: custom.headless_args.clone(),
            resume_args: custom.resume_args.clone(),
        });
    }

    // Sort installed tools first, preserving registration order within each band.
    list.sort_by_key(|t| (!t.installed, t.custom));
    list
}

fn new_session_id() -> String {
    let mut buf = [0u8; 6];
    let _ = getrandom::fill(&mut buf);
    let mut s = String::with_capacity(18);
    s.push_str("ask-");
    for b in buf {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn resolve_kubeconfig_for_cluster(
    profiles: &crate::kube::aks::Profiles,
    profile_id: Option<&str>,
) -> Option<PathBuf> {
    if let Some(id) = profile_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(path) = crate::kube::local::config(profiles, id) {
            return Some(path);
        }
    }
    if let Ok(env_kc) = std::env::var("KUBECONFIG") {
        if let Some(first) = std::env::split_paths(&env_kc).find(|p| p.is_file()) {
            return Some(first);
        }
    }
    std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join(".kube/config"))
        .filter(|p| p.is_file())
}

/// Materializes an isolated `0600` kubeconfig file with `current-context` explicitly
/// pinned to `context_name` so `kubectl`/`k9s`/external AI CLIs always target the exact
/// selected cluster without mutating the user's `~/.kube/config`.
fn materialize_pinned_kubeconfig(
    source: &Path,
    context_name: Option<&str>,
    session_key: &str,
) -> PathBuf {
    let Some(ctx) = context_name.map(str::trim).filter(|s| !s.is_empty()) else {
        return source.to_path_buf();
    };
    let Ok(raw) = fs::read_to_string(source) else {
        return source.to_path_buf();
    };
    let Ok(mut doc) = serde_saphyr::from_str::<serde_json::Value>(&raw) else {
        return source.to_path_buf();
    };
    let Some(obj) = doc.as_object_mut() else {
        return source.to_path_buf();
    };
    let has_context = obj
        .get("contexts")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| arr.iter().any(|c| c.get("name").and_then(|n| n.as_str()) == Some(ctx)));
    if !has_context {
        return source.to_path_buf();
    }
    obj.insert(
        "current-context".to_string(),
        serde_json::Value::String(ctx.to_string()),
    );
    let Ok(serialized) = serde_saphyr::to_string(&doc) else {
        return source.to_path_buf();
    };
    let dir = conch_home_dir().join("kube-sessions");
    if fs::create_dir_all(&dir).is_err() {
        return source.to_path_buf();
    }
    // Best-effort GC of stale pinned kubeconfigs older than 24h so ~/.conch/kube-sessions stays bounded
    if let Ok(entries) = fs::read_dir(&dir) {
        let cutoff = std::time::SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(86_400));
        for entry in entries.flatten() {
            if let (Some(limit), Ok(meta)) = (cutoff, entry.metadata()) {
                if meta.modified().ok().is_some_and(|m| m < limit) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
    let safe_key: String = session_key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(64)
        .collect();
    let target = dir.join(format!("{safe_key}.kubeconfig"));
    if fs::write(&target, serialized).is_err() {
        return source.to_path_buf();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o600));
    }
    target
}

fn build_invoke_script(socket_path: &Path) -> String {
    let sock_json = serde_json::to_string(&socket_path.to_string_lossy().to_string())
        .unwrap_or_else(|_| "\"~/.conch/cli.sock\"".into());
    format!(
        r#"#!/usr/bin/env node
// Auto-generated by Conch Ask AI session setup.
// Invokes a Conch Ask AI Function over the local Conch CLI socket.
// Usage: node invoke-conch-function.mjs --id "<function id>" [--input '<json>']
import http from "node:http";

const args = {{}};
for (let i = 2; i < process.argv.length; i += 2) {{
  const k = process.argv[i];
  if (!k?.startsWith("--")) {{
    console.error('Usage: node invoke-conch-function.mjs --id "<id>" [--input \'<json>\']');
    process.exit(2);
  }}
  args[k.slice(2)] = process.argv[i + 1] ?? "";
}}
const id = (args.id ?? "").trim();
if (!id) {{
  console.error("Missing --id");
  process.exit(2);
}}
let input = undefined;
if (args.input !== undefined && args.input !== "") {{
  try {{ input = JSON.parse(args.input); }} catch (e) {{
    console.error("Invalid JSON --input:", e.message);
    process.exit(2);
  }}
}}
const socketPath = {sock_json};
const body = JSON.stringify({{ id, input, conversation: process.cwd() }});
const req = http.request(
  {{
    socketPath,
    path: "/ask-ai/functions/invoke",
    method: "POST",
    headers: {{
      "content-type": "application/json",
      "content-length": Buffer.byteLength(body),
    }},
  }},
  (res) => {{
    const chunks = [];
    res.on("data", (c) => chunks.push(c));
    res.on("end", () => {{
      const text = Buffer.concat(chunks).toString("utf8");
      if (res.statusCode === 200) {{
        console.log(text);
      }} else {{
        console.error(text || `HTTP ${{res.statusCode}}`);
        process.exitCode = 1;
      }}
    }});
  }},
);
req.on("error", (err) => {{
  console.error(`Could not reach Conch socket (${{socketPath}}): ${{err.message}}`);
  process.exitCode = 1;
}});
req.end(body);
"#
    )
}

/// Generates the Ask AI session directory containing `AGENTS.md`, `CLAUDE.md`,
/// `invoke-conch-function.mjs`, and `.agents/skills/` + `.claude/skills/` definitions.
pub fn prepare_ask_ai_session_workspace(
    session_id: &str,
    cluster_context: Option<&str>,
    cluster_label: Option<&str>,
    namespace: Option<&str>,
) -> Result<(PathBuf, usize), String> {
    let safe_id: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(48)
        .collect();
    if safe_id.is_empty() {
        return Err("无效的会话 ID".into());
    }
    let dir = conch_home_dir().join("ask-ai-sessions").join(&safe_id);
    fs::create_dir_all(&dir).map_err(|e| format!("创建 Ask AI 会话目录失败：{e}"))?;

    let sock = cli_socket_path();
    let script_path = dir.join("invoke-conch-function.mjs");
    fs::write(&script_path, build_invoke_script(&sock))
        .map_err(|e| format!("写入 Ask AI 函数调用脚本失败：{e}"))?;

    let specs = functions_socket::builtin_function_specs();
    for root in [".agents/skills", ".claude/skills"] {
        let root_dir = dir.join(root);
        fs::create_dir_all(&root_dir).map_err(|e| e.to_string())?;
        for spec in &specs {
            let skill_slug = format!("conch-function-{}", spec.id.replace('.', "-"));
            let skill_dir = root_dir.join(&skill_slug);
            fs::create_dir_all(&skill_dir).map_err(|e| e.to_string())?;
            let skill_md = format!(
                "---\nname: {skill_slug}\ndescription: {}\n---\n\n# {}\n\n{}\n\n## Input Schema\n\n```json\n{}\n```\n\n## How to invoke\n\n```bash\nnode {} --id \"{}\" --input '{}'\n```\n",
                spec.description,
                spec.id,
                spec.description,
                spec.input_schema_json,
                quote_for_shell(ShellFamily::Posix, &script_path.to_string_lossy()),
                spec.id,
                spec.example_input_json,
            );
            fs::write(skill_dir.join("SKILL.md"), skill_md).map_err(|e| e.to_string())?;
        }
    }

    let cluster_section = match cluster_context {
        Some(ctx) if !ctx.trim().is_empty() => format!(
            "## Active Kubernetes Cluster\n\n- **Cluster ID / Context**: `{}`\n- **Display Label**: `{}`\n- **Default Namespace**: `{}`\n\n`KUBECONFIG`, `CONCH_CLUSTER_ID`, and `CONCH_CONTEXT` are pre-configured in this shell.\n",
            ctx.trim(),
            cluster_label.unwrap_or(ctx).trim(),
            namespace.filter(|n| !n.trim().is_empty()).unwrap_or("all"),
        ),
        _ => "## Active Workspace\n\nThis session is attached to your running Conch desktop application.\n".to_string(),
    };

    let cluster_for_example = cluster_context
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("default");

    let mut fn_list = String::new();
    for spec in &specs {
        fn_list.push_str(&format!("- `{}` — {}\n", spec.id, spec.description));
    }

    let agents_md = format!(
        "# Conch Ask AI — Cluster & Terminal Assistant Instructions\n\n{cluster_section}\n\
## Make Kubernetes resources clickable\n\n\
Whenever you mention a specific Kubernetes resource (Pod, Deployment, Service, Node, Secret, Ingress, etc.), render it as a markdown link using Conch's deep-link protocol:\n\n\
`[resource-name](conch://app/resource?cluster={cluster_for_example}&type=<plural>&namespace=<namespace>&name=<name>)`\n\n\
- Omit `namespace` for cluster-scoped resources (e.g., `nodes`, `namespaces`, `clusterroles`).\n\
- Use lowercase plural resource names (`pods`, `deployments`, `services`, `nodes`, `events`, ...).\n\n\
## Conch Ask AI Functions (Skills)\n\n\
The following typed functions talk directly to the running Conch desktop app via `.agents/skills/` and `.claude/skills/`:\n\n\
{fn_list}\n\
Invoke any function with:\n\
```bash\n\
node invoke-conch-function.mjs --id \"conch.list_clusters\"\n\
```\n"
    );

    fs::write(dir.join("AGENTS.md"), &agents_md).map_err(|e| e.to_string())?;
    fs::write(dir.join("CLAUDE.md"), &agents_md).map_err(|e| e.to_string())?;
    Ok((dir, specs.len()))
}

fn validate_custom_tool(tool: &CustomAiTool) -> Result<(), String> {
    if tool.id.trim().is_empty()
        || tool.id.len() > 48
        || !tool
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err("自定义 AI 工具 ID 仅允许字母、数字、-、_。".into());
    }
    if BUILTIN_TOOLS.iter().any(|b| b.id == tool.id) {
        return Err("不能覆盖内置 AI 工具 ID，请使用新的自定义 ID。".into());
    }
    if tool.name.trim().is_empty() || tool.name.len() > 80 {
        return Err("自定义 AI 工具名称不能为空且不超过 80 字符。".into());
    }
    if tool.binary.trim().is_empty()
        || tool.binary.len() > 260
        || tool.binary.chars().any(char::is_control)
    {
        return Err("可执行文件路径或命令名无效。".into());
    }
    Ok(())
}

#[tauri::command(async)]
pub fn ai_tools_detect(store: State<'_, Mutex<Store>>) -> Result<AiToolsOverview, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    let cfg = load_stored_config(&s);
    let tools = detect_all_tools(&cfg);
    let sessions = load_saved_sessions(&s);
    let selected_id = if !cfg.selected_id.is_empty()
        && tools.iter().any(|t| t.id == cfg.selected_id)
    {
        cfg.selected_id
    } else {
        tools
            .iter()
            .find(|t| t.installed)
            .or_else(|| tools.first())
            .map(|t| t.id.clone())
            .unwrap_or_else(|| "claude".into())
    };
    Ok(AiToolsOverview {
        selected_id,
        tools,
        sessions,
        socket_path: cli_socket_path().to_string_lossy().to_string(),
    })
}

#[tauri::command(async)]
pub fn ai_tools_select(
    store: State<'_, Mutex<Store>>,
    tool_id: String,
) -> Result<String, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    let mut cfg = load_stored_config(&s);
    let tools = detect_all_tools(&cfg);
    let trimmed = tool_id.trim().to_string();
    if !tools.iter().any(|t| t.id == trimmed) {
        return Err(format!("未知的外部 AI 工具：{trimmed}"));
    }
    cfg.selected_id = trimmed.clone();
    save_stored_config(&s, &cfg)?;
    Ok(trimmed)
}

#[tauri::command(async)]
pub fn ai_tools_save_custom(
    store: State<'_, Mutex<Store>>,
    tool: CustomAiTool,
    remove: Option<bool>,
) -> Result<AiToolsOverview, String> {
    {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut cfg = load_stored_config(&s);
        if remove.unwrap_or(false) {
            cfg.custom_tools.retain(|item| item.id != tool.id);
            if cfg.selected_id == tool.id {
                cfg.selected_id.clear();
            }
        } else {
            validate_custom_tool(&tool)?;
            cfg.custom_tools.retain(|item| item.id != tool.id);
            cfg.custom_tools.push(tool);
        }
        save_stored_config(&s, &cfg)?;
    }
    ai_tools_detect(store)
}

#[tauri::command]
pub fn ai_tools_launch_session(
    app: AppHandle,
    store: State<'_, Mutex<Store>>,
    sessions: State<'_, crate::pty::SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    req: LaunchAiSessionRequest,
) -> Result<LaunchAiSessionResult, String> {
    let (tool, existing_record) = {
        let s = store.lock().map_err(|e| e.to_string())?;
        let cfg = load_stored_config(&s);
        let tools = detect_all_tools(&cfg);
        let existing = req.session_id.as_deref().and_then(|sid| {
            load_saved_sessions(&s)
                .into_iter()
                .find(|r| r.session_id == sid)
        });
        let target_id = req
            .tool_id
            .clone()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| existing.as_ref().map(|r| r.tool_id.clone()))
            .or_else(|| (!cfg.selected_id.is_empty()).then_some(cfg.selected_id.clone()))
            .or_else(|| tools.iter().find(|t| t.installed).map(|t| t.id.clone()))
            .unwrap_or_else(|| "claude".into());
        let found = tools
            .into_iter()
            .find(|t| t.id == target_id)
            .ok_or_else(|| format!("未找到外部 AI 工具：{target_id}"))?;
        (found, existing)
    };

    let session_id = req
        .session_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(new_session_id);
    let cluster_context = req
        .cluster_context
        .clone()
        .or_else(|| existing_record.as_ref().and_then(|r| r.cluster_context.clone()));
    let cluster_label = req
        .cluster_label
        .clone()
        .or_else(|| existing_record.as_ref().and_then(|r| r.cluster_label.clone()));
    let namespace = req
        .namespace
        .clone()
        .or_else(|| existing_record.as_ref().and_then(|r| r.namespace.clone()));

    let (cwd, skills_count) = prepare_ask_ai_session_workspace(
        &session_id,
        cluster_context.as_deref(),
        cluster_label.as_deref(),
        namespace.as_deref(),
    )?;

    let kubeconfig = cluster_context
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|_| resolve_kubeconfig_for_cluster(&profiles, req.cluster_profile.as_deref()));

    let bin = tool
        .resolved_path
        .clone()
        .unwrap_or_else(|| tool.binary.clone());
    let mut args: Vec<String> = Vec::new();
    if req.resume && !tool.resume_args.is_empty() {
        args.extend(tool.resume_args.clone());
    } else {
        args.extend(tool.interactive_args.clone());
        let prompt = req.prompt.trim();
        if !prompt.is_empty() {
            args.push(prompt.to_string());
        }
    }

    let mut preview_parts = vec![quote_for_shell(ShellFamily::Posix, &bin)];
    for arg in &args {
        preview_parts.push(quote_for_shell(ShellFamily::Posix, arg));
    }
    let command_preview = preview_parts.join(" ");

    let mode = req.mode.as_deref().unwrap_or("pty");
    let pty_session_id = if mode == "external" {
        None
    } else {
        if !tool.installed {
            return Err(format!(
                "未在本机检测到 {}（命令 `{}`），请先安装或在设置中配置自定义路径。",
                tool.name, tool.binary
            ));
        }
        let sid = format!("ai-cli-{session_id}-{}", Utc::now().timestamp_millis() % 100_000);
        let mut cmd = CommandBuilder::new(&bin);
        cmd.args(&args);
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("CONCH_ASK_AI_SESSION", &session_id);
        cmd.env("CONCH_CLI_SOCK", cli_socket_path());
        if let Some(ctx) = cluster_context.as_deref().filter(|s| !s.trim().is_empty()) {
            cmd.env("CONCH_CLUSTER_ID", ctx);
            cmd.env("CONCH_CONTEXT", ctx);
        }
        if let Some(ns) = namespace.as_deref().filter(|s| !s.trim().is_empty()) {
            cmd.env("CONCH_NAMESPACE", ns);
        }
        if let Some(kc) = &kubeconfig {
            let pinned = materialize_pinned_kubeconfig(kc, cluster_context.as_deref(), &session_id);
            cmd.env("KUBECONFIG", pinned);
        }
        // Extend PATH so Homebrew / nvm / local CLIs are visible inside PTY.
        let merged_path = std::env::join_paths(candidate_search_dirs())
            .ok()
            .and_then(|v| v.into_string().ok());
        if let Some(p) = merged_path {
            cmd.env("PATH", p);
        }
        sessions.open_pty_command(&app, &sid, cmd, false, None, None)?;
        Some(sid)
    };

    // Persist session record for resume across restarts.
    {
        let s = store.lock().map_err(|e| e.to_string())?;
        let mut saved = load_saved_sessions(&s);
        let now = Utc::now().to_rfc3339();
        let created_at = existing_record
            .as_ref()
            .map(|r| r.created_at.clone())
            .unwrap_or_else(|| now.clone());
        let prompt_to_store = if req.prompt.trim().is_empty() {
            existing_record
                .as_ref()
                .map(|r| r.prompt.clone())
                .unwrap_or_default()
        } else {
            req.prompt.chars().take(280).collect()
        };
        saved.retain(|r| r.session_id != session_id);
        saved.insert(
            0,
            AiToolSessionRecord {
                session_id: session_id.clone(),
                tool_id: tool.id.clone(),
                tool_name: tool.name.clone(),
                cwd: cwd.to_string_lossy().to_string(),
                cluster_context,
                cluster_label,
                namespace,
                prompt: prompt_to_store,
                created_at,
                last_resumed_at: now,
            },
        );
        save_sessions(&s, &saved)?;
    }

    Ok(LaunchAiSessionResult {
        session_id,
        pty_session_id,
        tool_id: tool.id,
        tool_name: tool.name,
        cwd: cwd.to_string_lossy().to_string(),
        command_preview,
        kubeconfig_injected: kubeconfig.is_some(),
        skills_count,
    })
}

#[tauri::command]
pub fn ai_tools_session_delete(
    store: State<'_, Mutex<Store>>,
    session_id: String,
) -> Result<Vec<AiToolSessionRecord>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    let mut saved = load_saved_sessions(&s);
    saved.retain(|r| r.session_id != session_id);
    save_sessions(&s, &saved)?;
    Ok(saved)
}

/// Opens a cluster-scoped terminal (`shell` or `k9s`) with `CONCH_CLUSTER_ID`,
/// `CONCH_CONTEXT`, `CONCH_CLI_SOCK`, and scoped `KUBECONFIG` pre-injected.
#[tauri::command]
pub fn ai_tools_open_cluster_shell(
    app: AppHandle,
    sessions: State<'_, crate::pty::SessionManager>,
    profiles: State<'_, crate::kube::aks::Profiles>,
    req: ClusterShellRequest,
) -> Result<ClusterShellResult, String> {
    let ctx = req.context.trim();
    if ctx.is_empty() || ctx.chars().any(char::is_control) {
        return Err("无效的集群上下文名称。".into());
    }
    let kind = match req.kind.as_deref().unwrap_or("shell") {
        "k9s" => "k9s",
        _ => "shell",
    };
    let sid = req
        .sid
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("kube-{kind}-{}", Utc::now().timestamp_millis()));

    let kubeconfig = resolve_kubeconfig_for_cluster(&profiles, req.profile.as_deref())
        .map(|kc| materialize_pinned_kubeconfig(&kc, Some(ctx), &sid));

    let mut cmd = if kind == "k9s" {
        let k9s_bin = detect_binary_in_paths("k9s")
            .ok_or_else(|| "未在本机检测到 `k9s`，请先安装（例如 `brew install k9s`）。".to_string())?;
        let mut c = CommandBuilder::new(k9s_bin);
        c.args(["--context", ctx]);
        if let Some(ns) = req.namespace.as_deref().filter(|s| !s.trim().is_empty()) {
            c.args(["-n", ns]);
        }
        c
    } else {
        #[cfg(unix)]
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        #[cfg(windows)]
        let shell = std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".into());
        let mut c = CommandBuilder::new(&shell);
        #[cfg(unix)]
        c.arg("-l");
        c
    };

    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("CONCH_CLUSTER_ID", ctx);
    cmd.env("CONCH_CONTEXT", ctx);
    cmd.env("CONCH_CLI_SOCK", cli_socket_path());
    if let Some(ns) = req.namespace.as_deref().filter(|s| !s.trim().is_empty()) {
        cmd.env("CONCH_NAMESPACE", ns);
    }
    if let Some(kc) = &kubeconfig {
        cmd.env("KUBECONFIG", kc);
    }
    if let Ok(path_str) = std::env::join_paths(candidate_search_dirs()).map(|v| v.to_string_lossy().to_string()) {
        cmd.env("PATH", path_str);
    }
    if let Ok(home) = std::env::var("HOME") {
        cmd.cwd(home);
    }

    sessions.open_pty_command(&app, &sid, cmd, false, None, None)?;
    Ok(ClusterShellResult {
        sid,
        kind: kind.to_string(),
        context: ctx.to_string(),
        kubeconfig_injected: kubeconfig.is_some(),
    })
}

/// Simple `{{var}}` prompt template renderer shared by background jobs.
pub fn render_prompt_template(template: &str, vars: &HashMap<String, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        let needle = format!("{{{{{k}}}}}");
        out = out.replace(&needle, v);
    }
    out
}
