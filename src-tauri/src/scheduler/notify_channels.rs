//! Alerting 2.0 multi-channel payload builders & RFC 2104 HMAC-SHA256 signing.
//!
//! Supported channels:
//! - `feishu` (Rich Interactive Card with red/orange/green header)
//! - `slack` (Block Kit: header + section + context)
//! - `pagerduty` (Events API v2 trigger/resolve with deterministic dedup_key)
//! - `discord` (Embeds with red/orange/green color)
//! - `teams` (Microsoft Teams AdaptiveCard)
//! - `telegram` (Telegram Bot API sendMessage)
//! - `custom` / `generic` (safe JSON-escaped placeholder template + optional HMAC-SHA256)
//! - `dingtalk` & `wecom` (Markdown cards)

use crate::redact::redact_sensitive;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub struct AlertMessage<'a> {
    pub job_id: &'a str,
    pub job_name: &'a str,
    pub status: &'a str, // "ok" | "anomaly" | "error" | "resolved"
    pub summary: &'a str,
    pub ai_brief: Option<&'a str>,
    pub timestamp: &'a str,
    pub custom_template: &'a str,
    pub extra_config: &'a Value,
    pub routing_key: Option<&'a str>,
}

/// Pure-Rust RFC 2104 HMAC-SHA256 hex digest using `sha2::Sha256` (zero extra crates).
pub fn hmac_sha256_hex(secret: &[u8], payload: &[u8]) -> String {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if secret.len() > BLOCK_SIZE {
        let digest = Sha256::digest(secret);
        key_block[..digest.len()].copy_from_slice(&digest);
    } else {
        key_block[..secret.len()].copy_from_slice(secret);
    }
    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(payload);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn format_signature_header(secret: &str, body_bytes: &[u8]) -> String {
    format!("sha256={}", hmac_sha256_hex(secret.as_bytes(), body_bytes))
}

pub(crate) fn parse_hhmm_minutes(raw: &str) -> Option<u32> {
    let (h, m) = raw.trim().split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let hh: u32 = h.parse().ok()?;
    let mm: u32 = m.parse().ok()?;
    if hh < 24 && mm < 60 {
        Some(hh * 60 + mm)
    } else {
        None
    }
}

/// Checks if `now_local` falls within `[start_hhmm, end_hhmm)`, handling overnight windows
/// such as `23:00` – `07:00`.
pub(crate) fn is_in_quiet_hours(
    start_hhmm: Option<&str>,
    end_hhmm: Option<&str>,
    now_local: chrono::NaiveTime,
) -> bool {
    use chrono::Timelike;
    let (Some(s_raw), Some(e_raw)) = (start_hhmm, end_hhmm) else {
        return false;
    };
    let (Some(start), Some(end)) = (parse_hhmm_minutes(s_raw), parse_hhmm_minutes(e_raw)) else {
        return false;
    };
    if start == end {
        return false;
    }
    let cur = now_local.hour() * 60 + now_local.minute();
    if start < end {
        cur >= start && cur < end
    } else {
        cur >= start || cur < end
    }
}

fn status_badge(status: &str) -> &'static str {
    match status {
        "anomaly" => "[异常告警]",
        "error" => "[执行失败]",
        "resolved" => "[告警已恢复]",
        _ => "[巡检正常]",
    }
}

fn derive_severity<'a>(status: &str, extra: &'a Value) -> &'a str {
    if let Some(sev) = extra
        .get("severity")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "critical" | "error" | "warning" | "info"))
    {
        return sev;
    }
    match status {
        "anomaly" => "critical",
        "error" => "error",
        _ => "info",
    }
}

fn json_string_inner_escape(raw: &str) -> String {
    let quoted = serde_json::to_string(raw).unwrap_or_else(|_| "\"\"".into());
    quoted
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or("")
        .to_string()
}

/// Builds a safe `conch://` deep link back into Conch's Scheduler or Incident Autopilot view.
pub fn build_alert_deep_link(job_id: &str, status: &str) -> String {
    let clean_id: String = job_id
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(128)
        .collect();
    if matches!(status, "anomaly" | "error") {
        if clean_id.is_empty() {
            "conch://app/view?section=autopilot".into()
        } else {
            format!("conch://app/view?section=scheduler&jobId={clean_id}")
        }
    } else if clean_id.is_empty() {
        "conch://app/view?section=scheduler".into()
    } else {
        format!("conch://app/view?section=scheduler&jobId={clean_id}")
    }
}

/// Safe placeholder substitution (`{{job}}`, `{{status}}`, `{{summary}}`, `{{time}}`,
/// `{{severity}}`, `{{aiSummary}}`, `{{deepLink}}`) with JSON string escaping to prevent JSON injection.
pub fn render_custom_template(
    template: &str,
    job: &str,
    status: &str,
    summary: &str,
    time: &str,
    severity: &str,
    ai_brief: Option<&str>,
) -> Result<Value, String> {
    let trimmed = template.trim();
    if trimmed.is_empty() {
        return Err("自定义模板为空".into());
    }
    let safe_job = json_string_inner_escape(&redact_sensitive(job));
    let safe_status = json_string_inner_escape(&redact_sensitive(status));
    let safe_summary = json_string_inner_escape(&redact_sensitive(summary));
    let safe_time = json_string_inner_escape(&redact_sensitive(time));
    let safe_severity = json_string_inner_escape(&redact_sensitive(severity));
    let safe_ai = json_string_inner_escape(&redact_sensitive(ai_brief.unwrap_or("")));
    let safe_link = json_string_inner_escape(&build_alert_deep_link(job, status));

    let rendered = trimmed
        .replace("{{job}}", &safe_job)
        .replace("{{status}}", &safe_status)
        .replace("{{summary}}", &safe_summary)
        .replace("{{time}}", &safe_time)
        .replace("{{severity}}", &safe_severity)
        .replace("{{aiSummary}}", &safe_ai)
        .replace("{{deepLink}}", &safe_link);

    serde_json::from_str::<Value>(&rendered)
        .map_err(|e| format!("自定义 Webhook 模板渲染后不是合法 JSON：{e}"))
}

pub fn build_channel_payload(kind: &str, msg: &AlertMessage<'_>) -> Result<Value, String> {
    let safe_job = redact_sensitive(msg.job_name);
    let safe_summary = redact_sensitive(msg.summary);
    let safe_status = redact_sensitive(msg.status);
    let safe_time = redact_sensitive(msg.timestamp);
    let safe_ai = msg
        .ai_brief
        .map(redact_sensitive)
        .filter(|s| !s.trim().is_empty());
    let badge = status_badge(msg.status);
    let severity = derive_severity(msg.status, msg.extra_config);
    let deep_link = build_alert_deep_link(msg.job_id, msg.status);
    let headline = format!("Conch {badge} {safe_job}");
    let mut full_text = format!("{headline}\n{safe_summary}");
    if let Some(brief) = &safe_ai {
        full_text.push_str(&format!("\n\nAI 诊断摘要：\n{brief}"));
    }
    full_text.push_str(&format!("\n\nOpen in Conch: {deep_link}"));

    match kind {
        "feishu" => {
            let header_template = match msg.status {
                "anomaly" => "red",
                "error" => "orange",
                "resolved" | "ok" => "green",
                _ => "blue",
            };
            let mut md_body = format!("**状态**：`{safe_status}` · **级别**：`{severity}`\n\n{safe_summary}");
            if let Some(brief) = &safe_ai {
                md_body.push_str(&format!("\n\n---\n**AI 诊断摘要**\n{brief}"));
            }
            md_body.push_str(&format!("\n\n[在 Conch 中打开排障上下文]({deep_link})"));
            Ok(json!({
                "msg_type": "interactive",
                "card": {
                    "config": { "wide_screen_mode": true },
                    "header": {
                        "template": header_template,
                        "title": { "tag": "plain_text", "content": headline }
                    },
                    "elements": [
                        { "tag": "markdown", "content": md_body },
                        {
                            "tag": "note",
                            "elements": [
                                { "tag": "plain_text", "content": format!("Conch Scheduler · {safe_time}") }
                            ]
                        }
                    ]
                }
            }))
        }
        "slack" => {
            let mut section_text = safe_summary;
            if let Some(brief) = &safe_ai {
                section_text.push_str(&format!("\n\n*AI 诊断摘要*\n{brief}"));
            }
            Ok(json!({
                "text": full_text,
                "blocks": [
                    {
                        "type": "header",
                        "text": { "type": "plain_text", "text": headline, "emoji": true }
                    },
                    {
                        "type": "section",
                        "text": { "type": "mrkdwn", "text": section_text }
                    },
                    {
                        "type": "context",
                        "elements": [
                            { "type": "mrkdwn", "text": format!("Status: `{safe_status}` | Severity: `{severity}` | {safe_time} | <{deep_link}|Open in Conch>") }
                        ]
                    }
                ]
            }))
        }
        "pagerduty" => {
            let event_action = match msg.status {
                "resolved" | "ok" => "resolve",
                _ => "trigger",
            };
            let dedup_key = format!("conch-job-{}", msg.job_id);
            let routing_key = msg.routing_key.unwrap_or("").trim();
            Ok(json!({
                "routing_key": routing_key,
                "event_action": event_action,
                "dedup_key": dedup_key,
                "payload": {
                    "summary": format!("{headline}: {safe_summary}").chars().take(1024).collect::<String>(),
                    "source": "conch-scheduler",
                    "severity": severity,
                    "timestamp": safe_time,
                    "custom_details": {
                        "job": safe_job,
                        "jobId": msg.job_id,
                        "status": safe_status,
                        "summary": safe_summary,
                        "aiSummary": safe_ai,
                        "deepLink": deep_link,
                    }
                }
            }))
        }
        "discord" => {
            let color: u32 = match msg.status {
                "anomaly" => 0xE74C3C, // red
                "error" => 0xE67E22,   // orange
                "resolved" | "ok" => 0x2ECC71, // green
                _ => 0x3498DB,
            };
            let mut desc = safe_summary;
            if let Some(brief) = &safe_ai {
                desc.push_str(&format!("\n\n**AI 诊断摘要**\n{brief}"));
            }
            desc.push_str(&format!("\n\n`{deep_link}`"));
            Ok(json!({
                "embeds": [{
                    "title": headline,
                    "description": desc,
                    "color": color,
                    "timestamp": safe_time,
                    "fields": [
                        { "name": "Status", "value": safe_status, "inline": true },
                        { "name": "Severity", "value": severity, "inline": true }
                    ],
                    "footer": { "text": "Conch Scheduler" }
                }]
            }))
        }
        "teams" => {
            let color = match msg.status {
                "anomaly" | "error" => "Attention",
                "resolved" | "ok" => "Good",
                _ => "Default",
            };
            let mut body_blocks = vec![
                json!({
                    "type": "TextBlock",
                    "size": "Medium",
                    "weight": "Bolder",
                    "color": color,
                    "text": headline
                }),
                json!({
                    "type": "TextBlock",
                    "wrap": true,
                    "text": safe_summary
                }),
                json!({
                    "type": "FactSet",
                    "facts": [
                        { "title": "Status", "value": safe_status },
                        { "title": "Severity", "value": severity },
                        { "title": "Time", "value": safe_time }
                    ]
                }),
            ];
            if let Some(brief) = &safe_ai {
                body_blocks.push(json!({
                    "type": "TextBlock",
                    "wrap": true,
                    "isSubtle": true,
                    "text": format!("AI 诊断摘要：{brief}")
                }));
            }
            Ok(json!({
                "type": "message",
                "attachments": [{
                    "contentType": "application/vnd.microsoft.card.adaptive",
                    "contentUrl": null,
                    "content": {
                        "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                        "type": "AdaptiveCard",
                        "version": "1.4",
                        "body": body_blocks
                    }
                }]
            }))
        }
        "telegram" => {
            let chat_id = msg
                .extra_config
                .get("chatId")
                .or_else(|| msg.extra_config.get("chat_id"))
                .cloned()
                .unwrap_or(Value::String(String::new()));
            let mut text = format!("*{headline}*\n{safe_summary}\n_{safe_time}_");
            if let Some(brief) = &safe_ai {
                text.push_str(&format!("\n\n*AI 诊断摘要*\n{brief}"));
            }
            Ok(json!({
                "chat_id": chat_id,
                "text": text,
                "parse_mode": "Markdown",
                "disable_web_page_preview": true
            }))
        }
        "dingtalk" => Ok(json!({
            "msgtype": "markdown",
            "markdown": {
                "title": headline,
                "text": format!(
                    "### {headline}\n\n{safe_summary}{}",
                    safe_ai.as_ref().map(|b| format!("\n\n> **AI 摘要**：{b}")).unwrap_or_default()
                )
            }
        })),
        "wecom" => Ok(json!({
            "msgtype": "markdown",
            "markdown": {
                "content": format!(
                    "**{headline}**\n{safe_summary}{}",
                    safe_ai.as_ref().map(|b| format!("\n\n> AI 摘要：{b}")).unwrap_or_default()
                )
            }
        })),
        "custom" => render_custom_template(
            msg.custom_template,
            msg.job_name,
            msg.status,
            msg.summary,
            msg.timestamp,
            severity,
            msg.ai_brief,
        ),
        _ => {
            if !msg.custom_template.trim().is_empty() {
                render_custom_template(
                    msg.custom_template,
                    msg.job_name,
                    msg.status,
                    msg.summary,
                    msg.timestamp,
                    severity,
                    msg.ai_brief,
                )
            } else {
                Ok(json!({
                    "event": "conch.scheduled_run",
                    "jobId": msg.job_id,
                    "job": safe_job,
                    "status": safe_status,
                    "severity": severity,
                    "summary": safe_summary,
                    "aiSummary": safe_ai,
                    "timestamp": safe_time,
                }))
            }
        }
    }
}
