//! Shell-domain persisted entities introduced in SQLite schema v8:
//! - Host shell option normalizers/validators (encoding, backspace, log mode, protocol, jump chain)
//! - Decoupled reusable Credentials library (`credentials`, secrets stored in OS Keychain)
//! - Hierarchical multi-line Snippets (`snippet_groups`, `snippet_items`)
//! - Nested Host/Workspace Notes (`note_groups`, `notes`)

use super::Store;
use rusqlite::params;
use serde::{Deserialize, Serialize};

pub const SUPPORTED_ENCODINGS: &[&str] = &[
    "UTF-8",
    "GBK",
    "GB2312",
    "GB18030",
    "BIG5",
    "Shift_JIS",
    "EUC-JP",
    "EUC-KR",
    "ISO-8859-1",
];

pub fn normalize_encoding(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "UTF-8".into();
    }
    let upper = trimmed.to_ascii_uppercase();
    match upper.as_str() {
        "UTF-8" | "UTF8" => "UTF-8".into(),
        "GBK" => "GBK".into(),
        "GB2312" => "GB2312".into(),
        "GB18030" => "GB18030".into(),
        "BIG5" => "BIG5".into(),
        "SHIFT_JIS" | "SHIFT-JIS" | "SJIS" => "Shift_JIS".into(),
        "EUC-JP" | "EUCJP" => "EUC-JP".into(),
        "EUC-KR" | "EUCKR" => "EUC-KR".into(),
        "ISO-8859-1" | "LATIN1" => "ISO-8859-1".into(),
        _ => "UTF-8".into(),
    }
}

pub fn validate_encoding(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("UTF-8".into());
    }
    let upper = trimmed.to_ascii_uppercase();
    match upper.as_str() {
        "UTF-8" | "UTF8" => Ok("UTF-8".into()),
        "GBK" => Ok("GBK".into()),
        "GB2312" => Ok("GB2312".into()),
        "GB18030" => Ok("GB18030".into()),
        "BIG5" => Ok("BIG5".into()),
        "SHIFT_JIS" | "SHIFT-JIS" | "SJIS" => Ok("Shift_JIS".into()),
        "EUC-JP" | "EUCJP" => Ok("EUC-JP".into()),
        "EUC-KR" | "EUCKR" => Ok("EUC-KR".into()),
        "ISO-8859-1" | "LATIN1" => Ok("ISO-8859-1".into()),
        other => Err(format!("不支持的字符编码：{other}")),
    }
}

pub fn normalize_backspace_sequence(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "BS" | "CTRL-H" | "^H" => "BS".into(),
        _ => "DEL".into(),
    }
}

pub fn normalize_session_log_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "printable" => "printable".into(),
        "all" => "all".into(),
        _ => "disabled".into(),
    }
}

pub fn normalize_host_protocol(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "telnet" => "telnet".into(),
        "serial" => "serial".into(),
        "vnc" => "vnc".into(),
        "rdp" => "rdp".into(),
        _ => "ssh".into(),
    }
}

pub fn validate_host_protocol(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "ssh" => Ok("ssh"),
        "telnet" => Ok("telnet"),
        "serial" => Ok("serial"),
        "vnc" => Ok("vnc"),
        "rdp" => Ok("rdp"),
        other => Err(format!(
            "不支持的协议类型：{other}（仅支持 ssh / telnet / serial / vnc / rdp）"
        )),
    }
}

pub fn normalize_telnet_line_ending(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "LF" => "LF".into(),
        "CR" => "CR".into(),
        _ => "CRLF".into(),
    }
}

/// Parse an ordered list of jump host IDs — accepts both comma-separated strings (`"1,2,3"`)
/// and JSON arrays (`"[1,2,3]"` / `["1","2"]`) — deduplicating while preserving order and
/// capping at 8 hops.
pub fn parse_jump_host_ids(raw: &str) -> Vec<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut push_id = |id: i64| -> bool {
        if id > 0 && !out.contains(&id) && out.len() < 8 {
            out.push(id);
        }
        out.len() >= 8
    };
    if trimmed.starts_with('[') {
        if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(trimmed) {
            for item in arr {
                if let Some(id) = item
                    .as_i64()
                    .or_else(|| item.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                {
                    if push_id(id) {
                        break;
                    }
                }
            }
            return out;
        }
    }
    for part in trimmed.split(',') {
        let piece = part.trim();
        if piece.is_empty() {
            continue;
        }
        if let Ok(id) = piece.parse::<i64>() {
            if push_id(id) {
                break;
            }
        }
    }
    out
}

pub fn format_jump_host_ids(ids: &[i64]) -> String {
    ids.iter()
        .filter(|&&id| id > 0)
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn gen_id(prefix: &str) -> Result<String, String> {
    let mut rnd = [0u8; 8];
    getrandom::fill(&mut rnd).map_err(|e| e.to_string())?;
    let hex: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{prefix}-{hex}"))
}

// ---------------------------------------------------------------------------
// Reusable Credentials Library (`credentials`, secrets stay in OS Keychain)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CredentialRecord {
    pub id: String,
    pub name: String,
    pub credential_type: String, // "password" | "key"
    pub username: String,
    pub key_path: String,
    pub certificate_path: String,
    pub sync_enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default = "default_cred_type")]
    pub credential_type: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub key_path: String,
    #[serde(default)]
    pub certificate_path: String,
    #[serde(default = "default_true_val")]
    pub sync_enabled: bool,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
}

impl std::fmt::Debug for CredentialInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialInput")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("credential_type", &self.credential_type)
            .field("secrets", &"[redacted]")
            .finish_non_exhaustive()
    }
}

fn default_cred_type() -> String {
    "key".into()
}
fn default_true_val() -> bool {
    true
}

pub fn credential_password_key(id: &str) -> String {
    format!("cred.{id}.password")
}

pub fn credential_passphrase_key(id: &str) -> String {
    format!("cred.{id}.passphrase")
}

// ---------------------------------------------------------------------------
// Hierarchical Snippets (`snippet_groups` + `snippet_items`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnippetGroup {
    pub id: String,
    pub name: String,
    pub parent_id: String,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnippetGroupInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub parent_id: String,
    #[serde(default)]
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnippetParamDef {
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub default_value: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnippetItem {
    pub id: String,
    pub name: String,
    pub content: String,
    pub description: String,
    pub group_id: String,
    pub tags: Vec<String>,
    pub params: Vec<SnippetParamDef>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnippetItemInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub content: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub group_id: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub params: Vec<SnippetParamDef>,
}

// ---------------------------------------------------------------------------
// Nested Notes (`note_groups` + `notes`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NoteGroup {
    pub id: String,
    pub name: String,
    pub parent_id: String,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteGroupInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub parent_id: String,
    #[serde(default)]
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NoteRecord {
    pub id: String,
    pub title: String,
    pub content: String,
    pub plain_text: String,
    pub group_id: String,
    pub host_id: Option<i64>,
    pub note_type: String,
    pub tags: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteInput {
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub plain_text: String,
    #[serde(default)]
    pub group_id: String,
    #[serde(default)]
    pub host_id: Option<i64>,
    #[serde(default = "default_note_type")]
    pub note_type: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_note_type() -> String {
    "markdown".into()
}

impl Store {
    // --- Credentials ---

    pub fn credential_list(&self) -> Result<Vec<CredentialRecord>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,name,credential_type,username,key_path,certificate_path,sync_enabled,created_at,updated_at
                 FROM credentials ORDER BY updated_at DESC, name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| {
                Ok(CredentialRecord {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    credential_type: r.get(2)?,
                    username: r.get(3)?,
                    key_path: r.get(4)?,
                    certificate_path: r.get(5)?,
                    sync_enabled: r.get::<_, i64>(6)? != 0,
                    created_at: r.get(7)?,
                    updated_at: r.get(8)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn credential_get(&self, id: &str) -> Result<Option<CredentialRecord>, String> {
        let clean = id.trim();
        if clean.is_empty() {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT id,name,credential_type,username,key_path,certificate_path,sync_enabled,created_at,updated_at
                 FROM credentials WHERE id=?1",
                [clean],
                |r| {
                    Ok(CredentialRecord {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        credential_type: r.get(2)?,
                        username: r.get(3)?,
                        key_path: r.get(4)?,
                        certificate_path: r.get(5)?,
                        sync_enabled: r.get::<_, i64>(6)? != 0,
                        created_at: r.get(7)?,
                        updated_at: r.get(8)?,
                    })
                },
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other.to_string()),
            })
    }

    pub fn credential_save(&self, input: &CredentialInput) -> Result<CredentialRecord, String> {
        let name = input.name.trim();
        if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
            return Err("凭据名称不能为空且不能包含控制字符".into());
        }
        let cred_type = match input.credential_type.trim().to_ascii_lowercase().as_str() {
            "password" => "password",
            "key" => "key",
            other => return Err(format!("不支持的凭据类型：{other}（仅支持 password / key）")),
        };
        let username = input.username.trim();
        let key_path = input.key_path.trim();
        let cert_path = input.certificate_path.trim();
        if username.len() > 256
            || key_path.len() > 4096
            || cert_path.len() > 4096
            || [username, key_path, cert_path]
                .iter()
                .any(|s| s.chars().any(char::is_control))
        {
            return Err("凭据字段过长或包含非法控制字符".into());
        }
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => existing.to_string(),
            None => gen_id("cred")?,
        };
        let sync_int = i64::from(input.sync_enabled);
        self.conn
            .execute(
                "INSERT INTO credentials(id,name,credential_type,username,key_path,certificate_path,sync_enabled,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                   name=excluded.name,
                   credential_type=excluded.credential_type,
                   username=excluded.username,
                   key_path=excluded.key_path,
                   certificate_path=excluded.certificate_path,
                   sync_enabled=excluded.sync_enabled,
                   updated_at=datetime('now')",
                params![id, name, cred_type, username, key_path, cert_path, sync_int],
            )
            .map_err(|e| e.to_string())?;
        self.credential_get(&id)?
            .ok_or_else(|| "保存凭据后未能读取记录".into())
    }

    pub fn credential_delete(&self, id: &str) -> Result<bool, String> {
        let clean = id.trim();
        let in_use: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM hosts WHERE credential_id=?1)",
                [clean],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if in_use {
            return Err("有主机正在引用此凭据，请先解除关联后再删除".into());
        }
        let changed = self
            .conn
            .execute("DELETE FROM credentials WHERE id=?1", [clean])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    // --- Snippet Groups & Items ---

    pub fn snippet_group_list(&self) -> Result<Vec<SnippetGroup>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,name,parent_id,sort_order,created_at,updated_at
                 FROM snippet_groups ORDER BY sort_order ASC, name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| {
                Ok(SnippetGroup {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    parent_id: r.get(2)?,
                    sort_order: r.get(3)?,
                    created_at: r.get(4)?,
                    updated_at: r.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn snippet_group_save(&self, input: &SnippetGroupInput) -> Result<SnippetGroup, String> {
        let name = input.name.trim();
        if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            return Err("片段分组名称无效".into());
        }
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => existing.to_string(),
            None => gen_id("sg")?,
        };
        let parent_id = input.parent_id.trim();
        if parent_id == id {
            return Err("分组不能将自身设为父分组".into());
        }
        self.conn
            .execute(
                "INSERT INTO snippet_groups(id,name,parent_id,sort_order,updated_at)
                 VALUES(?1,?2,?3,?4,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                   name=excluded.name,
                   parent_id=excluded.parent_id,
                   sort_order=excluded.sort_order,
                   updated_at=datetime('now')",
                params![id, name, parent_id, input.sort_order],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .query_row(
                "SELECT id,name,parent_id,sort_order,created_at,updated_at FROM snippet_groups WHERE id=?1",
                [&id],
                |r| {
                    Ok(SnippetGroup {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        parent_id: r.get(2)?,
                        sort_order: r.get(3)?,
                        created_at: r.get(4)?,
                        updated_at: r.get(5)?,
                    })
                },
            )
            .map_err(|e| e.to_string())
    }

    pub fn snippet_group_delete(&self, id: &str) -> Result<bool, String> {
        let clean = id.trim();
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute("UPDATE snippet_items SET group_id='' WHERE group_id=?1", [clean])
            .map_err(|e| e.to_string())?;
        tx.execute("UPDATE snippet_groups SET parent_id='' WHERE parent_id=?1", [clean])
            .map_err(|e| e.to_string())?;
        let changed = tx
            .execute("DELETE FROM snippet_groups WHERE id=?1", [clean])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    pub fn snippet_item_list(&self) -> Result<Vec<SnippetItem>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,name,content,description,group_id,tags_json,params_json,created_at,updated_at
                 FROM snippet_items ORDER BY updated_at DESC, name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| {
                let tags_raw: String = r.get(5)?;
                let params_raw: String = r.get(6)?;
                Ok(SnippetItem {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    content: r.get(2)?,
                    description: r.get(3)?,
                    group_id: r.get(4)?,
                    tags: serde_json::from_str(&tags_raw).unwrap_or_default(),
                    params: serde_json::from_str(&params_raw).unwrap_or_default(),
                    created_at: r.get(7)?,
                    updated_at: r.get(8)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn snippet_item_save(&self, input: &SnippetItemInput) -> Result<SnippetItem, String> {
        let name = input.name.trim();
        if name.is_empty() || name.len() > 200 || name.chars().any(char::is_control) {
            return Err("命令片段名称无效".into());
        }
        if input.content.trim().is_empty() || input.content.len() > 65_536 {
            return Err("命令片段内容不能为空且不得超过 64 KiB".into());
        }
        if input.content.contains('\0') {
            return Err("命令片段内容不能包含空字节".into());
        }
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => existing.to_string(),
            None => gen_id("snip")?,
        };
        let clean_tags: Vec<String> = input
            .tags
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty() && t.len() <= 64)
            .take(16)
            .collect();
        let tags_json = serde_json::to_string(&clean_tags).map_err(|e| e.to_string())?;
        let params_json = serde_json::to_string(&input.params).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO snippet_items(id,name,content,description,group_id,tags_json,params_json,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                   name=excluded.name,
                   content=excluded.content,
                   description=excluded.description,
                   group_id=excluded.group_id,
                   tags_json=excluded.tags_json,
                   params_json=excluded.params_json,
                   updated_at=datetime('now')",
                params![
                    id,
                    name,
                    input.content,
                    input.description.trim(),
                    input.group_id.trim(),
                    tags_json,
                    params_json
                ],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .query_row(
                "SELECT id,name,content,description,group_id,tags_json,params_json,created_at,updated_at
                 FROM snippet_items WHERE id=?1",
                [&id],
                |r| {
                    let tags_raw: String = r.get(5)?;
                    let params_raw: String = r.get(6)?;
                    Ok(SnippetItem {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        content: r.get(2)?,
                        description: r.get(3)?,
                        group_id: r.get(4)?,
                        tags: serde_json::from_str(&tags_raw).unwrap_or_default(),
                        params: serde_json::from_str(&params_raw).unwrap_or_default(),
                        created_at: r.get(7)?,
                        updated_at: r.get(8)?,
                    })
                },
            )
            .map_err(|e| e.to_string())
    }

    pub fn snippet_item_delete(&self, id: &str) -> Result<bool, String> {
        let changed = self
            .conn
            .execute("DELETE FROM snippet_items WHERE id=?1", [id.trim()])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    // --- Note Groups & Notes ---

    pub fn note_group_list(&self) -> Result<Vec<NoteGroup>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,name,parent_id,sort_order,created_at,updated_at
                 FROM note_groups ORDER BY sort_order ASC, name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| {
                Ok(NoteGroup {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    parent_id: r.get(2)?,
                    sort_order: r.get(3)?,
                    created_at: r.get(4)?,
                    updated_at: r.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn note_group_save(&self, input: &NoteGroupInput) -> Result<NoteGroup, String> {
        let name = input.name.trim();
        if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            return Err("笔记文件夹名称无效".into());
        }
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => existing.to_string(),
            None => gen_id("ng")?,
        };
        let parent_id = input.parent_id.trim();
        if parent_id == id {
            return Err("文件夹不能将自身设为父文件夹".into());
        }
        self.conn
            .execute(
                "INSERT INTO note_groups(id,name,parent_id,sort_order,updated_at)
                 VALUES(?1,?2,?3,?4,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                   name=excluded.name,
                   parent_id=excluded.parent_id,
                   sort_order=excluded.sort_order,
                   updated_at=datetime('now')",
                params![id, name, parent_id, input.sort_order],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .query_row(
                "SELECT id,name,parent_id,sort_order,created_at,updated_at FROM note_groups WHERE id=?1",
                [&id],
                |r| {
                    Ok(NoteGroup {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        parent_id: r.get(2)?,
                        sort_order: r.get(3)?,
                        created_at: r.get(4)?,
                        updated_at: r.get(5)?,
                    })
                },
            )
            .map_err(|e| e.to_string())
    }

    pub fn note_group_delete(&self, id: &str) -> Result<bool, String> {
        let clean = id.trim();
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute("UPDATE notes SET group_id='' WHERE group_id=?1", [clean])
            .map_err(|e| e.to_string())?;
        tx.execute("UPDATE note_groups SET parent_id='' WHERE parent_id=?1", [clean])
            .map_err(|e| e.to_string())?;
        let changed = tx
            .execute("DELETE FROM note_groups WHERE id=?1", [clean])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    pub fn note_list(&self, host_id: Option<i64>) -> Result<Vec<NoteRecord>, String> {
        let mut out = Vec::new();
        if let Some(hid) = host_id {
            let mut st = self
                .conn
                .prepare(
                    "SELECT id,title,content,plain_text,group_id,host_id,note_type,tags_json,created_at,updated_at
                     FROM notes WHERE host_id=?1 ORDER BY updated_at DESC, title ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = st
                .query_map([hid], Self::row_to_note)
                .map_err(|e| e.to_string())?;
            for r in rows {
                out.push(r.map_err(|e| e.to_string())?);
            }
        } else {
            let mut st = self
                .conn
                .prepare(
                    "SELECT id,title,content,plain_text,group_id,host_id,note_type,tags_json,created_at,updated_at
                     FROM notes ORDER BY updated_at DESC, title ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = st
                .query_map([], Self::row_to_note)
                .map_err(|e| e.to_string())?;
            for r in rows {
                out.push(r.map_err(|e| e.to_string())?);
            }
        }
        Ok(out)
    }

    fn row_to_note(r: &rusqlite::Row) -> rusqlite::Result<NoteRecord> {
        let tags_raw: String = r.get(7)?;
        Ok(NoteRecord {
            id: r.get(0)?,
            title: r.get(1)?,
            content: r.get(2)?,
            plain_text: r.get(3)?,
            group_id: r.get(4)?,
            host_id: r.get(5)?,
            note_type: r.get(6)?,
            tags: serde_json::from_str(&tags_raw).unwrap_or_default(),
            created_at: r.get(8)?,
            updated_at: r.get(9)?,
        })
    }

    pub fn note_save(&self, input: &NoteInput) -> Result<NoteRecord, String> {
        let title = input.title.trim();
        if title.is_empty() || title.len() > 256 || title.chars().any(char::is_control) {
            return Err("笔记标题不能为空且不能包含控制字符".into());
        }
        if input.content.len() > 512 * 1024 {
            return Err("单条笔记内容不得超过 512 KiB".into());
        }
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => existing.to_string(),
            None => gen_id("note")?,
        };
        let note_type = match input.note_type.trim().to_ascii_lowercase().as_str() {
            "richtext" => "richtext",
            _ => "markdown",
        };
        let plain_text = if input.plain_text.is_empty() {
            input.content.clone()
        } else {
            input.plain_text.clone()
        };
        let clean_tags: Vec<String> = input
            .tags
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty() && t.len() <= 64)
            .take(16)
            .collect();
        let tags_json = serde_json::to_string(&clean_tags).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO notes(id,title,content,plain_text,group_id,host_id,note_type,tags_json,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                   title=excluded.title,
                   content=excluded.content,
                   plain_text=excluded.plain_text,
                   group_id=excluded.group_id,
                   host_id=excluded.host_id,
                   note_type=excluded.note_type,
                   tags_json=excluded.tags_json,
                   updated_at=datetime('now')",
                params![
                    id,
                    title,
                    input.content,
                    plain_text,
                    input.group_id.trim(),
                    input.host_id,
                    note_type,
                    tags_json
                ],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .query_row(
                "SELECT id,title,content,plain_text,group_id,host_id,note_type,tags_json,created_at,updated_at
                 FROM notes WHERE id=?1",
                [&id],
                Self::row_to_note,
            )
            .map_err(|e| e.to_string())
    }

    pub fn note_delete(&self, id: &str) -> Result<bool, String> {
        let changed = self
            .conn
            .execute("DELETE FROM notes WHERE id=?1", [id.trim()])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    // ── Known Hosts CRUD (v9) ───────────────────────────────────────────

    pub fn known_host_list(&self) -> Result<Vec<KnownHostEntry>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT host, port, fingerprint, key_type, updated_at
                 FROM known_hosts ORDER BY updated_at DESC, host ASC, port ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| {
                Ok(KnownHostEntry {
                    host: r.get(0)?,
                    port: r.get::<_, i64>(1)?.clamp(0, 65535) as u16,
                    fingerprint: r.get(2)?,
                    key_type: r.get(3)?,
                    updated_at: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn known_host_put_with_type(
        &self,
        host: &str,
        port: u16,
        fingerprint: &str,
        key_type: &str,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO known_hosts(host, port, fingerprint, key_type, updated_at)
                 VALUES(?1, ?2, ?3, ?4, datetime('now'))
                 ON CONFLICT(host, port) DO UPDATE SET
                   fingerprint=excluded.fingerprint,
                   key_type=CASE WHEN excluded.key_type != '' THEN excluded.key_type ELSE known_hosts.key_type END,
                   updated_at=datetime('now')",
                params![host, port, fingerprint, key_type],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn known_host_delete(&self, host: &str, port: u16) -> Result<bool, String> {
        let changed = self
            .conn
            .execute(
                "DELETE FROM known_hosts WHERE host=?1 AND port=?2",
                params![host.trim(), port],
            )
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    pub fn known_host_clear(&self) -> Result<usize, String> {
        let changed = self
            .conn
            .execute("DELETE FROM known_hosts", [])
            .map_err(|e| e.to_string())?;
        Ok(changed)
    }

    // ── Built-in SQL Database Connections CRUD (v9 + v10) ───────────────

    pub fn db_connection_list(&self) -> Result<Vec<DbConnectionRecord>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,name,db_type,host,port,username,database_name,file_path,ssl_mode,ssh_host_id,options_json,created_at,updated_at,env_tag,read_only,kube_context,kube_namespace,kube_service,kube_port
                 FROM db_connections ORDER BY updated_at DESC, name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], Self::row_to_db_connection)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn db_connection_get(&self, id: &str) -> Result<DbConnectionRecord, String> {
        self.conn
            .query_row(
                "SELECT id,name,db_type,host,port,username,database_name,file_path,ssl_mode,ssh_host_id,options_json,created_at,updated_at,env_tag,read_only,kube_context,kube_namespace,kube_service,kube_port
                 FROM db_connections WHERE id=?1",
                [id.trim()],
                Self::row_to_db_connection,
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => format!("未找到数据库连接：{id}"),
                other => other.to_string(),
            })
    }

    fn row_to_db_connection(r: &rusqlite::Row) -> rusqlite::Result<DbConnectionRecord> {
        Ok(DbConnectionRecord {
            id: r.get(0)?,
            name: r.get(1)?,
            db_type: r.get(2)?,
            host: r.get(3)?,
            port: r.get::<_, i64>(4)?.clamp(0, 65535) as u16,
            username: r.get(5)?,
            database_name: r.get(6)?,
            file_path: r.get(7)?,
            ssl_mode: r.get(8)?,
            ssh_host_id: r.get(9)?,
            options_json: r.get(10)?,
            created_at: r.get(11)?,
            updated_at: r.get(12)?,
            env_tag: r.get(13)?,
            read_only: r.get::<_, i64>(14)? != 0,
            kube_context: r.get(15)?,
            kube_namespace: r.get(16)?,
            kube_service: r.get(17)?,
            kube_port: r.get::<_, i64>(18)?.clamp(0, 65535) as u16,
        })
    }

    pub fn db_connection_save(&self, input: &DbConnectionInput) -> Result<DbConnectionRecord, String> {
        let name = input.name.trim();
        if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            return Err("数据库连接名称不能为空且不能包含控制字符".into());
        }
        let db_type = match input.db_type.trim().to_ascii_lowercase().as_str() {
            "postgres" | "postgresql" | "pg" => "postgres",
            "sqlite" | "sqlite3" => "sqlite",
            "redis" => "redis",
            "clickhouse" | "ch" => "clickhouse",
            "mongodb" | "mongo" => "mongodb",
            _ => "mysql",
        };
        let uses_kube = !input.kube_service.trim().is_empty();
        if db_type == "sqlite" {
            if input.file_path.trim().is_empty() || input.file_path.contains('\0') {
                return Err("SQLite 数据库文件路径不能为空".into());
            }
        } else if uses_kube {
            if input.kube_namespace.trim().is_empty() || input.kube_port == 0 {
                return Err("Kubernetes Service 转发通道必须指定命名空间和目标端口".into());
            }
        } else if input.host.trim().is_empty()
            || input.host.len() > 256
            || input.host.chars().any(char::is_control)
            || input.port == 0
        {
            return Err("数据库主机地址或端口无效".into());
        }
        let ssl_mode = match input.ssl_mode.trim().to_ascii_lowercase().as_str() {
            "disable" => "disable",
            "require" => "require",
            _ => "prefer",
        };
        let env_tag = super::infra_entities::normalize_env_tag(&input.env_tag);
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => existing.to_string(),
            None => gen_id("db")?,
        };
        let options_json = if input.options_json.trim().is_empty() {
            "{}".to_string()
        } else {
            input.options_json.trim().to_string()
        };
        self.conn
            .execute(
                "INSERT INTO db_connections(id,name,db_type,host,port,username,database_name,file_path,ssl_mode,ssh_host_id,options_json,env_tag,read_only,kube_context,kube_namespace,kube_service,kube_port,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                   name=excluded.name,
                   db_type=excluded.db_type,
                   host=excluded.host,
                   port=excluded.port,
                   username=excluded.username,
                   database_name=excluded.database_name,
                   file_path=excluded.file_path,
                   ssl_mode=excluded.ssl_mode,
                   ssh_host_id=excluded.ssh_host_id,
                   options_json=excluded.options_json,
                   env_tag=excluded.env_tag,
                   read_only=excluded.read_only,
                   kube_context=excluded.kube_context,
                   kube_namespace=excluded.kube_namespace,
                   kube_service=excluded.kube_service,
                   kube_port=excluded.kube_port,
                   updated_at=datetime('now')",
                params![
                    id,
                    name,
                    db_type,
                    input.host.trim(),
                    input.port as i64,
                    input.username.trim(),
                    input.database_name.trim(),
                    input.file_path.trim(),
                    ssl_mode,
                    input.ssh_host_id,
                    options_json,
                    env_tag,
                    i64::from(input.read_only),
                    input.kube_context.trim(),
                    input.kube_namespace.trim(),
                    input.kube_service.trim(),
                    input.kube_port as i64,
                ],
            )
            .map_err(|e| e.to_string())?;
        self.db_connection_get(&id)
    }

    pub fn db_connection_delete(&self, id: &str) -> Result<bool, String> {
        let _ = self
            .conn
            .execute("DELETE FROM sql_saved_queries WHERE connection_id=?1", [id.trim()]);
        let changed = self
            .conn
            .execute("DELETE FROM db_connections WHERE id=?1", [id.trim()])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHostEntry {
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
    #[serde(default)]
    pub key_type: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbConnectionRecord {
    pub id: String,
    pub name: String,
    pub db_type: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub database_name: String,
    pub file_path: String,
    pub ssl_mode: String,
    pub ssh_host_id: Option<i64>,
    pub options_json: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub env_tag: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub kube_context: String,
    #[serde(default)]
    pub kube_namespace: String,
    #[serde(default)]
    pub kube_service: String,
    #[serde(default)]
    pub kube_port: u16,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbConnectionInput {
    pub id: Option<String>,
    pub name: String,
    #[serde(default = "default_db_type")]
    pub db_type: String,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_db_port")]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub database_name: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default = "default_db_ssl")]
    pub ssl_mode: String,
    #[serde(default)]
    pub ssh_host_id: Option<i64>,
    #[serde(default)]
    pub options_json: String,
    #[serde(default)]
    pub env_tag: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub kube_context: String,
    #[serde(default)]
    pub kube_namespace: String,
    #[serde(default)]
    pub kube_service: String,
    #[serde(default)]
    pub kube_port: u16,
}

fn default_db_type() -> String {
    "mysql".into()
}
fn default_db_port() -> u16 {
    3306
}
fn default_db_ssl() -> String {
    "prefer".into()
}
