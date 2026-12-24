//! M4 Pure-Rust S3-compatible Object Storage Client (AWS S3 / MinIO / Cloudflare R2 / Aliyun OSS / Tencent COS)
//! featuring AWS Signature Version 4 (HMAC-SHA256 via `ring` + `sha2`), path-style & virtual-hosted URLs,
//! presigned GET URL generation, multi-hop SSH tunneling (via `infra_transport`), OS Keychain secret storage,
//! and strictly redacted read-only preview for Quick Look and MCP.

use crate::{
    infra_transport::{self, InfraChannel},
    redact::redact_sensitive,
    secrets,
    store::{ObjectStorageConnection, ObjectStorageConnectionInput, Store},
};
use chrono::Utc;
use ring::hmac;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::State;

const S3_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PREVIEW_BYTES: usize = 256 * 1024;
const MAX_UPLOAD_BYTES: u64 = 256 * 1024 * 1024;

pub fn s3_secret_key(id: &str) -> String {
    format!("s3.{id}.secret_key")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3BucketInfo {
    pub name: String,
    pub creation_date: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3ObjectItem {
    pub key: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub last_modified: String,
    pub etag: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3ListObjectsResult {
    pub bucket: String,
    pub prefix: String,
    pub items: Vec<S3ObjectItem>,
    pub is_truncated: bool,
    pub next_token: Option<String>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3PreviewResult {
    pub bucket: String,
    pub key: String,
    pub content_type: String,
    pub size: u64,
    pub text: String,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

// ── Pure-Rust AWS Signature Version 4 ───────────────────────────────────────

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data)
        .as_ref()
        .to_vec()
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn aws_uri_encode(raw: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        let keep = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (!encode_slash && b == b'/');
        if keep {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn derive_signing_key(secret_key: &str, date_stamp: &str, region: &str) -> Vec<u8> {
    let k_date = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    hmac_sha256(&k_service, b"aws4_request")
}

fn build_object_url(
    conn: &ObjectStorageConnection,
    bucket: Option<&str>,
    key: Option<&str>,
    query: &BTreeMap<String, String>,
) -> Result<(String, String, String), String> {
    let mut base = conn.endpoint.trim().trim_end_matches('/').to_string();
    if !base.starts_with("http://") && !base.starts_with("https://") {
        let scheme = if conn.ssl_mode == "disable" {
            "http"
        } else {
            "https"
        };
        base = format!("{scheme}://{base}");
    }
    let mut parsed = reqwest::Url::parse(&base).map_err(|e| format!("无效的对象存储 Endpoint：{e}"))?;
    let mut path_segments = String::from("/");

    if let Some(b) = bucket.map(str::trim).filter(|s| !s.is_empty()) {
        if conn.path_style {
            path_segments.push_str(&aws_uri_encode(b, true));
            if let Some(k) = key.map(|s| s.trim_start_matches('/')).filter(|s| !s.is_empty()) {
                path_segments.push('/');
                path_segments.push_str(&aws_uri_encode(k, false));
            }
        } else {
            let orig_host = parsed
                .host_str()
                .ok_or_else(|| "Endpoint 缺少主机名".to_string())?
                .to_string();
            parsed
                .set_host(Some(&format!("{b}.{orig_host}")))
                .map_err(|_| "构造虚拟主机桶地址失败".to_string())?;
            if let Some(k) = key.map(|s| s.trim_start_matches('/')).filter(|s| !s.is_empty()) {
                path_segments.push_str(&aws_uri_encode(k, false));
            }
        }
    }

    let host_hdr = match parsed.port() {
        Some(p) => format!("{}:{p}", parsed.host_str().unwrap_or("")),
        None => parsed.host_str().unwrap_or("").to_string(),
    };

    let canonical_query = query
        .iter()
        .map(|(k, v)| format!("{}={}", aws_uri_encode(k, true), aws_uri_encode(v, true)))
        .collect::<Vec<_>>()
        .join("&");

    let full_url = if canonical_query.is_empty() {
        format!(
            "{}://{}{}",
            parsed.scheme(),
            host_hdr,
            path_segments
        )
    } else {
        format!(
            "{}://{}{}?{}",
            parsed.scheme(),
            host_hdr,
            path_segments,
            canonical_query
        )
    };
    Ok((full_url, host_hdr, path_segments))
}

/// Sign an S3 HTTP request using AWS Signature Version 4.
#[allow(clippy::too_many_arguments)]
pub fn sign_s3_headers(
    method: &str,
    canonical_uri: &str,
    query: &BTreeMap<String, String>,
    host_header: &str,
    region: &str,
    access_key: &str,
    secret_key: &str,
    payload: &[u8],
    amz_date: &str,
) -> Vec<(String, String)> {
    let date_stamp = &amz_date[0..8];
    let payload_hash = sha256_hex(payload);

    let canonical_query = query
        .iter()
        .map(|(k, v)| format!("{}={}", aws_uri_encode(k, true), aws_uri_encode(v, true)))
        .collect::<Vec<_>>()
        .join("&");

    let canonical_headers = format!(
        "host:{}\nx-amz-content-sha256:{}\nx-amz-date:{}\n",
        host_header.to_ascii_lowercase(),
        payload_hash,
        amz_date
    );
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let credential_scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let signing_key = derive_signing_key(secret_key, date_stamp, region);
    let signature = hex_lower(&hmac_sha256(&signing_key, string_to_sign.as_bytes()));

    let mut headers = vec![
        ("x-amz-date".into(), amz_date.to_string()),
        ("x-amz-content-sha256".into(), payload_hash),
    ];
    if !access_key.is_empty() && !secret_key.is_empty() {
        headers.push((
            "Authorization".into(),
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
            ),
        ));
    }
    headers
}

pub fn generate_presigned_get_url(
    conn: &ObjectStorageConnection,
    secret_key: &str,
    bucket: &str,
    key: &str,
    expires_secs: u64,
) -> Result<String, String> {
    if conn.access_key.trim().is_empty() || secret_key.is_empty() {
        return Err("生成预签名链接需要配置 Access Key 和 Secret Key。".into());
    }
    let now = Utc::now();
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = &amz_date[0..8];
    let region = if conn.region.trim().is_empty() {
        "us-east-1"
    } else {
        conn.region.trim()
    };
    let ttl = expires_secs.clamp(60, 7 * 86400);
    let credential_scope = format!("{date_stamp}/{region}/s3/aws4_request");

    let empty = BTreeMap::new();
    let (base_url, host_hdr, canonical_uri) = build_object_url(conn, Some(bucket), Some(key), &empty)?;

    let mut q: BTreeMap<String, String> = BTreeMap::new();
    q.insert("X-Amz-Algorithm".into(), "AWS4-HMAC-SHA256".into());
    q.insert(
        "X-Amz-Credential".into(),
        format!("{}/{credential_scope}", conn.access_key.trim()),
    );
    q.insert("X-Amz-Date".into(), amz_date.clone());
    q.insert("X-Amz-Expires".into(), ttl.to_string());
    q.insert("X-Amz-SignedHeaders".into(), "host".into());

    let canonical_query = q
        .iter()
        .map(|(k, v)| format!("{}={}", aws_uri_encode(k, true), aws_uri_encode(v, true)))
        .collect::<Vec<_>>()
        .join("&");
    let canonical_request = format!(
        "GET\n{canonical_uri}\n{canonical_query}\nhost:{}\n\nhost\nUNSIGNED-PAYLOAD",
        host_hdr.to_ascii_lowercase()
    );
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let signing_key = derive_signing_key(secret_key, date_stamp, region);
    let signature = hex_lower(&hmac_sha256(&signing_key, string_to_sign.as_bytes()));
    Ok(format!("{base_url}?{canonical_query}&X-Amz-Signature={signature}"))
}

// ── Minimal S3 XML Extraction Helpers ───────────────────────────────────────

fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn extract_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)?;
    Some(xml_unescape(&xml[start..start + end]))
}

fn extract_blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(s) = rest.find(&open) {
        let after = &rest[s + open.len()..];
        let Some(e) = after.find(&close) else { break };
        out.push(&after[..e]);
        rest = &after[e + close.len()..];
    }
    out
}

pub fn parse_list_buckets_xml(xml: &str) -> Vec<S3BucketInfo> {
    extract_blocks(xml, "Bucket")
        .into_iter()
        .filter_map(|blk| {
            let name = extract_tag(blk, "Name")?;
            Some(S3BucketInfo {
                name,
                creation_date: extract_tag(blk, "CreationDate").unwrap_or_default(),
            })
        })
        .collect()
}

pub fn parse_list_objects_xml(xml: &str, bucket: &str, prefix: &str, elapsed_ms: u64) -> S3ListObjectsResult {
    let mut items = Vec::new();
    for blk in extract_blocks(xml, "CommonPrefixes") {
        if let Some(p) = extract_tag(blk, "Prefix") {
            let name = p.strip_prefix(prefix).unwrap_or(&p).trim_end_matches('/').to_string();
            if !name.is_empty() {
                items.push(S3ObjectItem {
                    key: p,
                    name,
                    is_dir: true,
                    size: 0,
                    last_modified: String::new(),
                    etag: String::new(),
                });
            }
        }
    }
    for blk in extract_blocks(xml, "Contents") {
        if let Some(key) = extract_tag(blk, "Key") {
            if key == prefix {
                continue;
            }
            let name = key.strip_prefix(prefix).unwrap_or(&key).to_string();
            items.push(S3ObjectItem {
                key,
                name,
                is_dir: false,
                size: extract_tag(blk, "Size")
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0),
                last_modified: extract_tag(blk, "LastModified").unwrap_or_default(),
                etag: extract_tag(blk, "ETag")
                    .unwrap_or_default()
                    .trim_matches('"')
                    .to_string(),
            });
        }
    }
    let is_truncated = extract_tag(xml, "IsTruncated")
        .map(|v| v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let next_token = extract_tag(xml, "NextContinuationToken").filter(|s| !s.is_empty());

    S3ListObjectsResult {
        bucket: bucket.into(),
        prefix: prefix.into(),
        items,
        is_truncated,
        next_token,
        elapsed_ms,
    }
}

async fn load_s3_and_secret(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<(ObjectStorageConnection, String), String> {
    let rec = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.object_storage_get(connection_id)?
    };
    let secret_key = s3_secret_key(&rec.id);
    let secret = tokio::task::spawn_blocking(move || -> Result<String, String> {
        match secrets::get(&secret_key) {
            Ok(v) => Ok(v.unwrap_or_default()),
            Err(e) => Err(e),
        }
    })
    .await
    .map_err(|e| format!("读取对象存储凭据任务失败：{e}"))??;
    Ok((rec, secret))
}

#[allow(clippy::too_many_arguments)]
async fn send_s3_request(
    store: &Mutex<Store>,
    conn: &ObjectStorageConnection,
    secret_key: &str,
    method: &str,
    bucket: Option<&str>,
    key: Option<&str>,
    query: &BTreeMap<String, String>,
    body: Vec<u8>,
    extra_headers: &[(&str, String)],
) -> Result<(u16, String, Vec<u8>), String> {
    let (full_url, host_hdr, canonical_uri) = build_object_url(conn, bucket, key, query)?;
    let (ep_host, ep_port, _) = infra_transport::parse_endpoint_host_port(&full_url, 443)?;
    let channel = if let Some(hid) = conn.ssh_host_id {
        InfraChannel::SshTunnel {
            ssh_host_id: hid,
            target_host: ep_host,
            target_port: ep_port,
        }
    } else {
        InfraChannel::Direct {
            host: ep_host,
            port: ep_port,
        }
    };
    let ctx =
        infra_transport::prepare_http_context(store, &full_url, &channel, false, S3_TIMEOUT)
            .await?;

    let amz_date = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let region = if conn.region.trim().is_empty() {
        "us-east-1"
    } else {
        conn.region.trim()
    };
    let sig_headers = sign_s3_headers(
        method,
        &canonical_uri,
        query,
        &host_hdr,
        region,
        conn.access_key.trim(),
        secret_key,
        &body,
        &amz_date,
    );

    let req_method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|_| format!("无效 HTTP 方法：{method}"))?;
    let mut req = ctx.request(req_method);
    for (k, v) in sig_headers {
        req = req.header(&k, &v);
    }
    for (k, v) in extra_headers {
        req = req.header(*k, v);
    }
    if !body.is_empty() {
        req = req.body(body);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("对象存储请求失败：{e}"))?;
    let status = resp.status().as_u16();
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取对象存储响应失败：{e}"))?
        .to_vec();
    if status >= 400 {
        let msg = String::from_utf8_lossy(&bytes);
        let code = extract_tag(&msg, "Code").unwrap_or_else(|| format!("HTTP {status}"));
        let detail = extract_tag(&msg, "Message")
            .unwrap_or_else(|| msg.chars().take(300).collect());
        return Err(format!("对象存储错误（{code}）：{detail}"));
    }
    Ok((status, content_type, bytes))
}

pub async fn list_buckets_internal(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<Vec<S3BucketInfo>, String> {
    let (conn, secret) = load_s3_and_secret(store, connection_id).await?;
    let query = BTreeMap::new();
    let (_, _, bytes) =
        send_s3_request(store, &conn, &secret, "GET", None, None, &query, vec![], &[]).await?;
    let xml = String::from_utf8_lossy(&bytes);
    let mut buckets = parse_list_buckets_xml(&xml);
    if buckets.is_empty() && !conn.bucket.trim().is_empty() {
        buckets.push(S3BucketInfo {
            name: conn.bucket.trim().to_string(),
            creation_date: String::new(),
        });
    }
    Ok(buckets)
}

pub async fn list_objects_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    bucket: &str,
    prefix: &str,
    continuation_token: Option<&str>,
) -> Result<S3ListObjectsResult, String> {
    let started = Instant::now();
    let (conn, secret) = load_s3_and_secret(store, connection_id).await?;
    let mut query = BTreeMap::new();
    query.insert("list-type".into(), "2".into());
    query.insert("delimiter".into(), "/".into());
    query.insert("max-keys".into(), "200".into());
    if !prefix.is_empty() {
        query.insert("prefix".into(), prefix.to_string());
    }
    if let Some(tok) = continuation_token.filter(|s| !s.is_empty()) {
        query.insert("continuation-token".into(), tok.to_string());
    }
    let (_, _, bytes) = send_s3_request(
        store,
        &conn,
        &secret,
        "GET",
        Some(bucket),
        None,
        &query,
        vec![],
        &[],
    )
    .await?;
    let xml = String::from_utf8_lossy(&bytes);
    Ok(parse_list_objects_xml(
        &xml,
        bucket,
        prefix,
        started.elapsed().as_millis() as u64,
    ))
}

pub async fn preview_object_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    bucket: &str,
    key: &str,
    max_bytes: usize,
) -> Result<S3PreviewResult, String> {
    let started = Instant::now();
    let (conn, secret) = load_s3_and_secret(store, connection_id).await?;
    let cap = max_bytes.clamp(1024, MAX_PREVIEW_BYTES);
    let query = BTreeMap::new();
    let extra = [("Range", format!("bytes=0-{}", cap - 1))];
    let (_, content_type, bytes) = send_s3_request(
        store,
        &conn,
        &secret,
        "GET",
        Some(bucket),
        Some(key),
        &query,
        vec![],
        &extra,
    )
    .await?;
    let truncated = bytes.len() >= cap;
    let text = redact_sensitive(&String::from_utf8_lossy(&bytes));
    Ok(S3PreviewResult {
        bucket: bucket.into(),
        key: key.into(),
        content_type,
        size: bytes.len() as u64,
        text,
        truncated,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

// ── Tauri Commands ──────────────────────────────────────────────────────────

#[tauri::command]
pub fn s3_connection_list(
    store: State<'_, Mutex<Store>>,
) -> Result<Vec<ObjectStorageConnection>, String> {
    let s = store.lock().map_err(|e| e.to_string())?;
    s.object_storage_list()
}

#[tauri::command]
pub fn s3_connection_save(
    store: State<'_, Mutex<Store>>,
    input: ObjectStorageConnectionInput,
) -> Result<ObjectStorageConnection, String> {
    let rec = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.object_storage_save(&input)?
    };
    if let Some(sk) = input.secret_key.as_deref() {
        if !sk.is_empty() {
            secrets::set(&s3_secret_key(&rec.id), sk)?;
        }
    }
    Ok(rec)
}

#[tauri::command]
pub fn s3_connection_delete(
    store: State<'_, Mutex<Store>>,
    id: String,
) -> Result<bool, String> {
    let deleted = {
        let s = store.lock().map_err(|e| e.to_string())?;
        s.object_storage_delete(&id)?
    };
    let _ = secrets::delete(&s3_secret_key(id.trim()));
    Ok(deleted)
}

#[tauri::command]
pub async fn s3_list_buckets(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
) -> Result<Vec<S3BucketInfo>, String> {
    list_buckets_internal(&store, &connection_id).await
}

#[tauri::command]
pub async fn s3_list_objects(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    bucket: String,
    prefix: Option<String>,
    continuation_token: Option<String>,
) -> Result<S3ListObjectsResult, String> {
    list_objects_internal(
        &store,
        &connection_id,
        &bucket,
        prefix.as_deref().unwrap_or(""),
        continuation_token.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn s3_preview_object(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    bucket: String,
    key: String,
    max_bytes: Option<usize>,
) -> Result<S3PreviewResult, String> {
    preview_object_internal(
        &store,
        &connection_id,
        &bucket,
        &key,
        max_bytes.unwrap_or(64 * 1024),
    )
    .await
}

#[tauri::command]
pub async fn s3_presign_url(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    bucket: String,
    key: String,
    expires_secs: Option<u64>,
) -> Result<String, String> {
    let (conn, secret) = load_s3_and_secret(&store, &connection_id).await?;
    generate_presigned_get_url(&conn, &secret, &bucket, &key, expires_secs.unwrap_or(900))
}

#[tauri::command]
pub async fn s3_upload_file_dialog(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    bucket: String,
    prefix: Option<String>,
) -> Result<Option<String>, String> {
    let picked = tokio::task::spawn_blocking(|| rfd::FileDialog::new().pick_file())
        .await
        .map_err(|e| e.to_string())?;
    let Some(path) = picked else {
        return Ok(None);
    };
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|e| format!("读取本地文件元信息失败：{e}"))?;
    if meta.len() > MAX_UPLOAD_BYTES {
        return Err("单次上传文件不得超过 256 MiB。".into());
    }
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| format!("读取本地文件失败：{e}"))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "无法获取文件名".to_string())?;
    let key = format!("{}{}", prefix.unwrap_or_default(), file_name);
    let (conn, secret) = load_s3_and_secret(&store, &connection_id).await?;
    let query = BTreeMap::new();
    send_s3_request(
        &store,
        &conn,
        &secret,
        "PUT",
        Some(&bucket),
        Some(&key),
        &query,
        bytes,
        &[],
    )
    .await?;
    Ok(Some(key))
}

#[tauri::command]
pub async fn s3_download_file_dialog(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    bucket: String,
    key: String,
) -> Result<Option<String>, String> {
    let suggested = key.rsplit('/').next().unwrap_or("object.bin").to_string();
    let target = tokio::task::spawn_blocking(move || {
        rfd::FileDialog::new().set_file_name(&suggested).save_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(path) = target else {
        return Ok(None);
    };
    let (conn, secret) = load_s3_and_secret(&store, &connection_id).await?;
    let query = BTreeMap::new();
    let (_, _, bytes) = send_s3_request(
        &store,
        &conn,
        &secret,
        "GET",
        Some(&bucket),
        Some(&key),
        &query,
        vec![],
        &[],
    )
    .await?;
    tokio::fs::write(&path, &bytes)
        .await
        .map_err(|e| format!("保存文件失败：{e}"))?;
    Ok(Some(path.to_string_lossy().to_string()))
}

#[tauri::command]
pub async fn s3_delete_object(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    bucket: String,
    key: String,
    confirm: bool,
) -> Result<bool, String> {
    if !confirm {
        return Err("删除对象存储文件需要确认。".into());
    }
    let (conn, secret) = load_s3_and_secret(&store, &connection_id).await?;
    let query = BTreeMap::new();
    send_s3_request(
        &store,
        &conn,
        &secret,
        "DELETE",
        Some(&bucket),
        Some(&key),
        &query,
        vec![],
        &[],
    )
    .await?;
    if let Ok(s) = store.lock() {
        let _ = s.audit_add(
            0,
            &format!("DELETE s3://{bucket}/{key}"),
            "warn",
            &format!("s3:{} delete object", conn.name),
            "approved",
        );
    }
    Ok(true)
}
