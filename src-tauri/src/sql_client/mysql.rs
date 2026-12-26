//! Pure-Rust async MySQL 4.1+/8.0 wire-protocol client supporting direct TCP and
//! SSH `direct-tcpip` tunnels, `mysql_native_password` & `caching_sha2_password` auth,
//! and `COM_QUERY` text result sets.

use super::{
    quote_mysql_ident, AsyncSqlStream, SqlQueryResult, SqlTableColumn, SqlTablePage,
    MAX_RESULT_ROWS,
};
use crate::store::DbConnectionRecord;
use sha2::{Digest, Sha256};
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CLIENT_LONG_PASSWORD: u32 = 0x0000_0001;
const CLIENT_PROTOCOL_41: u32 = 0x0000_0200;
const CLIENT_SSL: u32 = 0x0000_0800;
const CLIENT_SECURE_CONNECTION: u32 = 0x0000_8000;
const CLIENT_CONNECT_WITH_DB: u32 = 0x0000_0008;
const CLIENT_PLUGIN_AUTH: u32 = 0x0008_0000;
const CLIENT_DEPRECATE_EOF: u32 = 0x0100_0000;

/// FIPS 180-4 SHA-1 (used solely for MySQL `mysql_native_password` handshake scramble).
fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let (mut h0, mut h1, mut h2, mut h3, mut h4) = (
        0x67452301u32,
        0xEFCDAB89u32,
        0x98BADCFEu32,
        0x10325476u32,
        0xC3D2E1F0u32,
    );
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }
    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

fn mysql_native_scramble(password: &str, salt: &[u8]) -> Vec<u8> {
    if password.is_empty() {
        return Vec::new();
    }
    let s1 = sha1_digest(password.as_bytes());
    let s2 = sha1_digest(&s1);
    let mut combined = Vec::with_capacity(salt.len() + 20);
    combined.extend_from_slice(salt);
    combined.extend_from_slice(&s2);
    let s3 = sha1_digest(&combined);
    s1.iter().zip(s3.iter()).map(|(a, b)| a ^ b).collect()
}

fn caching_sha2_scramble(password: &str, salt: &[u8]) -> Vec<u8> {
    if password.is_empty() {
        return Vec::new();
    }
    let s1 = Sha256::digest(password.as_bytes());
    let s2 = Sha256::digest(s1);
    let mut hasher = Sha256::new();
    hasher.update(s2);
    hasher.update(salt);
    let s3 = hasher.finalize();
    s1.iter().zip(s3.iter()).map(|(a, b)| a ^ b).collect()
}

async fn read_packet(stream: &mut Box<dyn AsyncSqlStream>) -> Result<(u8, Vec<u8>), String> {
    let mut hdr = [0u8; 4];
    stream
        .read_exact(&mut hdr)
        .await
        .map_err(|e| format!("读取 MySQL 报文头失败：{e}"))?;
    let len = (hdr[0] as usize) | ((hdr[1] as usize) << 8) | ((hdr[2] as usize) << 16);
    let seq = hdr[3];
    if len > 16 * 1024 * 1024 {
        return Err("MySQL 报文长度超出上限。".into());
    }
    let mut payload = vec![0u8; len];
    stream
        .read_exact(&mut payload)
        .await
        .map_err(|e| format!("读取 MySQL 载荷失败：{e}"))?;
    Ok((seq, payload))
}

async fn write_packet(stream: &mut Box<dyn AsyncSqlStream>, seq: u8, payload: &[u8]) -> Result<(), String> {
    let len = payload.len();
    let mut buf = Vec::with_capacity(4 + len);
    buf.push((len & 0xff) as u8);
    buf.push(((len >> 8) & 0xff) as u8);
    buf.push(((len >> 16) & 0xff) as u8);
    buf.push(seq);
    buf.extend_from_slice(payload);
    stream
        .write_all(&buf)
        .await
        .map_err(|e| format!("发送 MySQL 报文失败：{e}"))
}

fn parse_lenenc_int(data: &[u8], pos: &mut usize) -> Option<u64> {
    if *pos >= data.len() {
        return None;
    }
    let first = data[*pos];
    *pos += 1;
    match first {
        0..=0xfa => Some(first as u64),
        0xfb => None, // NULL
        0xfc if *pos + 2 <= data.len() => {
            let v = u16::from_le_bytes([data[*pos], data[*pos + 1]]) as u64;
            *pos += 2;
            Some(v)
        }
        0xfd if *pos + 3 <= data.len() => {
            let v = (data[*pos] as u64) | ((data[*pos + 1] as u64) << 8) | ((data[*pos + 2] as u64) << 16);
            *pos += 3;
            Some(v)
        }
        0xfe if *pos + 8 <= data.len() => {
            let mut b = [0u8; 8];
            b.copy_from_slice(&data[*pos..*pos + 8]);
            *pos += 8;
            Some(u64::from_le_bytes(b))
        }
        _ => None,
    }
}

fn parse_lenenc_str(data: &[u8], pos: &mut usize) -> Option<String> {
    let len = parse_lenenc_int(data, pos)? as usize;
    let end = (*pos + len).min(data.len());
    let s = String::from_utf8_lossy(&data[*pos..end]).to_string();
    *pos = end;
    Some(s)
}

fn parse_err_packet(payload: &[u8]) -> String {
    if payload.len() < 3 {
        return "MySQL 返回未知错误".into();
    }
    let code = u16::from_le_bytes([payload[1], payload[2]]);
    let msg_start = if payload.len() >= 9 && payload[3] == b'#' {
        9
    } else {
        3
    };
    let msg = String::from_utf8_lossy(&payload[msg_start..]).to_string();
    format!("MySQL 错误 {code}: {msg}")
}

struct HandshakeInfo {
    server_version: String,
    deprecate_eof: bool,
}

async fn handshake(
    mut stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<(Box<dyn AsyncSqlStream>, HandshakeInfo), String> {
    let (mut seq, pkt) = read_packet(&mut stream).await?;
    if pkt.is_empty() || pkt[0] == 0xff {
        return Err(parse_err_packet(&pkt));
    }
    let mut i = 1usize; // protocol_version == 10
    let ver_start = i;
    while i < pkt.len() && pkt[i] != 0 {
        i += 1;
    }
    let server_version = String::from_utf8_lossy(&pkt[ver_start..i]).to_string();
    i += 1; // NUL
    i = (i + 4).min(pkt.len()); // connection_id

    let mut salt = Vec::with_capacity(20);
    if i + 8 <= pkt.len() {
        salt.extend_from_slice(&pkt[i..i + 8]);
        i += 8;
    }
    i = (i + 1).min(pkt.len()); // filler

    let cap_low = if i + 2 <= pkt.len() {
        let v = u16::from_le_bytes([pkt[i], pkt[i + 1]]) as u32;
        i += 2;
        v
    } else {
        0
    };
    let mut cap_high = 0u32;
    let mut auth_plugin = "mysql_native_password".to_string();
    if i + 3 <= pkt.len() {
        i += 3; // charset (1) + status (2)
        if i + 2 <= pkt.len() {
            cap_high = (u16::from_le_bytes([pkt[i], pkt[i + 1]]) as u32) << 16;
            i += 2;
        }
        let auth_len = if i < pkt.len() {
            let v = pkt[i] as usize;
            i += 1;
            v
        } else {
            0
        };
        i = (i + 10).min(pkt.len()); // reserved
        let part2_len = auth_len.saturating_sub(8).max(13);
        let end2 = (i + part2_len).min(pkt.len());
        let p2 = &pkt[i..end2];
        let trimmed_p2 = p2.strip_suffix(&[0]).unwrap_or(p2);
        salt.extend_from_slice(trimmed_p2);
        i = end2;
        if i < pkt.len() {
            let pname = pkt[i..].split(|&b| b == 0).next().unwrap_or(&[]);
            if !pname.is_empty() {
                auth_plugin = String::from_utf8_lossy(pname).to_string();
            }
        }
    }

    let server_caps = cap_low | cap_high;
    let deprecate_eof = (server_caps & CLIENT_DEPRECATE_EOF) != 0;
    let mut client_caps = CLIENT_LONG_PASSWORD
        | CLIENT_PROTOCOL_41
        | CLIENT_SECURE_CONNECTION
        | CLIENT_PLUGIN_AUTH;
    if deprecate_eof {
        client_caps |= CLIENT_DEPRECATE_EOF;
    }
    let has_db = !rec.database_name.trim().is_empty();
    if has_db {
        client_caps |= CLIENT_CONNECT_WITH_DB;
    }

    // Negotiate MySQL TLS/SSL upgrade when ssl_mode is "prefer" or "require"
    let ssl_mode = rec.ssl_mode.trim().to_ascii_lowercase();
    let mut tls_active = false;
    if ssl_mode != "disable" {
        if (server_caps & CLIENT_SSL) != 0 {
            client_caps |= CLIENT_SSL;
            let mut ssl_req = Vec::with_capacity(32);
            ssl_req.extend_from_slice(&client_caps.to_le_bytes());
            ssl_req.extend_from_slice(&(16u32 * 1024 * 1024).to_le_bytes());
            ssl_req.push(45); // utf8mb4_general_ci
            ssl_req.extend_from_slice(&[0u8; 23]);
            seq = seq.wrapping_add(1);
            write_packet(&mut stream, seq, &ssl_req).await?;
            stream = super::tls::upgrade_stream(stream, &rec.host).await?;
            tls_active = true;
        } else if ssl_mode == "require" {
            return Err("MySQL 服务器未启用 TLS/SSL，已按 Require 模式拒绝明文连接。".into());
        }
    }

    let auth_resp = if auth_plugin == "caching_sha2_password" {
        caching_sha2_scramble(password, &salt)
    } else {
        mysql_native_scramble(password, &salt)
    };

    let user = if rec.username.is_empty() {
        "root"
    } else {
        rec.username.as_str()
    };

    let mut resp = Vec::new();
    resp.extend_from_slice(&client_caps.to_le_bytes());
    resp.extend_from_slice(&(16u32 * 1024 * 1024).to_le_bytes()); // max packet
    resp.push(45); // utf8mb4_general_ci
    resp.extend_from_slice(&[0u8; 23]);
    resp.extend_from_slice(user.as_bytes());
    resp.push(0);
    resp.push(auth_resp.len() as u8);
    resp.extend_from_slice(&auth_resp);
    if has_db {
        resp.extend_from_slice(rec.database_name.trim().as_bytes());
        resp.push(0);
    }
    resp.extend_from_slice(auth_plugin.as_bytes());
    resp.push(0);
    seq = seq.wrapping_add(1);
    write_packet(&mut stream, seq, &resp).await?;

    loop {
        let (rseq, rpkt) = read_packet(&mut stream).await?;
        if rpkt.is_empty() {
            return Err("MySQL 认证响应为空。".into());
        }
        match rpkt[0] {
            0x00 => {
                return Ok((
                    stream,
                    HandshakeInfo {
                        server_version,
                        deprecate_eof,
                    },
                ))
            }
            0xff => return Err(parse_err_packet(&rpkt)),
            0xfe => {
                // AuthSwitchRequest
                let mut parts = rpkt[1..].splitn(2, |&b| b == 0);
                let plugin = String::from_utf8_lossy(parts.next().unwrap_or(&[])).to_string();
                let new_salt = parts.next().unwrap_or(&[]);
                let new_salt = new_salt.strip_suffix(&[0]).unwrap_or(new_salt);
                let switched = if plugin == "caching_sha2_password" {
                    caching_sha2_scramble(password, new_salt)
                } else {
                    mysql_native_scramble(password, new_salt)
                };
                write_packet(&mut stream, rseq.wrapping_add(1), &switched).await?;
            }
            0x01 => {
                // caching_sha2_password AuthMoreData
                if rpkt.get(1) == Some(&0x03) {
                    // Fast auth success, wait for OK packet
                    continue;
                }
                if rpkt.get(1) == Some(&0x04) {
                    let secure_channel = tls_active
                        || rec.ssh_host_id.is_some()
                        || super::tls::is_loopback_host(&rec.host);
                    if !secure_channel {
                        return Err(
                            "MySQL 8.0 caching_sha2_password 完整认证需要加密链路，请将 TLS 模式设为 Prefer/Require 或通过 SSH 隧道连接。"
                                .into(),
                        );
                    }
                    let mut p = password.as_bytes().to_vec();
                    p.push(0);
                    write_packet(&mut stream, rseq.wrapping_add(1), &p).await?;
                }
            }
            _ => return Err("MySQL 认证协商返回未知状态包。".into()),
        }
    }
}

async fn run_query(
    stream: &mut Box<dyn AsyncSqlStream>,
    deprecate_eof: bool,
    sql: &str,
) -> Result<SqlQueryResult, String> {
    let started = Instant::now();
    let mut cmd = Vec::with_capacity(1 + sql.len());
    cmd.push(0x03); // COM_QUERY
    cmd.extend_from_slice(sql.as_bytes());
    write_packet(stream, 0, &cmd).await?;

    let (_, first) = read_packet(stream).await?;
    if first.is_empty() {
        return Err("MySQL 返回空响应。".into());
    }
    if first[0] == 0xff {
        return Err(parse_err_packet(&first));
    }
    if first[0] == 0x00 {
        let mut pos = 1;
        let affected = parse_lenenc_int(&first, &mut pos).unwrap_or(0);
        return Ok(SqlQueryResult {
            columns: Vec::new(),
            rows: Vec::new(),
            affected_rows: affected,
            elapsed_ms: started.elapsed().as_millis() as u64,
            truncated: false,
            message: format!("影响 {affected} 行"),
            timing: None,
        });
    }

    let mut pos = 0;
    let col_count = parse_lenenc_int(&first, &mut pos).unwrap_or(0) as usize;
    let mut columns = Vec::with_capacity(col_count);
    for _ in 0..col_count {
        let (_, col_pkt) = read_packet(stream).await?;
        let mut cpos = 0;
        let _catalog = parse_lenenc_str(&col_pkt, &mut cpos);
        let _schema = parse_lenenc_str(&col_pkt, &mut cpos);
        let _table = parse_lenenc_str(&col_pkt, &mut cpos);
        let _org_table = parse_lenenc_str(&col_pkt, &mut cpos);
        let name = parse_lenenc_str(&col_pkt, &mut cpos).unwrap_or_else(|| "col".into());
        columns.push(name);
    }
    if !deprecate_eof {
        let _ = read_packet(stream).await?; // EOF after column defs
    }

    let mut rows = Vec::new();
    let mut truncated = false;
    loop {
        let (_, rpkt) = read_packet(stream).await?;
        if rpkt.is_empty() {
            break;
        }
        if rpkt[0] == 0xff {
            return Err(parse_err_packet(&rpkt));
        }
        if rpkt[0] == 0xfe && rpkt.len() < 9 {
            break; // EOF / OK terminator
        }
        if rows.len() >= MAX_RESULT_ROWS {
            truncated = true;
            continue;
        }
        let mut rpos = 0;
        let mut vals = Vec::with_capacity(col_count);
        for _ in 0..col_count {
            if rpos < rpkt.len() && rpkt[rpos] == 0xfb {
                rpos += 1;
                vals.push(None);
            } else {
                vals.push(parse_lenenc_str(&rpkt, &mut rpos));
            }
        }
        rows.push(vals);
    }

    let count = rows.len() as u64;
    Ok(SqlQueryResult {
        columns,
        rows,
        affected_rows: count,
        elapsed_ms: started.elapsed().as_millis() as u64,
        truncated,
        message: format!("返回 {count} 行"),
        timing: None,
    })
}

async fn quit(stream: &mut Box<dyn AsyncSqlStream>) {
    let _ = write_packet(stream, 0, &[0x01]).await;
}

async fn fetch_table_columns(
    stream: &mut Box<dyn AsyncSqlStream>,
    deprecate_eof: bool,
    qtable: &str,
) -> Result<Vec<SqlTableColumn>, String> {
    let res = run_query(stream, deprecate_eof, &format!("DESCRIBE {qtable}")).await?;
    Ok(res
        .rows
        .into_iter()
        .map(|r| SqlTableColumn {
            name: r.first().and_then(|v| v.clone()).unwrap_or_default(),
            data_type: r.get(1).and_then(|v| v.clone()).unwrap_or_default(),
            nullable: r.get(2).and_then(|v| v.as_deref()).unwrap_or("YES") != "NO",
            primary_key: r.get(3).and_then(|v| v.as_deref()) == Some("PRI"),
            default_value: r.get(4).and_then(|v| v.clone()),
            extra: r.get(5).and_then(|v| v.clone()).unwrap_or_default(),
        })
        .collect())
}

pub async fn test_connection(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<String, String> {
    let (mut stream, info) = handshake(stream, rec, password).await?;
    quit(&mut stream).await;
    Ok(format!("MySQL {}", info.server_version))
}

pub async fn list_databases(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
) -> Result<Vec<String>, String> {
    let (mut stream, info) = handshake(stream, rec, password).await?;
    let res = run_query(&mut stream, info.deprecate_eof, "SHOW DATABASES").await?;
    quit(&mut stream).await;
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
    let (mut stream, info) = handshake(stream, rec, password).await?;
    let res = run_query(&mut stream, info.deprecate_eof, "SHOW TABLES").await?;
    quit(&mut stream).await;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|r| r.into_iter().next().flatten())
        .collect())
}

pub async fn describe_table(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    table: &str,
) -> Result<Vec<SqlTableColumn>, String> {
    let (mut stream, info) = handshake(stream, rec, password).await?;
    let qtable = quote_mysql_ident(table)?;
    let cols = fetch_table_columns(&mut stream, info.deprecate_eof, &qtable).await?;
    quit(&mut stream).await;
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
    let (mut stream, info) = handshake(stream, rec, password).await?;
    let qtable = quote_mysql_ident(table)?;
    let columns = fetch_table_columns(&mut stream, info.deprecate_eof, &qtable).await?;

    let cnt_res = run_query(&mut stream, info.deprecate_eof, &format!("SELECT COUNT(*) FROM {qtable}")).await?;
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
            quote_mysql_ident(col)?,
            if order_desc { "DESC" } else { "ASC" }
        ),
        None => String::new(),
    };
    let data_res = run_query(
        &mut stream,
        info.deprecate_eof,
        &format!("SELECT * FROM {qtable}{order_clause} LIMIT {limit} OFFSET {offset}"),
    )
    .await?;
    quit(&mut stream).await;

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

/// Reusable authenticated MySQL wire-protocol session for connection pooling and interactive transactions.
pub struct MysqlSession {
    stream: Box<dyn AsyncSqlStream>,
    deprecate_eof: bool,
    pub server_version: String,
    pub in_transaction: bool,
}

impl MysqlSession {
    pub async fn connect(
        stream: Box<dyn AsyncSqlStream>,
        rec: &DbConnectionRecord,
        password: &str,
    ) -> Result<Self, String> {
        let (stream, info) = handshake(stream, rec, password).await?;
        Ok(Self {
            stream,
            deprecate_eof: info.deprecate_eof,
            server_version: info.server_version,
            in_transaction: false,
        })
    }

    /// Lightweight `COM_PING` (`0x0e`) liveness probe before returning a pooled connection.
    pub async fn ping(&mut self) -> Result<(), String> {
        write_packet(&mut self.stream, 0, &[0x0e]).await?;
        let (_, pkt) = read_packet(&mut self.stream).await?;
        if pkt.first() == Some(&0x00) {
            Ok(())
        } else {
            Err(parse_err_packet(&pkt))
        }
    }

    pub async fn query(&mut self, sql: &str) -> Result<SqlQueryResult, String> {
        run_query(&mut self.stream, self.deprecate_eof, sql).await
    }

    pub async fn close(mut self) {
        quit(&mut self.stream).await;
    }
}

pub async fn execute_query(
    stream: Box<dyn AsyncSqlStream>,
    rec: &DbConnectionRecord,
    password: &str,
    sql: &str,
) -> Result<SqlQueryResult, String> {
    let (mut stream, info) = handshake(stream, rec, password).await?;
    let res = run_query(&mut stream, info.deprecate_eof, sql).await?;
    quit(&mut stream).await;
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
    let (mut stream, info) = handshake(stream, rec, password).await?;
    if transactional {
        if let Err(err) = run_query(&mut stream, info.deprecate_eof, "START TRANSACTION").await {
            quit(&mut stream).await;
            return Err(format!("开启 MySQL 事务失败：{err}"));
        }
    }

    let mut results = Vec::with_capacity(statements.len());
    let mut total_affected = 0u64;
    for (idx, stmt_sql) in statements.iter().enumerate() {
        match run_query(&mut stream, info.deprecate_eof, stmt_sql).await {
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
                    let _ = run_query(&mut stream, info.deprecate_eof, "ROLLBACK").await;
                    quit(&mut stream).await;
                    return Err(format!(
                        "第 {} 条 MySQL 语句执行失败（事务已自动回滚）：{err}",
                        idx + 1
                    ));
                }
                quit(&mut stream).await;
                return Err(format!("第 {} 条 MySQL 语句执行失败：{err}", idx + 1));
            }
        }
    }

    if transactional {
        if let Err(err) = run_query(&mut stream, info.deprecate_eof, "COMMIT").await {
            let _ = run_query(&mut stream, info.deprecate_eof, "ROLLBACK").await;
            quit(&mut stream).await;
            return Err(format!("提交 MySQL 事务失败（已回滚）：{err}"));
        }
    }
    quit(&mut stream).await;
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
