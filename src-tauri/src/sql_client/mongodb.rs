//! Zero-dependency pure-Rust async MongoDB wire-protocol (`OP_MSG`, opcode 2013) client
//! with minimal BSON encoder/decoder, SCRAM-SHA-256 auth, optional TLS, SSH tunnel support,
//! and strict read-only query/command validation for MCP & AI Agent access.

use super::{tls, AsyncSqlStream, SqlTableColumn};
use crate::store::DbConnectionRecord;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use ring::{hmac, pbkdf2};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, num::NonZeroU32, time::Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const OP_MSG: i32 = 2013;
const MAX_BSON_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoFindResult {
    pub collection: String,
    pub documents: Vec<Value>,
    pub total_count: u64,
    pub limit: u64,
    pub skip: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoCommandResult {
    pub output: Value,
    pub elapsed_ms: u64,
}

// ── Minimal BSON Encoder / Decoder (JSON <-> BSON) ──────────────────────────

fn encode_bson_entries<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a Value)>,
) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    for (k, v) in entries {
        encode_bson_elem(&mut body, k, v)?;
    }
    body.push(0); // trailing NUL
    let total = (body.len() + 4) as i32;
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

pub fn encode_bson_doc(map: &Map<String, Value>) -> Result<Vec<u8>, String> {
    encode_bson_entries(map.iter().map(|(k, v)| (k.as_str(), v)))
}

const KNOWN_PRIMARY_MONGO_COMMANDS: &[&str] = &[
    "ping",
    "hello",
    "isMaster",
    "buildInfo",
    "serverStatus",
    "listDatabases",
    "listCollections",
    "listIndexes",
    "find",
    "count",
    "distinct",
    "collStats",
    "dbStats",
    "currentOp",
    "aggregate",
    "insert",
    "update",
    "delete",
    "findAndModify",
    "create",
    "drop",
    "dropDatabase",
    "createIndexes",
    "dropIndexes",
    "renameCollection",
    "collMod",
    "explain",
    "validate",
    "compact",
    "saslStart",
    "saslContinue",
    "endSessions",
    "replSetGetStatus",
    "getParameter",
    "setParameter",
    "usersInfo",
    "rolesInfo",
    "connectionStatus",
    "whatsmyuri",
    "hostInfo",
    "features",
    "getLog",
    "top",
    "killOp",
];

const KNOWN_MONGO_MODIFIER_KEYS: &[&str] = &[
    "$db",
    "filter",
    "documents",
    "updates",
    "deletes",
    "pipeline",
    "cursor",
    "projection",
    "sort",
    "limit",
    "skip",
    "batchSize",
    "singleBatch",
    "ordered",
    "bypassDocumentValidation",
    "writeConcern",
    "readConcern",
    "collation",
    "hint",
    "comment",
    "let",
    "maxTimeMS",
    "lsid",
    "txnNumber",
    "autocommit",
    "nameOnly",
    "authorizedDatabases",
    "query",
    "key",
    "scale",
    "inprog",
    "active",
    "mechanism",
    "payload",
    "conversationId",
    "options",
    "indexes",
    "verbosity",
    "new",
    "upsert",
    "remove",
    "fields",
];

/// Identify the primary MongoDB command verb inside a `serde_json::Map` (which is
/// alphabetically sorted as a `BTreeMap`). MongoDB's `OP_MSG` protocol strictly requires
/// the command verb to be the FIRST BSON field and `$db` to follow it.
pub fn infer_mongo_command_key(map: &Map<String, Value>) -> Option<&str> {
    for &cmd in KNOWN_PRIMARY_MONGO_COMMANDS {
        if map.contains_key(cmd) {
            return Some(cmd);
        }
    }
    map.keys()
        .find(|k| !KNOWN_MONGO_MODIFIER_KEYS.contains(&k.as_str()))
        .or_else(|| map.keys().find(|k| k.as_str() != "$db"))
        .map(String::as_str)
}

/// Encode a MongoDB `OP_MSG` command document with the command verb guaranteed first
/// and `$db` placed last (preventing `BTreeMap` alphabetical ordering from putting
/// `$db`, `documents`, `filter`, or `conversationId` before the command name).
pub fn encode_bson_command_doc(
    map: &Map<String, Value>,
    target_db: &str,
    primary_key: Option<&str>,
) -> Result<Vec<u8>, String> {
    let first_key = primary_key
        .filter(|k| map.contains_key(*k))
        .or_else(|| infer_mongo_command_key(map));
    let db_val = Value::String(target_db.to_string());
    let mut entries: Vec<(&str, &Value)> = Vec::with_capacity(map.len() + 1);
    if let Some(fk) = first_key {
        if let Some(v) = map.get(fk) {
            entries.push((fk, v));
        }
    }
    for (k, v) in map {
        if k == "$db" || first_key == Some(k.as_str()) {
            continue;
        }
        entries.push((k.as_str(), v));
    }
    entries.push(("$db", &db_val));
    encode_bson_entries(entries)
}

fn encode_bson_elem(out: &mut Vec<u8>, key: &str, val: &Value) -> Result<(), String> {
    if key.contains('\0') {
        return Err("BSON 字段名不能包含 NUL 字节。".into());
    }
    match val {
        Value::Null => {
            out.push(0x0A);
            out.extend_from_slice(key.as_bytes());
            out.push(0);
        }
        Value::Bool(b) => {
            out.push(0x08);
            out.extend_from_slice(key.as_bytes());
            out.push(0);
            out.push(u8::from(*b));
        }
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32_val) = i32::try_from(i) {
                    out.push(0x10);
                    out.extend_from_slice(key.as_bytes());
                    out.push(0);
                    out.extend_from_slice(&i32_val.to_le_bytes());
                } else {
                    out.push(0x12);
                    out.extend_from_slice(key.as_bytes());
                    out.push(0);
                    out.extend_from_slice(&i.to_le_bytes());
                }
            } else {
                let f = n.as_f64().unwrap_or(0.0);
                out.push(0x01);
                out.extend_from_slice(key.as_bytes());
                out.push(0);
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        Value::String(s) => {
            out.push(0x02);
            out.extend_from_slice(key.as_bytes());
            out.push(0);
            let bytes = s.as_bytes();
            let len = (bytes.len() + 1) as i32;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(bytes);
            out.push(0);
        }
        Value::Array(arr) => {
            let keys: Vec<String> = (0..arr.len()).map(|idx| idx.to_string()).collect();
            let doc = encode_bson_entries(
                keys.iter()
                    .zip(arr.iter())
                    .map(|(k, item)| (k.as_str(), item)),
            )?;
            out.push(0x04);
            out.extend_from_slice(key.as_bytes());
            out.push(0);
            out.extend_from_slice(&doc);
        }
        Value::Object(obj) => {
            // Extended JSON support for `$oid` and `$binary`
            if obj.len() == 1 {
                if let Some(oid_hex) = obj.get("$oid").and_then(Value::as_str) {
                    if let Some(oid) = decode_hex_12(oid_hex) {
                        out.push(0x07);
                        out.extend_from_slice(key.as_bytes());
                        out.push(0);
                        out.extend_from_slice(&oid);
                        return Ok(());
                    }
                }
                if let Some(b64) = obj.get("$binary").and_then(Value::as_str) {
                    if let Ok(raw) = B64.decode(b64) {
                        out.push(0x05);
                        out.extend_from_slice(key.as_bytes());
                        out.push(0);
                        out.extend_from_slice(&(raw.len() as i32).to_le_bytes());
                        out.push(0x00); // generic binary subtype
                        out.extend_from_slice(&raw);
                        return Ok(());
                    }
                }
            }
            let doc = encode_bson_doc(obj)?;
            out.push(0x03);
            out.extend_from_slice(key.as_bytes());
            out.push(0);
            out.extend_from_slice(&doc);
        }
    }
    Ok(())
}

fn decode_hex_12(hex: &str) -> Option<[u8; 12]> {
    let bytes = hex.trim().as_bytes();
    if bytes.len() != 24 {
        return None;
    }
    let mut out = [0u8; 12];
    for i in 0..12 {
        let hi = (bytes[i * 2] as char).to_digit(16)?;
        let lo = (bytes[i * 2 + 1] as char).to_digit(16)?;
        out[i] = ((hi << 4) | lo) as u8;
    }
    Some(out)
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

const MAX_BSON_DEPTH: usize = 64;

fn read_le_bytes<const N: usize>(buf: &[u8], pos: usize, size: usize, label: &str) -> Result<[u8; N], String> {
    let end = pos
        .checked_add(N)
        .filter(|&e| e <= size && e <= buf.len())
        .ok_or_else(|| format!("{label} 越界"))?;
    buf[pos..end]
        .try_into()
        .map_err(|_| format!("{label} 长度异常"))
}

fn read_i32_le(buf: &[u8], pos: usize, size: usize, label: &str) -> Result<i32, String> {
    Ok(i32::from_le_bytes(read_le_bytes::<4>(buf, pos, size, label)?))
}

fn read_u32_le(buf: &[u8], pos: usize, size: usize, label: &str) -> Result<u32, String> {
    Ok(u32::from_le_bytes(read_le_bytes::<4>(buf, pos, size, label)?))
}

fn read_i64_le(buf: &[u8], pos: usize, size: usize, label: &str) -> Result<i64, String> {
    Ok(i64::from_le_bytes(read_le_bytes::<8>(buf, pos, size, label)?))
}

fn read_f64_le(buf: &[u8], pos: usize, size: usize, label: &str) -> Result<f64, String> {
    Ok(f64::from_le_bytes(read_le_bytes::<8>(buf, pos, size, label)?))
}

pub fn decode_bson_doc(buf: &[u8]) -> Result<(Value, usize), String> {
    decode_bson_doc_depth(buf, 0)
}

fn decode_bson_doc_depth(buf: &[u8], depth: usize) -> Result<(Value, usize), String> {
    if depth > MAX_BSON_DEPTH {
        return Err("BSON 嵌套层级过深。".into());
    }
    if buf.len() < 5 {
        return Err("BSON 文档过短。".into());
    }
    let raw_size = i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let size = usize::try_from(raw_size)
        .map_err(|_| format!("BSON 文档长度非法：{raw_size}"))?;
    if size < 5 || size > buf.len() || size > MAX_BSON_BYTES {
        return Err(format!("BSON 文档长度非法：{size}"));
    }
    let mut pos = 4usize;
    let mut map = Map::new();
    while pos < size - 1 {
        let tag = buf[pos];
        pos += 1;
        if tag == 0 {
            break;
        }
        let nul = buf[pos..size]
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| "BSON 字段名缺少 NUL 终止符。".to_string())?;
        let key = String::from_utf8_lossy(&buf[pos..pos + nul]).into_owned();
        pos += nul + 1;

        let val = match tag {
            0x01 => {
                let f = read_f64_le(buf, pos, size, "BSON Double")?;
                pos += 8;
                serde_json::Number::from_f64(f)
                    .map(Value::Number)
                    .unwrap_or(Value::Null)
            }
            0x02 | 0x0D | 0x0E => {
                let raw_slen = read_i32_le(buf, pos, size, "BSON String 长度")?;
                let slen = usize::try_from(raw_slen)
                    .map_err(|_| format!("BSON String 长度非法：{raw_slen}"))?;
                pos += 4;
                let end = pos
                    .checked_add(slen)
                    .filter(|&e| slen > 0 && e <= size)
                    .ok_or_else(|| "BSON String 内容越界".to_string())?;
                let s = String::from_utf8_lossy(&buf[pos..end - 1]).into_owned();
                pos = end;
                Value::String(s)
            }
            0x03 => {
                let (v, used) = decode_bson_doc_depth(&buf[pos..size], depth + 1)?;
                pos = pos
                    .checked_add(used)
                    .filter(|&e| e <= size)
                    .ok_or_else(|| "BSON 嵌套文档越界".to_string())?;
                v
            }
            0x04 => {
                let (v, used) = decode_bson_doc_depth(&buf[pos..size], depth + 1)?;
                pos = pos
                    .checked_add(used)
                    .filter(|&e| e <= size)
                    .ok_or_else(|| "BSON 数组文档越界".to_string())?;
                if let Value::Object(m) = v {
                    let mut pairs: Vec<(usize, Value)> = m
                        .into_iter()
                        .map(|(k, v)| (k.parse::<usize>().unwrap_or(usize::MAX), v))
                        .collect();
                    pairs.sort_by_key(|(idx, _)| *idx);
                    Value::Array(pairs.into_iter().map(|(_, v)| v).collect())
                } else {
                    Value::Array(vec![])
                }
            }
            0x05 => {
                let raw_blen = read_i32_le(buf, pos, size, "BSON Binary")?;
                let blen = usize::try_from(raw_blen)
                    .map_err(|_| format!("BSON Binary 长度非法：{raw_blen}"))?;
                pos = pos
                    .checked_add(5)
                    .filter(|&e| e <= size)
                    .ok_or_else(|| "BSON Binary 越界".to_string())?;
                let end = pos
                    .checked_add(blen)
                    .filter(|&e| e <= size)
                    .ok_or_else(|| "BSON Binary 内容越界".to_string())?;
                let b64 = B64.encode(&buf[pos..end]);
                pos = end;
                json!({ "$binary": b64 })
            }
            0x06 | 0x0A => Value::Null,
            0x07 => {
                let end = pos
                    .checked_add(12)
                    .filter(|&e| e <= size)
                    .ok_or_else(|| "BSON ObjectId 越界".to_string())?;
                let hex = encode_hex(&buf[pos..end]);
                pos = end;
                json!({ "$oid": hex })
            }
            0x08 => {
                if pos >= size {
                    return Err("BSON Bool 越界".into());
                }
                let b = buf[pos] != 0;
                pos += 1;
                Value::Bool(b)
            }
            0x09 => {
                let ms = read_i64_le(buf, pos, size, "BSON DateTime")?;
                pos += 8;
                let iso = chrono::DateTime::from_timestamp_millis(ms)
                    .map(|dt| dt.to_rfc3339())
                    .unwrap_or_else(|| ms.to_string());
                json!({ "$date": iso })
            }
            0x0B => {
                let n1 = buf[pos..size]
                    .iter()
                    .position(|&b| b == 0)
                    .ok_or("Regex 越界")?;
                let pat = String::from_utf8_lossy(&buf[pos..pos + n1]).into_owned();
                pos += n1 + 1;
                let n2 = buf[pos..size]
                    .iter()
                    .position(|&b| b == 0)
                    .ok_or("Regex opts 越界")?;
                let opts = String::from_utf8_lossy(&buf[pos..pos + n2]).into_owned();
                pos += n2 + 1;
                json!({ "$regex": pat, "$options": opts })
            }
            0x10 => {
                let n = read_i32_le(buf, pos, size, "BSON Int32")?;
                pos += 4;
                Value::Number(n.into())
            }
            0x11 => {
                let inc = read_u32_le(buf, pos, size, "BSON Timestamp")?;
                let t = read_u32_le(buf, pos + 4, size, "BSON Timestamp")?;
                pos += 8;
                json!({ "$timestamp": { "t": t, "i": inc } })
            }
            0x12 => {
                let n = read_i64_le(buf, pos, size, "BSON Int64")?;
                pos += 8;
                Value::Number(n.into())
            }
            0x13 => {
                let end = pos
                    .checked_add(16)
                    .filter(|&e| e <= size)
                    .ok_or_else(|| "BSON Decimal128 越界".to_string())?;
                let hex = encode_hex(&buf[pos..end]);
                pos = end;
                json!({ "$decimal128": format!("0x{hex}") })
            }
            0xFF | 0x7F => Value::Null,
            other => return Err(format!("不支持的 BSON 类型字节：0x{other:02x}")),
        };
        map.insert(key, val);
    }
    Ok((Value::Object(map), size))
}

// ── Wire Protocol OP_MSG + SCRAM-SHA-256 Session ────────────────────────────

struct MongoConn {
    stream: Box<dyn AsyncSqlStream>,
    req_id: i32,
}

impl MongoConn {
    async fn connect(
        stream: Box<dyn AsyncSqlStream>,
        rec: &DbConnectionRecord,
        password: &str,
    ) -> Result<Self, String> {
        let stream: Box<dyn AsyncSqlStream> = if rec.ssl_mode == "require" {
            tls::upgrade_stream(stream, &rec.host).await?
        } else {
            stream
        };
        let mut conn = Self { stream, req_id: 1 };
        if !rec.username.trim().is_empty() {
            conn.authenticate_scram_sha256(&rec.username, password, &rec.database_name)
                .await?;
        }
        Ok(conn)
    }

    async fn run_op_msg(
        &mut self,
        db: &str,
        primary_key: Option<&str>,
        cmd: Map<String, Value>,
    ) -> Result<Value, String> {
        let target_db = if db.trim().is_empty() {
            "admin"
        } else {
            db.trim()
        };
        let bson = encode_bson_command_doc(&cmd, target_db, primary_key)?;
        let req_id = self.req_id;
        self.req_id = self.req_id.wrapping_add(1);

        let total_len = (16 + 4 + 1 + bson.len()) as i32;
        let mut frame = Vec::with_capacity(total_len as usize);
        frame.extend_from_slice(&total_len.to_le_bytes());
        frame.extend_from_slice(&req_id.to_le_bytes());
        frame.extend_from_slice(&0i32.to_le_bytes()); // responseTo
        frame.extend_from_slice(&OP_MSG.to_le_bytes());
        frame.extend_from_slice(&0u32.to_le_bytes()); // flagBits
        frame.push(0u8); // section kind 0 (body)
        frame.extend_from_slice(&bson);

        self.stream
            .write_all(&frame)
            .await
            .map_err(|e| format!("发送 MongoDB OP_MSG 失败：{e}"))?;
        self.stream
            .flush()
            .await
            .map_err(|e| format!("刷新 MongoDB 连接失败：{e}"))?;

        let mut hdr = [0u8; 16];
        self.stream
            .read_exact(&mut hdr)
            .await
            .map_err(|e| format!("读取 MongoDB 响应头失败：{e}"))?;
        let resp_len = i32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        let opcode = i32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
        if !(21..=MAX_BSON_BYTES).contains(&resp_len) {
            return Err(format!("MongoDB 响应帧长度非法：{resp_len}"));
        }
        if opcode != OP_MSG {
            return Err(format!("MongoDB 返回了非 OP_MSG 响应（opcode={opcode}）"));
        }
        let mut payload = vec![0u8; resp_len - 16];
        self.stream
            .read_exact(&mut payload)
            .await
            .map_err(|e| format!("读取 MongoDB 响应体失败：{e}"))?;
        if payload.len() < 6 || payload[4] != 0 {
            return Err("MongoDB OP_MSG 缺少有效文档区段。".into());
        }
        let (doc, _) = decode_bson_doc(&payload[5..])?;
        if doc.get("ok").and_then(Value::as_f64).unwrap_or(0.0) == 0.0 {
            let errmsg = doc
                .get("errmsg")
                .and_then(Value::as_str)
                .unwrap_or("MongoDB 命令执行失败");
            return Err(format!("MongoDB 错误：{errmsg}"));
        }
        Ok(doc)
    }

    async fn authenticate_scram_sha256(
        &mut self,
        username: &str,
        password: &str,
        db: &str,
    ) -> Result<(), String> {
        let auth_db = if db.trim().is_empty() {
            "admin"
        } else {
            db.trim()
        };
        let mut nonce_raw = [0u8; 18];
        getrandom::fill(&mut nonce_raw).map_err(|e| e.to_string())?;
        let client_nonce = B64.encode(nonce_raw);
        let safe_user = username.replace('=', "=3D").replace(',', "=2C");
        let client_first_bare = format!("n={safe_user},r={client_nonce}");
        let client_first = format!("n,,{client_first_bare}");

        let mut start_cmd = Map::new();
        start_cmd.insert("saslStart".into(), Value::Number(1.into()));
        start_cmd.insert("mechanism".into(), Value::String("SCRAM-SHA-256".into()));
        start_cmd.insert(
            "payload".into(),
            json!({ "$binary": B64.encode(client_first.as_bytes()) }),
        );
        let resp1 = self.run_op_msg(auth_db, Some("saslStart"), start_cmd).await?;
        let conv_id = resp1.get("conversationId").cloned().unwrap_or(json!(1));
        let server_first_b64 = resp1
            .pointer("/payload/$binary")
            .and_then(Value::as_str)
            .ok_or_else(|| "MongoDB SCRAM 握手缺少 payload".to_string())?;
        let server_first_bytes = B64
            .decode(server_first_b64)
            .map_err(|e| format!("解码 SCRAM payload 失败：{e}"))?;
        let server_first = String::from_utf8_lossy(&server_first_bytes).into_owned();

        let mut s_nonce = "";
        let mut salt_b64 = "";
        let mut iter_count = 0u32;
        for part in server_first.split(',') {
            if let Some(v) = part.strip_prefix("r=") {
                s_nonce = v;
            } else if let Some(v) = part.strip_prefix("s=") {
                salt_b64 = v;
            } else if let Some(v) = part.strip_prefix("i=") {
                iter_count = v.parse().unwrap_or(0);
            }
        }
        if !s_nonce.starts_with(&client_nonce) || salt_b64.is_empty() || iter_count == 0 {
            return Err("MongoDB SCRAM-SHA-256 服务端质询无效。".into());
        }
        let salt = B64
            .decode(salt_b64)
            .map_err(|e| format!("解码 SCRAM salt 失败：{e}"))?;
        let mut salted = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(iter_count).ok_or("SCRAM 迭代次数无效")?,
            &salt,
            password.as_bytes(),
            &mut salted,
        );
        let client_key = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &salted), b"Client Key");
        let stored_key = Sha256::digest(client_key.as_ref());
        let client_final_without_proof = format!("c=biws,r={s_nonce}");
        let auth_msg = format!("{client_first_bare},{server_first},{client_final_without_proof}");
        let client_sig = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA256, &stored_key),
            auth_msg.as_bytes(),
        );
        let proof: Vec<u8> = client_key
            .as_ref()
            .iter()
            .zip(client_sig.as_ref().iter())
            .map(|(a, b)| a ^ b)
            .collect();
        let client_final = format!("{client_final_without_proof},p={}", B64.encode(proof));

        let mut cont_cmd = Map::new();
        cont_cmd.insert("saslContinue".into(), Value::Number(1.into()));
        cont_cmd.insert("conversationId".into(), conv_id.clone());
        cont_cmd.insert(
            "payload".into(),
            json!({ "$binary": B64.encode(client_final.as_bytes()) }),
        );
        let resp2 = self.run_op_msg(auth_db, Some("saslContinue"), cont_cmd).await?;
        if !resp2.get("done").and_then(Value::as_bool).unwrap_or(false) {
            let mut fin_cmd = Map::new();
            fin_cmd.insert("saslContinue".into(), Value::Number(1.into()));
            fin_cmd.insert("conversationId".into(), conv_id);
            fin_cmd.insert("payload".into(), json!({ "$binary": "" }));
            let _ = self.run_op_msg(auth_db, Some("saslContinue"), fin_cmd).await?;
        }
        Ok(())
    }
}

// ── Strict Read-Only Guards & Redaction for MCP / Agent ─────────────────────

const FORBIDDEN_MONGO_OPERATORS: &[&str] = &["$where", "$function", "$accumulator", "$out", "$merge"];

const READONLY_MONGO_COMMANDS: &[&str] = &[
    "ping",
    "hello",
    "isMaster",
    "buildInfo",
    "serverStatus",
    "listDatabases",
    "listCollections",
    "listIndexes",
    "find",
    "count",
    "distinct",
    "collStats",
    "dbStats",
    "currentOp",
];

const READONLY_MONGO_MODIFIERS: &[&str] = &[
    "$db",
    "filter",
    "projection",
    "sort",
    "limit",
    "skip",
    "key",
    "query",
    "nameOnly",
    "authorizedDatabases",
    "scale",
    "inprog",
    "active",
    "maxTimeMS",
];

fn check_forbidden_operators(val: &Value) -> Result<(), String> {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                if FORBIDDEN_MONGO_OPERATORS
                    .iter()
                    .any(|op| op.eq_ignore_ascii_case(k))
                {
                    return Err(format!("只读模式禁止使用危险 MongoDB 操作符：{k}"));
                }
                check_forbidden_operators(v)?;
            }
            Ok(())
        }
        Value::Array(arr) => {
            for item in arr {
                check_forbidden_operators(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Validate a MongoDB query filter for read-only MCP/Agent usage.
pub fn validate_readonly_mongo_filter(filter: &Value) -> Result<(), String> {
    if !filter.is_object() {
        return Err("MongoDB 只读查询过滤条件必须是 JSON 对象。".into());
    }
    check_forbidden_operators(filter)
}

/// Strictly validate a MongoDB command object for read-only mode.
/// Guards against `BTreeMap` key-ordering tricks like `{"collStats": 1, "drop": "users"}`
/// by validating EVERY top-level key and requiring exactly one read-only primary command.
pub fn validate_readonly_mongo_command(cmd: &Value) -> Result<(), String> {
    let map = cmd
        .as_object()
        .ok_or_else(|| "MongoDB 命令必须是 JSON 对象。".to_string())?;
    if map.is_empty() {
        return Err("MongoDB 命令对象不能为空。".into());
    }
    let mut primary_count = 0usize;
    for key in map.keys() {
        if READONLY_MONGO_COMMANDS.contains(&key.as_str()) {
            primary_count += 1;
        } else if READONLY_MONGO_MODIFIERS.contains(&key.as_str()) {
            continue;
        } else {
            return Err(format!("只读模式禁止执行该 MongoDB 命令或参数：{key}"));
        }
    }
    if primary_count != 1 {
        return Err("只读模式仅允许单条只读 MongoDB 诊断/查询命令。".into());
    }
    check_forbidden_operators(cmd)
}

/// Recursively redact sensitive document fields before returning to MCP / AI Agent.
pub fn redact_sensitive_mongo_value(val: &mut Value) {
    match val {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if super::readonly_guard::is_sensitive_column_name(k) {
                    if !v.is_null() {
                        *v = Value::String("[REDACTED]".into());
                    }
                } else {
                    redact_sensitive_mongo_value(v);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                redact_sensitive_mongo_value(item);
            }
        }
        _ => {}
    }
}

// ── Public Wire Operations ──────────────────────────────────────────────────

pub async fn test_connection(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<String, String> {
    let mut conn = MongoConn::connect(stream, rec, password).await?;
    let mut cmd = Map::new();
    cmd.insert("buildInfo".into(), Value::Number(1.into()));
    let res = conn.run_op_msg("admin", Some("buildInfo"), cmd).await?;
    let ver = res
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    Ok(format!("MongoDB {ver}"))
}

pub async fn list_databases(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<Vec<String>, String> {
    let mut conn = MongoConn::connect(stream, rec, password).await?;
    let mut cmd = Map::new();
    cmd.insert("listDatabases".into(), Value::Number(1.into()));
    cmd.insert("nameOnly".into(), Value::Bool(true));
    let res = conn.run_op_msg("admin", Some("listDatabases"), cmd).await?;
    Ok(res
        .get("databases")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| d.get("name").and_then(Value::as_str).map(str::to_string))
        .collect())
}

pub async fn list_collections(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<Vec<String>, String> {
    let mut conn = MongoConn::connect(stream, rec, password).await?;
    let mut cmd = Map::new();
    cmd.insert("listCollections".into(), Value::Number(1.into()));
    cmd.insert("nameOnly".into(), Value::Bool(true));
    let db = if rec.database_name.trim().is_empty() {
        "test"
    } else {
        rec.database_name.trim()
    };
    let res = conn.run_op_msg(db, Some("listCollections"), cmd).await?;
    Ok(res
        .pointer("/cursor/firstBatch")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("name").and_then(Value::as_str).map(str::to_string))
        .collect())
}

fn infer_json_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "Null",
        Value::Bool(_) => "Boolean",
        Value::Number(n) if n.is_i64() => "Int64",
        Value::Number(_) => "Double",
        Value::String(_) => "String",
        Value::Array(_) => "Array",
        Value::Object(m) if m.len() == 1 && m.contains_key("$oid") => "ObjectId",
        Value::Object(m) if m.len() == 1 && m.contains_key("$date") => "DateTime",
        Value::Object(m) if m.len() == 1 && m.contains_key("$binary") => "Binary",
        Value::Object(_) => "Document",
    }
}

/// Sample up to 20 documents in a collection to infer field schema for the database panel and MCP.
pub async fn describe_collection_schema(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    collection: &str,
) -> Result<Vec<SqlTableColumn>, String> {
    let page = find_documents(stream, rec, password, collection, json!({}), None, 20, 0).await?;
    let mut seen: BTreeMap<String, (Vec<&'static str>, usize)> = BTreeMap::new();
    let sample_count = page.documents.len();
    for doc in &page.documents {
        if let Some(map) = doc.as_object() {
            for (k, v) in map {
                let entry = seen.entry(k.clone()).or_insert_with(|| (Vec::new(), 0));
                let ty = infer_json_type(v);
                if !entry.0.contains(&ty) {
                    entry.0.push(ty);
                }
                entry.1 += 1;
            }
        }
    }
    Ok(seen
        .into_iter()
        .map(|(name, (types, count))| SqlTableColumn {
            primary_key: name == "_id",
            nullable: count < sample_count || types.contains(&"Null"),
            data_type: types.join(" | "),
            default_value: None,
            extra: format!("{count}/{sample_count} docs"),
            name,
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
pub async fn find_documents(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    collection: &str,
    filter: Value,
    sort: Option<Value>,
    limit: u64,
    skip: u64,
) -> Result<MongoFindResult, String> {
    let started = Instant::now();
    let mut conn = MongoConn::connect(stream, rec, password).await?;
    let db = if rec.database_name.trim().is_empty() {
        "test"
    } else {
        rec.database_name.trim()
    };

    let mut count_cmd = Map::new();
    count_cmd.insert("count".into(), Value::String(collection.into()));
    if filter.is_object() {
        count_cmd.insert("query".into(), filter.clone());
    }
    let total_count = conn
        .run_op_msg(db, Some("count"), count_cmd)
        .await
        .ok()
        .and_then(|v| v.get("n").and_then(Value::as_u64))
        .unwrap_or(0);

    let mut find_cmd = Map::new();
    find_cmd.insert("find".into(), Value::String(collection.into()));
    if filter.is_object() {
        find_cmd.insert("filter".into(), filter);
    }
    if let Some(s) = sort.filter(|v| v.as_object().is_some_and(|m| !m.is_empty())) {
        find_cmd.insert("sort".into(), s);
    }
    find_cmd.insert(
        "limit".into(),
        Value::Number((limit.clamp(1, 200) as i64).into()),
    );
    find_cmd.insert("skip".into(), Value::Number((skip as i64).into()));

    let res = conn.run_op_msg(db, Some("find"), find_cmd).await?;
    let documents = res
        .pointer("/cursor/firstBatch")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    Ok(MongoFindResult {
        collection: collection.into(),
        total_count: total_count.max(documents.len() as u64),
        documents,
        limit,
        skip,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

pub(crate) fn validate_mongo_write_result(
    op: &str,
    output: &Value,
    expect_affected: bool,
) -> Result<u64, String> {
    if let Some(errs) = output.get("writeErrors").and_then(Value::as_array) {
        if !errs.is_empty() {
            let details: Vec<String> = errs
                .iter()
                .take(3)
                .map(|e| {
                    let msg = e
                        .get("errmsg")
                        .and_then(Value::as_str)
                        .unwrap_or("写入被拒绝");
                    match e.get("code").and_then(Value::as_i64) {
                        Some(code) => format!("[{code}] {msg}"),
                        None => msg.to_string(),
                    }
                })
                .collect();
            return Err(format!("MongoDB {op} 写入失败：{}", details.join("；")));
        }
    }
    if let Some(wc) = output.get("writeConcernError").and_then(Value::as_object) {
        let msg = wc
            .get("errmsg")
            .and_then(Value::as_str)
            .unwrap_or("writeConcern 未满足");
        let code = wc.get("code").and_then(Value::as_i64);
        return Err(match code {
            Some(c) => format!("MongoDB {op} 写关注错误 [{c}]：{msg}"),
            None => format!("MongoDB {op} 写关注错误：{msg}"),
        });
    }
    let affected = output.get("n").and_then(Value::as_u64).ok_or_else(|| {
        format!("MongoDB {op} 返回结果缺少影响行数 n，无法确认是否写入成功。")
    })?;
    if expect_affected && affected == 0 {
        return Err(format!(
            "MongoDB {op} 未影响任何文档（n=0），请确认目标文档是否存在或筛选条件是否匹配。"
        ));
    }
    Ok(affected)
}

pub async fn insert_document(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    collection: &str,
    document: Value,
) -> Result<MongoCommandResult, String> {
    let started = Instant::now();
    if !document.is_object() {
        return Err("插入的 MongoDB 文档必须是 JSON 对象。".into());
    }
    let mut conn = MongoConn::connect(stream, rec, password).await?;
    let db = if rec.database_name.trim().is_empty() {
        "test"
    } else {
        rec.database_name.trim()
    };
    let mut cmd = Map::new();
    cmd.insert("insert".into(), Value::String(collection.into()));
    cmd.insert("documents".into(), Value::Array(vec![document]));
    let output = conn.run_op_msg(db, Some("insert"), cmd).await?;
    validate_mongo_write_result("insert", &output, true)?;
    Ok(MongoCommandResult {
        output,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn update_document(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    collection: &str,
    filter: Value,
    update: Value,
) -> Result<MongoCommandResult, String> {
    let started = Instant::now();
    if !filter.is_object() || !update.is_object() {
        return Err("filter 与 update 必须是 JSON 对象。".into());
    }
    let mut conn = MongoConn::connect(stream, rec, password).await?;
    let db = if rec.database_name.trim().is_empty() {
        "test"
    } else {
        rec.database_name.trim()
    };
    let mut cmd = Map::new();
    cmd.insert("update".into(), Value::String(collection.into()));
    cmd.insert(
        "updates".into(),
        json!([{ "q": filter, "u": update, "multi": false }]),
    );
    let output = conn.run_op_msg(db, Some("update"), cmd).await?;
    validate_mongo_write_result("update", &output, true)?;
    Ok(MongoCommandResult {
        output,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn delete_document(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    collection: &str,
    filter: Value,
) -> Result<MongoCommandResult, String> {
    let started = Instant::now();
    if !filter.is_object() || filter.as_object().is_some_and(Map::is_empty) {
        return Err("删除文档必须提供非空 filter 条件（例如 {\"_id\": ...}）。".into());
    }
    let mut conn = MongoConn::connect(stream, rec, password).await?;
    let db = if rec.database_name.trim().is_empty() {
        "test"
    } else {
        rec.database_name.trim()
    };
    let mut cmd = Map::new();
    cmd.insert("delete".into(), Value::String(collection.into()));
    cmd.insert("deletes".into(), json!([{ "q": filter, "limit": 1 }]));
    let output = conn.run_op_msg(db, Some("delete"), cmd).await?;
    validate_mongo_write_result("delete", &output, true)?;
    Ok(MongoCommandResult {
        output,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn run_command(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    command_json: Value,
) -> Result<MongoCommandResult, String> {
    let started = Instant::now();
    let map = command_json
        .as_object()
        .cloned()
        .ok_or_else(|| "MongoDB 命令必须是 JSON 对象。".to_string())?;
    let mut conn = MongoConn::connect(stream, rec, password).await?;
    let db = if rec.database_name.trim().is_empty() {
        "admin"
    } else {
        rec.database_name.trim()
    };
    let output = conn.run_op_msg(db, None, map).await?;
    Ok(MongoCommandResult {
        output,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
