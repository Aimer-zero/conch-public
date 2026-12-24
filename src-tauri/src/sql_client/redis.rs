//! Zero-dependency native async Redis RESP2 client with ACL/legacy AUTH,
//! TLS 1.2/1.3 (`ssl_mode == "require"`), multi-hop SSH tunneling (via `sql_client::with_network_stream`),
//! non-blocking `SCAN` + pipelined `TYPE`/`TTL`, typed value inspection/editing, and CLI execution.

use super::{tls, AsyncSqlStream};
use crate::store::DbConnectionRecord;
use serde::{Deserialize, Serialize};
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const MAX_RESP_LINE: usize = 64 * 1024;
const MAX_RESP_BULK: usize = 16 * 1024 * 1024;
const MAX_RESP_ARRAY: usize = 100_000;
const MAX_RESP_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RespValue {
    SimpleString(String),
    Error(String),
    Integer(i64),
    BulkString(Option<Vec<u8>>),
    Array(Option<Vec<RespValue>>),
}

impl RespValue {
    fn as_str(&self) -> Option<String> {
        match self {
            RespValue::SimpleString(s) => Some(s.clone()),
            RespValue::BulkString(Some(b)) => Some(String::from_utf8_lossy(b).into_owned()),
            RespValue::Integer(n) => Some(n.to_string()),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            RespValue::Integer(n) => Some(*n),
            RespValue::SimpleString(s) => s.trim().parse().ok(),
            RespValue::BulkString(Some(b)) => String::from_utf8_lossy(b).trim().parse().ok(),
            _ => None,
        }
    }

    fn format_cli(&self, indent: usize) -> String {
        let pad = "  ".repeat(indent);
        match self {
            RespValue::SimpleString(s) => s.clone(),
            RespValue::Error(e) => format!("(error) {e}"),
            RespValue::Integer(n) => format!("(integer) {n}"),
            RespValue::BulkString(None) => "(nil)".into(),
            RespValue::BulkString(Some(b)) => String::from_utf8_lossy(b).into_owned(),
            RespValue::Array(None) => "(nil)".into(),
            RespValue::Array(Some(items)) if items.is_empty() => "(empty array)".into(),
            RespValue::Array(Some(items)) => items
                .iter()
                .enumerate()
                .map(|(idx, item)| format!("{pad}{}) {}", idx + 1, item.format_cli(indent + 1)))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisDbInfo {
    pub index: u16,
    pub label: String,
    pub keys: u64,
    pub expires: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisKeySummary {
    pub key: String,
    pub key_type: String,
    pub ttl: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisScanPage {
    pub cursor: String,
    pub keys: Vec<RedisKeySummary>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisEntryItem {
    pub field: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisKeyDetail {
    pub key: String,
    pub key_type: String,
    pub ttl: i64,
    pub size: u64,
    pub memory_bytes: Option<u64>,
    pub string_value: Option<String>,
    pub entries: Vec<RedisEntryItem>,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisMutationInput {
    pub key: String,
    pub key_type: String,
    /// Action: "set" | "add" | "remove" | "rename"
    #[serde(default = "default_set_action")]
    pub action: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub field: String,
    #[serde(default)]
    pub score: Option<f64>,
    #[serde(default)]
    pub ttl: Option<i64>,
    #[serde(default)]
    pub new_key: Option<String>,
}

fn default_set_action() -> String {
    "set".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisCommandResult {
    pub output: String,
    pub elapsed_ms: u64,
    pub is_error: bool,
}

pub fn encode_resp_command(args: &[&str]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(format!("*{}\r\n", args.len()).as_bytes());
    for arg in args {
        let bytes = arg.as_bytes();
        out.extend_from_slice(format!("${}\r\n", bytes.len()).as_bytes());
        out.extend_from_slice(bytes);
        out.extend_from_slice(b"\r\n");
    }
    out
}

async fn read_crlf_line(reader: &mut BufReader<Box<dyn AsyncSqlStream>>) -> Result<String, String> {
    let mut buf = Vec::with_capacity(128);
    loop {
        let avail = reader
            .fill_buf()
            .await
            .map_err(|e| format!("读取 Redis 响应失败：{e}"))?;
        if avail.is_empty() {
            return Err("Redis 连接已关闭（EOF）。".into());
        }
        if let Some(nl_pos) = avail.iter().position(|&b| b == b'\n') {
            if buf.len() + nl_pos + 1 > MAX_RESP_LINE {
                return Err("Redis 响应行超过安全长度限制。".into());
            }
            buf.extend_from_slice(&avail[..=nl_pos]);
            reader.consume(nl_pos + 1);
            break;
        } else {
            let take = avail.len();
            if buf.len() + take > MAX_RESP_LINE {
                return Err("Redis 响应行超过安全长度限制。".into());
            }
            buf.extend_from_slice(avail);
            reader.consume(take);
        }
    }
    if buf.ends_with(b"\r\n") {
        buf.truncate(buf.len() - 2);
    } else if buf.ends_with(b"\n") {
        buf.pop();
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn read_resp_value_boxed<'a>(
    reader: &'a mut BufReader<Box<dyn AsyncSqlStream>>,
    depth: usize,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<RespValue, String>> + Send + 'a>> {
    Box::pin(async move {
        if depth > MAX_RESP_DEPTH {
            return Err("Redis RESP 嵌套深度超限。".into());
        }
        let line = read_crlf_line(reader).await?;
        let mut chars = line.chars();
        let prefix = chars.next().ok_or("Redis 响应为空。")?;
        let rest = chars.as_str();
        match prefix {
            '+' => Ok(RespValue::SimpleString(rest.to_string())),
            '-' => Ok(RespValue::Error(rest.to_string())),
            ':' => {
                let n = rest
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("无效的 Redis 整数响应：{rest}"))?;
                Ok(RespValue::Integer(n))
            }
            '$' => {
                let len = rest
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("无效的 Redis Bulk 长度：{rest}"))?;
                if len < 0 {
                    return Ok(RespValue::BulkString(None));
                }
                let ulen = len as usize;
                if ulen > MAX_RESP_BULK {
                    return Err(format!("Redis 值过大（{ulen} 字节，超出 16 MiB 限制）。"));
                }
                let mut data = vec![0u8; ulen + 2];
                reader
                    .read_exact(&mut data)
                    .await
                    .map_err(|e| format!("读取 Redis 数据块失败：{e}"))?;
                data.truncate(ulen);
                Ok(RespValue::BulkString(Some(data)))
            }
            '*' => {
                let len = rest
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("无效的 Redis 数组长度：{rest}"))?;
                if len < 0 {
                    return Ok(RespValue::Array(None));
                }
                let ulen = len as usize;
                if ulen > MAX_RESP_ARRAY {
                    return Err(format!("Redis 数组元素数超限（{ulen}）。"));
                }
                let mut items = Vec::with_capacity(ulen.min(1024));
                for _ in 0..ulen {
                    items.push(read_resp_value_boxed(reader, depth + 1).await?);
                }
                Ok(RespValue::Array(Some(items)))
            }
            // Minimal RESP3 compatibility for verbatim/double/bool/null
            '_' => Ok(RespValue::BulkString(None)),
            '#' => Ok(RespValue::SimpleString(rest.to_string())),
            ',' => Ok(RespValue::SimpleString(rest.to_string())),
            other => Err(format!("不支持的 Redis RESP 前缀字节：{other:?}")),
        }
    })
}

struct RedisClient {
    io: BufReader<Box<dyn AsyncSqlStream>>,
}

impl RedisClient {
    async fn connect(
        stream: Box<dyn AsyncSqlStream>,
        rec: &DbConnectionRecord,
        password: &str,
        db_override: Option<u16>,
    ) -> Result<Self, String> {
        let transport = if rec.ssl_mode.eq_ignore_ascii_case("require") {
            tls::upgrade_stream(stream, &rec.host).await?
        } else {
            stream
        };
        let mut client = Self {
            io: BufReader::new(transport),
        };
        if !password.is_empty() {
            let user = rec.username.trim();
            if !user.is_empty() {
                match client.cmd(&["AUTH", user, password]).await {
                    Ok(_) => {}
                    Err(e) if e.to_ascii_lowercase().contains("wrong number of arguments") => {
                        client.cmd(&["AUTH", password]).await?;
                    }
                    Err(e) => return Err(format!("Redis 认证失败：{e}")),
                }
            } else {
                client
                    .cmd(&["AUTH", password])
                    .await
                    .map_err(|e| format!("Redis 认证失败：{e}"))?;
            }
        }
        let db_idx = db_override.unwrap_or_else(|| parse_db_index(&rec.database_name));
        if db_idx > 0 {
            let db_str = db_idx.to_string();
            client
                .cmd(&["SELECT", &db_str])
                .await
                .map_err(|e| format!("切换 Redis DB {db_idx} 失败：{e}"))?;
        }
        Ok(client)
    }

    async fn cmd_raw(&mut self, args: &[&str]) -> Result<RespValue, String> {
        let encoded = encode_resp_command(args);
        self.io
            .get_mut()
            .write_all(&encoded)
            .await
            .map_err(|e| format!("发送 Redis 命令失败：{e}"))?;
        self.io
            .get_mut()
            .flush()
            .await
            .map_err(|e| format!("刷新 Redis 发送缓冲失败：{e}"))?;
        read_resp_value_boxed(&mut self.io, 0).await
    }

    async fn cmd(&mut self, args: &[&str]) -> Result<RespValue, String> {
        match self.cmd_raw(args).await? {
            RespValue::Error(e) => Err(e),
            other => Ok(other),
        }
    }

    async fn pipeline(&mut self, commands: &[Vec<String>]) -> Result<Vec<RespValue>, String> {
        let mut buf = Vec::with_capacity(commands.len() * 32);
        for cmd in commands {
            let refs: Vec<&str> = cmd.iter().map(String::as_str).collect();
            buf.extend_from_slice(&encode_resp_command(&refs));
        }
        self.io
            .get_mut()
            .write_all(&buf)
            .await
            .map_err(|e| format!("发送 Redis Pipeline 失败：{e}"))?;
        self.io
            .get_mut()
            .flush()
            .await
            .map_err(|e| format!("刷新 Redis Pipeline 失败：{e}"))?;
        let mut out = Vec::with_capacity(commands.len());
        for _ in 0..commands.len() {
            out.push(read_resp_value_boxed(&mut self.io, 0).await?);
        }
        Ok(out)
    }
}

pub fn parse_db_index(raw: &str) -> u16 {
    let trimmed = raw.trim().to_ascii_lowercase();
    let num_part = trimmed.strip_prefix("db").unwrap_or(&trimmed);
    num_part.parse::<u16>().unwrap_or(0).min(127)
}

fn parse_keyspace_info(info: &str, max_dbs: u16) -> Vec<RedisDbInfo> {
    let mut map = std::collections::BTreeMap::<u16, (u64, u64)>::new();
    for line in info.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("db") {
            if let Some((idx_str, stats)) = rest.split_once(':') {
                if let Ok(idx) = idx_str.parse::<u16>() {
                    let mut keys = 0u64;
                    let mut expires = 0u64;
                    for kv in stats.split(',') {
                        if let Some((k, v)) = kv.split_once('=') {
                            match k.trim() {
                                "keys" => keys = v.trim().parse().unwrap_or(0),
                                "expires" => expires = v.trim().parse().unwrap_or(0),
                                _ => {}
                            }
                        }
                    }
                    map.insert(idx, (keys, expires));
                }
            }
        }
    }
    let count = max_dbs.clamp(1, 32);
    let mut out = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let (keys, expires) = map.get(&idx).copied().unwrap_or((0, 0));
        out.push(RedisDbInfo {
            index: idx,
            label: format!("db{idx}"),
            keys,
            expires,
        });
    }
    out
}

pub async fn test_connection(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<String, String> {
    let mut client = RedisClient::connect(stream, rec, password, None).await?;
    let pong = client.cmd(&["PING"]).await?;
    let mut version = format!("Redis ({})", pong.as_str().unwrap_or_else(|| "PONG".into()));
    if let Ok(info) = client.cmd(&["INFO", "server"]).await {
        if let Some(text) = info.as_str() {
            for line in text.lines() {
                if let Some(v) = line.trim().strip_prefix("redis_version:") {
                    version = format!("Redis {}", v.trim());
                    break;
                }
            }
        }
    }
    Ok(version)
}

pub async fn list_databases(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<Vec<RedisDbInfo>, String> {
    let mut client = RedisClient::connect(stream, rec, password, Some(0)).await?;
    let mut db_count = 16u16;
    if let Ok(RespValue::Array(Some(items))) = client.cmd(&["CONFIG", "GET", "databases"]).await {
        if items.len() >= 2 {
            if let Some(n) = items[1].as_i64() {
                db_count = n.clamp(1, 32) as u16;
            }
        }
    }
    let keyspace = client
        .cmd(&["INFO", "keyspace"])
        .await
        .ok()
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    Ok(parse_keyspace_info(&keyspace, db_count))
}

pub async fn scan_keys(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    db: u16,
    cursor: &str,
    pattern: &str,
    count: u32,
) -> Result<RedisScanPage, String> {
    let started = Instant::now();
    let mut client = RedisClient::connect(stream, rec, password, Some(db)).await?;
    let cur_str = if cursor.trim().is_empty() { "0" } else { cursor.trim() };
    let pat_str = if pattern.trim().is_empty() { "*" } else { pattern.trim() };
    let count_str = count.clamp(10, 500).to_string();

    let resp = client
        .cmd(&["SCAN", cur_str, "MATCH", pat_str, "COUNT", &count_str])
        .await?;
    let (next_cursor, raw_keys) = match resp {
        RespValue::Array(Some(mut parts)) if parts.len() >= 2 => {
            let next_cur = parts[0].as_str().unwrap_or_else(|| "0".into());
            let list = match parts.remove(1) {
                RespValue::Array(Some(arr)) => arr
                    .into_iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            };
            (next_cur, list)
        }
        _ => return Err("Redis SCAN 响应格式异常。".into()),
    };

    if raw_keys.is_empty() {
        return Ok(RedisScanPage {
            cursor: next_cursor,
            keys: Vec::new(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        });
    }

    let mut pipe_cmds = Vec::with_capacity(raw_keys.len() * 2);
    for k in &raw_keys {
        pipe_cmds.push(vec!["TYPE".into(), k.clone()]);
        pipe_cmds.push(vec!["TTL".into(), k.clone()]);
    }
    let pipe_res = client.pipeline(&pipe_cmds).await?;
    let mut keys = Vec::with_capacity(raw_keys.len());
    for (idx, key) in raw_keys.into_iter().enumerate() {
        let key_type = pipe_res
            .get(idx * 2)
            .and_then(RespValue::as_str)
            .unwrap_or_else(|| "unknown".into());
        let ttl = pipe_res
            .get(idx * 2 + 1)
            .and_then(RespValue::as_i64)
            .unwrap_or(-1);
        keys.push(RedisKeySummary { key, key_type, ttl });
    }
    Ok(RedisScanPage {
        cursor: next_cursor,
        keys,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn get_key(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    db: u16,
    key: &str,
) -> Result<RedisKeyDetail, String> {
    let started = Instant::now();
    let mut client = RedisClient::connect(stream, rec, password, Some(db)).await?;
    let meta = client
        .pipeline(&[
            vec!["TYPE".into(), key.into()],
            vec!["TTL".into(), key.into()],
            vec!["MEMORY".into(), "USAGE".into(), key.into()],
        ])
        .await?;
    let key_type = meta
        .first()
        .and_then(RespValue::as_str)
        .unwrap_or_else(|| "none".into());
    let ttl = meta.get(1).and_then(RespValue::as_i64).unwrap_or(-2);
    let memory_bytes = meta
        .get(2)
        .and_then(RespValue::as_i64)
        .and_then(|v| (v >= 0).then_some(v as u64));

    let mut string_value = None;
    let mut entries = Vec::new();
    let mut size = 0u64;
    let mut truncated = false;

    match key_type.as_str() {
        "string" => {
            let val = client.cmd(&["GET", key]).await?.as_str().unwrap_or_default();
            size = val.len() as u64;
            string_value = Some(val);
        }
        "hash" => {
            if let RespValue::Array(Some(arr)) = client.cmd(&["HGETALL", key]).await? {
                size = (arr.len() / 2) as u64;
                for pair in arr.chunks(2).take(500) {
                    let f = pair[0].as_str().unwrap_or_default();
                    let v = pair.get(1).and_then(RespValue::as_str).unwrap_or_default();
                    entries.push(RedisEntryItem {
                        field: f,
                        value: v,
                        score: None,
                    });
                }
                truncated = size > 500;
            }
        }
        "list" => {
            size = client.cmd(&["LLEN", key]).await?.as_i64().unwrap_or(0).max(0) as u64;
            if let RespValue::Array(Some(arr)) = client.cmd(&["LRANGE", key, "0", "499"]).await? {
                for (i, item) in arr.into_iter().enumerate() {
                    entries.push(RedisEntryItem {
                        field: i.to_string(),
                        value: item.as_str().unwrap_or_default(),
                        score: None,
                    });
                }
            }
            truncated = size > 500;
        }
        "set" => {
            size = client.cmd(&["SCARD", key]).await?.as_i64().unwrap_or(0).max(0) as u64;
            if let RespValue::Array(Some(mut parts)) =
                client.cmd(&["SSCAN", key, "0", "COUNT", "500"]).await?
            {
                if parts.len() >= 2 {
                    if let RespValue::Array(Some(arr)) = parts.remove(1) {
                        for (i, item) in arr.into_iter().enumerate() {
                            entries.push(RedisEntryItem {
                                field: i.to_string(),
                                value: item.as_str().unwrap_or_default(),
                                score: None,
                            });
                        }
                    }
                }
            }
            truncated = size > entries.len() as u64;
        }
        "zset" => {
            size = client.cmd(&["ZCARD", key]).await?.as_i64().unwrap_or(0).max(0) as u64;
            if let RespValue::Array(Some(arr)) =
                client.cmd(&["ZRANGE", key, "0", "499", "WITHSCORES"]).await?
            {
                for (i, pair) in arr.chunks(2).enumerate() {
                    let member = pair[0].as_str().unwrap_or_default();
                    let score = pair
                        .get(1)
                        .and_then(RespValue::as_str)
                        .and_then(|s| s.parse::<f64>().ok());
                    entries.push(RedisEntryItem {
                        field: i.to_string(),
                        value: member,
                        score,
                    });
                }
            }
            truncated = size > 500;
        }
        "stream" => {
            size = client.cmd(&["XLEN", key]).await?.as_i64().unwrap_or(0).max(0) as u64;
            if let RespValue::Array(Some(arr)) =
                client.cmd(&["XRANGE", key, "-", "+", "COUNT", "200"]).await?
            {
                for item in arr {
                    if let RespValue::Array(Some(mut row)) = item {
                        if row.len() >= 2 {
                            let id = row[0].as_str().unwrap_or_default();
                            let body = row.remove(1).format_cli(0);
                            entries.push(RedisEntryItem {
                                field: id,
                                value: body,
                                score: None,
                            });
                        }
                    }
                }
            }
            truncated = size > 200;
        }
        _ => {}
    }

    Ok(RedisKeyDetail {
        key: key.to_string(),
        key_type,
        ttl,
        size,
        memory_bytes,
        string_value,
        entries,
        truncated,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn set_key(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    db: u16,
    input: &RedisMutationInput,
) -> Result<String, String> {
    if input.key.is_empty() {
        return Err("Redis Key 不能为空。".into());
    }
    let mut client = RedisClient::connect(stream, rec, password, Some(db)).await?;
    let action = input.action.trim().to_ascii_lowercase();
    if action == "rename" {
        let target = input
            .new_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("新 Key 名称不能为空。")?;
        let ok = client.cmd(&["RENAMENX", &input.key, target]).await?.as_i64().unwrap_or(0);
        if ok == 0 {
            return Err(format!("目标 Key「{target}」已存在。"));
        }
        return Ok(format!("已重命名为 {target}"));
    }

    match input.key_type.trim().to_ascii_lowercase().as_str() {
        "string" => {
            client.cmd(&["SET", &input.key, &input.value]).await?;
        }
        "hash" => {
            if input.field.is_empty() {
                return Err("Hash 字段名不能为空。".into());
            }
            if action == "remove" {
                client.cmd(&["HDEL", &input.key, &input.field]).await?;
            } else {
                client.cmd(&["HSET", &input.key, &input.field, &input.value]).await?;
            }
        }
        "list" => {
            if action == "remove" {
                client.cmd(&["LREM", &input.key, "1", &input.value]).await?;
            } else {
                client.cmd(&["RPUSH", &input.key, &input.value]).await?;
            }
        }
        "set" => {
            if action == "remove" {
                client.cmd(&["SREM", &input.key, &input.value]).await?;
            } else {
                client.cmd(&["SADD", &input.key, &input.value]).await?;
            }
        }
        "zset" => {
            if action == "remove" {
                client.cmd(&["ZREM", &input.key, &input.value]).await?;
            } else {
                let score_str = input.score.unwrap_or(0.0).to_string();
                client.cmd(&["ZADD", &input.key, &score_str, &input.value]).await?;
            }
        }
        other => return Err(format!("暂不支持修改类型：{other}")),
    }

    if let Some(ttl) = input.ttl {
        if ttl < 0 {
            let _ = client.cmd(&["PERSIST", &input.key]).await;
        } else if ttl > 0 {
            let ttl_str = ttl.to_string();
            let _ = client.cmd(&["EXPIRE", &input.key, &ttl_str]).await;
        }
    }
    Ok("OK".into())
}

pub async fn delete_key(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    db: u16,
    key: &str,
) -> Result<u64, String> {
    let mut client = RedisClient::connect(stream, rec, password, Some(db)).await?;
    let n = match client.cmd(&["UNLINK", key]).await {
        Ok(v) => v.as_i64().unwrap_or(0),
        Err(_) => client.cmd(&["DEL", key]).await?.as_i64().unwrap_or(0),
    };
    Ok(n.max(0) as u64)
}

pub async fn set_ttl(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    db: u16,
    key: &str,
    ttl_secs: i64,
) -> Result<bool, String> {
    let mut client = RedisClient::connect(stream, rec, password, Some(db)).await?;
    let res = if ttl_secs < 0 {
        client.cmd(&["PERSIST", key]).await?
    } else {
        let s = ttl_secs.to_string();
        client.cmd(&["EXPIRE", key, &s]).await?
    };
    Ok(res.as_i64().unwrap_or(0) == 1)
}

pub async fn execute_command(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    db: u16,
    raw_command: &str,
) -> Result<RedisCommandResult, String> {
    let started = Instant::now();
    let trimmed = raw_command.trim();
    if trimmed.is_empty() {
        return Err("Redis 命令不能为空。".into());
    }
    let tokens = shell_words::split(trimmed).map_err(|e| format!("命令参数解析失败：{e}"))?;
    if tokens.is_empty() {
        return Err("Redis 命令不能为空。".into());
    }
    let mut client = RedisClient::connect(stream, rec, password, Some(db)).await?;
    let refs: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let val = client.cmd_raw(&refs).await?;
    let is_error = matches!(val, RespValue::Error(_));
    Ok(RedisCommandResult {
        output: val.format_cli(0),
        elapsed_ms: started.elapsed().as_millis() as u64,
        is_error,
    })
}
