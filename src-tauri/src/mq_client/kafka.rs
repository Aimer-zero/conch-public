//! Pure-Rust Kafka / Redpanda binary wire protocol client (`Metadata`, `ListOffsets`,
//! `Fetch` with MessageSet v0/v1 + RecordBatch v2, `ListGroups`, `OffsetFetch`, `Produce`,
//! optional SASL PLAIN & TLS).

use super::{MqConsumerGroupInfo, MqMessageItem, MqOverview, MqPublishResult, MqTopicInfo, OP_TIMEOUT};
use crate::{
    infra_transport::{self, channel_for_infra},
    redact::redact_sensitive,
    sql_client::tls as sql_tls,
    ssh_tunnel::AsyncBiStream,
    store::{InfraConnection, Store},
};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// ── Kafka Pure-Rust Wire Protocol Helpers ────────────────────────────────────

struct KafkaBuf {
    data: Vec<u8>,
}

impl KafkaBuf {
    fn new() -> Self {
        Self { data: Vec::with_capacity(256) }
    }
    fn i8(&mut self, v: i8) {
        self.data.push(v as u8);
    }
    fn i16(&mut self, v: i16) {
        self.data.extend_from_slice(&v.to_be_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.data.extend_from_slice(&v.to_be_bytes());
    }
    fn i64(&mut self, v: i64) {
        self.data.extend_from_slice(&v.to_be_bytes());
    }
    fn str(&mut self, s: &str) {
        self.i16(s.len() as i16);
        self.data.extend_from_slice(s.as_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.i32(b.len() as i32);
        self.data.extend_from_slice(b);
    }
    fn nullable_bytes(&mut self, b: Option<&[u8]>) {
        match b {
            Some(slice) => self.bytes(slice),
            None => self.i32(-1),
        }
    }
    fn build_request(api_key: i16, api_version: i16, corr_id: i32, payload: &[u8]) -> Vec<u8> {
        let mut req = KafkaBuf::new();
        req.i16(api_key);
        req.i16(api_version);
        req.i32(corr_id);
        req.str("conch");
        req.data.extend_from_slice(payload);
        let mut framed = Vec::with_capacity(4 + req.data.len());
        framed.extend_from_slice(&(req.data.len() as i32).to_be_bytes());
        framed.extend_from_slice(&req.data);
        framed
    }
}

struct KafkaReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> KafkaReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn rem(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.buf.len() {
            return Err("Kafka 响应帧不完整".into());
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn i8(&mut self) -> Result<i8, String> {
        Ok(self.take(1)?[0] as i8)
    }
    fn i16(&mut self) -> Result<i16, String> {
        let b = self.take(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }
    fn i32(&mut self) -> Result<i32, String> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i64(&mut self) -> Result<i64, String> {
        let b = self.take(8)?;
        Ok(i64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }
    fn str(&mut self) -> Result<String, String> {
        let len = self.i16()?;
        if len <= 0 {
            return Ok(String::new());
        }
        let b = self.take(len as usize)?;
        Ok(String::from_utf8_lossy(b).to_string())
    }
    fn nullable_bytes(&mut self) -> Result<Option<Vec<u8>>, String> {
        let len = self.i32()?;
        if len < 0 {
            return Ok(None);
        }
        Ok(Some(self.take(len as usize)?.to_vec()))
    }
    fn varint(&mut self) -> Result<i64, String> {
        let mut res: u64 = 0;
        let mut shift = 0u32;
        loop {
            let b = self.take(1)?[0];
            res |= ((b & 0x7f) as u64) << shift;
            if (b & 0x80) == 0 {
                break;
            }
            shift += 7;
            if shift > 63 {
                return Err("Kafka varint 溢出".into());
            }
        }
        // ZigZag decode
        Ok(((res >> 1) as i64) ^ (-((res & 1) as i64)))
    }
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

async fn kafka_rpc(
    stream: &mut Box<dyn AsyncBiStream>,
    api_key: i16,
    api_version: i16,
    corr_id: i32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let frame = KafkaBuf::build_request(api_key, api_version, corr_id, payload);
    stream
        .write_all(&frame)
        .await
        .map_err(|e| format!("Kafka 发送请求失败：{e}"))?;
    stream
        .flush()
        .await
        .map_err(|e| format!("Kafka flush 失败：{e}"))?;

    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .await
        .map_err(|e| format!("Kafka 读取响应长度失败：{e}"))?;
    let total_len = i32::from_be_bytes(len_buf);
    if !(4..=16 * 1024 * 1024).contains(&total_len) {
        return Err(format!("Kafka 响应长度异常：{total_len}"));
    }
    let mut resp = vec![0u8; total_len as usize];
    stream
        .read_exact(&mut resp)
        .await
        .map_err(|e| format!("Kafka 读取响应体失败：{e}"))?;
    // Skip correlation id (first 4 bytes)
    Ok(resp[4..].to_vec())
}

async fn kafka_maybe_auth(
    stream: &mut Box<dyn AsyncBiStream>,
    conn: &InfraConnection,
    secret: &str,
) -> Result<(), String> {
    let user = conn.username.trim();
    if user.is_empty() && secret.is_empty() {
        return Ok(());
    }
    // SaslHandshake (17 v1) with PLAIN
    let mut hs = KafkaBuf::new();
    hs.str("PLAIN");
    let hs_resp = kafka_rpc(stream, 17, 1, 10, &hs.data).await?;
    let mut r = KafkaReader::new(&hs_resp);
    let err_code = r.i16()?;
    if err_code != 0 {
        return Err(format!("Kafka SASL PLAIN 握手失败（error_code={err_code}）"));
    }
    // SaslAuthenticate (36 v0)
    let mut auth_bytes = Vec::new();
    auth_bytes.push(0);
    auth_bytes.extend_from_slice(user.as_bytes());
    auth_bytes.push(0);
    auth_bytes.extend_from_slice(secret.as_bytes());
    let mut auth = KafkaBuf::new();
    auth.bytes(&auth_bytes);
    let auth_resp = kafka_rpc(stream, 36, 0, 11, &auth.data).await?;
    let mut ar = KafkaReader::new(&auth_resp);
    let auth_err = ar.i16()?;
    if auth_err != 0 {
        let msg = ar.str().unwrap_or_default();
        return Err(format!("Kafka SASL 认证失败（code={auth_err}）：{msg}"));
    }
    Ok(())
}

struct KafkaMetadataParsed {
    brokers: Vec<(i32, String, i32)>,
    cluster_id: String,
    topics: Vec<(String, Vec<i32>)>,
}

async fn kafka_fetch_metadata(
    stream: &mut Box<dyn AsyncBiStream>,
    filter_topics: Option<&[&str]>,
) -> Result<KafkaMetadataParsed, String> {
    let mut payload = KafkaBuf::new();
    match filter_topics {
        Some(list) => {
            payload.i32(list.len() as i32);
            for t in list {
                payload.str(t);
            }
        }
        None => payload.i32(-1), // all topics (Metadata v1)
    }
    let resp = kafka_rpc(stream, 3, 1, 1, &payload.data).await?;
    let mut r = KafkaReader::new(&resp);
    let broker_count = r.i32()?.max(0) as usize;
    let mut brokers = Vec::with_capacity(broker_count);
    for _ in 0..broker_count {
        let id = r.i32()?;
        let host = r.str()?;
        let port = r.i32()?;
        let _rack = r.str()?;
        brokers.push((id, host, port));
    }
    let _controller_id = r.i32()?;
    let topic_count = r.i32()?.max(0) as usize;
    let mut topics = Vec::with_capacity(topic_count);
    for _ in 0..topic_count {
        let err = r.i16()?;
        let name = r.str()?;
        let is_internal = r.i8()? != 0;
        let p_count = r.i32()?.max(0) as usize;
        let mut parts = Vec::with_capacity(p_count);
        for _ in 0..p_count {
            let _perr = r.i16()?;
            let pid = r.i32()?;
            let _leader = r.i32()?;
            let rep_n = r.i32()?.max(0) as usize;
            for _ in 0..rep_n {
                let _ = r.i32()?;
            }
            let isr_n = r.i32()?.max(0) as usize;
            for _ in 0..isr_n {
                let _ = r.i32()?;
            }
            parts.push(pid);
        }
        if err == 0 && !is_internal {
            topics.push((name, parts));
        }
    }
    let cluster_id = brokers
        .first()
        .map(|(_, h, p)| format!("{h}:{p}"))
        .unwrap_or_else(|| "kafka".into());
    Ok(KafkaMetadataParsed {
        brokers,
        cluster_id,
        topics,
    })
}

async fn kafka_list_offset(
    stream: &mut Box<dyn AsyncBiStream>,
    topic: &str,
    partition: i32,
    timestamp: i64, // -1 latest, -2 earliest
) -> Result<i64, String> {
    let mut p = KafkaBuf::new();
    p.i32(-1); // replica_id
    p.i32(1); // 1 topic
    p.str(topic);
    p.i32(1); // 1 partition
    p.i32(partition);
    p.i64(timestamp);
    let resp = kafka_rpc(stream, 2, 1, 2, &p.data).await?;
    let mut r = KafkaReader::new(&resp);
    let t_count = r.i32()?;
    if t_count <= 0 {
        return Ok(0);
    }
    let _t = r.str()?;
    let p_count = r.i32()?;
    if p_count <= 0 {
        return Ok(0);
    }
    let _pid = r.i32()?;
    let err = r.i16()?;
    if err != 0 {
        return Ok(0);
    }
    let _ts = r.i64()?;
    let offset = r.i64()?;
    Ok(offset.max(0))
}

fn decode_kafka_records(
    topic: &str,
    partition: i32,
    raw: &[u8],
    limit: usize,
) -> Vec<MqMessageItem> {
    let mut out = Vec::new();
    let mut r = KafkaReader::new(raw);
    while r.rem() >= 12 && out.len() < limit {
        let start_pos = r.pos;
        let Ok(base_offset) = r.i64() else { break };
        let Ok(msg_or_batch_len) = r.i32() else { break };
        if msg_or_batch_len <= 0 || (msg_or_batch_len as usize) > r.rem() {
            break;
        }
        let end_pos = r.pos + msg_or_batch_len as usize;
        // Peek magic byte: RecordBatch v2 has magic at offset +4 (partitionLeaderEpoch) = +4 inside body => index 4
        let body = &raw[r.pos..end_pos];
        let is_v2 = body.len() >= 49 && body[4] == 2;
        if is_v2 {
            let mut br = KafkaReader::new(body);
            let _leader_epoch = br.i32().ok();
            let _magic = br.i8().ok();
            let _crc = br.i32().ok();
            let attrs = br.i16().unwrap_or(0);
            let _last_offset_delta = br.i32().ok();
            let first_ts = br.i64().unwrap_or(0);
            let _max_ts = br.i64().ok();
            let _prod_id = br.i64().ok();
            let _prod_epoch = br.i16().ok();
            let _base_seq = br.i32().ok();
            let rec_count = br.i32().unwrap_or(0).max(0) as usize;
            let compression = attrs & 0x07;
            if compression == 0 {
                for _ in 0..rec_count {
                    if out.len() >= limit || br.rem() == 0 {
                        break;
                    }
                    let Ok(rec_len) = br.varint() else { break };
                    if rec_len <= 0 || (rec_len as usize) > br.rem() {
                        break;
                    }
                    let rec_end = br.pos + rec_len as usize;
                    let _rec_attrs = br.i8().ok();
                    let ts_delta = br.varint().unwrap_or(0);
                    let off_delta = br.varint().unwrap_or(0);
                    let key_len = br.varint().unwrap_or(-1);
                    let key = if key_len > 0 {
                        br.take(key_len as usize)
                            .map(|b| String::from_utf8_lossy(b).to_string())
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let val_len = br.varint().unwrap_or(-1);
                    let payload = if val_len > 0 {
                        br.take(val_len as usize)
                            .map(|b| String::from_utf8_lossy(b).to_string())
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let hdr_count = br.varint().unwrap_or(0).max(0) as usize;
                    let mut headers = Vec::new();
                    for _ in 0..hdr_count.min(32) {
                        let hk_len = br.varint().unwrap_or(-1);
                        let hk = if hk_len > 0 {
                            br.take(hk_len as usize)
                                .map(|b| String::from_utf8_lossy(b).to_string())
                                .unwrap_or_default()
                        } else {
                            String::new()
                        };
                        let hv_len = br.varint().unwrap_or(-1);
                        let hv = if hv_len > 0 {
                            br.take(hv_len as usize)
                                .map(|b| String::from_utf8_lossy(b).to_string())
                                .unwrap_or_default()
                        } else {
                            String::new()
                        };
                        if !hk.is_empty() {
                            headers.push((hk, hv));
                        }
                    }
                    out.push(MqMessageItem {
                        topic: topic.to_string(),
                        partition,
                        offset: base_offset + off_delta,
                        key,
                        payload: redact_sensitive(&payload),
                        timestamp: (first_ts + ts_delta).to_string(),
                        headers,
                    });
                    br.pos = rec_end.min(body.len());
                }
            } else {
                out.push(MqMessageItem {
                    topic: topic.to_string(),
                    partition,
                    offset: base_offset,
                    key: String::new(),
                    payload: format!("[compressed RecordBatch codec={compression}, {rec_count} records]"),
                    timestamp: first_ts.to_string(),
                    headers: vec![],
                });
            }
        } else {
            // MessageSet v0 / v1
            let mut mr = KafkaReader::new(body);
            let _crc = mr.i32().ok();
            let magic = mr.i8().unwrap_or(0);
            let _attrs = mr.i8().ok();
            let ts = if magic >= 1 { mr.i64().unwrap_or(0) } else { 0 };
            let key = mr
                .nullable_bytes()
                .ok()
                .flatten()
                .map(|b| String::from_utf8_lossy(&b).to_string())
                .unwrap_or_default();
            let payload = mr
                .nullable_bytes()
                .ok()
                .flatten()
                .map(|b| String::from_utf8_lossy(&b).to_string())
                .unwrap_or_default();
            out.push(MqMessageItem {
                topic: topic.to_string(),
                partition,
                offset: base_offset,
                key,
                payload: redact_sensitive(&payload),
                timestamp: ts.to_string(),
                headers: vec![],
            });
        }
        r.pos = end_pos;
        if r.pos <= start_pos {
            break;
        }
    }
    out
}

async fn with_kafka_stream<T, F, Fut>(
    store: &Mutex<Store>,
    conn: &InfraConnection,
    secret: &str,
    work: F,
) -> Result<T, String>
where
    F: FnOnce(Box<dyn AsyncBiStream>) -> Fut + Send,
    Fut: std::future::Future<Output = Result<T, String>> + Send,
{
    let ch = channel_for_infra(conn, 9092)?;
    let use_tls = conn.ssl_mode.eq_ignore_ascii_case("require");
    let host_for_sni = infra_transport::parse_endpoint_host_port(&conn.endpoint, 9092)
        .map(|(h, _, _)| h)
        .unwrap_or_else(|_| "localhost".into());
    let conn_clone = conn.clone();
    let secret_clone = secret.to_string();
    infra_transport::with_tcp_stream(store, &ch, OP_TIMEOUT, |raw| async move {
        let mut stream: Box<dyn AsyncBiStream> = if use_tls {
            sql_tls::upgrade_stream(raw, &host_for_sni).await?
        } else {
            raw
        };
        kafka_maybe_auth(&mut stream, &conn_clone, &secret_clone).await?;
        work(stream).await
    })
    .await
}


pub async fn overview(
    store: &Mutex<Store>,
    conn: &InfraConnection,
    secret: &str,
    kind: String,
    started: Instant,
) -> Result<MqOverview, String> {
    let meta = with_kafka_stream(store, conn, secret, |mut s| async move {
        kafka_fetch_metadata(&mut s, None).await
    })
    .await?;
    let broker_addrs: Vec<String> = meta
        .brokers
        .iter()
        .map(|(id, h, p)| format!("#{id} {h}:{p}"))
        .collect();
    Ok(MqOverview {
        kind,
        cluster_name: meta.cluster_id,
        version: "Kafka Wire Protocol".into(),
        broker_count: meta.brokers.len(),
        topic_count: meta.topics.len(),
        message_total: 0,
        extra: vec![("Brokers".into(), broker_addrs.join(", "))],
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn list_topics(
    store: &Mutex<Store>,
    conn: &InfraConnection,
    secret: &str,
) -> Result<Vec<MqTopicInfo>, String> {
    with_kafka_stream(store, conn, secret, |mut s| async move {
        let meta = kafka_fetch_metadata(&mut s, None).await?;
        let mut rows = Vec::with_capacity(meta.topics.len());
        for (name, parts) in meta.topics {
            let mut total_msgs: i64 = 0;
            for &pid in parts.iter().take(8) {
                let earliest = kafka_list_offset(&mut s, &name, pid, -2).await.unwrap_or(0);
                let latest = kafka_list_offset(&mut s, &name, pid, -1).await.unwrap_or(0);
                total_msgs += (latest - earliest).max(0);
            }
            rows.push(MqTopicInfo {
                name,
                vhost_or_ns: "default".into(),
                partitions: parts.len(),
                messages: total_msgs,
                consumers: 0,
                state: "online".into(),
                detail: format!("{} partitions", parts.len()),
            });
        }
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(rows)
    })
    .await
}

pub async fn list_groups(
    store: &Mutex<Store>,
    conn: &InfraConnection,
    secret: &str,
    topic_filter: Option<String>,
) -> Result<Vec<MqConsumerGroupInfo>, String> {
    with_kafka_stream(store, conn, secret, |mut s| async move {
        let resp = kafka_rpc(&mut s, 16, 0, 3, &[]).await?;
        let mut r = KafkaReader::new(&resp);
        if r.i16()? != 0 {
            return Ok(Vec::new());
        }
        let g_count = r.i32()?.max(0) as usize;
        let mut group_ids = Vec::with_capacity(g_count);
        for _ in 0..g_count {
            group_ids.push((r.str()?, r.str()?));
        }
        let meta = kafka_fetch_metadata(&mut s, None).await.ok();
        let mut latest_cache: HashMap<(String, i32), i64> = HashMap::new();
        if let Some(ref m) = meta {
            for (tname, parts) in &m.topics {
                if topic_filter.as_deref().is_some_and(|tf| tf != tname) {
                    continue;
                }
                for &pid in parts.iter().take(8) {
                    let latest = kafka_list_offset(&mut s, tname, pid, -1).await.unwrap_or(0);
                    latest_cache.insert((tname.clone(), pid), latest);
                }
            }
        }
        let mut out = Vec::new();
        for (gid, proto) in group_ids.into_iter().take(40) {
            let mut p = KafkaBuf::new();
            p.str(&gid);
            let target_topics: Vec<(String, Vec<i32>)> = meta
                .as_ref()
                .map(|m| {
                    m.topics
                        .iter()
                        .filter(|(tn, _)| topic_filter.as_deref().is_none_or(|f| f == tn))
                        .take(8)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            p.i32(target_topics.len() as i32);
            for (tn, parts) in &target_topics {
                p.str(tn);
                p.i32(parts.len() as i32);
                for &pid in parts {
                    p.i32(pid);
                }
            }
            let mut total_lag: i64 = 0;
            let mut matched_topics = Vec::new();
            if let Ok(of_resp) = kafka_rpc(&mut s, 9, 1, 4, &p.data).await {
                let mut or = KafkaReader::new(&of_resp);
                let tc = or.i32().unwrap_or(0).max(0) as usize;
                for _ in 0..tc {
                    let Ok(tn) = or.str() else { break };
                    let pc = or.i32().unwrap_or(0).max(0) as usize;
                    let mut t_lag: i64 = 0;
                    let mut has_commit = false;
                    for _ in 0..pc {
                        let pid = or.i32().unwrap_or(0);
                        let committed = or.i64().unwrap_or(-1);
                        let _meta_str = or.str().unwrap_or_default();
                        let perr = or.i16().unwrap_or(0);
                        if perr == 0 && committed >= 0 {
                            has_commit = true;
                            let latest = latest_cache.get(&(tn.clone(), pid)).copied().unwrap_or(committed);
                            t_lag += (latest - committed).max(0);
                        }
                    }
                    if has_commit {
                        total_lag += t_lag;
                        matched_topics.push(format!("{tn} (lag {t_lag})"));
                    }
                }
            }
            out.push(MqConsumerGroupInfo {
                group: gid,
                topic: if matched_topics.is_empty() {
                    topic_filter.clone().unwrap_or_else(|| "*".into())
                } else {
                    matched_topics.join(", ")
                },
                state: if proto.is_empty() { "active".into() } else { proto },
                members: 1,
                lag: total_lag,
                detail: format!("lag {total_lag}"),
            });
        }
        Ok(out)
    })
    .await
}

pub async fn sample_messages(
    store: &Mutex<Store>,
    conn: &InfraConnection,
    secret: &str,
    topic: &str,
    partition: Option<i32>,
    count: usize,
) -> Result<Vec<MqMessageItem>, String> {
    let pid = partition.unwrap_or(0);
    let topic_owned = topic.to_string();
    with_kafka_stream(store, conn, secret, |mut s| async move {
        let earliest = kafka_list_offset(&mut s, &topic_owned, pid, -2).await.unwrap_or(0);
        let latest = kafka_list_offset(&mut s, &topic_owned, pid, -1).await.unwrap_or(0);
        let fetch_offset = (latest - count as i64).max(earliest).max(0);
        let mut p = KafkaBuf::new();
        p.i32(-1);
        p.i32(1500);
        p.i32(1);
        p.i32(1);
        p.str(&topic_owned);
        p.i32(1);
        p.i32(pid);
        p.i64(fetch_offset);
        p.i32(512 * 1024);
        let resp = kafka_rpc(&mut s, 1, 2, 5, &p.data).await?;
        let mut r = KafkaReader::new(&resp);
        let _throttle = r.i32()?;
        if r.i32()? <= 0 {
            return Ok(Vec::new());
        }
        let _tname = r.str()?;
        if r.i32()? <= 0 {
            return Ok(Vec::new());
        }
        let r_pid = r.i32()?;
        let err = r.i16()?;
        if err != 0 {
            return Err(format!("Kafka Fetch 失败（error_code={err}）"));
        }
        let _hwm = r.i64()?;
        let Some(record_bytes) = r.nullable_bytes()? else {
            return Ok(Vec::new());
        };
        Ok(decode_kafka_records(&topic_owned, r_pid, &record_bytes, count))
    })
    .await
}

pub async fn publish_message(
    store: &Mutex<Store>,
    conn: &InfraConnection,
    secret: &str,
    topic: &str,
    key: Option<&str>,
    payload: &str,
    started: Instant,
) -> Result<MqPublishResult, String> {
    let topic_owned = topic.to_string();
    let key_owned = key.map(str::to_string);
    let payload_owned = payload.to_string();
    let offset = with_kafka_stream(store, conn, secret, |mut s| async move {
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut msg_body = KafkaBuf::new();
        msg_body.i8(1);
        msg_body.i8(0);
        msg_body.i64(ts_ms);
        msg_body.nullable_bytes(key_owned.as_deref().map(str::as_bytes));
        msg_body.nullable_bytes(Some(payload_owned.as_bytes()));
        let crc = crc32_ieee(&msg_body.data) as i32;

        let mut msg = KafkaBuf::new();
        msg.i32(crc);
        msg.data.extend_from_slice(&msg_body.data);

        let mut msg_set = KafkaBuf::new();
        msg_set.i64(0);
        msg_set.i32(msg.data.len() as i32);
        msg_set.data.extend_from_slice(&msg.data);

        let mut p = KafkaBuf::new();
        p.i16(1);
        p.i32(5000);
        p.i32(1);
        p.str(&topic_owned);
        p.i32(1);
        p.i32(0);
        p.bytes(&msg_set.data);

        let resp = kafka_rpc(&mut s, 0, 2, 6, &p.data).await?;
        let mut r = KafkaReader::new(&resp);
        let _tc = r.i32()?;
        let _tn = r.str()?;
        let _pc = r.i32()?;
        let _pid = r.i32()?;
        let err = r.i16()?;
        if err != 0 {
            return Err(format!("Kafka Produce 失败（error_code={err}）"));
        }
        r.i64()
    })
    .await?;
    Ok(MqPublishResult {
        ok: true,
        detail: format!("Kafka offset {offset}"),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
