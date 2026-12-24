//! Persisted Dev+Ops infrastructure entities introduced in SQLite schema v10:
//! - `sql_saved_queries` (SQL console history & favorites)
//! - `object_storage_connections` (S3 / MinIO / R2 / OSS / COS bookmarks; secrets in OS Keychain)
//! - `http_saved_requests` (Tunneled HTTP / gRPC / WebSocket workbench collections)
//! - `infra_connections` (Unified MQ / Observability / Config & Registry connections)

use super::Store;
use rusqlite::params;
use serde::{Deserialize, Serialize};

fn gen_id(prefix: &str) -> Result<String, String> {
    let mut rnd = [0u8; 8];
    getrandom::fill(&mut rnd).map_err(|e| e.to_string())?;
    let hex: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{prefix}-{hex}"))
}

pub fn normalize_env_tag(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "prod" | "production" => "prod",
        "staging" | "stage" | "pre" => "staging",
        "dev" | "development" | "test" => "dev",
        _ => "",
    }
}

pub fn normalize_channel_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ssh" | "ssh_tunnel" => "ssh",
        "kube" | "k8s" | "kube_service" => "kube",
        _ => "direct",
    }
}

fn normalize_ssl_mode(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "disable" | "off" => "disable",
        "require" | "strict" => "require",
        "insecure" => "insecure",
        _ => "prefer",
    }
}

// ── SQL Saved Queries & History ─────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlSavedQuery {
    pub id: String,
    pub connection_id: String,
    pub title: String,
    pub sql: String,
    pub is_favorite: bool,
    pub duration_ms: u64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlSavedQueryInput {
    #[serde(default)]
    pub id: Option<String>,
    pub connection_id: String,
    #[serde(default)]
    pub title: String,
    pub sql: String,
    #[serde(default)]
    pub is_favorite: bool,
    #[serde(default)]
    pub duration_ms: u64,
}

// ── Object Storage Connections (S3 / MinIO / OSS / COS / R2) ────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectStorageConnection {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key: String,
    pub path_style: bool,
    pub ssl_mode: String,
    pub ssh_host_id: Option<i64>,
    #[serde(default)]
    pub env_tag: String,
    #[serde(default)]
    pub options_json: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectStorageConnectionInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default = "default_s3_provider")]
    pub provider: String,
    pub endpoint: String,
    #[serde(default = "default_s3_region")]
    pub region: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub access_key: String,
    #[serde(default)]
    pub secret_key: Option<String>,
    #[serde(default = "default_true")]
    pub path_style: bool,
    #[serde(default = "default_require_ssl")]
    pub ssl_mode: String,
    #[serde(default)]
    pub ssh_host_id: Option<i64>,
    #[serde(default)]
    pub env_tag: String,
    #[serde(default)]
    pub options_json: String,
}

// ── Tunneled HTTP / gRPC / WebSocket Saved Requests ─────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HttpSavedRequest {
    pub id: String,
    pub group_name: String,
    pub name: String,
    pub protocol: String,
    pub method: String,
    pub url: String,
    pub headers_json: String,
    pub body: String,
    pub auth_type: String,
    pub channel_kind: String,
    pub ssh_host_id: Option<i64>,
    pub kube_context: String,
    pub kube_namespace: String,
    pub kube_service: String,
    pub kube_port: u16,
    #[serde(default)]
    pub env_tag: String,
    #[serde(default)]
    pub options_json: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpSavedRequestInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub group_name: String,
    pub name: String,
    #[serde(default = "default_http_protocol")]
    pub protocol: String,
    #[serde(default = "default_http_method")]
    pub method: String,
    pub url: String,
    #[serde(default = "default_empty_array")]
    pub headers_json: String,
    #[serde(default)]
    pub body: String,
    #[serde(default = "default_none")]
    pub auth_type: String,
    #[serde(default)]
    pub auth_secret: Option<String>,
    #[serde(default = "default_direct")]
    pub channel_kind: String,
    #[serde(default)]
    pub ssh_host_id: Option<i64>,
    #[serde(default)]
    pub kube_context: String,
    #[serde(default)]
    pub kube_namespace: String,
    #[serde(default)]
    pub kube_service: String,
    #[serde(default)]
    pub kube_port: u16,
    #[serde(default)]
    pub env_tag: String,
    #[serde(default)]
    pub options_json: String,
}

// ── Unified Infrastructure Connections (MQ / Observability / Config Registry)

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InfraConnection {
    pub id: String,
    pub category: String,
    pub kind: String,
    pub name: String,
    pub endpoint: String,
    pub port: u16,
    pub username: String,
    pub namespace: String,
    pub ssl_mode: String,
    pub channel_kind: String,
    pub ssh_host_id: Option<i64>,
    pub kube_context: String,
    pub kube_namespace: String,
    pub kube_service: String,
    pub kube_port: u16,
    #[serde(default)]
    pub env_tag: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub options_json: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InfraConnectionInput {
    #[serde(default)]
    pub id: Option<String>,
    pub category: String,
    pub kind: String,
    pub name: String,
    pub endpoint: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default)]
    pub namespace: String,
    #[serde(default = "default_prefer")]
    pub ssl_mode: String,
    #[serde(default = "default_direct")]
    pub channel_kind: String,
    #[serde(default)]
    pub ssh_host_id: Option<i64>,
    #[serde(default)]
    pub kube_context: String,
    #[serde(default)]
    pub kube_namespace: String,
    #[serde(default)]
    pub kube_service: String,
    #[serde(default)]
    pub kube_port: u16,
    #[serde(default)]
    pub env_tag: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub options_json: String,
}

fn default_s3_provider() -> String {
    "s3".into()
}
fn default_s3_region() -> String {
    "us-east-1".into()
}
fn default_true() -> bool {
    true
}
fn default_require_ssl() -> String {
    "require".into()
}
fn default_http_protocol() -> String {
    "http".into()
}
fn default_http_method() -> String {
    "GET".into()
}
fn default_empty_array() -> String {
    "[]".into()
}
fn default_none() -> String {
    "none".into()
}
fn default_direct() -> String {
    "direct".into()
}
fn default_prefer() -> String {
    "prefer".into()
}

impl Store {
    // ── SQL Saved Queries CRUD ──────────────────────────────────────────

    pub fn sql_saved_query_list(
        &self,
        connection_id: Option<&str>,
    ) -> Result<Vec<SqlSavedQuery>, String> {
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<SqlSavedQuery> {
            Ok(SqlSavedQuery {
                id: r.get(0)?,
                connection_id: r.get(1)?,
                title: r.get(2)?,
                sql: r.get(3)?,
                is_favorite: r.get::<_, i64>(4)? != 0,
                duration_ms: r.get::<_, i64>(5)?.max(0) as u64,
                created_at: r.get(6)?,
            })
        };
        if let Some(cid) = connection_id.map(str::trim).filter(|s| !s.is_empty()) {
            let mut st = self
                .conn
                .prepare(
                    "SELECT id,connection_id,title,sql,is_favorite,duration_ms,created_at
                     FROM sql_saved_queries WHERE connection_id=?1
                     ORDER BY is_favorite DESC, created_at DESC LIMIT 120",
                )
                .map_err(|e| e.to_string())?;
            let rows = st.query_map([cid], map_row).map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        } else {
            let mut st = self
                .conn
                .prepare(
                    "SELECT id,connection_id,title,sql,is_favorite,duration_ms,created_at
                     FROM sql_saved_queries
                     ORDER BY is_favorite DESC, created_at DESC LIMIT 300",
                )
                .map_err(|e| e.to_string())?;
            let rows = st.query_map([], map_row).map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        }
    }

    pub fn sql_saved_query_save(
        &self,
        input: &SqlSavedQueryInput,
    ) -> Result<SqlSavedQuery, String> {
        let cid = input.connection_id.trim();
        let sql = input.sql.trim();
        if cid.is_empty() || sql.is_empty() || sql.len() > 64 * 1024 {
            return Err("查询语句或连接标识无效。".into());
        }
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => existing.to_string(),
            None => gen_id("sq")?,
        };
        let title: String = input.title.trim().chars().take(120).collect();
        self.conn
            .execute(
                "INSERT INTO sql_saved_queries(id,connection_id,title,sql,is_favorite,duration_ms,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                   title=excluded.title,
                   sql=excluded.sql,
                   is_favorite=excluded.is_favorite,
                   duration_ms=excluded.duration_ms",
                params![
                    id,
                    cid,
                    title,
                    sql,
                    i64::from(input.is_favorite),
                    input.duration_ms as i64,
                ],
            )
            .map_err(|e| e.to_string())?;

        // Cap non-favorite history entries at 60 per connection.
        if !input.is_favorite {
            let _ = self.conn.execute(
                "DELETE FROM sql_saved_queries
                 WHERE connection_id=?1 AND is_favorite=0 AND id NOT IN (
                   SELECT id FROM sql_saved_queries
                   WHERE connection_id=?1 AND is_favorite=0
                   ORDER BY created_at DESC LIMIT 60
                 )",
                [cid],
            );
        }

        self.conn
            .query_row(
                "SELECT id,connection_id,title,sql,is_favorite,duration_ms,created_at
                 FROM sql_saved_queries WHERE id=?1",
                [&id],
                |r| {
                    Ok(SqlSavedQuery {
                        id: r.get(0)?,
                        connection_id: r.get(1)?,
                        title: r.get(2)?,
                        sql: r.get(3)?,
                        is_favorite: r.get::<_, i64>(4)? != 0,
                        duration_ms: r.get::<_, i64>(5)?.max(0) as u64,
                        created_at: r.get(6)?,
                    })
                },
            )
            .map_err(|e| e.to_string())
    }

    pub fn sql_saved_query_delete(&self, id: &str) -> Result<bool, String> {
        let changed = self
            .conn
            .execute("DELETE FROM sql_saved_queries WHERE id=?1", [id.trim()])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    // ── Object Storage Connections CRUD ─────────────────────────────────

    fn row_to_object_storage(r: &rusqlite::Row<'_>) -> rusqlite::Result<ObjectStorageConnection> {
        Ok(ObjectStorageConnection {
            id: r.get(0)?,
            name: r.get(1)?,
            provider: r.get(2)?,
            endpoint: r.get(3)?,
            region: r.get(4)?,
            bucket: r.get(5)?,
            access_key: r.get(6)?,
            path_style: r.get::<_, i64>(7)? != 0,
            ssl_mode: r.get(8)?,
            ssh_host_id: r.get(9)?,
            env_tag: r.get(10)?,
            options_json: r.get(11)?,
            created_at: r.get(12)?,
            updated_at: r.get(13)?,
        })
    }

    pub fn object_storage_list(&self) -> Result<Vec<ObjectStorageConnection>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,name,provider,endpoint,region,bucket,access_key,path_style,ssl_mode,ssh_host_id,env_tag,options_json,created_at,updated_at
                 FROM object_storage_connections ORDER BY updated_at DESC, name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], Self::row_to_object_storage)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn object_storage_get(&self, id: &str) -> Result<ObjectStorageConnection, String> {
        self.conn
            .query_row(
                "SELECT id,name,provider,endpoint,region,bucket,access_key,path_style,ssl_mode,ssh_host_id,env_tag,options_json,created_at,updated_at
                 FROM object_storage_connections WHERE id=?1",
                [id.trim()],
                Self::row_to_object_storage,
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => format!("未找到对象存储连接：{id}"),
                other => other.to_string(),
            })
    }

    pub fn object_storage_save(
        &self,
        input: &ObjectStorageConnectionInput,
    ) -> Result<ObjectStorageConnection, String> {
        let name = input.name.trim();
        let endpoint = input.endpoint.trim();
        if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            return Err("对象存储名称不能为空且不能包含控制字符。".into());
        }
        if endpoint.is_empty() || endpoint.len() > 512 || endpoint.chars().any(char::is_control) {
            return Err("对象存储 Endpoint 不能为空。".into());
        }
        let provider = match input.provider.trim().to_ascii_lowercase().as_str() {
            "minio" => "minio",
            "r2" | "cloudflare_r2" => "r2",
            "oss" | "aliyun_oss" => "oss",
            "cos" | "tencent_cos" => "cos",
            _ => "s3",
        };
        let region = if input.region.trim().is_empty() {
            "us-east-1"
        } else {
            input.region.trim()
        };
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => existing.to_string(),
            None => gen_id("s3")?,
        };
        let options_json = if input.options_json.trim().is_empty() {
            "{}".to_string()
        } else {
            input.options_json.trim().to_string()
        };
        self.conn
            .execute(
                "INSERT INTO object_storage_connections(id,name,provider,endpoint,region,bucket,access_key,path_style,ssl_mode,ssh_host_id,env_tag,options_json,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                   name=excluded.name,
                   provider=excluded.provider,
                   endpoint=excluded.endpoint,
                   region=excluded.region,
                   bucket=excluded.bucket,
                   access_key=excluded.access_key,
                   path_style=excluded.path_style,
                   ssl_mode=excluded.ssl_mode,
                   ssh_host_id=excluded.ssh_host_id,
                   env_tag=excluded.env_tag,
                   options_json=excluded.options_json,
                   updated_at=datetime('now')",
                params![
                    id,
                    name,
                    provider,
                    endpoint,
                    region,
                    input.bucket.trim(),
                    input.access_key.trim(),
                    i64::from(input.path_style),
                    normalize_ssl_mode(&input.ssl_mode),
                    input.ssh_host_id,
                    normalize_env_tag(&input.env_tag),
                    options_json,
                ],
            )
            .map_err(|e| e.to_string())?;
        self.object_storage_get(&id)
    }

    pub fn object_storage_delete(&self, id: &str) -> Result<bool, String> {
        let changed = self
            .conn
            .execute(
                "DELETE FROM object_storage_connections WHERE id=?1",
                [id.trim()],
            )
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    // ── HTTP / gRPC / WS Saved Requests CRUD ────────────────────────────

    fn row_to_http_request(r: &rusqlite::Row<'_>) -> rusqlite::Result<HttpSavedRequest> {
        Ok(HttpSavedRequest {
            id: r.get(0)?,
            group_name: r.get(1)?,
            name: r.get(2)?,
            protocol: r.get(3)?,
            method: r.get(4)?,
            url: r.get(5)?,
            headers_json: r.get(6)?,
            body: r.get(7)?,
            auth_type: r.get(8)?,
            channel_kind: r.get(9)?,
            ssh_host_id: r.get(10)?,
            kube_context: r.get(11)?,
            kube_namespace: r.get(12)?,
            kube_service: r.get(13)?,
            kube_port: r.get::<_, i64>(14)?.clamp(0, 65535) as u16,
            env_tag: r.get(15)?,
            options_json: r.get(16)?,
            created_at: r.get(17)?,
            updated_at: r.get(18)?,
        })
    }

    pub fn http_saved_request_list(&self) -> Result<Vec<HttpSavedRequest>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,group_name,name,protocol,method,url,headers_json,body,auth_type,channel_kind,ssh_host_id,kube_context,kube_namespace,kube_service,kube_port,env_tag,options_json,created_at,updated_at
                 FROM http_saved_requests ORDER BY group_name ASC, updated_at DESC, name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], Self::row_to_http_request)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn http_saved_request_get(&self, id: &str) -> Result<HttpSavedRequest, String> {
        self.conn
            .query_row(
                "SELECT id,group_name,name,protocol,method,url,headers_json,body,auth_type,channel_kind,ssh_host_id,kube_context,kube_namespace,kube_service,kube_port,env_tag,options_json,created_at,updated_at
                 FROM http_saved_requests WHERE id=?1",
                [id.trim()],
                Self::row_to_http_request,
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => format!("未找到已保存请求：{id}"),
                other => other.to_string(),
            })
    }

    pub fn http_saved_request_save(
        &self,
        input: &HttpSavedRequestInput,
    ) -> Result<HttpSavedRequest, String> {
        let name = input.name.trim();
        let url = input.url.trim();
        if name.is_empty() || name.len() > 160 || name.chars().any(char::is_control) {
            return Err("请求名称不能为空且不能包含控制字符。".into());
        }
        if url.is_empty() || url.len() > 4096 || url.chars().any(char::is_control) {
            return Err("目标 URL / 地址不能为空。".into());
        }
        let protocol = match input.protocol.trim().to_ascii_lowercase().as_str() {
            "ws" | "websocket" => "ws",
            "grpc" => "grpc",
            _ => "http",
        };
        let method = input.method.trim().to_ascii_uppercase();
        let method = if method.is_empty() {
            "GET".to_string()
        } else {
            method
        };
        let auth_type = match input.auth_type.trim().to_ascii_lowercase().as_str() {
            "bearer" => "bearer",
            "basic" => "basic",
            "apikey" => "apikey",
            _ => "none",
        };
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => existing.to_string(),
            None => gen_id("req")?,
        };
        let headers_json = if input.headers_json.trim().is_empty() {
            "[]".to_string()
        } else {
            input.headers_json.trim().to_string()
        };
        let options_json = if input.options_json.trim().is_empty() {
            "{}".to_string()
        } else {
            input.options_json.trim().to_string()
        };
        self.conn
            .execute(
                "INSERT INTO http_saved_requests(id,group_name,name,protocol,method,url,headers_json,body,auth_type,channel_kind,ssh_host_id,kube_context,kube_namespace,kube_service,kube_port,env_tag,options_json,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                   group_name=excluded.group_name,
                   name=excluded.name,
                   protocol=excluded.protocol,
                   method=excluded.method,
                   url=excluded.url,
                   headers_json=excluded.headers_json,
                   body=excluded.body,
                   auth_type=excluded.auth_type,
                   channel_kind=excluded.channel_kind,
                   ssh_host_id=excluded.ssh_host_id,
                   kube_context=excluded.kube_context,
                   kube_namespace=excluded.kube_namespace,
                   kube_service=excluded.kube_service,
                   kube_port=excluded.kube_port,
                   env_tag=excluded.env_tag,
                   options_json=excluded.options_json,
                   updated_at=datetime('now')",
                params![
                    id,
                    input.group_name.trim(),
                    name,
                    protocol,
                    method,
                    url,
                    headers_json,
                    input.body,
                    auth_type,
                    normalize_channel_kind(&input.channel_kind),
                    input.ssh_host_id,
                    input.kube_context.trim(),
                    input.kube_namespace.trim(),
                    input.kube_service.trim(),
                    input.kube_port as i64,
                    normalize_env_tag(&input.env_tag),
                    options_json,
                ],
            )
            .map_err(|e| e.to_string())?;
        self.http_saved_request_get(&id)
    }

    pub fn http_saved_request_delete(&self, id: &str) -> Result<bool, String> {
        let changed = self
            .conn
            .execute("DELETE FROM http_saved_requests WHERE id=?1", [id.trim()])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    // ── Unified Infra Connections (MQ / Observability / Registry) CRUD ──

    fn row_to_infra_connection(r: &rusqlite::Row<'_>) -> rusqlite::Result<InfraConnection> {
        Ok(InfraConnection {
            id: r.get(0)?,
            category: r.get(1)?,
            kind: r.get(2)?,
            name: r.get(3)?,
            endpoint: r.get(4)?,
            port: r.get::<_, i64>(5)?.clamp(0, 65535) as u16,
            username: r.get(6)?,
            namespace: r.get(7)?,
            ssl_mode: r.get(8)?,
            channel_kind: r.get(9)?,
            ssh_host_id: r.get(10)?,
            kube_context: r.get(11)?,
            kube_namespace: r.get(12)?,
            kube_service: r.get(13)?,
            kube_port: r.get::<_, i64>(14)?.clamp(0, 65535) as u16,
            env_tag: r.get(15)?,
            read_only: r.get::<_, i64>(16)? != 0,
            options_json: r.get(17)?,
            created_at: r.get(18)?,
            updated_at: r.get(19)?,
        })
    }

    pub fn infra_connection_list(
        &self,
        category: Option<&str>,
    ) -> Result<Vec<InfraConnection>, String> {
        if let Some(cat) = category.map(str::trim).filter(|s| !s.is_empty()) {
            let mut st = self
                .conn
                .prepare(
                    "SELECT id,category,kind,name,endpoint,port,username,namespace,ssl_mode,channel_kind,ssh_host_id,kube_context,kube_namespace,kube_service,kube_port,env_tag,read_only,options_json,created_at,updated_at
                     FROM infra_connections WHERE category=?1 ORDER BY updated_at DESC, name ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = st
                .query_map([cat], Self::row_to_infra_connection)
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        } else {
            let mut st = self
                .conn
                .prepare(
                    "SELECT id,category,kind,name,endpoint,port,username,namespace,ssl_mode,channel_kind,ssh_host_id,kube_context,kube_namespace,kube_service,kube_port,env_tag,read_only,options_json,created_at,updated_at
                     FROM infra_connections ORDER BY category ASC, updated_at DESC, name ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = st
                .query_map([], Self::row_to_infra_connection)
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        }
    }

    pub fn infra_connection_get(&self, id: &str) -> Result<InfraConnection, String> {
        self.conn
            .query_row(
                "SELECT id,category,kind,name,endpoint,port,username,namespace,ssl_mode,channel_kind,ssh_host_id,kube_context,kube_namespace,kube_service,kube_port,env_tag,read_only,options_json,created_at,updated_at
                 FROM infra_connections WHERE id=?1",
                [id.trim()],
                Self::row_to_infra_connection,
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => format!("未找到基础设施连接：{id}"),
                other => other.to_string(),
            })
    }

    pub fn infra_connection_save(
        &self,
        input: &InfraConnectionInput,
    ) -> Result<InfraConnection, String> {
        let name = input.name.trim();
        if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            return Err("连接名称不能为空且不能包含控制字符。".into());
        }
        let category = match input.category.trim().to_ascii_lowercase().as_str() {
            "mq" => "mq",
            "observability" => "observability",
            "registry" => "registry",
            other => return Err(format!("不支持的基础设施分类：{other}")),
        };
        let kind = match input.kind.trim().to_ascii_lowercase().as_str() {
            "kafka" | "redpanda" => "kafka",
            "rabbitmq" => "rabbitmq",
            "nats" => "nats",
            "elasticsearch" => "elasticsearch",
            "opensearch" => "opensearch",
            "prometheus" => "prometheus",
            "loki" => "loki",
            "etcd" => "etcd",
            "nacos" => "nacos",
            "consul" => "consul",
            other => return Err(format!("不支持的组件类型：{other}")),
        };
        let channel_kind = normalize_channel_kind(&input.channel_kind);
        if channel_kind != "kube"
            && (input.endpoint.trim().is_empty() || input.endpoint.chars().any(char::is_control))
        {
            return Err("连接地址不能为空。".into());
        }
        let env_tag = normalize_env_tag(&input.env_tag);
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => existing.to_string(),
            None => gen_id("inf")?,
        };
        let options_json = if input.options_json.trim().is_empty() {
            "{}".to_string()
        } else {
            input.options_json.trim().to_string()
        };
        self.conn
            .execute(
                "INSERT INTO infra_connections(id,category,kind,name,endpoint,port,username,namespace,ssl_mode,channel_kind,ssh_host_id,kube_context,kube_namespace,kube_service,kube_port,env_tag,read_only,options_json,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,datetime('now'))
                 ON CONFLICT(id) DO UPDATE SET
                   category=excluded.category,
                   kind=excluded.kind,
                   name=excluded.name,
                   endpoint=excluded.endpoint,
                   port=excluded.port,
                   username=excluded.username,
                   namespace=excluded.namespace,
                   ssl_mode=excluded.ssl_mode,
                   channel_kind=excluded.channel_kind,
                   ssh_host_id=excluded.ssh_host_id,
                   kube_context=excluded.kube_context,
                   kube_namespace=excluded.kube_namespace,
                   kube_service=excluded.kube_service,
                   kube_port=excluded.kube_port,
                   env_tag=excluded.env_tag,
                   read_only=excluded.read_only,
                   options_json=excluded.options_json,
                   updated_at=datetime('now')",
                params![
                    id,
                    category,
                    kind,
                    name,
                    input.endpoint.trim(),
                    input.port as i64,
                    input.username.trim(),
                    input.namespace.trim(),
                    normalize_ssl_mode(&input.ssl_mode),
                    channel_kind,
                    input.ssh_host_id,
                    input.kube_context.trim(),
                    input.kube_namespace.trim(),
                    input.kube_service.trim(),
                    input.kube_port as i64,
                    env_tag,
                    i64::from(input.read_only),
                    options_json,
                ],
            )
            .map_err(|e| e.to_string())?;
        self.infra_connection_get(&id)
    }

    pub fn infra_connection_delete(&self, id: &str) -> Result<bool, String> {
        let changed = self
            .conn
            .execute("DELETE FROM infra_connections WHERE id=?1", [id.trim()])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }
}
