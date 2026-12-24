//! M6 Message Queues & Event Streams Client (`Kafka / Redpanda`, `RabbitMQ`, `NATS JetStream`).

mod kafka;

use crate::{
    infra_transport::{
        self, base_http_url_for_infra, channel_for_infra, check_infra_write_guard,
        load_infra_conn_and_secret_async,
    },
    redact::redact_sensitive,
    ssh_tunnel::AsyncBiStream,
    store::{InfraConnection, Store},
};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::State;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

pub(crate) const OP_TIMEOUT: Duration = Duration::from_secs(15);


#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MqOverview {
    pub kind: String,
    pub cluster_name: String,
    pub version: String,
    pub broker_count: usize,
    pub topic_count: usize,
    pub message_total: i64,
    pub extra: Vec<(String, String)>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MqTopicInfo {
    pub name: String,
    pub vhost_or_ns: String,
    pub partitions: usize,
    pub messages: i64,
    pub consumers: usize,
    pub state: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MqConsumerGroupInfo {
    pub group: String,
    pub topic: String,
    pub state: String,
    pub members: usize,
    pub lag: i64,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MqMessageItem {
    pub topic: String,
    pub partition: i32,
    pub offset: i64,
    pub key: String,
    pub payload: String,
    pub timestamp: String,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MqPublishResult {
    pub ok: bool,
    pub detail: String,
    pub elapsed_ms: u64,
}

fn default_port_for_kind(kind: &str) -> u16 {
    match kind.trim().to_ascii_lowercase().as_str() {
        "kafka" | "redpanda" => 9092,
        "rabbitmq" | "amqp" => 15672,
        "nats" | "jetstream" => 4222,
        _ => 9092,
    }
}


// ── RabbitMQ Management HTTP Helpers ─────────────────────────────────────────

async fn rabbitmq_request(
    store: &Mutex<Store>,
    conn: &InfraConnection,
    secret: &str,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let base = base_http_url_for_infra(conn, 15672)?;
    let full_url = format!("{base}{path}");
    let ch = channel_for_infra(conn, 15672)?;
    let ctx = infra_transport::prepare_http_context(store, &full_url, &ch, false, OP_TIMEOUT).await?;
    let user = if conn.username.trim().is_empty() {
        "guest"
    } else {
        conn.username.trim()
    };
    let pass = if secret.is_empty() && user == "guest" {
        "guest"
    } else {
        secret
    };
    let mut req = ctx.request(method).basic_auth(user, Some(pass));
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("RabbitMQ API 请求失败：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("RabbitMQ HTTP {}：{}", status.as_u16(), text.trim()));
    }
    serde_json::from_str(&text).map_err(|e| format!("解析 RabbitMQ JSON 失败：{e}"))
}

// ── NATS / JetStream Pure-Rust Text Protocol Helpers ─────────────────────────

async fn nats_connect_and_ping(
    reader: &mut BufReader<Box<dyn AsyncBiStream>>,
    conn: &InfraConnection,
    secret: &str,
) -> Result<Value, String> {
    let mut info_line = String::new();
    reader
        .read_line(&mut info_line)
        .await
        .map_err(|e| format!("读取 NATS INFO 失败：{e}"))?;
    let info_json = info_line
        .trim()
        .strip_prefix("INFO ")
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_else(|| json!({}));

    let mut connect_obj = json!({
        "verbose": false,
        "pedantic": false,
        "lang": "rust",
        "name": "conch",
        "protocol": 1,
    });
    if !conn.username.trim().is_empty() {
        connect_obj["user"] = json!(conn.username.trim());
        connect_obj["pass"] = json!(secret);
    } else if !secret.is_empty() {
        connect_obj["auth_token"] = json!(secret);
    }
    let wire = format!("CONNECT {}\r\nPING\r\n", connect_obj);
    reader
        .get_mut()
        .write_all(wire.as_bytes())
        .await
        .map_err(|e| format!("NATS CONNECT 失败：{e}"))?;
    reader.get_mut().flush().await.map_err(|e| e.to_string())?;

    let mut line = String::new();
    for _ in 0..4 {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("读取 NATS PONG 失败：{e}"))?;
        if n == 0 {
            return Err("NATS 连接被服务器关闭。".into());
        }
        let trimmed = line.trim();
        if trimmed == "PONG" {
            return Ok(info_json);
        }
        if trimmed.starts_with("-ERR") {
            return Err(format!("NATS 拒绝连接：{trimmed}"));
        }
    }
    Err("NATS 握手超时，未收到 PONG。".into())
}

async fn nats_js_request(
    reader: &mut BufReader<Box<dyn AsyncBiStream>>,
    subject: &str,
    payload: &str,
) -> Result<Value, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let inbox = format!("_INBOX.conch.{ts}");
    let wire = format!(
        "SUB {inbox} 1\r\nUNSUB 1 1\r\nPUB {subject} {inbox} {}\r\n{payload}\r\n",
        payload.len()
    );
    reader
        .get_mut()
        .write_all(wire.as_bytes())
        .await
        .map_err(|e| format!("NATS JetStream 请求写入失败：{e}"))?;
    reader.get_mut().flush().await.map_err(|e| e.to_string())?;

    let mut header = String::new();
    loop {
        header.clear();
        let n = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut header))
            .await
            .map_err(|_| format!("NATS JetStream 响应超时（{subject}）"))?
            .map_err(|e| format!("读取 NATS 响应失败：{e}"))?;
        if n == 0 {
            return Err("NATS 连接提前关闭。".into());
        }
        let trimmed = header.trim();
        if trimmed.starts_with("PING") {
            let _ = reader.get_mut().write_all(b"PONG\r\n").await;
            let _ = reader.get_mut().flush().await;
            continue;
        }
        if trimmed.starts_with("-ERR") {
            return Err(format!("NATS 错误：{trimmed}"));
        }
        if trimmed.starts_with("MSG ") {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            let byte_len: usize = parts
                .last()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("无法解析 NATS MSG 长度：{trimmed}"))?;
            let mut body = vec![0u8; byte_len];
            reader
                .read_exact(&mut body)
                .await
                .map_err(|e| format!("读取 NATS MSG 载荷失败：{e}"))?;
            let mut crlf = [0u8; 2];
            let _ = reader.read_exact(&mut crlf).await;
            return serde_json::from_slice(&body)
                .map_err(|e| format!("解析 NATS JetStream JSON 失败：{e}"));
        }
    }
}

// ── Unified Public Operations (used by both Tauri commands & `infra_mcp`) ────


pub async fn mq_overview_internal(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<MqOverview, String> {
    let started = Instant::now();
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();

    match kind.as_str() {
        "kafka" | "redpanda" => kafka::overview(store, &conn, &secret, kind, started).await,
        "rabbitmq" | "amqp" => {
            let ov = rabbitmq_request(store, &conn, &secret, reqwest::Method::GET, "/api/overview", None)
                .await?;
            let cluster = ov.get("cluster_name").and_then(Value::as_str).unwrap_or("rabbitmq").to_string();
            let version = ov.get("rabbitmq_version").and_then(Value::as_str).unwrap_or("-").to_string();
            let queues = ov.pointer("/object_totals/queues").and_then(Value::as_u64).unwrap_or(0) as usize;
            let conns = ov.pointer("/object_totals/connections").and_then(Value::as_u64).unwrap_or(0);
            let msgs = ov.pointer("/queue_totals/messages").and_then(Value::as_i64).unwrap_or(0);
            let ready = ov.pointer("/queue_totals/messages_ready").and_then(Value::as_i64).unwrap_or(0);
            let unacked = ov.pointer("/queue_totals/messages_unacknowledged").and_then(Value::as_i64).unwrap_or(0);
            Ok(MqOverview {
                kind: "rabbitmq".into(),
                cluster_name: cluster,
                version,
                broker_count: 1,
                topic_count: queues,
                message_total: msgs,
                extra: vec![
                    ("Connections".into(), conns.to_string()),
                    ("Ready".into(), ready.to_string()),
                    ("Unacked".into(), unacked.to_string()),
                ],
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "nats" | "jetstream" => {
            let ch = channel_for_infra(&conn, default_port_for_kind(&kind))?;
            let conn_c = conn.clone();
            let secret_c = secret.clone();
            let (info, streams_val) = infra_transport::with_tcp_stream(store, &ch, OP_TIMEOUT, |s| async move {
                let mut reader = BufReader::new(s);
                let info = nats_connect_and_ping(&mut reader, &conn_c, &secret_c).await?;
                let streams = nats_js_request(&mut reader, "$JS.API.STREAM.LIST", "{}")
                    .await
                    .unwrap_or_else(|_| json!({ "streams": [] }));
                Ok((info, streams))
            })
            .await?;
            let streams = streams_val
                .get("streams")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let total_msgs: i64 = streams
                .iter()
                .filter_map(|st| st.pointer("/state/messages").and_then(Value::as_i64))
                .sum();
            Ok(MqOverview {
                kind: "nats".into(),
                cluster_name: info
                    .get("server_name")
                    .and_then(Value::as_str)
                    .unwrap_or("nats")
                    .to_string(),
                version: info
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("-")
                    .to_string(),
                broker_count: 1,
                topic_count: streams.len(),
                message_total: total_msgs,
                extra: vec![(
                    "JetStream".into(),
                    if info.get("jetstream").and_then(Value::as_bool).unwrap_or(false) {
                        "enabled".into()
                    } else {
                        "core".into()
                    },
                )],
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        other => Err(format!("不支持的消息队列类型：{other}")),
    }
}


pub async fn mq_list_topics_internal(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<Vec<MqTopicInfo>, String> {
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();

    match kind.as_str() {
        "kafka" | "redpanda" => kafka::list_topics(store, &conn, &secret).await,
        "rabbitmq" | "amqp" => {
            let val = rabbitmq_request(store, &conn, &secret, reqwest::Method::GET, "/api/queues", None)
                .await?;
            let list = val.as_array().cloned().unwrap_or_default();
            Ok(list
                .into_iter()
                .map(|q| {
                    let ready = q.get("messages_ready").and_then(Value::as_i64).unwrap_or(0);
                    let unacked = q.get("messages_unacknowledged").and_then(Value::as_i64).unwrap_or(0);
                    MqTopicInfo {
                        name: q.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                        vhost_or_ns: q.get("vhost").and_then(Value::as_str).unwrap_or("/").to_string(),
                        partitions: 1,
                        messages: q.get("messages").and_then(Value::as_i64).unwrap_or(ready + unacked),
                        consumers: q.get("consumers").and_then(Value::as_u64).unwrap_or(0) as usize,
                        state: q.get("state").and_then(Value::as_str).unwrap_or("running").to_string(),
                        detail: format!("ready {ready} · unacked {unacked}"),
                    }
                })
                .collect())
        }
        "nats" | "jetstream" => {
            let ch = channel_for_infra(&conn, 4222)?;
            let conn_c = conn.clone();
            let secret_c = secret.clone();
            let val = infra_transport::with_tcp_stream(store, &ch, OP_TIMEOUT, |s| async move {
                let mut reader = BufReader::new(s);
                let _ = nats_connect_and_ping(&mut reader, &conn_c, &secret_c).await?;
                nats_js_request(&mut reader, "$JS.API.STREAM.LIST", "{}").await
            })
            .await?;
            let streams = val.get("streams").and_then(Value::as_array).cloned().unwrap_or_default();
            Ok(streams
                .into_iter()
                .map(|st| {
                    let subjects: Vec<String> = st
                        .pointer("/config/subjects")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    MqTopicInfo {
                        name: st.pointer("/config/name").and_then(Value::as_str).unwrap_or("").to_string(),
                        vhost_or_ns: "JetStream".into(),
                        partitions: subjects.len().max(1),
                        messages: st.pointer("/state/messages").and_then(Value::as_i64).unwrap_or(0),
                        consumers: st.pointer("/state/consumer_count").and_then(Value::as_u64).unwrap_or(0) as usize,
                        state: "active".into(),
                        detail: subjects.join(", "),
                    }
                })
                .collect())
        }
        other => Err(format!("不支持的消息队列类型：{other}")),
    }
}


pub async fn mq_list_groups_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    topic: Option<&str>,
) -> Result<Vec<MqConsumerGroupInfo>, String> {
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();
    let topic_filter = topic.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);

    match kind.as_str() {
        "kafka" | "redpanda" => kafka::list_groups(store, &conn, &secret, topic_filter).await,
        "rabbitmq" | "amqp" => {
            let val = rabbitmq_request(store, &conn, &secret, reqwest::Method::GET, "/api/queues", None)
                .await?;
            let list = val.as_array().cloned().unwrap_or_default();
            Ok(list
                .into_iter()
                .filter(|q| {
                    topic_filter
                        .as_deref()
                        .is_none_or(|f| q.get("name").and_then(Value::as_str) == Some(f))
                })
                .map(|q| {
                    let name = q.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                    let ready = q.get("messages_ready").and_then(Value::as_i64).unwrap_or(0);
                    let unacked = q.get("messages_unacknowledged").and_then(Value::as_i64).unwrap_or(0);
                    let consumers = q.get("consumers").and_then(Value::as_u64).unwrap_or(0) as usize;
                    MqConsumerGroupInfo {
                        group: format!("consumers@{name}"),
                        topic: name,
                        state: q.get("state").and_then(Value::as_str).unwrap_or("running").to_string(),
                        members: consumers,
                        lag: ready + unacked,
                        detail: format!("ready {ready} · unacked {unacked}"),
                    }
                })
                .collect())
        }
        "nats" | "jetstream" => {
            let ch = channel_for_infra(&conn, 4222)?;
            let conn_c = conn.clone();
            let secret_c = secret.clone();
            let stream_name = topic_filter.clone();
            infra_transport::with_tcp_stream(store, &ch, OP_TIMEOUT, |s| async move {
                let mut reader = BufReader::new(s);
                let _ = nats_connect_and_ping(&mut reader, &conn_c, &secret_c).await?;
                let names: Vec<String> = if let Some(sn) = stream_name {
                    vec![sn]
                } else {
                    let list = nats_js_request(&mut reader, "$JS.API.STREAM.LIST", "{}").await?;
                    list.get("streams")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|st| st.pointer("/config/name").and_then(Value::as_str).map(str::to_string))
                                .take(10)
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let mut out = Vec::new();
                for sn in names {
                    let subj = format!("$JS.API.CONSUMER.LIST.{sn}");
                    if let Ok(val) = nats_js_request(&mut reader, &subj, "{}").await {
                        for c in val.get("consumers").and_then(Value::as_array).into_iter().flatten() {
                            let pending = c.get("num_pending").and_then(Value::as_i64).unwrap_or(0);
                            let ack_pend = c.get("num_ack_pending").and_then(Value::as_i64).unwrap_or(0);
                            out.push(MqConsumerGroupInfo {
                                group: c.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                                topic: sn.clone(),
                                state: "active".into(),
                                members: 1,
                                lag: pending + ack_pend,
                                detail: format!("pending {pending} · ack_pending {ack_pend}"),
                            });
                        }
                    }
                }
                Ok(out)
            })
            .await
        }
        other => Err(format!("不支持的消息队列类型：{other}")),
    }
}


pub async fn mq_sample_messages_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    topic: &str,
    partition: Option<i32>,
    limit: Option<usize>,
) -> Result<Vec<MqMessageItem>, String> {
    let topic = topic.trim();
    if topic.is_empty() {
        return Err("必须指定 Topic / Queue / Stream 名称。".into());
    }
    let count = limit.unwrap_or(20).clamp(1, 50);
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();

    match kind.as_str() {
        "kafka" | "redpanda" => kafka::sample_messages(store, &conn, &secret, topic, partition, count).await,
        "rabbitmq" | "amqp" => {
            let vhost = if conn.namespace.trim().is_empty() {
                "%2F".to_string()
            } else {
                infra_transport::pct_encode_segment(conn.namespace.trim())
            };
            let qname = infra_transport::pct_encode_segment(topic);
            let path = format!("/api/queues/{vhost}/{qname}/get");
            let val = rabbitmq_request(
                store,
                &conn,
                &secret,
                reqwest::Method::POST,
                &path,
                Some(json!({
                    "count": count,
                    "ackmode": "ack_requeue_true",
                    "encoding": "auto",
                    "truncate": 65536
                })),
            )
            .await?;
            let arr = val.as_array().cloned().unwrap_or_default();
            Ok(arr
                .into_iter()
                .enumerate()
                .map(|(i, m)| {
                    let payload = m.get("payload").and_then(Value::as_str).unwrap_or("");
                    MqMessageItem {
                        topic: topic.to_string(),
                        partition: 0,
                        offset: i as i64,
                        key: m.get("routing_key").and_then(Value::as_str).unwrap_or("").to_string(),
                        payload: redact_sensitive(payload),
                        timestamp: m
                            .pointer("/properties/timestamp")
                            .and_then(Value::as_i64)
                            .map(|t| t.to_string())
                            .unwrap_or_default(),
                        headers: vec![],
                    }
                })
                .collect())
        }
        "nats" | "jetstream" => {
            let ch = channel_for_infra(&conn, 4222)?;
            let conn_c = conn.clone();
            let secret_c = secret.clone();
            let stream_name = topic.to_string();
            infra_transport::with_tcp_stream(store, &ch, OP_TIMEOUT, |s| async move {
                let mut reader = BufReader::new(s);
                let _ = nats_connect_and_ping(&mut reader, &conn_c, &secret_c).await?;
                let info = nats_js_request(&mut reader, &format!("$JS.API.STREAM.INFO.{stream_name}"), "{}")
                    .await?;
                let first_seq = info.pointer("/state/first_seq").and_then(Value::as_i64).unwrap_or(1);
                let last_seq = info.pointer("/state/last_seq").and_then(Value::as_i64).unwrap_or(0);
                if last_seq < first_seq || last_seq == 0 {
                    return Ok(Vec::new());
                }
                let start = (last_seq - count as i64 + 1).max(first_seq);
                let mut out = Vec::new();
                for seq in start..=last_seq {
                    let req_body = format!(r#"{{"seq":{seq}}}"#);
                    if let Ok(msg_resp) = nats_js_request(
                        &mut reader,
                        &format!("$JS.API.STREAM.MSG.GET.{stream_name}"),
                        &req_body,
                    )
                    .await
                    {
                        if let Some(m) = msg_resp.get("message") {
                            let raw_data = m
                                .get("data")
                                .and_then(Value::as_str)
                                .and_then(|b64| B64.decode(b64).ok())
                                .map(|b| String::from_utf8_lossy(&b).to_string())
                                .unwrap_or_default();
                            out.push(MqMessageItem {
                                topic: stream_name.clone(),
                                partition: 0,
                                offset: m.get("seq").and_then(Value::as_i64).unwrap_or(seq),
                                key: m.get("subject").and_then(Value::as_str).unwrap_or("").to_string(),
                                payload: redact_sensitive(&raw_data),
                                timestamp: m.get("time").and_then(Value::as_str).unwrap_or("").to_string(),
                                headers: vec![],
                            });
                        }
                    }
                }
                Ok(out)
            })
            .await
        }
        other => Err(format!("不支持的消息队列类型：{other}")),
    }
}


pub async fn mq_publish_message_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    topic: &str,
    key: Option<&str>,
    payload: &str,
    confirm: bool,
) -> Result<MqPublishResult, String> {
    let started = Instant::now();
    let topic = topic.trim();
    if topic.is_empty() {
        return Err("必须指定目标 Topic / Queue / Subject。".into());
    }
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    check_infra_write_guard(&conn, confirm, &format!("发布消息到 {topic}"))?;
    let kind = conn.kind.trim().to_ascii_lowercase();

    match kind.as_str() {
        "kafka" | "redpanda" => kafka::publish_message(store, &conn, &secret, topic, key, payload, started).await,
        "rabbitmq" | "amqp" => {
            let vhost = if conn.namespace.trim().is_empty() {
                "%2F".to_string()
            } else {
                infra_transport::pct_encode_segment(conn.namespace.trim())
            };
            let path = format!("/api/exchanges/{vhost}/amq.default/publish");
            let val = rabbitmq_request(
                store,
                &conn,
                &secret,
                reqwest::Method::POST,
                &path,
                Some(json!({
                    "properties": {},
                    "routing_key": topic,
                    "payload": payload,
                    "payload_encoding": "string"
                })),
            )
            .await?;
            let routed = val.get("routed").and_then(Value::as_bool).unwrap_or(false);
            Ok(MqPublishResult {
                ok: routed,
                detail: if routed { "routed=true".into() } else { "routed=false (check queue/routing_key)".into() },
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "nats" | "jetstream" => {
            let ch = channel_for_infra(&conn, 4222)?;
            let conn_c = conn.clone();
            let secret_c = secret.clone();
            let subj = topic.to_string();
            let data = payload.to_string();
            infra_transport::with_tcp_stream(store, &ch, OP_TIMEOUT, |s| async move {
                let mut reader = BufReader::new(s);
                let _ = nats_connect_and_ping(&mut reader, &conn_c, &secret_c).await?;
                let wire = format!("PUB {subj} {}\r\n{data}\r\nPING\r\n", data.len());
                reader
                    .get_mut()
                    .write_all(wire.as_bytes())
                    .await
                    .map_err(|e| format!("NATS PUB 写入失败：{e}"))?;
                reader.get_mut().flush().await.map_err(|e| e.to_string())?;
                let mut line = String::new();
                reader.read_line(&mut line).await.map_err(|e| e.to_string())?;
                if line.trim().starts_with("-ERR") {
                    return Err(format!("NATS 发布被拒绝：{}", line.trim()));
                }
                Ok(())
            })
            .await?;
            Ok(MqPublishResult {
                ok: true,
                detail: format!("Published to {topic}"),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        other => Err(format!("不支持的消息队列类型：{other}")),
    }
}

// ── Tauri Commands ───────────────────────────────────────────────────────────

#[tauri::command]
pub async fn mq_overview(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
) -> Result<MqOverview, String> {
    mq_overview_internal(&store, &connection_id).await
}

#[tauri::command]
pub async fn mq_list_topics(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
) -> Result<Vec<MqTopicInfo>, String> {
    mq_list_topics_internal(&store, &connection_id).await
}

#[tauri::command]
pub async fn mq_list_groups(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    topic: Option<String>,
) -> Result<Vec<MqConsumerGroupInfo>, String> {
    mq_list_groups_internal(&store, &connection_id, topic.as_deref()).await
}

#[tauri::command]
pub async fn mq_sample_messages(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    topic: String,
    partition: Option<i32>,
    limit: Option<usize>,
) -> Result<Vec<MqMessageItem>, String> {
    mq_sample_messages_internal(&store, &connection_id, &topic, partition, limit).await
}

#[tauri::command]
pub async fn mq_publish_message(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    topic: String,
    key: Option<String>,
    payload: String,
    confirm: bool,
) -> Result<MqPublishResult, String> {
    mq_publish_message_internal(&store, &connection_id, &topic, key.as_deref(), &payload, confirm)
        .await
}
