//! M8 Config & Service Registry Client (`etcd v3`, `Nacos`, `Consul`).
//!
//! Powered by Conch's unified `infra_transport::prepare_http_context` (Direct, SSH Tunnel,
//! and Kubernetes Service port-forward), with OS Keychain auth secrets, PROD/RO write guard,
//! and read-only MCP tool integration (`conch_registry_get`).

use crate::{
    infra_transport::{
        self, base_http_url_for_infra, channel_for_infra, check_infra_write_guard,
        load_infra_conn_and_secret_async, pct_encode_segment,
    },
    store::{InfraConnection, Store},
};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::State;

const OP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryKeyItem {
    pub key: String,
    pub group: String,
    pub value: String,
    pub version: String,
    pub content_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryHistoryItem {
    pub id: String,
    pub version: String,
    pub updated_at: String,
    pub operator: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryServiceInstance {
    pub service: String,
    pub instance_id: String,
    pub address: String,
    pub port: u16,
    pub healthy: bool,
    pub metadata: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryWriteResult {
    pub ok: bool,
    pub detail: String,
    pub elapsed_ms: u64,
}

fn default_port_for_registry(kind: &str) -> u16 {
    match kind.trim().to_ascii_lowercase().as_str() {
        "etcd" => 2379,
        "nacos" => 8848,
        "consul" => 8500,
        _ => 2379,
    }
}

/// Compute etcd v3 range_end for prefix scan (`prefix` incremented by 1 byte, or `"\0"` for all).
fn etcd_prefix_range_end(prefix: &str) -> Vec<u8> {
    if prefix.is_empty() {
        return vec![0];
    }
    let mut bytes = prefix.as_bytes().to_vec();
    for i in (0..bytes.len()).rev() {
        if bytes[i] < 0xff {
            bytes[i] += 1;
            bytes.truncate(i + 1);
            return bytes;
        }
    }
    vec![0]
}

async fn registry_http(
    store: &Mutex<Store>,
    conn: &InfraConnection,
    secret: &str,
    method: reqwest::Method,
    path_and_query: &str,
    body: Option<(&str, String)>, // (content_type, raw_body)
    extra_header: Option<(&str, &str)>,
) -> Result<(u16, String), String> {
    let fallback = default_port_for_registry(&conn.kind);
    let base = base_http_url_for_infra(conn, fallback)?;
    let full_url = format!("{base}{path_and_query}");
    let ch = channel_for_infra(conn, fallback)?;
    let ctx = infra_transport::prepare_http_context(store, &full_url, &ch, false, OP_TIMEOUT).await?;

    let mut req = ctx.request(method);
    let kind = conn.kind.trim().to_ascii_lowercase();
    if kind == "consul" && !secret.is_empty() {
        req = req.header("X-Consul-Token", secret);
    } else if kind == "etcd" && !secret.is_empty() {
        req = req.header("Authorization", secret);
    }
    if let Some((hk, hv)) = extra_header {
        req = req.header(hk, hv);
    }
    if let Some((ct, raw)) = body {
        req = req.header("Content-Type", ct).body(raw);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("配置中心 HTTP 请求失败：{e}"))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(format!("Registry HTTP {status}：{}", text.trim()));
    }
    Ok((status, text))
}

async fn nacos_access_token(
    store: &Mutex<Store>,
    conn: &InfraConnection,
    secret: &str,
) -> Option<String> {
    let user = conn.username.trim();
    if user.is_empty() || secret.is_empty() {
        return None;
    }
    let form = format!(
        "username={}&password={}",
        pct_encode_segment(user),
        pct_encode_segment(secret)
    );
    let (_, txt) = registry_http(
        store,
        conn,
        secret,
        reqwest::Method::POST,
        "/nacos/v1/auth/login",
        Some(("application/x-www-form-urlencoded", form)),
        None,
    )
    .await
    .ok()?;
    serde_json::from_str::<Value>(&txt)
        .ok()
        .and_then(|v| v.get("accessToken").and_then(Value::as_str).map(str::to_string))
}

pub async fn registry_list_keys_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    prefix: Option<&str>,
) -> Result<Vec<RegistryKeyItem>, String> {
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();
    let pfx = prefix.unwrap_or("").trim();

    match kind.as_str() {
        "etcd" => {
            let key_b64 = if pfx.is_empty() {
                B64.encode([0u8])
            } else {
                B64.encode(pfx.as_bytes())
            };
            let range_end_b64 = B64.encode(etcd_prefix_range_end(pfx));
            let payload = json!({
                "key": key_b64,
                "range_end": range_end_b64,
                "limit": 200
            })
            .to_string();
            let (_, txt) = registry_http(
                store,
                &conn,
                &secret,
                reqwest::Method::POST,
                "/v3/kv/range",
                Some(("application/json", payload)),
                None,
            )
            .await?;
            let v: Value = serde_json::from_str(&txt)
                .map_err(|e| format!("解析 etcd 响应失败：{e}"))?;
            let kvs = v.get("kvs").and_then(Value::as_array).cloned().unwrap_or_default();
            Ok(kvs
                .into_iter()
                .map(|kv| {
                    let key = kv
                        .get("key")
                        .and_then(Value::as_str)
                        .and_then(|s| B64.decode(s).ok())
                        .map(|b| String::from_utf8_lossy(&b).to_string())
                        .unwrap_or_default();
                    let val = kv
                        .get("value")
                        .and_then(Value::as_str)
                        .and_then(|s| B64.decode(s).ok())
                        .map(|b| String::from_utf8_lossy(&b).to_string())
                        .unwrap_or_default();
                    let rev = kv
                        .get("mod_revision")
                        .and_then(|x| x.as_str().map(str::to_string).or_else(|| x.as_i64().map(|n| n.to_string())))
                        .unwrap_or_else(|| "0".into());
                    RegistryKeyItem {
                        key,
                        group: "etcd-v3".into(),
                        value: val,
                        version: format!("rev {rev}"),
                        content_type: "text".into(),
                    }
                })
                .collect())
        }
        "nacos" => {
            let token = nacos_access_token(store, &conn, &secret).await;
            let tenant = conn.namespace.trim();
            let mut path = format!(
                "/nacos/v1/cs/configs?dataId={}&group=&search=blur&pageNo=1&pageSize=100",
                pct_encode_segment(if pfx.is_empty() { "" } else { pfx })
            );
            if !tenant.is_empty() {
                path.push_str(&format!("&tenant={}", pct_encode_segment(tenant)));
            }
            if let Some(ref tk) = token {
                path.push_str(&format!("&accessToken={}", pct_encode_segment(tk)));
            }
            let (_, txt) = registry_http(
                store,
                &conn,
                &secret,
                reqwest::Method::GET,
                &path,
                None,
                None,
            )
            .await?;
            let v: Value = serde_json::from_str(&txt)
                .map_err(|e| format!("解析 Nacos 配置列表失败：{e}"))?;
            let items = v
                .get("pageItems")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            Ok(items
                .into_iter()
                .map(|c| RegistryKeyItem {
                    key: c.get("dataId").and_then(Value::as_str).unwrap_or("").to_string(),
                    group: c.get("group").and_then(Value::as_str).unwrap_or("DEFAULT_GROUP").to_string(),
                    value: c.get("content").and_then(Value::as_str).unwrap_or("").to_string(),
                    version: c.get("md5").and_then(Value::as_str).unwrap_or("").chars().take(8).collect(),
                    content_type: c.get("type").and_then(Value::as_str).unwrap_or("text").to_string(),
                })
                .collect())
        }
        "consul" => {
            let clean_pfx = pfx.trim_start_matches('/');
            let path = format!("/v1/kv/{clean_pfx}?recurse=true");
            let (_, txt) = match registry_http(
                store,
                &conn,
                &secret,
                reqwest::Method::GET,
                &path,
                None,
                None,
            )
            .await
            {
                Ok(ok) => ok,
                Err(e) if e.contains("HTTP 404") => return Ok(Vec::new()),
                Err(e) => return Err(e),
            };
            let arr: Vec<Value> = serde_json::from_str(&txt).unwrap_or_default();
            Ok(arr
                .into_iter()
                .take(200)
                .map(|item| {
                    let val = item
                        .get("Value")
                        .and_then(Value::as_str)
                        .and_then(|s| B64.decode(s).ok())
                        .map(|b| String::from_utf8_lossy(&b).to_string())
                        .unwrap_or_default();
                    let rev = item.get("ModifyIndex").and_then(Value::as_u64).unwrap_or(0);
                    RegistryKeyItem {
                        key: item.get("Key").and_then(Value::as_str).unwrap_or("").to_string(),
                        group: "consul-kv".into(),
                        value: val,
                        version: format!("idx {rev}"),
                        content_type: "text".into(),
                    }
                })
                .collect())
        }
        other => Err(format!("不支持的配置/注册中心类型：{other}")),
    }
}

pub async fn registry_get_history_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    key: &str,
    group: Option<&str>,
) -> Result<Vec<RegistryHistoryItem>, String> {
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();
    if kind != "nacos" {
        return Ok(Vec::new());
    }
    let token = nacos_access_token(store, &conn, &secret).await;
    let grp = group.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("DEFAULT_GROUP");
    let mut path = format!(
        "/nacos/v1/cs/history?search=accurate&dataId={}&group={}&pageNo=1&pageSize=15",
        pct_encode_segment(key.trim()),
        pct_encode_segment(grp)
    );
    if !conn.namespace.trim().is_empty() {
        path.push_str(&format!("&tenant={}", pct_encode_segment(conn.namespace.trim())));
    }
    if let Some(ref tk) = token {
        path.push_str(&format!("&accessToken={}", pct_encode_segment(tk)));
    }
    let (_, txt) = registry_http(store, &conn, &secret, reqwest::Method::GET, &path, None, None).await?;
    let v: Value = serde_json::from_str(&txt).unwrap_or_else(|_| json!({}));
    let items = v.get("pageItems").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(items
        .into_iter()
        .map(|h| RegistryHistoryItem {
            id: h
                .get("id")
                .and_then(|x| x.as_str().map(str::to_string).or_else(|| x.as_i64().map(|n| n.to_string())))
                .unwrap_or_default(),
            version: h.get("md5").and_then(Value::as_str).unwrap_or("").chars().take(8).collect(),
            updated_at: h.get("lastModifiedTime").and_then(Value::as_str).unwrap_or("").to_string(),
            operator: h.get("srcUser").and_then(Value::as_str).unwrap_or("-").to_string(),
            content: h.get("content").and_then(Value::as_str).unwrap_or("").to_string(),
        })
        .collect())
}

pub async fn registry_list_services_internal(
    store: &Mutex<Store>,
    connection_id: &str,
) -> Result<Vec<RegistryServiceInstance>, String> {
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    let kind = conn.kind.trim().to_ascii_lowercase();

    match kind.as_str() {
        "etcd" => {
            let (_, txt) = registry_http(
                store,
                &conn,
                &secret,
                reqwest::Method::POST,
                "/v3/cluster/member/list",
                Some(("application/json", "{}".into())),
                None,
            )
            .await?;
            let v: Value = serde_json::from_str(&txt).unwrap_or_else(|_| json!({}));
            let members = v.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
            Ok(members
                .into_iter()
                .map(|m| {
                    let urls: Vec<String> = m
                        .get("clientURLs")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                        .unwrap_or_default();
                    let first = urls.first().cloned().unwrap_or_default();
                    let (host, port, _) =
                        infra_transport::parse_endpoint_host_port(&first, 2379).unwrap_or(("etcd".into(), 2379, false));
                    RegistryServiceInstance {
                        service: "etcd-member".into(),
                        instance_id: m.get("name").and_then(Value::as_str).unwrap_or("member").to_string(),
                        address: host,
                        port,
                        healthy: !m.get("isLearner").and_then(Value::as_bool).unwrap_or(false),
                        metadata: urls.join(", "),
                    }
                })
                .collect())
        }
        "nacos" => {
            let token = nacos_access_token(store, &conn, &secret).await;
            let mut list_path = "/nacos/v1/ns/service/list?pageNo=1&pageSize=30".to_string();
            if !conn.namespace.trim().is_empty() {
                list_path.push_str(&format!("&namespaceId={}", pct_encode_segment(conn.namespace.trim())));
            }
            if let Some(ref tk) = token {
                list_path.push_str(&format!("&accessToken={}", pct_encode_segment(tk)));
            }
            let (_, txt) =
                registry_http(store, &conn, &secret, reqwest::Method::GET, &list_path, None, None).await?;
            let v: Value = serde_json::from_str(&txt).unwrap_or_else(|_| json!({}));
            let doms = v.get("doms").and_then(Value::as_array).cloned().unwrap_or_default();
            let mut out = Vec::new();
            for svc_val in doms.into_iter().take(20) {
                let Some(svc) = svc_val.as_str() else { continue };
                let mut ipath = format!("/nacos/v1/ns/instance/list?serviceName={}", pct_encode_segment(svc));
                if !conn.namespace.trim().is_empty() {
                    ipath.push_str(&format!("&namespaceId={}", pct_encode_segment(conn.namespace.trim())));
                }
                if let Some(ref tk) = token {
                    ipath.push_str(&format!("&accessToken={}", pct_encode_segment(tk)));
                }
                if let Ok((_, itxt)) =
                    registry_http(store, &conn, &secret, reqwest::Method::GET, &ipath, None, None).await
                {
                    let iv: Value = serde_json::from_str(&itxt).unwrap_or_else(|_| json!({}));
                    for h in iv.get("hosts").and_then(Value::as_array).into_iter().flatten() {
                        out.push(RegistryServiceInstance {
                            service: svc.to_string(),
                            instance_id: h.get("instanceId").and_then(Value::as_str).unwrap_or("").to_string(),
                            address: h.get("ip").and_then(Value::as_str).unwrap_or("").to_string(),
                            port: h.get("port").and_then(Value::as_u64).unwrap_or(0) as u16,
                            healthy: h.get("healthy").and_then(Value::as_bool).unwrap_or(true),
                            metadata: h.get("metadata").map(|m| m.to_string()).unwrap_or_default(),
                        });
                    }
                }
            }
            Ok(out)
        }
        "consul" => {
            let (_, txt) = registry_http(
                store,
                &conn,
                &secret,
                reqwest::Method::GET,
                "/v1/catalog/services",
                None,
                None,
            )
            .await?;
            let map = serde_json::from_str::<serde_json::Map<String, Value>>(&txt).unwrap_or_default();
            let mut out = Vec::new();
            for svc in map.keys().take(25) {
                let hpath = format!("/v1/health/service/{}", pct_encode_segment(svc));
                if let Ok((_, htxt)) =
                    registry_http(store, &conn, &secret, reqwest::Method::GET, &hpath, None, None).await
                {
                    let entries: Vec<Value> = serde_json::from_str(&htxt).unwrap_or_default();
                    for e in entries {
                        let checks = e.get("Checks").and_then(Value::as_array);
                        let healthy = checks.is_none_or(|arr| {
                            arr.iter()
                                .all(|c| c.get("Status").and_then(Value::as_str) == Some("passing"))
                        });
                        let addr = e
                            .pointer("/Service/Address")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| e.pointer("/Node/Address").and_then(Value::as_str))
                            .unwrap_or("")
                            .to_string();
                        out.push(RegistryServiceInstance {
                            service: svc.clone(),
                            instance_id: e.pointer("/Service/ID").and_then(Value::as_str).unwrap_or(svc).to_string(),
                            address: addr,
                            port: e.pointer("/Service/Port").and_then(Value::as_u64).unwrap_or(0) as u16,
                            healthy,
                            metadata: e.pointer("/Node/Node").and_then(Value::as_str).unwrap_or("").to_string(),
                        });
                    }
                }
            }
            Ok(out)
        }
        other => Err(format!("不支持的配置/注册中心类型：{other}")),
    }
}

pub async fn registry_put_key_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    key: &str,
    group: Option<&str>,
    value: &str,
    confirm: bool,
) -> Result<RegistryWriteResult, String> {
    let started = Instant::now();
    let key = key.trim();
    if key.is_empty() {
        return Err("配置 Key / DataId 不能为空。".into());
    }
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    check_infra_write_guard(&conn, confirm, &format!("写入配置 {key}"))?;
    let kind = conn.kind.trim().to_ascii_lowercase();

    match kind.as_str() {
        "etcd" => {
            let payload = json!({
                "key": B64.encode(key.as_bytes()),
                "value": B64.encode(value.as_bytes()),
            })
            .to_string();
            let _ = registry_http(
                store,
                &conn,
                &secret,
                reqwest::Method::POST,
                "/v3/kv/put",
                Some(("application/json", payload)),
                None,
            )
            .await?;
            Ok(RegistryWriteResult {
                ok: true,
                detail: format!("etcd PUT {key} ok"),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "nacos" => {
            let token = nacos_access_token(store, &conn, &secret).await;
            let grp = group.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("DEFAULT_GROUP");
            let mut form = format!(
                "dataId={}&group={}&content={}",
                pct_encode_segment(key),
                pct_encode_segment(grp),
                pct_encode_segment(value)
            );
            if !conn.namespace.trim().is_empty() {
                form.push_str(&format!("&tenant={}", pct_encode_segment(conn.namespace.trim())));
            }
            let mut path = "/nacos/v1/cs/configs".to_string();
            if let Some(ref tk) = token {
                path.push_str(&format!("?accessToken={}", pct_encode_segment(tk)));
            }
            let _ = registry_http(
                store,
                &conn,
                &secret,
                reqwest::Method::POST,
                &path,
                Some(("application/x-www-form-urlencoded", form)),
                None,
            )
            .await?;
            Ok(RegistryWriteResult {
                ok: true,
                detail: format!("Nacos published {key} ({grp})"),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "consul" => {
            let clean_key = key.trim_start_matches('/');
            let _ = registry_http(
                store,
                &conn,
                &secret,
                reqwest::Method::PUT,
                &format!("/v1/kv/{clean_key}"),
                Some(("text/plain; charset=utf-8", value.to_string())),
                None,
            )
            .await?;
            Ok(RegistryWriteResult {
                ok: true,
                detail: format!("Consul PUT {clean_key} ok"),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        other => Err(format!("不支持的配置/注册中心类型：{other}")),
    }
}

pub async fn registry_delete_key_internal(
    store: &Mutex<Store>,
    connection_id: &str,
    key: &str,
    group: Option<&str>,
    confirm: bool,
) -> Result<RegistryWriteResult, String> {
    let started = Instant::now();
    let key = key.trim();
    if key.is_empty() {
        return Err("配置 Key / DataId 不能为空。".into());
    }
    let (conn, secret) = load_infra_conn_and_secret_async(store, connection_id).await?;
    check_infra_write_guard(&conn, confirm, &format!("删除配置 {key}"))?;
    let kind = conn.kind.trim().to_ascii_lowercase();

    match kind.as_str() {
        "etcd" => {
            let payload = json!({ "key": B64.encode(key.as_bytes()) }).to_string();
            let _ = registry_http(
                store,
                &conn,
                &secret,
                reqwest::Method::POST,
                "/v3/kv/deleterange",
                Some(("application/json", payload)),
                None,
            )
            .await?;
            Ok(RegistryWriteResult {
                ok: true,
                detail: format!("etcd DELETE {key} ok"),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "nacos" => {
            let token = nacos_access_token(store, &conn, &secret).await;
            let grp = group.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("DEFAULT_GROUP");
            let mut path = format!(
                "/nacos/v1/cs/configs?dataId={}&group={}",
                pct_encode_segment(key),
                pct_encode_segment(grp)
            );
            if !conn.namespace.trim().is_empty() {
                path.push_str(&format!("&tenant={}", pct_encode_segment(conn.namespace.trim())));
            }
            if let Some(ref tk) = token {
                path.push_str(&format!("&accessToken={}", pct_encode_segment(tk)));
            }
            let _ = registry_http(store, &conn, &secret, reqwest::Method::DELETE, &path, None, None).await?;
            Ok(RegistryWriteResult {
                ok: true,
                detail: format!("Nacos deleted {key}"),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        "consul" => {
            let clean_key = key.trim_start_matches('/');
            let _ = registry_http(
                store,
                &conn,
                &secret,
                reqwest::Method::DELETE,
                &format!("/v1/kv/{clean_key}"),
                None,
                None,
            )
            .await?;
            Ok(RegistryWriteResult {
                ok: true,
                detail: format!("Consul deleted {clean_key}"),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        other => Err(format!("不支持的配置/注册中心类型：{other}")),
    }
}

#[tauri::command]
pub async fn registry_list_keys(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    prefix: Option<String>,
) -> Result<Vec<RegistryKeyItem>, String> {
    registry_list_keys_internal(&store, &connection_id, prefix.as_deref()).await
}

#[tauri::command]
pub async fn registry_get_history(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    key: String,
    group: Option<String>,
) -> Result<Vec<RegistryHistoryItem>, String> {
    registry_get_history_internal(&store, &connection_id, &key, group.as_deref()).await
}

#[tauri::command]
pub async fn registry_list_services(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
) -> Result<Vec<RegistryServiceInstance>, String> {
    registry_list_services_internal(&store, &connection_id).await
}

#[tauri::command]
pub async fn registry_put_key(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    key: String,
    group: Option<String>,
    value: String,
    confirm: bool,
) -> Result<RegistryWriteResult, String> {
    registry_put_key_internal(&store, &connection_id, &key, group.as_deref(), &value, confirm).await
}

#[tauri::command]
pub async fn registry_delete_key(
    store: State<'_, Mutex<Store>>,
    connection_id: String,
    key: String,
    group: Option<String>,
    confirm: bool,
) -> Result<RegistryWriteResult, String> {
    registry_delete_key_internal(&store, &connection_id, &key, group.as_deref(), confirm).await
}
