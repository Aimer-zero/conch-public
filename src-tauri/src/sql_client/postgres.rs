//! Pure-Rust async PostgreSQL v3 wire-protocol client supporting direct TCP and
//! SSH `direct-tcpip` tunnels, Cleartext / MD5 / SCRAM-SHA-256 auth, and Simple Query.

use super::{
    quote_pg_ident, quote_pg_table_ref, quote_sql_literal, split_pg_schema_table, AsyncSqlStream,
    SqlQueryResult, SqlTableColumn, SqlTablePage, MAX_RESULT_ROWS,
};
use crate::store::DbConnectionRecord;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use ring::{hmac, pbkdf2};
use sha2::{Digest, Sha256};
use std::{num::NonZeroU32, time::Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// RFC 1321 MD5 (used solely for PostgreSQL legacy `AuthenticationMD5Password` challenge).
fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    let mut out = String::with_capacity(32);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn pg_md5_password(user: &str, password: &str, salt: &[u8; 4]) -> String {
    let mut first_in = Vec::with_capacity(password.len() + user.len());
    first_in.extend_from_slice(password.as_bytes());
    first_in.extend_from_slice(user.as_bytes());
    let first = md5_hex(&first_in);
    let mut second_in = Vec::with_capacity(36);
    second_in.extend_from_slice(first.as_bytes());
    second_in.extend_from_slice(salt);
    format!("md5{}", md5_hex(&second_in))
}

fn parse_pg_error(payload: &[u8]) -> String {
    let mut msg = String::new();
    let mut detail = String::new();
    let mut i = 0;
    while i < payload.len() && payload[i] != 0 {
        let field = payload[i];
        i += 1;
        let start = i;
        while i < payload.len() && payload[i] != 0 {
            i += 1;
        }
        let val = String::from_utf8_lossy(&payload[start..i]).to_string();
        i += 1;
        match field {
            b'M' => msg = val,
            b'D' => detail = val,
            _ => {}
        }
    }
    if detail.is_empty() {
        if msg.is_empty() {
            "PostgreSQL 返回错误".into()
        } else {
            msg
        }
    } else {
        format!("{msg} ({detail})")
    }
}

async fn read_msg(stream: &mut Box<dyn AsyncSqlStream>) -> Result<(u8, Vec<u8>), String> {
    let mut hdr = [0u8; 5];
    stream
        .read_exact(&mut hdr)
        .await
        .map_err(|e| format!("读取 PostgreSQL 报文失败：{e}"))?;
    let tag = hdr[0];
    let len = u32::from_be_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
    if !(4..=32 * 1024 * 1024).contains(&len) {
        return Err("PostgreSQL 报文长度异常。".into());
    }
    let mut payload = vec![0u8; len - 4];
    stream
        .read_exact(&mut payload)
        .await
        .map_err(|e| format!("读取 PostgreSQL 载荷失败：{e}"))?;
    Ok((tag, payload))
}

async fn send_msg(stream: &mut Box<dyn AsyncSqlStream>, tag: u8, payload: &[u8]) -> Result<(), String> {
    let mut buf = Vec::with_capacity(5 + payload.len());
    buf.push(tag);
    buf.extend_from_slice(&((payload.len() + 4) as u32).to_be_bytes());
    buf.extend_from_slice(payload);
    stream
        .write_all(&buf)
        .await
        .map_err(|e| format!("发送 PostgreSQL 报文失败：{e}"))
}

async fn negotiate_tls(
    mut stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
) -> Result<Box<dyn AsyncSqlStream>, String> {
    let mode = rec.ssl_mode.trim().to_ascii_lowercase();
    if mode == "disable" {
        return Ok(stream);
    }
    // PostgreSQL SSLRequest: Int32(8), Int32(80877103)
    const SSL_REQUEST: [u8; 8] = [0x00, 0x00, 0x00, 0x08, 0x04, 0xd2, 0x16, 0x2f];
    stream
        .write_all(&SSL_REQUEST)
        .await
        .map_err(|e| format!("发送 PostgreSQL SSLRequest 失败：{e}"))?;
    let mut reply = [0u8; 1];
    stream
        .read_exact(&mut reply)
        .await
        .map_err(|e| format!("读取 PostgreSQL SSL 协商响应失败：{e}"))?;
    match reply[0] {
        b'S' => super::tls::upgrade_stream(stream, &rec.host).await,
        b'N' => {
            if mode == "require" {
                Err("PostgreSQL 服务器未启用 TLS/SSL，已按 Require 模式拒绝明文连接。".into())
            } else {
                Ok(stream)
            }
        }
        other => Err(format!(
            "PostgreSQL SSL 协商返回意外字节：0x{other:02x}"
        )),
    }
}

async fn handshake(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<Box<dyn AsyncSqlStream>, String> {
    let mut stream = negotiate_tls(stream, rec).await?;
    let user = if rec.username.is_empty() {
        "postgres"
    } else {
        rec.username.as_str()
    };
    let db = if rec.database_name.is_empty() {
        user
    } else {
        rec.database_name.as_str()
    };

    // StartupMessage (v3.0)
    let mut body = Vec::new();
    body.extend_from_slice(&196608u32.to_be_bytes());
    for (k, v) in [("user", user), ("database", db), ("client_encoding", "UTF8")] {
        body.extend_from_slice(k.as_bytes());
        body.push(0);
        body.extend_from_slice(v.as_bytes());
        body.push(0);
    }
    body.push(0);
    let mut pkt = Vec::with_capacity(4 + body.len());
    pkt.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
    pkt.extend_from_slice(&body);
    stream
        .write_all(&pkt)
        .await
        .map_err(|e| format!("发送 PostgreSQL 启动包失败：{e}"))?;

    let mut scram_client_nonce = String::new();
    let mut scram_client_first_bare = String::new();
    let mut expected_server_sig: Option<String> = None;

    loop {
        let (tag, payload) = read_msg(&mut stream).await?;
        match tag {
            b'R' => {
                if payload.len() < 4 {
                    return Err("PostgreSQL 认证包格式异常。".into());
                }
                let code = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
                match code {
                    0 => {} // AuthenticationOk
                    3 => {
                        let mut p = password.as_bytes().to_vec();
                        p.push(0);
                        send_msg(&mut stream, b'p', &p).await?;
                    }
                    5 => {
                        if payload.len() < 8 {
                            return Err("PostgreSQL MD5 盐长度异常。".into());
                        }
                        let salt = [payload[4], payload[5], payload[6], payload[7]];
                        let hash = pg_md5_password(user, password, &salt);
                        let mut p = hash.into_bytes();
                        p.push(0);
                        send_msg(&mut stream, b'p', &p).await?;
                    }
                    10 => {
                        // SASL -> SCRAM-SHA-256
                        let mut rnd = [0u8; 18];
                        let _ = getrandom::fill(&mut rnd);
                        scram_client_nonce = B64.encode(rnd);
                        scram_client_first_bare = format!("n=,r={scram_client_nonce}");
                        let client_first = format!("n,,{scram_client_first_bare}");
                        let mut p = Vec::new();
                        p.extend_from_slice(b"SCRAM-SHA-256\0");
                        p.extend_from_slice(&(client_first.len() as u32).to_be_bytes());
                        p.extend_from_slice(client_first.as_bytes());
                        send_msg(&mut stream, b'p', &p).await?;
                    }
                    11 => {
                        // AuthenticationSASLContinue
                        let server_first = String::from_utf8_lossy(&payload[4..]).to_string();
                        let mut srv_nonce = "";
                        let mut salt_b64 = "";
                        let mut iterations = 4096u32;
                        for part in server_first.split(',') {
                            if let Some(v) = part.strip_prefix("r=") {
                                srv_nonce = v;
                            } else if let Some(v) = part.strip_prefix("s=") {
                                salt_b64 = v;
                            } else if let Some(v) = part.strip_prefix("i=") {
                                iterations = v.parse().unwrap_or(4096);
                            }
                        }
                        if !srv_nonce.starts_with(&scram_client_nonce) {
                            return Err("PostgreSQL SCRAM 服务端 nonce 校验失败。".into());
                        }
                        let salt = B64
                            .decode(salt_b64)
                            .map_err(|_| "PostgreSQL SCRAM 盐解码失败。".to_string())?;
                        let mut salted = [0u8; 32];
                        pbkdf2::derive(
                            pbkdf2::PBKDF2_HMAC_SHA256,
                            NonZeroU32::new(iterations.max(1)).unwrap(),
                            &salt,
                            password.as_bytes(),
                            &mut salted,
                        );
                        let key = hmac::Key::new(hmac::HMAC_SHA256, &salted);
                        let client_key = hmac::sign(&key, b"Client Key");
                        let server_key = hmac::sign(&key, b"Server Key");
                        let stored_key = Sha256::digest(client_key.as_ref());
                        let final_wo_proof = format!("c=biws,r={srv_nonce}");
                        let auth_msg = format!(
                            "{scram_client_first_bare},{server_first},{final_wo_proof}"
                        );
                        let sig_key = hmac::Key::new(hmac::HMAC_SHA256, stored_key.as_ref());
                        let client_sig = hmac::sign(&sig_key, auth_msg.as_bytes());
                        let srv_sig_key = hmac::Key::new(hmac::HMAC_SHA256, server_key.as_ref());
                        let srv_sig = hmac::sign(&srv_sig_key, auth_msg.as_bytes());
                        expected_server_sig = Some(B64.encode(srv_sig.as_ref()));
                        let proof: Vec<u8> = client_key
                            .as_ref()
                            .iter()
                            .zip(client_sig.as_ref().iter())
                            .map(|(a, b)| a ^ b)
                            .collect();
                        let client_final = format!("{final_wo_proof},p={}", B64.encode(proof));
                        send_msg(&mut stream, b'p', client_final.as_bytes()).await?;
                    }
                    12 => {
                        // RFC 5802 AuthenticationSASLFinal server signature verification
                        if let Some(expected) = expected_server_sig.as_deref() {
                            let server_final = String::from_utf8_lossy(&payload[4..]);
                            let got = server_final
                                .split(',')
                                .find_map(|p| p.strip_prefix("v="));
                            if got != Some(expected) {
                                return Err("PostgreSQL SCRAM 服务端签名校验失败。".into());
                            }
                        }
                    }
                    other => {
                        return Err(format!("暂不支持的 PostgreSQL 认证方式代码：{other}"));
                    }
                }
            }
            b'Z' => return Ok(stream), // ReadyForQuery
            b'E' => return Err(parse_pg_error(&payload)),
            b'S' | b'K' | b'N' => {} // ParameterStatus / BackendKeyData / NoticeResponse
            _ => {}
        }
    }
}

async fn run_simple_query(
    stream: &mut Box<dyn AsyncSqlStream>,
    sql: &str,
) -> Result<SqlQueryResult, String> {
    let started = Instant::now();
    let mut payload = sql.as_bytes().to_vec();
    payload.push(0);
    send_msg(stream, b'Q', &payload).await?;

    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut truncated = false;
    let mut affected_rows = 0u64;
    let mut message = String::new();
    let mut last_err: Option<String> = None;

    loop {
        let (tag, data) = read_msg(stream).await?;
        match tag {
            b'T' => {
                // RowDescription: reset rows for multi-statement scripts so the latest result set stays aligned
                columns.clear();
                rows.clear();
                truncated = false;
                if data.len() >= 2 {
                    let count = u16::from_be_bytes([data[0], data[1]]) as usize;
                    let mut i = 2;
                    for _ in 0..count {
                        let start = i;
                        while i < data.len() && data[i] != 0 {
                            i += 1;
                        }
                        columns.push(String::from_utf8_lossy(&data[start..i]).to_string());
                        i = (i + 1 + 18).min(data.len());
                    }
                }
            }
            b'D' => {
                if rows.len() >= MAX_RESULT_ROWS {
                    truncated = true;
                    continue;
                }
                if data.len() >= 2 {
                    let count = u16::from_be_bytes([data[0], data[1]]) as usize;
                    let mut i = 2;
                    let mut vals = Vec::with_capacity(count);
                    for _ in 0..count {
                        if i + 4 > data.len() {
                            break;
                        }
                        let len = i32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
                        i += 4;
                        if len < 0 {
                            vals.push(None);
                        } else {
                            let end = (i + len as usize).min(data.len());
                            vals.push(Some(String::from_utf8_lossy(&data[i..end]).to_string()));
                            i = end;
                        }
                    }
                    rows.push(vals);
                }
            }
            b'C' => {
                let tag_str = String::from_utf8_lossy(&data).trim_end_matches('\0').to_string();
                if let Some(last_tok) = tag_str.split_whitespace().last() {
                    if let Ok(n) = last_tok.parse::<u64>() {
                        affected_rows = n;
                    }
                }
                message = tag_str;
            }
            b'E' => {
                last_err = Some(parse_pg_error(&data));
            }
            b'Z' => break,
            _ => {}
        }
    }

    if let Some(err) = last_err {
        return Err(err);
    }
    if affected_rows == 0 && !rows.is_empty() {
        affected_rows = rows.len() as u64;
    }
    if message.is_empty() {
        message = format!("返回 {} 行", rows.len());
    }
    Ok(SqlQueryResult {
        columns,
        rows,
        affected_rows,
        elapsed_ms: started.elapsed().as_millis() as u64,
        truncated,
        message,
        timing: None,
    })
}

async fn terminate(stream: &mut Box<dyn AsyncSqlStream>) {
    let _ = send_msg(stream, b'X', &[]).await;
}

async fn fetch_table_columns(
    stream: &mut Box<dyn AsyncSqlStream>,
    table: &str,
) -> Result<Vec<SqlTableColumn>, String> {
    let (schema_name, table_name) = split_pg_schema_table(table)?;
    let slit = quote_sql_literal(&Some(schema_name.to_string()));
    let tlit = quote_sql_literal(&Some(table_name.to_string()));
    let sql = format!(
        "SELECT c.column_name, c.data_type, c.is_nullable, c.column_default, \
         EXISTS(SELECT 1 FROM information_schema.table_constraints tc \
         JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
         WHERE tc.constraint_type = 'PRIMARY KEY' AND tc.table_schema = {slit} AND tc.table_name = c.table_name AND kcu.column_name = c.column_name) AS is_pk \
         FROM information_schema.columns c WHERE c.table_schema = {slit} AND c.table_name = {tlit} ORDER BY c.ordinal_position"
    );
    let res = run_simple_query(stream, &sql).await?;
    Ok(res
        .rows
        .into_iter()
        .map(|r| SqlTableColumn {
            name: r.first().and_then(|v| v.clone()).unwrap_or_default(),
            data_type: r.get(1).and_then(|v| v.clone()).unwrap_or_default(),
            nullable: r.get(2).and_then(|v| v.as_deref()).unwrap_or("YES") != "NO",
            default_value: r.get(3).and_then(|v| v.clone()),
            primary_key: r.get(4).and_then(|v| v.as_deref()) == Some("t"),
            extra: String::new(),
        })
        .collect())
}

pub async fn test_connection(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<String, String> {
    let mut stream = handshake(stream, rec, password).await?;
    let res = run_simple_query(&mut stream, "SELECT version()").await?;
    terminate(&mut stream).await;
    Ok(res
        .rows
        .first()
        .and_then(|r| r.first())
        .and_then(|c| c.clone())
        .unwrap_or_else(|| "PostgreSQL".into()))
}

pub async fn list_databases(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<Vec<String>, String> {
    let mut stream = handshake(stream, rec, password).await?;
    let res = run_simple_query(
        &mut stream,
        "SELECT datname FROM pg_database WHERE datistemplate = false ORDER BY datname",
    )
    .await?;
    terminate(&mut stream).await;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|mut r| r.pop().flatten())
        .collect())
}

pub async fn list_tables(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<Vec<String>, String> {
    let mut stream = handshake(stream, rec, password).await?;
    let res = run_simple_query(
        &mut stream,
        "SELECT CASE WHEN table_schema = 'public' THEN table_name ELSE table_schema || '.' || table_name END \
         FROM information_schema.tables \
         WHERE table_schema NOT IN ('pg_catalog', 'information_schema') \
           AND table_type IN ('BASE TABLE', 'VIEW') \
         ORDER BY (table_schema <> 'public'), table_schema, table_name",
    )
    .await?;
    terminate(&mut stream).await;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|mut r| r.pop().flatten())
        .collect())
}

pub async fn describe_table(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    table: &str,
) -> Result<Vec<SqlTableColumn>, String> {
    let mut stream = handshake(stream, rec, password).await?;
    let cols = fetch_table_columns(&mut stream, table).await?;
    terminate(&mut stream).await;
    Ok(cols)
}

#[allow(clippy::too_many_arguments)]
pub async fn read_table(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    table: &str,
    limit: u64,
    offset: u64,
    order_by: Option<&str>,
    order_desc: bool,
) -> Result<SqlTablePage, String> {
    let started = Instant::now();
    let mut stream = handshake(stream, rec, password).await?;
    let qtable = quote_pg_table_ref(table)?;
    let columns = fetch_table_columns(&mut stream, table).await?;

    let cnt_res = run_simple_query(&mut stream, &format!("SELECT COUNT(*) FROM {qtable}")).await?;
    let total_rows = cnt_res
        .rows
        .first()
        .and_then(|r| r.first())
        .and_then(|v| v.as_deref())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    let order_clause = match order_by {
        Some(col) => format!(
            " ORDER BY {} {}",
            quote_pg_ident(col)?,
            if order_desc { "DESC" } else { "ASC" }
        ),
        None => String::new(),
    };
    let data_res = run_simple_query(
        &mut stream,
        &format!("SELECT * FROM {qtable}{order_clause} LIMIT {limit} OFFSET {offset}"),
    )
    .await?;
    terminate(&mut stream).await;

    Ok(SqlTablePage {
        table: table.to_string(),
        columns,
        rows: data_res.rows,
        total_rows,
        limit,
        offset,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

/// Reusable authenticated PostgreSQL v3 session for connection pooling and interactive transactions.
pub struct PgSession {
    stream: Box<dyn AsyncSqlStream>,
    pub in_transaction: bool,
}

impl PgSession {
    pub async fn connect(
        stream: Box<dyn AsyncSqlStream>,
        rec: &DbConnectionRecord,
        password: &str,
    ) -> Result<Self, String> {
        let stream = handshake(stream, rec, password).await?;
        Ok(Self {
            stream,
            in_transaction: false,
        })
    }

    /// Lightweight liveness probe before returning a pooled connection.
    pub async fn ping(&mut self) -> Result<(), String> {
        let _ = run_simple_query(&mut self.stream, "SELECT 1").await?;
        Ok(())
    }

    pub async fn query(&mut self, sql: &str) -> Result<SqlQueryResult, String> {
        run_simple_query(&mut self.stream, sql).await
    }

    pub async fn close(mut self) {
        terminate(&mut self.stream).await;
    }
}

pub async fn execute_query(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    sql: &str,
) -> Result<SqlQueryResult, String> {
    let mut stream = handshake(stream, rec, password).await?;
    let res = run_simple_query(&mut stream, sql).await?;
    terminate(&mut stream).await;
    Ok(res)
}

pub async fn execute_batch(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    statements: &[String],
    transactional: bool,
    max_rows: usize,
) -> Result<super::SqlWriteResult, String> {
    if statements.is_empty() {
        return Err("SQL 语句不能为空。".into());
    }
    let started = Instant::now();
    let cap = max_rows.clamp(1, MAX_RESULT_ROWS);
    let mut stream = handshake(stream, rec, password).await?;
    if transactional {
        if let Err(err) = run_simple_query(&mut stream, "BEGIN").await {
            terminate(&mut stream).await;
            return Err(format!("开启 PostgreSQL 事务失败：{err}"));
        }
    }

    let mut results = Vec::with_capacity(statements.len());
    let mut total_affected = 0u64;
    for (idx, stmt_sql) in statements.iter().enumerate() {
        match run_simple_query(&mut stream, stmt_sql).await {
            Ok(mut res) => {
                if res.rows.len() > cap {
                    res.rows.truncate(cap);
                    res.truncated = true;
                }
                total_affected = total_affected.saturating_add(res.affected_rows);
                results.push(super::SqlWriteStatementResult {
                    index: idx,
                    statement_preview: super::statement_preview(stmt_sql),
                    affected_rows: res.affected_rows,
                    columns: res.columns,
                    rows: res.rows,
                    truncated: res.truncated,
                    elapsed_ms: res.elapsed_ms,
                    message: res.message,
                });
            }
            Err(err) => {
                if transactional {
                    let _ = run_simple_query(&mut stream, "ROLLBACK").await;
                    terminate(&mut stream).await;
                    return Err(format!(
                        "第 {} 条 PostgreSQL 语句执行失败（事务已自动回滚）：{err}",
                        idx + 1
                    ));
                }
                terminate(&mut stream).await;
                return Err(format!("第 {} 条 PostgreSQL 语句执行失败：{err}", idx + 1));
            }
        }
    }

    if transactional {
        if let Err(err) = run_simple_query(&mut stream, "COMMIT").await {
            let _ = run_simple_query(&mut stream, "ROLLBACK").await;
            terminate(&mut stream).await;
            return Err(format!("提交 PostgreSQL 事务失败（已回滚）：{err}"));
        }
    }
    terminate(&mut stream).await;
    Ok(super::SqlWriteResult {
        transactional,
        committed: true,
        statement_count: results.len(),
        total_affected_rows: total_affected,
        elapsed_ms: started.elapsed().as_millis() as u64,
        results,
        timing: None,
    })
}
