//! Bounded process-wide SQL connection pool (MySQL & PostgreSQL) built over the shared
//! single-flight SSH tunnel pool (`crate::ssh_tunnel::open_pooled_direct_tcpip_stream`),
//! eliminating repeated SSH jump-chain handshakes and cold DB logins across concurrent MCP calls.

use super::{mysql::MysqlSession, postgres::PgSession, AsyncSqlStream, SqlQueryResult, SqlTiming, DB_OP_TIMEOUT};
use crate::{
    infra_transport::{start_kube_service_loopback, InfraChannel, LoopbackTunnelGuard},
    ssh_tunnel,
    store::{DbConnectionRecord, Store},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::net::TcpStream;

const MAX_IDLE_PER_KEY: usize = 4;
const IDLE_TTL: Duration = Duration::from_secs(90);
const MAX_LIFETIME: Duration = Duration::from_secs(600);
const PING_TIMEOUT: Duration = Duration::from_secs(3);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DbPoolKey {
    connection_id: String,
    db_type: String,
    host: String,
    port: u16,
    username: String,
    database: String,
    ssh_host_id: Option<i64>,
    ssl_mode: String,
    kube_context: String,
    kube_namespace: String,
    kube_service: String,
    kube_port: u16,
    password_digest: [u8; 16],
}

impl DbPoolKey {
    fn from_record(rec: &DbConnectionRecord, password: &str) -> Self {
        let hash = Sha256::digest(password.as_bytes());
        let mut digest = [0u8; 16];
        digest.copy_from_slice(&hash[..16]);
        Self {
            connection_id: rec.id.clone(),
            db_type: rec.db_type.clone(),
            host: rec.host.clone(),
            port: rec.port,
            username: rec.username.clone(),
            database: rec.database_name.clone(),
            ssh_host_id: rec.ssh_host_id,
            ssl_mode: rec.ssl_mode.clone(),
            kube_context: rec.kube_context.clone(),
            kube_namespace: rec.kube_namespace.clone(),
            kube_service: rec.kube_service.clone(),
            kube_port: rec.kube_port,
            password_digest: digest,
        }
    }
}

struct PooledMysql {
    session: MysqlSession,
    _kube_guard: Option<LoopbackTunnelGuard>,
    created_at: Instant,
    last_used: Instant,
}

struct PooledPg {
    session: PgSession,
    _kube_guard: Option<LoopbackTunnelGuard>,
    created_at: Instant,
    last_used: Instant,
}

static MYSQL_POOL: OnceLock<Mutex<HashMap<DbPoolKey, VecDeque<PooledMysql>>>> = OnceLock::new();
static PG_POOL: OnceLock<Mutex<HashMap<DbPoolKey, VecDeque<PooledPg>>>> = OnceLock::new();

fn mysql_pool() -> &'static Mutex<HashMap<DbPoolKey, VecDeque<PooledMysql>>> {
    MYSQL_POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pg_pool() -> &'static Mutex<HashMap<DbPoolKey, VecDeque<PooledPg>>> {
    PG_POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Open a transport stream (Direct TCP, pooled SSH `direct-tcpip`, or K8s Service loopback)
/// returning the stream, optional K8s guard, and per-stage tunnel timing.
pub(crate) async fn open_db_transport_stream(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
) -> Result<(Box<dyn AsyncSqlStream>, Option<LoopbackTunnelGuard>, ssh_tunnel::TunnelAcquireTiming), String> {
    if !rec.kube_service.trim().is_empty() {
        let t0 = Instant::now();
        let ch = InfraChannel::KubeService {
            kube_context: rec.kube_context.clone(),
            namespace: if rec.kube_namespace.trim().is_empty() {
                "default".into()
            } else {
                rec.kube_namespace.clone()
            },
            service: rec.kube_service.clone(),
            port: if rec.kube_port > 0 { rec.kube_port } else { rec.port },
        };
        if let InfraChannel::KubeService {
            kube_context,
            namespace,
            service,
            port,
        } = ch
        {
            let guard = start_kube_service_loopback(&kube_context, &namespace, &service, port).await?;
            let addr = format!("127.0.0.1:{}", guard.local_port);
            let tcp = tokio::time::timeout(Duration::from_secs(8), TcpStream::connect(&addr))
                .await
                .map_err(|_| format!("连接 K8s 本地转发端口 {addr} 超时。"))?
                .map_err(|e| format!("连接 K8s 本地转发端口 {addr} 失败：{e}"))?;
            let _ = tcp.set_nodelay(true);
            return Ok((
                Box::new(tcp),
                Some(guard),
                ssh_tunnel::TunnelAcquireTiming {
                    queue_ms: 0,
                    tunnel_ms: t0.elapsed().as_millis() as u64,
                    tunnel_reused: false,
                },
            ));
        }
    }

    if let Some(ssh_host_id) = rec.ssh_host_id {
        let (stream, timing) =
            ssh_tunnel::open_pooled_direct_tcpip_stream(store, ssh_host_id, &rec.host, rec.port)
                .await?;
        return Ok((stream, None, timing));
    }

    let t0 = Instant::now();
    let addr = format!("{}:{}", rec.host, rec.port);
    let tcp = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("连接数据库 {addr} 超时（10s）。"))?
        .map_err(|e| format!("连接数据库 {addr} 失败：{e}"))?;
    let _ = tcp.set_nodelay(true);
    Ok((
        Box::new(tcp),
        None,
        ssh_tunnel::TunnelAcquireTiming {
            queue_ms: 0,
            tunnel_ms: t0.elapsed().as_millis() as u64,
            tunnel_reused: false,
        },
    ))
}

fn spawn_close_mysql(entry: PooledMysql) {
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(async move {
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, entry.session.close()).await;
            drop(entry._kube_guard);
        });
    }
}

fn spawn_close_pg(entry: PooledPg) {
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(async move {
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, entry.session.close()).await;
            drop(entry._kube_guard);
        });
    }
}

fn prune_expired_mysql(map: &mut HashMap<DbPoolKey, VecDeque<PooledMysql>>, now: Instant) -> Vec<PooledMysql> {
    let mut dropped = Vec::new();
    map.retain(|_, q| {
        let mut kept = VecDeque::with_capacity(q.len());
        while let Some(item) = q.pop_front() {
            if now.duration_since(item.last_used) < IDLE_TTL
                && now.duration_since(item.created_at) < MAX_LIFETIME
            {
                kept.push_back(item);
            } else {
                dropped.push(item);
            }
        }
        *q = kept;
        !q.is_empty()
    });
    dropped
}

fn prune_expired_pg(map: &mut HashMap<DbPoolKey, VecDeque<PooledPg>>, now: Instant) -> Vec<PooledPg> {
    let mut dropped = Vec::new();
    map.retain(|_, q| {
        let mut kept = VecDeque::with_capacity(q.len());
        while let Some(item) = q.pop_front() {
            if now.duration_since(item.last_used) < IDLE_TTL
                && now.duration_since(item.created_at) < MAX_LIFETIME
            {
                kept.push_back(item);
            } else {
                dropped.push(item);
            }
        }
        *q = kept;
        !q.is_empty()
    });
    dropped
}

fn pop_mysql(key: &DbPoolKey) -> Option<PooledMysql> {
    let (res, dropped) = {
        let mut map = mysql_pool().lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let dropped = prune_expired_mysql(&mut map, now);
        let item = map.get_mut(key).and_then(VecDeque::pop_front);
        if map.get(key).is_some_and(VecDeque::is_empty) {
            map.remove(key);
        }
        (item, dropped)
    };
    for item in dropped {
        spawn_close_mysql(item);
    }
    res
}

fn put_mysql(key: DbPoolKey, mut entry: PooledMysql) {
    if entry.session.in_transaction {
        spawn_close_mysql(entry);
        return;
    }
    let now = Instant::now();
    entry.last_used = now;
    let dropped = {
        let mut map = mysql_pool().lock().unwrap_or_else(|e| e.into_inner());
        let mut dropped = prune_expired_mysql(&mut map, now);
        let q = map.entry(key).or_default();
        if q.len() >= MAX_IDLE_PER_KEY {
            if let Some(oldest) = q.pop_front() {
                dropped.push(oldest);
            }
        }
        q.push_back(entry);
        dropped
    };
    for item in dropped {
        spawn_close_mysql(item);
    }
}

fn pop_pg(key: &DbPoolKey) -> Option<PooledPg> {
    let (res, dropped) = {
        let mut map = pg_pool().lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let dropped = prune_expired_pg(&mut map, now);
        let item = map.get_mut(key).and_then(VecDeque::pop_front);
        if map.get(key).is_some_and(VecDeque::is_empty) {
            map.remove(key);
        }
        (item, dropped)
    };
    for item in dropped {
        spawn_close_pg(item);
    }
    res
}

fn put_pg(key: DbPoolKey, mut entry: PooledPg) {
    if entry.session.in_transaction {
        spawn_close_pg(entry);
        return;
    }
    let now = Instant::now();
    entry.last_used = now;
    let dropped = {
        let mut map = pg_pool().lock().unwrap_or_else(|e| e.into_inner());
        let mut dropped = prune_expired_pg(&mut map, now);
        let q = map.entry(key).or_default();
        if q.len() >= MAX_IDLE_PER_KEY {
            if let Some(oldest) = q.pop_front() {
                dropped.push(oldest);
            }
        }
        q.push_back(entry);
        dropped
    };
    for item in dropped {
        spawn_close_pg(item);
    }
}

/// Evict all idle pooled SQL connections (including their K8s loopback tunnel guards)
/// on OS sleep/wake, network change, or clean application exit. Active in-flight queries
/// and interactive transactions are untouched.
pub fn evict_all_idle() {
    let mut dropped_mysql = Vec::new();
    if let Ok(mut map) = mysql_pool().lock() {
        for (_, mut q) in map.drain() {
            dropped_mysql.extend(q.drain(..));
        }
    }
    for item in dropped_mysql {
        spawn_close_mysql(item);
    }

    let mut dropped_pg = Vec::new();
    if let Ok(mut map) = pg_pool().lock() {
        for (_, mut q) in map.drain() {
            dropped_pg.extend(q.drain(..));
        }
    }
    for item in dropped_pg {
        spawn_close_pg(item);
    }
}

/// Evict all pooled SQL sessions for a connection (called on connection edit/delete).
pub fn invalidate_connection(connection_id: &str) {
    let mut dropped_mysql = Vec::new();
    if let Ok(mut map) = mysql_pool().lock() {
        map.retain(|k, q| {
            if k.connection_id == connection_id {
                dropped_mysql.extend(q.drain(..));
                false
            } else {
                true
            }
        });
    }
    for item in dropped_mysql {
        spawn_close_mysql(item);
    }

    let mut dropped_pg = Vec::new();
    if let Ok(mut map) = pg_pool().lock() {
        map.retain(|k, q| {
            if k.connection_id == connection_id {
                dropped_pg.extend(q.drain(..));
                false
            } else {
                true
            }
        });
    }
    for item in dropped_pg {
        spawn_close_pg(item);
    }
}

/// Execute a MySQL query using a pooled session (and pooled SSH tunnel), recording per-stage timings.
pub(crate) async fn execute_mysql_pooled(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    sql: &str,
) -> Result<SqlQueryResult, String> {
    let total_started = Instant::now();
    let key = DbPoolKey::from_record(rec, password);

    let mut acquired: Option<PooledMysql> = None;
    let mut queue_ms = 0u64;
    let mut tunnel_ms = 0u64;
    let mut db_connect_ms = 0u64;
    let mut tunnel_reused = false;
    let mut pool_reused = false;

    while let Some(mut candidate) = pop_mysql(&key) {
        let ping_started = Instant::now();
        let alive = tokio::time::timeout(PING_TIMEOUT, candidate.session.ping())
            .await
            .map(|r| r.is_ok())
            .unwrap_or(false);
        if alive {
            db_connect_ms = ping_started.elapsed().as_millis() as u64;
            pool_reused = true;
            tunnel_reused = rec.ssh_host_id.is_some();
            acquired = Some(candidate);
            break;
        }
        spawn_close_mysql(candidate);
    }

    let mut entry = match acquired {
        Some(e) => e,
        None => {
            let (stream, guard, t_timing) = open_db_transport_stream(store, rec).await?;
            queue_ms = t_timing.queue_ms;
            tunnel_ms = t_timing.tunnel_ms;
            tunnel_reused = t_timing.tunnel_reused;
            let conn_started = Instant::now();
            let session = tokio::time::timeout(
                Duration::from_secs(12),
                MysqlSession::connect(stream, rec, password),
            )
            .await
            .map_err(|_| "MySQL 握手认证超时（12s）。".to_string())??;
            db_connect_ms = conn_started.elapsed().as_millis() as u64;
            let now = Instant::now();
            PooledMysql {
                session,
                _kube_guard: guard,
                created_at: now,
                last_used: now,
            }
        }
    };

    let sql_started = Instant::now();
    let res = tokio::time::timeout(DB_OP_TIMEOUT, entry.session.query(sql)).await;
    let sql_ms = sql_started.elapsed().as_millis() as u64;

    match res {
        Ok(Ok(mut out)) => {
            put_mysql(key, entry);
            out.timing = Some(SqlTiming {
                queue_ms,
                tunnel_ms,
                db_connect_ms,
                sql_ms,
                total_ms: total_started.elapsed().as_millis() as u64,
                tunnel_reused,
                pool_reused,
            });
            Ok(out)
        }
        Ok(Err(err)) => {
            // SQL-level error (e.g. syntax/permission) leaves MySQL protocol synchronized,
            // only drop if transport error; safest default is dropping on error to avoid state leak.
            spawn_close_mysql(entry);
            Err(err)
        }
        Err(_) => {
            drop(entry);
            Err("数据库请求执行超时（20s）。".into())
        }
    }
}

/// Execute a PostgreSQL query using a pooled session (and pooled SSH tunnel), recording per-stage timings.
pub(crate) async fn execute_pg_pooled(
    store: &Mutex<Store>,
    rec: &DbConnectionRecord,
    password: &str,
    sql: &str,
) -> Result<SqlQueryResult, String> {
    let total_started = Instant::now();
    let key = DbPoolKey::from_record(rec, password);

    let mut acquired: Option<PooledPg> = None;
    let mut queue_ms = 0u64;
    let mut tunnel_ms = 0u64;
    let mut db_connect_ms = 0u64;
    let mut tunnel_reused = false;
    let mut pool_reused = false;

    while let Some(mut candidate) = pop_pg(&key) {
        let ping_started = Instant::now();
        let alive = tokio::time::timeout(PING_TIMEOUT, candidate.session.ping())
            .await
            .map(|r| r.is_ok())
            .unwrap_or(false);
        if alive {
            db_connect_ms = ping_started.elapsed().as_millis() as u64;
            pool_reused = true;
            tunnel_reused = rec.ssh_host_id.is_some();
            acquired = Some(candidate);
            break;
        }
        spawn_close_pg(candidate);
    }

    let mut entry = match acquired {
        Some(e) => e,
        None => {
            let (stream, guard, t_timing) = open_db_transport_stream(store, rec).await?;
            queue_ms = t_timing.queue_ms;
            tunnel_ms = t_timing.tunnel_ms;
            tunnel_reused = t_timing.tunnel_reused;
            let conn_started = Instant::now();
            let session = tokio::time::timeout(
                Duration::from_secs(12),
                PgSession::connect(stream, rec, password),
            )
            .await
            .map_err(|_| "PostgreSQL 握手认证超时（12s）。".to_string())??;
            db_connect_ms = conn_started.elapsed().as_millis() as u64;
            let now = Instant::now();
            PooledPg {
                session,
                _kube_guard: guard,
                created_at: now,
                last_used: now,
            }
        }
    };

    let sql_started = Instant::now();
    let res = tokio::time::timeout(DB_OP_TIMEOUT, entry.session.query(sql)).await;
    let sql_ms = sql_started.elapsed().as_millis() as u64;

    match res {
        Ok(Ok(mut out)) => {
            put_pg(key, entry);
            out.timing = Some(SqlTiming {
                queue_ms,
                tunnel_ms,
                db_connect_ms,
                sql_ms,
                total_ms: total_started.elapsed().as_millis() as u64,
                tunnel_reused,
                pool_reused,
            });
            Ok(out)
        }
        Ok(Err(err)) => {
            spawn_close_pg(entry);
            Err(err)
        }
        Err(_) => {
            drop(entry);
            Err("数据库请求执行超时（20s）。".into())
        }
    }
}
