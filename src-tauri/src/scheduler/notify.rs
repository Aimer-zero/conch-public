//! Desktop notifications, Alerting 2.0 Webhooks (Feishu/Slack/PagerDuty/Discord/Teams/Telegram/
//! DingTalk/WeCom/Custom + HMAC-SHA256), and optional AI brief.

use super::notify_channels::{build_channel_payload, format_signature_header, AlertMessage};
use crate::redact::redact_sensitive;
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};

pub fn validate_webhook_url(url: &str) -> Result<String, String> {
    let clean = url.trim();
    if clean.is_empty() || clean.len() > 2048 || clean.chars().any(char::is_control) {
        return Err("Webhook URL 无效".into());
    }
    let parsed = reqwest::Url::parse(clean).map_err(|_| "Webhook URL 格式无效".to_string())?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Webhook URL 不允许包含用户名或密码".into());
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "Webhook URL 缺少有效主机名".to_string())?;
    match parsed.scheme() {
        "https" => Ok(clean.to_string()),
        "http" if matches!(host, "127.0.0.1" | "localhost" | "[::1]") => Ok(clean.to_string()),
        _ => Err(
            "Webhook 必须使用 https://（仅允许本机调试使用 http://127.0.0.1 / localhost / [::1]）"
                .into(),
        ),
    }
}

pub fn validate_custom_headers(headers: &BTreeMap<String, String>) -> Result<(), String> {
    if headers.len() > 32 {
        return Err("自定义请求头最多 32 项".into());
    }
    for (k, v) in headers {
        let key = k.trim();
        if key.is_empty()
            || key.len() > 128
            || key.chars().any(|c| c.is_control() || c == ':' || c.is_whitespace())
        {
            return Err(format!("自定义请求头名「{k}」无效"));
        }
        let lower = key.to_ascii_lowercase();
        if matches!(lower.as_str(), "host" | "content-length" | "transfer-encoding") {
            return Err(format!("不允许覆盖受保护的 HTTP 请求头「{key}」"));
        }
        if v.len() > 2048 || v.chars().any(char::is_control) {
            return Err(format!("自定义请求头「{key}」的值无效"));
        }
    }
    Ok(())
}

pub fn build_webhook_payload(
    kind: &str,
    job_name: &str,
    status: &str,
    summary: &str,
    ai_brief: Option<&str>,
) -> Value {
    let ts = chrono::Utc::now().to_rfc3339();
    let empty_extra = json!({});
    build_channel_payload(
        kind,
        &AlertMessage {
            job_id: "default",
            job_name,
            status,
            summary,
            ai_brief,
            timestamp: &ts,
            custom_template: "",
            extra_config: &empty_extra,
            routing_key: None,
        },
    )
    .unwrap_or_else(|_| {
        json!({
            "event": "conch.scheduled_run",
            "job": redact_sensitive(job_name),
            "status": redact_sensitive(status),
            "summary": redact_sensitive(summary),
        })
    })
}

pub async fn send_webhook(
    kind: &str,
    url: &str,
    job_name: &str,
    status: &str,
    summary: &str,
    ai_brief: Option<&str>,
) -> Result<(), String> {
    send_webhook_v2(
        kind,
        url,
        "default",
        job_name,
        status,
        summary,
        ai_brief,
        "",
        &BTreeMap::new(),
        &json!({}),
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn send_webhook_v2(
    kind: &str,
    url: &str,
    job_id: &str,
    job_name: &str,
    status: &str,
    summary: &str,
    ai_brief: Option<&str>,
    custom_template: &str,
    custom_headers: &BTreeMap<String, String>,
    extra_config: &Value,
    channel_secret: Option<&str>,
) -> Result<(), String> {
    let url = validate_webhook_url(url)?;
    validate_custom_headers(custom_headers)?;
    let ts = chrono::Utc::now().to_rfc3339();
    let routing_key = if kind == "pagerduty" {
        channel_secret
    } else {
        None
    };
    let payload = build_channel_payload(
        kind,
        &AlertMessage {
            job_id,
            job_name,
            status,
            summary,
            ai_brief,
            timestamp: &ts,
            custom_template,
            extra_config,
            routing_key,
        },
    )?;
    let body_bytes = serde_json::to_vec(&payload).map_err(|e| format!("序列化 Webhook 载荷失败：{e}"))?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;

    let mut req = client
        .post(&url)
        .header("Content-Type", "application/json")
        .body(body_bytes.clone());

    for (k, v) in custom_headers {
        req = req.header(k.trim(), v.as_str());
    }
    if kind != "pagerduty" {
        if let Some(secret) = channel_secret.filter(|s| !s.trim().is_empty()) {
            let sig = format_signature_header(secret.trim(), &body_bytes);
            req = req.header("X-Conch-Signature-256", sig);
        }
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("Webhook 发送失败：{e}"))?;
    let status_code = resp.status();
    let body_text = resp.text().await.unwrap_or_default();
    if !status_code.is_success() {
        return Err(format!("Webhook 返回 HTTP {}", status_code.as_u16()));
    }
    // Feishu, DingTalk, WeCom, and Telegram return HTTP 200 with JSON error indicators on rejection.
    if let Ok(parsed) = serde_json::from_str::<Value>(&body_text) {
        if let Some(code) = parsed.get("errcode").and_then(Value::as_i64) {
            if code != 0 {
                let msg = parsed
                    .get("errmsg")
                    .and_then(Value::as_str)
                    .unwrap_or("机器人拒绝请求");
                return Err(format!("Webhook 业务错误 (errcode={code})：{msg}"));
            }
        }
        if let Some(code) = parsed.get("code").and_then(Value::as_i64) {
            if code != 0 {
                let msg = parsed
                    .get("msg")
                    .and_then(Value::as_str)
                    .unwrap_or("机器人拒绝请求");
                return Err(format!("Webhook 业务错误 (code={code})：{msg}"));
            }
        }
        if parsed.get("ok").and_then(Value::as_bool) == Some(false) {
            let msg = parsed
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("通道拒绝请求");
            return Err(format!("Webhook 业务错误：{msg}"));
        }
    }
    Ok(())
}

/// Optional non-streaming AI summary when an anomaly occurs and a provider is configured.
pub async fn generate_ai_brief(
    base_url: &str,
    api_key: &str,
    model: &str,
    job_name: &str,
    redacted_report: &str,
) -> Option<String> {
    let endpoint = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let safe_report: String = redact_sensitive(redacted_report)
        .chars()
        .take(6000)
        .collect();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .ok()?;
    let mut req = client.post(&endpoint).json(&json!({
        "model": model,
        "temperature": 0.2,
        "max_tokens": 350,
        "messages": [
            {
                "role": "system",
                "content": "你是 Conch 运维巡检助手。基于提供的只读巡检异常数据，用 3-5 句简明简体中文概括异常点、可能根因和建议下一步只读排查动作，不要输出客套话。"
            },
            {
                "role": "user",
                "content": format!("巡检任务：{job_name}\n巡检结果（已脱敏）：\n{safe_report}")
            }
        ]
    }));
    if !api_key.trim().is_empty() {
        req = req.bearer_auth(api_key.trim());
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: Value = resp.json().await.ok()?;
    body["choices"][0]["message"]["content"]
        .as_str()
        .map(|s| redact_sensitive(s.trim()))
        .filter(|s| !s.is_empty())
}
