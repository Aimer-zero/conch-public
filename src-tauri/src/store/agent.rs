use super::*;

impl Store {
    /// 新建 agent 会话，返回自增 id。
    pub fn agent_session_create(
        &self,
        host_id: i64,
        title: &str,
        mode: &str,
        model: &str,
        scope: &str,
    ) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO agent_sessions(host_id, title, mode, model, scope) VALUES(?1,?2,?3,?4,?5)",
                rusqlite::params![host_id, title, mode, model, scope],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn agent_session_latest(&self, scope: &str) -> Result<Option<i64>, String> {
        use rusqlite::OptionalExtension;
        // Legacy rows have no verified target. Preserve them without guessing where they belong.
        self.conn.query_row("SELECT s.id FROM agent_sessions s JOIN agent_messages m ON m.session_id=s.id WHERE s.scope=?1 AND s.scope<>'' ORDER BY m.id DESC LIMIT 1", [scope], |r| r.get(0))
            .optional().map_err(|e| e.to_string())
    }
    pub fn agent_session_resolve(&self,scope:&str,requested:Option<i64>)->Result<Option<i64>,String>{
        if let Some(id)=requested{
            let matches=self.conn.query_row("SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE id=?1 AND scope=?2 AND scope<>'')",params![id,scope],|r|r.get::<_,bool>(0)).map_err(|e|e.to_string())?;
            if !matches{return Err("历史对话与当前已验证连接不匹配；未载入，也未发送给模型。".into());}
            return Ok(Some(id));
        }self.agent_session_latest(scope)
    }

    pub fn agent_sessions_list(&self, scope: &str) -> Result<Vec<AgentSessionSummary>, String> {
        if scope.is_empty() {
            return Ok(vec![]);
        }
        let mut stmt = self.conn.prepare(
            "SELECT
                s.id,
                s.title,
                s.custom_title,
                s.model,
                (SELECT m.content_json FROM agent_messages m
                 WHERE m.session_id = s.id
                   AND CASE WHEN json_valid(m.content_json) THEN json_extract(m.content_json, '$.kind') = 'user' ELSE 0 END
                 ORDER BY m.id ASC LIMIT 1) AS first_user,
                (SELECT COUNT(*) FROM agent_messages m
                 WHERE m.session_id = s.id
                   AND CASE WHEN json_valid(m.content_json) THEN json_extract(m.content_json, '$.kind') IN ('user','summary','intent','output','error') ELSE 0 END) AS msg_count,
                COALESCE((SELECT MAX(m.created_at) FROM agent_messages m WHERE m.session_id = s.id), s.created_at) AS updated_at,
                COALESCE((SELECT MAX(m.id) FROM agent_messages m WHERE m.session_id = s.id), 0) AS last_msg_id
             FROM agent_sessions s
             WHERE s.scope = ?1 AND s.scope <> ''
             GROUP BY s.id
             HAVING msg_count > 0
             ORDER BY last_msg_id DESC, s.id DESC
             LIMIT 50",
        ).map_err(|e| e.to_string())?;
        let rows = stmt.query_map([scope], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
            ))
        }).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let (id, title, custom_title, model, first_user, message_count, updated_at) = row.map_err(|e| e.to_string())?;
            let preview = if !custom_title.trim().is_empty() {
                custom_title.trim().chars().take(120).collect::<String>()
            } else {
                first_user
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                    .and_then(|v| v["text"].as_str().map(str::trim).map(str::to_owned))
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(120).collect::<String>())
                    .unwrap_or_else(|| if title.is_empty() { format!("会话 #{id}") } else { title.clone() })
            };
            out.push(AgentSessionSummary {
                id,
                title,
                preview,
                model,
                message_count,
                updated_at,
            });
        }
        Ok(out)
    }

    pub fn agent_session_rename(&self, scope: &str, session_id: i64, name: &str) -> Result<bool, String> {
        if scope.is_empty() {
            return Ok(false);
        }
        let clean: String = name.trim().chars().take(120).collect();
        let changed = self.conn.execute(
            "UPDATE agent_sessions SET custom_title=?1 WHERE id=?2 AND scope=?3 AND scope<>''",
            params![clean, session_id, scope],
        ).map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    pub fn agent_session_delete(&self, scope: &str, session_id: i64) -> Result<bool, String> {
        if scope.is_empty() {
            return Ok(false);
        }
        let owned: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE id=?1 AND scope=?2 AND scope<>'')",
            params![session_id, scope],
            |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        if !owned {
            return Ok(false);
        }
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM agent_messages WHERE session_id=?1", [session_id])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM agent_sessions WHERE id=?1 AND scope=?2", params![session_id, scope])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(true)
    }
    pub fn agent_recent_tasks(&self)->Result<Vec<RecentTask>,String>{
        if self.setting_get("agent.restore")?.as_deref()==Some("off"){return Ok(vec![]);}
        let mut stmt=self.conn.prepare("SELECT s.id,s.host_id,s.title,m.content_json,m.created_at,(SELECT u.content_json FROM agent_messages u WHERE u.session_id=s.id AND CASE WHEN json_valid(u.content_json) THEN json_extract(u.content_json,'$.kind')='user' ELSE 0 END ORDER BY u.id DESC LIMIT 1),s.scope FROM agent_sessions s JOIN agent_messages m ON m.id=(SELECT MAX(t.id) FROM agent_messages t WHERE t.session_id=s.id AND CASE WHEN json_valid(t.content_json) THEN json_extract(t.content_json,'$.kind')='task' ELSE 0 END) WHERE s.scope<>'' ORDER BY m.id DESC LIMIT 30").map_err(|e|e.to_string())?;
        let rows=stmt.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,Option<String>>(5)?,r.get::<_,String>(6)?))).map_err(|e|e.to_string())?;
        let mut tasks=vec![];
        for row in rows{let(session_id,host_id,title,json,updated_at,user,scope)=row.map_err(|e|e.to_string())?;
            let Ok(value)=serde_json::from_str::<serde_json::Value>(&json) else{continue;};let task=&value["task"];
            let Some(goal)=task["goal"].as_str().filter(|s|!s.is_empty()&&s.len()<=32000)else{continue;};
            let status=match task["status"].as_str(){Some("finished")=>"finished",_=>"paused"}.to_string();
            let context=user.and_then(|j|serde_json::from_str::<serde_json::Value>(&j).ok());
            let target=context.as_ref().and_then(|v|v["context"]["executionScope"].as_str()).and_then(|s|serde_json::from_str::<serde_json::Value>(s).ok()).filter(|v|v[0]=="container").and_then(|v|v[2].as_str().map(str::to_owned));
            tasks.push(RecentTask{session_id,kind:if scope=="local"{"local"}else{"ssh"}.into(),host_id,title,goal:goal.into(),status,updated_at,target});
        }Ok(tasks)
    }

    /// 追加一条会话消息（content_json 为前端序列化后的消息体），返回自增 id。
    pub fn agent_message_add(
        &self,
        session_id: i64,
        role: &str,
        content_json: &str,
    ) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO agent_messages(session_id, role, content_json) VALUES(?1,?2,?3)",
                rusqlite::params![session_id, role, content_json],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    /// 按插入序拉取会话消息：(id, role, content_json, created_at)。
    pub fn agent_messages_list(
        &self,
        session_id: i64,
    ) -> Result<Vec<(i64, String, String, String)>, String> {
        let mut st = self.conn.prepare(
            "SELECT id, role, content_json, created_at FROM agent_messages WHERE session_id=?1 ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([session_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    /// 审计日志追加（append-only：不提供更新/删除方法）；写入前先脱敏凭据与令牌。
    pub fn audit_add(
        &self,
        session_id: i64,
        command: &str,
        level: &str,
        reason: &str,
        action: &str,
    ) -> Result<(), String> {
        let safe_command = crate::redact::redact_sensitive(command);
        let safe_reason = crate::redact::redact_sensitive(reason);
        self.conn.execute("INSERT INTO audit_log(session_id, command, level, reason, action) VALUES(?1,?2,?3,?4,?5)",
            rusqlite::params![session_id, safe_command, level, safe_reason, action]).map(|_| ()).map_err(|e| e.to_string())
    }

    /// Read recent audit log rows (newest first), redacting defensively for compliance exports.
    pub fn audit_recent_rows(&self, limit: usize) -> Result<Vec<AuditLogRow>, String> {
        let cap = limit.clamp(1, 5000) as i64;
        let mut st = self
            .conn
            .prepare(
                "SELECT id, session_id, command, level, reason, action, created_at
                 FROM audit_log ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([cap], |r| {
                let cmd: String = r.get(2)?;
                let reason: String = r.get(4)?;
                Ok(AuditLogRow {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    command: crate::redact::redact_sensitive(&cmd),
                    level: r.get(3)?,
                    reason: crate::redact::redact_sensitive(&reason),
                    action: r.get(5)?,
                    created_at: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn ops_playbooks_list(&self) -> Result<Vec<OpsPlaybookRow>, String> {
        let mut st = self.conn.prepare(
            "SELECT id, title, category, description, prompt, updated_at FROM ops_playbooks ORDER BY updated_at DESC, id DESC"
        ).map_err(|e| e.to_string())?;
        let rows = st.query_map([], |r| {
            Ok(OpsPlaybookRow {
                id: r.get(0)?,
                title: r.get(1)?,
                category: r.get(2)?,
                description: r.get(3)?,
                prompt: r.get(4)?,
                updated_at: r.get(5)?,
            })
        }).map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn ops_playbook_save(&self, input: &OpsPlaybookInput) -> Result<OpsPlaybookRow, String> {
        let title: String = input.title.trim().chars().take(120).collect();
        let prompt: String = input.prompt.trim().chars().take(8000).collect();
        if title.is_empty() || prompt.is_empty() {
            return Err("剧本名称和排查指令不能为空。".into());
        }
        let category = match input.category.trim() {
            "k8s" | "shell" | "docker" | "custom" => input.category.trim().to_string(),
            _ => "custom".to_string(),
        };
        let description: String = input.description.trim().chars().take(400).collect();
        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 80)
            .map(str::to_owned)
            .unwrap_or_else(|| next_generated_id("custom"));
        self.conn.execute(
            "INSERT INTO ops_playbooks(id, title, category, description, prompt, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, datetime('now'))
             ON CONFLICT(id) DO UPDATE SET
               title=excluded.title,
               category=excluded.category,
               description=excluded.description,
               prompt=excluded.prompt,
               updated_at=datetime('now')",
            params![id, title, category, description, prompt],
        ).map_err(|e| e.to_string())?;
        self.conn.query_row(
            "SELECT id, title, category, description, prompt, updated_at FROM ops_playbooks WHERE id=?1",
            [&id],
            |r| Ok(OpsPlaybookRow {
                id: r.get(0)?,
                title: r.get(1)?,
                category: r.get(2)?,
                description: r.get(3)?,
                prompt: r.get(4)?,
                updated_at: r.get(5)?,
            }),
        ).map_err(|e| e.to_string())
    }

    pub fn ops_playbook_delete(&self, id: &str) -> Result<bool, String> {
        let changed = self.conn.execute("DELETE FROM ops_playbooks WHERE id=?1", [id.trim()])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    pub fn agent_sessions_search(
        &self,
        scope: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<AgentSessionHit>, String> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(vec![]);
        }
        let escaped = q
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        let cap = limit.clamp(1, 50) as i64;
        let scope_filter = scope.map(str::trim).filter(|s| !s.is_empty());

        let sql = if scope_filter.is_some() {
            "SELECT s.id, s.scope, s.host_id, s.title, s.custom_title,
                    (SELECT m.content_json FROM agent_messages m WHERE m.session_id=s.id
                      AND CASE WHEN json_valid(m.content_json) THEN json_extract(m.content_json,'$.kind')='user' ELSE 0 END
                      ORDER BY m.id ASC LIMIT 1) AS first_user,
                    (SELECT m.content_json FROM agent_messages m WHERE m.session_id=s.id
                      AND m.content_json LIKE ?1 ESCAPE '\\'
                      ORDER BY m.id DESC LIMIT 1) AS matched_msg,
                    COALESCE((SELECT MAX(m.created_at) FROM agent_messages m WHERE m.session_id=s.id), s.created_at) AS updated_at
             FROM agent_sessions s
             WHERE s.scope = ?2 AND s.scope <> ''
               AND (
                 s.custom_title LIKE ?1 ESCAPE '\\'
                 OR s.title LIKE ?1 ESCAPE '\\'
                 OR EXISTS(SELECT 1 FROM agent_messages m WHERE m.session_id=s.id AND m.content_json LIKE ?1 ESCAPE '\\')
               )
             ORDER BY updated_at DESC, s.id DESC
             LIMIT ?3"
        } else {
            "SELECT s.id, s.scope, s.host_id, s.title, s.custom_title,
                    (SELECT m.content_json FROM agent_messages m WHERE m.session_id=s.id
                      AND CASE WHEN json_valid(m.content_json) THEN json_extract(m.content_json,'$.kind')='user' ELSE 0 END
                      ORDER BY m.id ASC LIMIT 1) AS first_user,
                    (SELECT m.content_json FROM agent_messages m WHERE m.session_id=s.id
                      AND m.content_json LIKE ?1 ESCAPE '\\'
                      ORDER BY m.id DESC LIMIT 1) AS matched_msg,
                    COALESCE((SELECT MAX(m.created_at) FROM agent_messages m WHERE m.session_id=s.id), s.created_at) AS updated_at
             FROM agent_sessions s
             WHERE s.scope <> ''
               AND (
                 s.custom_title LIKE ?1 ESCAPE '\\'
                 OR s.title LIKE ?1 ESCAPE '\\'
                 OR EXISTS(SELECT 1 FROM agent_messages m WHERE m.session_id=s.id AND m.content_json LIKE ?1 ESCAPE '\\')
               )
             ORDER BY updated_at DESC, s.id DESC
             LIMIT ?2"
        };

        let mut st = self.conn.prepare(sql).map_err(|e| e.to_string())?;
        let map_row = |r: &rusqlite::Row<'_>| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
            ))
        };
        let rows: Vec<_> = if let Some(sc) = scope_filter {
            st.query_map(params![pattern, sc, cap], map_row)
                .map_err(|e| e.to_string())?
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?
        } else {
            st.query_map(params![pattern, cap], map_row)
                .map_err(|e| e.to_string())?
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?
        };

        let q_lower = q.to_lowercase();
        let mut out = Vec::with_capacity(rows.len());
        for (id, sc, host_id, title, custom_title, first_user, matched_msg, updated_at) in rows {
            let preview = if !custom_title.trim().is_empty() {
                custom_title.trim().chars().take(120).collect::<String>()
            } else {
                first_user
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                    .and_then(|v| v["text"].as_str().map(str::trim).map(str::to_owned))
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(120).collect::<String>())
                    .unwrap_or_else(|| if title.is_empty() { format!("会话 #{id}") } else { title.clone() })
            };
            let matched_snippet = matched_msg
                .and_then(|raw| extract_search_snippet(&raw, &q_lower))
                .unwrap_or_else(|| preview.clone());
            out.push(AgentSessionHit {
                id,
                scope: sc,
                host_id,
                title,
                preview,
                matched_snippet,
                updated_at,
            });
        }
        Ok(out)
    }

    pub fn ssh_tunnel_configs_list(&self, host_id: Option<i64>) -> Result<Vec<SshTunnelConfigRow>, String> {
        let map_row = |r: &rusqlite::Row<'_>| {
            Ok(SshTunnelConfigRow {
                id: r.get(0)?,
                host_id: r.get(1)?,
                label: r.get(2)?,
                mode: r.get(3)?,
                local_port: r.get::<_, i64>(4)?.clamp(0, 65535) as u16,
                remote_host: r.get(5)?,
                remote_port: r.get::<_, i64>(6)?.clamp(0, 65535) as u16,
                auto_start: r.get::<_, i64>(7)? != 0,
                created_at: r.get(8)?,
            })
        };
        if let Some(hid) = host_id {
            let mut st = self.conn.prepare(
                "SELECT id, host_id, label, mode, local_port, remote_host, remote_port, auto_start, created_at
                 FROM ssh_tunnels WHERE host_id=?1 ORDER BY created_at DESC, id DESC"
            ).map_err(|e| e.to_string())?;
            let rows = st.query_map([hid], map_row).map_err(|e| e.to_string())?;
            rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
        } else {
            let mut st = self.conn.prepare(
                "SELECT id, host_id, label, mode, local_port, remote_host, remote_port, auto_start, created_at
                 FROM ssh_tunnels ORDER BY created_at DESC, id DESC"
            ).map_err(|e| e.to_string())?;
            let rows = st.query_map([], map_row).map_err(|e| e.to_string())?;
            rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
        }
    }

    pub fn ssh_tunnel_config_save(&self, input: &SshTunnelConfigInput) -> Result<SshTunnelConfigRow, String> {
        let mode = match input.mode.trim() {
            "socks5" => "socks5",
            "remote" => "remote",
            _ => "local",
        };
        let remote_host = if mode == "socks5" {
            String::new()
        } else {
            let h = input.remote_host.trim();
            if h.is_empty() { "127.0.0.1".to_string() } else { h.chars().take(128).collect() }
        };
        let remote_port = if mode == "socks5" { 0 } else { input.remote_port };
        if mode == "local" && remote_port == 0 {
            return Err("本地转发必须指定有效的远端端口（1-65535）。".into());
        }
        if mode == "remote" && input.local_port == 0 {
            return Err("远端转发必须指定有效的本地目标端口（1-65535）。".into());
        }
        let label: String = if input.label.trim().is_empty() {
            if mode == "socks5" {
                format!("SOCKS5 :{}", input.local_port)
            } else if mode == "remote" {
                format!("R {remote_host}:{remote_port} → :{}", input.local_port)
            } else {
                format!("{remote_host}:{remote_port}")
            }
        } else {
            input.label.trim().chars().take(80).collect()
        };
        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 80)
            .map(str::to_owned)
            .unwrap_or_else(|| next_generated_id("tun-cfg"));
        self.conn.execute(
            "INSERT INTO ssh_tunnels(id, host_id, label, mode, local_port, remote_host, remote_port, auto_start, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, datetime('now'))
             ON CONFLICT(id) DO UPDATE SET
               host_id=excluded.host_id,
               label=excluded.label,
               mode=excluded.mode,
               local_port=excluded.local_port,
               remote_host=excluded.remote_host,
               remote_port=excluded.remote_port,
               auto_start=excluded.auto_start",
            params![id, input.host_id, label, mode, input.local_port as i64, remote_host, remote_port as i64, if input.auto_start { 1 } else { 0 }],
        ).map_err(|e| e.to_string())?;
        self.conn.query_row(
            "SELECT id, host_id, label, mode, local_port, remote_host, remote_port, auto_start, created_at FROM ssh_tunnels WHERE id=?1",
            [&id],
            |r| Ok(SshTunnelConfigRow {
                id: r.get(0)?,
                host_id: r.get(1)?,
                label: r.get(2)?,
                mode: r.get(3)?,
                local_port: r.get::<_, i64>(4)?.clamp(0, 65535) as u16,
                remote_host: r.get(5)?,
                remote_port: r.get::<_, i64>(6)?.clamp(0, 65535) as u16,
                auto_start: r.get::<_, i64>(7)? != 0,
                created_at: r.get(8)?,
            }),
        ).map_err(|e| e.to_string())
    }

    pub fn ssh_tunnel_config_delete(&self, id: &str) -> Result<bool, String> {
        let changed = self.conn.execute("DELETE FROM ssh_tunnels WHERE id=?1", [id.trim()])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }
}

fn next_generated_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:x}-{seq}")
}

pub(super) fn extract_search_snippet(raw_json: &str, query_lower: &str) -> Option<String> {
    let candidates: Vec<String> = if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw_json) {
        ["text", "command", "output", "title"]
            .into_iter()
            .filter_map(|k| v[k].as_str().map(str::to_owned))
            .collect()
    } else {
        vec![raw_json.to_string()]
    };
    for text in candidates {
        let clean = text.replace(['\r', '\n'], " ");
        let lower = clean.to_lowercase();
        if let Some(byte_pos) = lower.find(query_lower) {
            // Convert byte offset safely to char offset and clamp for case-expanding Unicode (e.g. 'İ').
            let chars: Vec<char> = clean.chars().collect();
            let char_idx = lower[..byte_pos].chars().count().min(chars.len());
            let start = char_idx.saturating_sub(36).min(chars.len());
            let end = (char_idx + 104).min(chars.len());
            let mut snippet: String = chars[start..end].iter().collect();
            if start > 0 { snippet.insert(0, '…'); }
            if end < chars.len() { snippet.push('…'); }
            return Some(snippet.trim().to_string());
        }
    }
    None
}
