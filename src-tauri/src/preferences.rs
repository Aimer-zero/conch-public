//! User-facing settings operations. Secrets never enter profiles or backups.
use crate::store::{HostInput, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Mutex};
use tauri::State;
type Db<'a> = State<'a, Mutex<Store>>;

fn default_protocol() -> String { "openai".into() }
fn default_prompt_caching() -> bool { true }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub base_url: String,
    pub model: String,
    #[serde(default = "default_protocol")]
    pub protocol: String,
    #[serde(default, alias = "apiVersion")]
    pub api_version: String,
    #[serde(default, alias = "proxyUrl")]
    pub proxy_url: String,
    #[serde(default = "default_prompt_caching", alias = "promptCaching")]
    pub prompt_caching: bool,
}
pub fn profiles(s: &Store) -> Result<Vec<Profile>, String> {
    let mut items: Vec<Profile> = serde_json::from_str(&s.setting_get("provider.profiles")?.unwrap_or_else(|| "[]".into())).map_err(|e| e.to_string())?;
    if let Some(raw) = s.setting_get("provider.default")? {
        let p: Profile = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if !items.iter().any(|v| v.name == p.name) { items.push(p); }
    }
    Ok(items)
}
#[tauri::command]
pub fn provider_list(state: Db<'_>) -> Result<Vec<Profile>, String> { profiles(&*state.lock().map_err(|e| e.to_string())?) }
#[tauri::command]
pub fn provider_activate(state: Db<'_>, name: String) -> Result<(), String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    let p = profiles(&s)?.into_iter().find(|p| p.name == name).ok_or("模型配置不存在")?;
    s.setting_set("provider.default", &serde_json::to_string(&p).map_err(|e| e.to_string())?)
}
#[tauri::command]
pub async fn provider_delete(state: Db<'_>, name: String) -> Result<(), String> {
    {
        let s = state.lock().map_err(|e| e.to_string())?;
        let items = profiles(&s)?;
        if !items.iter().any(|p| p.name == name) {
            return Err("模型配置不存在".into());
        }
        let active: Option<Profile> = s
            .setting_get("provider.default")?
            .map(|v| serde_json::from_str(&v))
            .transpose()
            .map_err(|e| e.to_string())?;
        if active.is_some_and(|p| p.name == name) {
            return Err("请先切换到另一个模型配置，再删除当前配置".into());
        }
    }
    let key = format!("llm.{name}.key");
    tokio::task::spawn_blocking(move || crate::secrets::delete(&key))
        .await
        .map_err(|e| e.to_string())??;
    let s = state.lock().map_err(|e| e.to_string())?;
    let active: Option<Profile> = s
        .setting_get("provider.default")?
        .map(|v| serde_json::from_str(&v))
        .transpose()
        .map_err(|e| e.to_string())?;
    if active.is_some_and(|p| p.name == name) {
        return Err("请先切换到另一个模型配置，再删除当前配置".into());
    }
    let mut items = profiles(&s)?;
    items.retain(|p| p.name != name);
    let _ = s.conn.execute("DELETE FROM providers WHERE name=?1", [&name]);
    s.setting_set(
        "provider.profiles",
        &serde_json::to_string(&items).map_err(|e| e.to_string())?,
    )
}

pub fn validate_setting(key: &str, value: &str) -> Result<(), String> {
    match key {
        key if key.starts_with("team.") => return Err("团队连接必须通过专用接口保存".into()),
        "agent.policy.v1" => return Err("执行权限必须通过专用权限接口保存".into()),
        "mcp.local.config.v1" => return Err("本地 MCP 服务配置必须通过专用接口保存".into()),
        "kube.cluster_envs.v1" => return Err("集群环境标签必须通过专用接口保存".into()),
        crate::scheduler::TRAY_MINIMIZE_SETTING_KEY => return Err("托盘驻留偏好必须通过专用接口保存".into()),
        crate::kube::client_pool::BACKEND_MODE_SETTING_KEY => return Err("Kubernetes 引擎设置必须通过专用接口保存".into()),
        "sftp.transfer_queue.config.v1" => return Err("传输队列配置必须通过专用接口保存".into()),
        crate::kube::discovery::SETTINGS_KEY => return Err("云集群发现设置必须通过专用接口保存".into()),
        crate::kube::pod_tools::FORWARD_SETTINGS_KEY => return Err("端口转发配置必须通过专用接口保存".into()),
        crate::sync_vault::VAULT_SYNC_CONFIG_KEY => return Err("加密保险库同步配置必须通过专用接口保存".into()),
        crate::updater::UPDATE_CHANNEL_SETTING_KEY => return Err("更新通道必须通过专用接口保存".into()),
        crate::enterprise::ENTERPRISE_NETWORK_KEY => return Err("企业网络设置必须通过专用接口保存".into()),
        key if key.starts_with(crate::kube::integrations::ARGO_ALIAS_PREFIX) => return Err("Argo CD API 地址绑定必须通过专用接口保存".into()),
        "update.auto" if !["true", "false"].contains(&value) => return Err("自动更新检查设置无效".into()),
        "agent.mode" if !["manual", "auto"].contains(&value) => return Err("审批模式无效".into()),
        "agent.restore" if !["on", "off"].contains(&value) => return Err("恢复设置无效".into()),
        "agent.rules" => { let rules: Vec<crate::rules::CustomRule> = serde_json::from_str(value).map_err(|e| format!("规则格式无效：{e}"))?; crate::rules::validate_rules(&rules)?; }
        "agent.routing.v1" => {
            if value.len() > 4096 { return Err("模型路由配置过长".into()); }
            let parsed: Value = serde_json::from_str(value).map_err(|e| format!("模型路由配置格式无效：{e}"))?;
            if !parsed.is_object() { return Err("模型路由配置必须是 JSON 对象".into()); }
        }
        _ => {}
    }
    Ok(())
}
#[tauri::command]
pub fn agent_preferences_save(state: Db<'_>, mode: String, restore: bool, rules: Vec<crate::rules::CustomRule>) -> Result<(), String> {
    validate_setting("agent.mode", &mode)?; crate::rules::validate_rules(&rules)?;
    let s = state.lock().map_err(|e| e.to_string())?;
    let tx = s.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    s.setting_set("agent.mode", &mode)?;
    s.setting_set("agent.restore", if restore { "on" } else { "off" })?;
    s.setting_set("agent.rules", &serde_json::to_string(&rules).map_err(|e| e.to_string())?)?;
    tx.commit().map_err(|e| e.to_string())
}

pub fn validate_host(h: &HostInput) -> Result<(), String> {
    let proto = crate::store::validate_host_protocol(&h.protocol)?;
    if h.alias.trim().is_empty() || h.alias.len() > 256 || h.alias.chars().any(char::is_control) {
        return Err("主机配置字段无效（别名不能为空且不能包含控制字符）".into());
    }
    if proto == "ssh" {
        if [&h.host, &h.username].iter().any(|s| s.trim().is_empty() || s.len() > 256 || s.chars().any(char::is_control))
            || h.port == 0 || !["password", "key", "agent", "keyboard-interactive"].contains(&h.auth_type.as_str())
            || h.group_name.len() > 256 || h.key_path.as_ref().is_some_and(|p| p.len() > 4096 || p.chars().any(char::is_control))
            || h.certificate_path.as_ref().is_some_and(|p| p.len() > 4096 || p.chars().any(char::is_control))
            || !(1..=3600).contains(&h.keepalive_interval_secs) || !(1..=100).contains(&h.keepalive_max)
            || !(1..=300).contains(&h.connect_timeout_secs) || !(1..=300).contains(&h.auth_timeout_secs) {
            return Err("主机配置字段无效（地址、用户名、端口或超时）".into());
        }
    } else if proto == "telnet" || proto == "vnc" || proto == "rdp" {
        if h.host.trim().is_empty() || h.host.len() > 256 || h.host.chars().any(char::is_control) || h.port == 0 {
            return Err(format!("{} 主机地址或端口无效", proto.to_uppercase()));
        }
    } else if proto == "serial"
        && (h.host.trim().is_empty() || h.host.len() > 512 || h.host.chars().any(char::is_control))
    {
        return Err("串口设备路径不能为空".into());
    }
    crate::store::validate_encoding(&h.encoding)?;
    if [
        &h.local_cmd_pre_connect,
        &h.local_cmd_post_connect,
        &h.local_cmd_pre_disconnect,
    ]
    .iter()
    .any(|s| s.len() > 2048 || s.contains('\0'))
    {
        return Err("本地钩子命令过长或包含非法字符".into());
    }
    if h.session_log_dir.len() > 1024 || h.session_log_dir.chars().any(char::is_control) {
        return Err("会话日志目录路径无效".into());
    }
    if h.serial_config.len() > 2048 || h.serial_config.contains('\0') {
        return Err("串口配置过长".into());
    }
    if h.rdp_options.len() > 4096 || h.rdp_options.contains('\0') {
        return Err("RDP 配置过长或包含非法字符".into());
    }
    if h.vnc_options.len() > 4096 || h.vnc_options.contains('\0') {
        return Err("VNC 配置过长或包含非法字符".into());
    }
    if h.expect_rules.len() > 16384 || h.expect_rules.contains('\0') {
        return Err("自动应答脚本配置过长或包含非法字符".into());
    }
    crate::x11::validate_x11_mode(&h.forward_x11)?;
    crate::store::validate_file_transfer_mode(&h.file_transfer_mode)?;
    if let Some(env) = h.env.as_deref() {
        crate::store::normalize_env_tag(env)?;
    }
    let proxy_type = crate::store::normalize_proxy_type(&h.proxy_type)?;
    if h.proxy_host.len() > 256 || h.proxy_host.chars().any(char::is_control) {
        return Err("代理主机地址无效".into());
    }
    if h.proxy_command.len() > 1024 || h.proxy_command.chars().any(char::is_control) {
        return Err("ProxyCommand 配置过长或包含非法控制字符".into());
    }
    match proxy_type {
        "http" | "socks5" => {
            crate::ssh_proxy::validate_proxy_host(&h.proxy_host)?;
            if !h.proxy_username.is_empty() {
                crate::ssh_proxy::ProxyCredentials {
                    username: h.proxy_username.clone(),
                    // Empty means preserve the saved password; validate supplied values only.
                    password: h.proxy_password.clone().filter(|v| !v.is_empty()).unwrap_or_else(|| "saved".into()),
                }.validate(proxy_type == "socks5")?;
            } else if h.proxy_password.as_ref().is_some_and(|v| !v.is_empty()) {
                return Err("SSH_PROXY_AUTH_INVALID".into());
            }
            if h.proxy_port == 0 {
                return Err("HTTP / SOCKS5 代理端口必须在 1–65535 范围内".into());
            }
        }
        "command" => {
            let clean = h.proxy_command.trim();
            let tokens = shell_words::split(clean)
                .map_err(|e| format!("ProxyCommand 引号或转义无效：{e}"))?;
            if tokens.is_empty() || tokens[0].is_empty() || tokens[0].contains('%') {
                return Err("ProxyCommand 必须包含有效的可执行命令名".into());
            }
        }
        _ => {}
    }
    Ok(())
}
const BACKUP_KEYS: &[&str] = &["agent.mode", "agent.restore", "agent.rules", "terminal.snippets"];
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup { format: String, version: u32, hosts: Vec<Value>, preferences: BTreeMap<String, String> }
pub fn backup(s: &Store) -> Result<Backup, String> {
    let mut preferences = BTreeMap::new();
    for key in BACKUP_KEYS { if let Some(v) = s.setting_get(key)? { preferences.insert(key.to_string(), v); } }
    let all = s.host_list()?;
    let hosts = all.iter().map(|h| {
        let mut v = serde_json::to_value(h).expect("Host serialization");
        let obj = v.as_object_mut().unwrap();
        obj.remove("jump_host_id");
        if let Some(id) = h.jump_host_id {
            if let Some(pos) = all.iter().position(|p| p.id == id) {
                obj.insert("jump_index".into(), json!(pos));
            }
        }
        obj.remove("id"); obj.remove("sort_order"); v
    }).collect();
    Ok(Backup { format: "conch-backup".into(), version: 1, hosts, preferences })
}
fn parse_backup(text: &str) -> Result<Backup, String> {
    if text.len() > 2_000_000 { return Err("备份超过 2 MB".into()); }
    let b: Backup = serde_json::from_str(text).map_err(|e| format!("备份格式错误：{e}"))?;
    if b.format != "conch-backup" || b.version != 1 || b.hosts.len() > 2000 { return Err("不支持的备份格式或主机数量".into()); }
    for v in &b.hosts {
        if v.get("jump_host_id").is_some_and(|v| !v.is_null()) { return Err("备份不能使用本机跳板 ID".into()); }
        if let Some(index) = v.get("jump_index") { if index.as_u64().is_none_or(|i|i as usize>=b.hosts.len()) { return Err("备份跳板引用无效".into()); } }
        if ["password", "passphrase", "id"].iter().any(|k| v.get(k).is_some()) { return Err("备份不得包含凭据或主机 ID".into()); }
        let h: HostInput = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?; validate_host(&h)?;
    }
    for (k, v) in &b.preferences {
        if !BACKUP_KEYS.contains(&k.as_str()) { return Err(format!("不允许导入设置：{k}")); }
        validate_setting(k, v)?;
        if k == "terminal.snippets" {
            let items: Vec<crate::snippets::Snippet> = serde_json::from_str(v).map_err(|e| e.to_string())?;
            crate::snippets::validate(&items)?;
        }
    }
    Ok(b)
}
pub fn import(s: &Store, text: &str, apply: bool) -> Result<Value, String> {
    let b = parse_backup(text)?;
    let mut existing = s.host_list()?;
    let tx = s.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut added = 0; let mut skipped = 0;
    let mut ids = Vec::new(); let mut created = Vec::new();
    for v in &b.hosts {
        let h: HostInput = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
        if let Some(old) = existing.iter().find(|v| v.host == h.host && v.port == h.port && v.username == h.username && v.alias == h.alias) {
            ids.push(old.id); created.push(false); skipped += 1; continue;
        }
        let host = s.host_save(h)?; ids.push(host.id); created.push(true); existing.push(host); added += 1;
    }
    for (i,v) in b.hosts.iter().enumerate() {
        let jump = v.get("jump_index").and_then(Value::as_u64).map(|n|ids[n as usize]);
        if !created[i] {
            if s.host_by_id(ids[i])?.jump_host_id != jump { return Err("同名现有连接的跳板配置不同，请先编辑或重命名后导入".into()); }
            continue;
        }
        let mut h: HostInput = serde_json::from_value(v.clone()).map_err(|e|e.to_string())?;
        h.id = Some(ids[i]); h.jump_host_id = jump; s.host_save(h)?;
    }
    if apply {
        for (k, v) in &b.preferences { s.setting_set(k, v)?; }
        tx.commit().map_err(|e| e.to_string())?;
    } // dry run rolls back all rows, including AUTOINCREMENT.
    Ok(json!({"added":added,"skipped":skipped,"preferences":b.preferences.keys().collect::<Vec<_>>(),"hosts":b.hosts.iter().map(|h|json!({"alias":h["alias"],"host":h["host"],"port":h["port"],"username":h["username"]})).collect::<Vec<_>>()}))
}
#[tauri::command]
pub fn backup_import(state: Db<'_>, text: String, apply: bool) -> Result<Value, String> { import(&*state.lock().map_err(|e| e.to_string())?, &text, apply) }
#[tauri::command]
pub async fn backup_export(state: Db<'_>) -> Result<Option<String>, String> {
    let text = { let s = state.lock().map_err(|e| e.to_string())?; serde_json::to_string_pretty(&backup(&s)?).map_err(|e| e.to_string())? };
    let Some(p) = rfd::AsyncFileDialog::new().set_file_name("conch-backup.json").add_filter("Conch backup", &["json"]).save_file().await else { return Ok(None); };
    tokio::fs::write(p.path(), text).await.map_err(|e| e.to_string())?;
    Ok(Some(p.path().display().to_string()))
}

#[tauri::command]
pub fn audit_list(state: Db<'_>, before: Option<i64>, query: String) -> Result<Vec<Value>, String> {
    if query.len() > 512 { return Err("搜索内容过长".into()); }
    let s = state.lock().map_err(|e| e.to_string())?;
    let mut stmt = s.conn.prepare("SELECT id,session_id,command,level,reason,action,created_at FROM audit_log WHERE id < ?1 AND (instr(command,?2)>0 OR instr(reason,?2)>0 OR instr(action,?2)>0) ORDER BY id DESC LIMIT 100").map_err(|e| e.to_string())?;
    let rows = stmt.query_map(rusqlite::params![before.unwrap_or(i64::MAX),query], |r| Ok(json!({"id":r.get::<_,i64>(0)?,"sessionId":r.get::<_,i64>(1)?,"command":r.get::<_,String>(2)?,"level":r.get::<_,String>(3)?,"reason":r.get::<_,String>(4)?,"action":r.get::<_,String>(5)?,"createdAt":r.get::<_,String>(6)?}))).map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>,_>>().map_err(|e| e.to_string())
}

fn audit_query_impl(s: &Store, page: u64, page_size: u64, query: &str, level: &str) -> Result<Value, String> {
    if query.len() > 512 { return Err("搜索内容过长".into()); }
    let q = query.trim().to_lowercase();
    let lvl = level.trim().to_lowercase();
    let size = page_size.clamp(1, 100) as i64;
    let total: i64 = s.conn.query_row(
        "SELECT COUNT(*) FROM audit_log
         WHERE (?1 = '' OR lower(level) = ?1)
           AND (?2 = '' OR instr(lower(command), ?2) > 0 OR instr(lower(reason), ?2) > 0 OR instr(lower(action), ?2) > 0)",
        rusqlite::params![lvl, q],
        |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    let total_pages = ((total as u64).saturating_add(size as u64 - 1) / (size as u64)).max(1);
    let safe_page = page.clamp(1, total_pages);
    let offset = ((safe_page - 1) as i64) * size;
    let mut stmt = s.conn.prepare(
        "SELECT id,session_id,command,level,reason,action,created_at FROM audit_log
         WHERE (?1 = '' OR lower(level) = ?1)
           AND (?2 = '' OR instr(lower(command), ?2) > 0 OR instr(lower(reason), ?2) > 0 OR instr(lower(action), ?2) > 0)
         ORDER BY id DESC LIMIT ?3 OFFSET ?4",
    ).map_err(|e| e.to_string())?;
    let items: Vec<Value> = stmt.query_map(rusqlite::params![lvl, q, size, offset], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "sessionId": r.get::<_, i64>(1)?,
            "command": r.get::<_, String>(2)?,
            "level": r.get::<_, String>(3)?,
            "reason": r.get::<_, String>(4)?,
            "action": r.get::<_, String>(5)?,
            "createdAt": r.get::<_, String>(6)?,
        }))
    }).map_err(|e| e.to_string())?
      .collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    Ok(json!({ "items": items, "total": total, "page": safe_page, "pageSize": size }))
}

fn audit_delete_impl(s: &Store, id: i64) -> Result<bool, String> {
    let changed = s.conn.execute("DELETE FROM audit_log WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn audit_clear_impl(s: &Store, query: &str, level: &str) -> Result<u64, String> {
    if query.len() > 512 { return Err("搜索内容过长".into()); }
    let q = query.trim().to_lowercase();
    let lvl = level.trim().to_lowercase();
    let changed = s.conn.execute(
        "DELETE FROM audit_log
         WHERE (?1 = '' OR lower(level) = ?1)
           AND (?2 = '' OR instr(lower(command), ?2) > 0 OR instr(lower(reason), ?2) > 0 OR instr(lower(action), ?2) > 0)",
        rusqlite::params![lvl, q],
    ).map_err(|e| e.to_string())?;
    Ok(changed as u64)
}

#[allow(non_snake_case)]
#[tauri::command]
pub fn audit_query(state: Db<'_>, page: u64, pageSize: u64, query: String, level: String) -> Result<Value, String> {
    audit_query_impl(&*state.lock().map_err(|e| e.to_string())?, page, pageSize, &query, &level)
}

#[tauri::command]
pub fn audit_delete(state: Db<'_>, id: i64) -> Result<bool, String> {
    audit_delete_impl(&*state.lock().map_err(|e| e.to_string())?, id)
}

#[tauri::command]
pub fn audit_clear(state: Db<'_>, query: String, level: String) -> Result<u64, String> {
    audit_clear_impl(&*state.lock().map_err(|e| e.to_string())?, &query, &level)
}

#[tauri::command]
pub fn audit_reject(state: Db<'_>, sid: String, command: String, session_id: Option<i64>) -> Result<(), String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    let v = crate::rules::assess(&command, &crate::rules::stored_rules(&s)?);
    s.audit_add(session_id.unwrap_or(0), &command, &format!("{:?}",v.level).to_lowercase(), &format!("{sid} · {}",v.reason), "rejected")?;
    Ok(())
}
