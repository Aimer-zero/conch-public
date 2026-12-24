//! Versioned SQLite schema migrations driven by `PRAGMA user_version`.
//!
//! Pre-versioned Conch databases start at `user_version = 0`; each migration step is
//! idempotent so upgrading legacy v0 databases preserves all existing user rows, while
//! already-current databases skip all DDL checks in O(1) on startup.

use super::Store;
use crate::error::{AppError, AppResult};
use rusqlite::Connection;

pub const CURRENT_SCHEMA_VERSION: u32 = 12;

pub fn schema_version(conn: &Connection) -> AppResult<u32> {
    let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok(version)
}

fn set_schema_version(conn: &Connection, version: u32) -> AppResult<()> {
    conn.execute_batch(&format!("PRAGMA user_version = {version};"))?;
    Ok(())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> AppResult<bool> {
    let mut stmt = conn.prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name=?2")?;
    Ok(stmt.exists([table, column])?)
}

fn ensure_column(conn: &Connection, table: &str, column: &str, ddl: &str) -> AppResult<()> {
    if !has_column(conn, table, column)? {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {ddl}"), [])?;
    }
    Ok(())
}

fn current_schema_intact(conn: &Connection) -> bool {
    conn.prepare("SELECT key_path, keepalive_enabled, jump_host_id, env, auto_record, legacy_crypto, mosh_mode, bastion_single_pty, certificate_path, forward_x11, file_transfer_mode, proxy_username, encoding, backspace_sequence, disable_monitoring, local_cmd_pre_connect, local_cmd_post_connect, local_cmd_pre_disconnect, session_log_mode, session_log_dir, session_log_auto_filename, jump_host_ids, credential_id, protocol, telnet_line_ending, serial_config, rdp_options, vnc_options, expect_rules FROM hosts LIMIT 0")
        .is_ok()
        && conn
            .prepare("SELECT host, port, fingerprint, key_type, updated_at FROM known_hosts LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, name, db_type, host, port, username, database_name, file_path, ssl_mode, ssh_host_id, options_json, env_tag, read_only, kube_context, kube_namespace, kube_service, kube_port FROM db_connections LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, connection_id, title, sql, is_favorite, duration_ms, created_at FROM sql_saved_queries LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, name, provider, endpoint, region, bucket, access_key, path_style, ssl_mode, ssh_host_id, env_tag, options_json FROM object_storage_connections LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, group_name, name, protocol, method, url, headers_json, body, auth_type, channel_kind, ssh_host_id, kube_context, kube_namespace, kube_service, kube_port, env_tag, options_json FROM http_saved_requests LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, category, kind, name, endpoint, port, username, namespace, ssl_mode, channel_kind, ssh_host_id, kube_context, kube_namespace, kube_service, kube_port, env_tag, read_only, options_json FROM infra_connections LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, name, patterns, public_key, fingerprint, revoked, created_at FROM ssh_host_cas LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, name, credential_type, username, key_path, certificate_path, sync_enabled FROM credentials LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, name, parent_id, sort_order FROM snippet_groups LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, name, content, group_id, tags_json, params_json FROM snippet_items LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, name, parent_id, sort_order FROM note_groups LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, title, content, plain_text, group_id, host_id, note_type, tags_json FROM notes LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT scope, custom_title FROM agent_sessions LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT protocol, api_version, proxy_url, prompt_caching FROM providers LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, name, env, description, owner, entry_url, tags_json, confirmed, updated_at FROM service_topologies LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, service_id, source_kind, source_id, source_label, target_kind, target_id, target_label, relation, source_origin, confirmed, metadata_json, updated_at FROM topology_edges LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, title, scope_label, service_id, severity, summary_json, created_at FROM ops_incident_snapshots LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, title, env, state, plan_json, created_at, updated_at FROM ops_change_plans LIMIT 0")
            .is_ok()
        && conn
            .prepare("SELECT id, title, service_name, env, status, record_json, created_at, updated_at FROM ops_investigations LIMIT 0")
            .is_ok()
}

pub fn run_migrations(store: &Store) -> AppResult<()> {
    let current = schema_version(&store.conn)?;
    if current > CURRENT_SCHEMA_VERSION {
        return Err(AppError::conflict(format!(
            "数据库 schema 版本（v{current}）高于当前 Conch 支持的版本（v{CURRENT_SCHEMA_VERSION}），请升级应用后再打开。"
        )));
    }
    if current == CURRENT_SCHEMA_VERSION && current_schema_intact(&store.conn) {
        return Ok(());
    }

    if current < 1 || !current_schema_intact(&store.conn) {
        migrate_v1(&store.conn)?;
        if current < 1 {
            set_schema_version(&store.conn, 1)?;
        }
    }

    if current < 2 {
        migrate_v2(store)?;
        set_schema_version(&store.conn, 2)?;
    }

    if current < 3 {
        migrate_v3(&store.conn)?;
        set_schema_version(&store.conn, 3)?;
    }

    if current < 4 {
        migrate_v4(&store.conn)?;
        set_schema_version(&store.conn, 4)?;
    }

    if current < 5 {
        migrate_v5(&store.conn)?;
        set_schema_version(&store.conn, 5)?;
    }

    if current < 6 {
        migrate_v6(&store.conn)?;
        set_schema_version(&store.conn, 6)?;
    }

    if current < 7 {
        migrate_v7(&store.conn)?;
        set_schema_version(&store.conn, 7)?;
    }

    if current < 8 {
        migrate_v8(&store.conn)?;
        set_schema_version(&store.conn, 8)?;
    }

    if current < 9 {
        migrate_v8(&store.conn)?;
        migrate_v9(&store.conn)?;
        set_schema_version(&store.conn, 9)?;
    }

    if current < 10 {
        migrate_v8(&store.conn)?;
        migrate_v9(&store.conn)?;
        migrate_v10(&store.conn)?;
        set_schema_version(&store.conn, 10)?;
    }

    if current < 11 {
        migrate_v8(&store.conn)?;
        migrate_v9(&store.conn)?;
        migrate_v10(&store.conn)?;
        migrate_v11(&store.conn)?;
        set_schema_version(&store.conn, 11)?;
    }

    if current < 12 || !current_schema_intact(&store.conn) {
        migrate_v8(&store.conn)?;
        migrate_v9(&store.conn)?;
        migrate_v10(&store.conn)?;
        migrate_v11(&store.conn)?;
        migrate_v12(&store.conn)?;
        set_schema_version(&store.conn, 12)?;
    }

    Ok(())
}

/// v1: Core tables + legacy pre-versioned column upgrades (`hosts`, `agent_sessions`, `providers`).
fn migrate_v1(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS hosts(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            alias TEXT NOT NULL,
            host TEXT NOT NULL,
            port INTEGER NOT NULL DEFAULT 22,
            username TEXT NOT NULL,
            auth_type TEXT NOT NULL DEFAULT 'password',
            group_name TEXT NOT NULL DEFAULT '',
            sort_order INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            bastion_single_pty INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS settings(
            key TEXT PRIMARY KEY, value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS terminal_history(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            scope TEXT NOT NULL, command TEXT NOT NULL,
            UNIQUE(scope, command)
        );
        CREATE TABLE IF NOT EXISTS sftp_jobs(
            id TEXT PRIMARY KEY, scope TEXT NOT NULL, job_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS transfer_records(
            id TEXT PRIMARY KEY, record_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS editor_drafts(
            scope TEXT NOT NULL, path TEXT NOT NULL, original_json TEXT NOT NULL,
            text TEXT NOT NULL, updated_at INTEGER NOT NULL,
            PRIMARY KEY(scope, path)
        );
        CREATE TABLE IF NOT EXISTS known_hosts(
            host TEXT NOT NULL, port INTEGER NOT NULL, fingerprint TEXT NOT NULL,
            updated_at TEXT NOT NULL DEFAULT (datetime('now')),
            PRIMARY KEY (host, port)
        );
        CREATE TABLE IF NOT EXISTS agent_sessions(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            host_id INTEGER NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            mode TEXT NOT NULL DEFAULT 'manual',
            model TEXT NOT NULL DEFAULT '',
            tokens_total INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS agent_messages(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id INTEGER NOT NULL,
            role TEXT NOT NULL,
            content_json TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS batch_records(
            id TEXT PRIMARY KEY, kind TEXT NOT NULL, title TEXT NOT NULL,
            created_at TEXT NOT NULL, data TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS batch_records_created_id ON batch_records(created_at DESC,id DESC);
        CREATE TABLE IF NOT EXISTS compose_deployments(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project TEXT NOT NULL COLLATE NOCASE,
            environment TEXT NOT NULL COLLATE NOCASE,
            target TEXT NOT NULL,
            source TEXT NOT NULL,
            UNIQUE(project, environment), UNIQUE(target, source)
        );
        CREATE TABLE IF NOT EXISTS compose_releases(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            deployment_id INTEGER NOT NULL,
            epoch TEXT NOT NULL,
            phase TEXT NOT NULL,
            data TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS compose_releases_environment ON compose_releases(deployment_id, id DESC);
        CREATE UNIQUE INDEX IF NOT EXISTS compose_releases_running ON compose_releases(deployment_id)
            WHERE phase IN ('applying', 'recovering');
        CREATE TABLE IF NOT EXISTS audit_log(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id INTEGER NOT NULL,
            command TEXT NOT NULL,
            level TEXT NOT NULL,
            reason TEXT NOT NULL,
            action TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE INDEX IF NOT EXISTS audit_log_created_at ON audit_log(created_at DESC);
        CREATE INDEX IF NOT EXISTS audit_log_level ON audit_log(level);
        CREATE INDEX IF NOT EXISTS audit_log_session_id ON audit_log(session_id);
        CREATE TABLE IF NOT EXISTS ops_playbooks(
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            category TEXT NOT NULL DEFAULT 'custom',
            description TEXT NOT NULL DEFAULT '',
            prompt TEXT NOT NULL,
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS ssh_tunnels(
            id TEXT PRIMARY KEY,
            host_id INTEGER NOT NULL,
            label TEXT NOT NULL,
            mode TEXT NOT NULL DEFAULT 'local',
            local_port INTEGER NOT NULL DEFAULT 0,
            remote_host TEXT NOT NULL DEFAULT '127.0.0.1',
            remote_port INTEGER NOT NULL DEFAULT 0,
            auto_start INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS scheduled_jobs(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            schedule_kind TEXT NOT NULL,
            schedule_expr TEXT NOT NULL,
            catch_up_on_wake INTEGER NOT NULL DEFAULT 1,
            expires_at INTEGER,
            target_kind TEXT NOT NULL,
            target_ids_json TEXT NOT NULL DEFAULT '[]',
            action_kind TEXT NOT NULL,
            action_payload_json TEXT NOT NULL DEFAULT '{}',
            notify_policy TEXT NOT NULL DEFAULT 'on_anomaly',
            ai_summary INTEGER NOT NULL DEFAULT 0,
            webhook_ids_json TEXT NOT NULL DEFAULT '[]',
            last_run_at INTEGER,
            next_run_at INTEGER,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS scheduled_runs(
            id TEXT PRIMARY KEY,
            job_id TEXT NOT NULL,
            job_name TEXT NOT NULL DEFAULT '',
            trigger_kind TEXT NOT NULL,
            status TEXT NOT NULL,
            summary TEXT NOT NULL,
            detail_json TEXT NOT NULL,
            ai_summary_text TEXT,
            started_at INTEGER NOT NULL,
            finished_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS scheduled_runs_started ON scheduled_runs(started_at DESC);
        CREATE TABLE IF NOT EXISTS webhook_channels(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            kind TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS providers(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE,
            base_url TEXT NOT NULL,
            model TEXT NOT NULL,
            protocol TEXT NOT NULL DEFAULT 'openai',
            api_version TEXT NOT NULL DEFAULT '',
            proxy_url TEXT NOT NULL DEFAULT '',
            prompt_caching INTEGER NOT NULL DEFAULT 1
        );
        CREATE TABLE IF NOT EXISTS ssh_host_cas(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL DEFAULT '',
            patterns TEXT NOT NULL,
            public_key TEXT NOT NULL,
            fingerprint TEXT NOT NULL,
            revoked INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;

    for (col, ddl) in [
        ("key_path", "TEXT NOT NULL DEFAULT ''"),
        ("keepalive_enabled", "INTEGER NOT NULL DEFAULT 1"),
        ("keepalive_interval_secs", "INTEGER NOT NULL DEFAULT 30"),
        ("keepalive_max", "INTEGER NOT NULL DEFAULT 3"),
        ("connect_timeout_secs", "INTEGER NOT NULL DEFAULT 15"),
        ("auth_timeout_secs", "INTEGER NOT NULL DEFAULT 30"),
        ("jump_host_id", "INTEGER"),
        ("env", "TEXT NOT NULL DEFAULT ''"),
        ("forward_agent", "INTEGER NOT NULL DEFAULT 0"),
        ("proxy_type", "TEXT NOT NULL DEFAULT ''"),
        ("proxy_host", "TEXT NOT NULL DEFAULT ''"),
        ("proxy_port", "INTEGER NOT NULL DEFAULT 0"),
        ("proxy_command", "TEXT NOT NULL DEFAULT ''"),
        ("proxy_username", "TEXT NOT NULL DEFAULT ''"),
        ("auto_record", "INTEGER NOT NULL DEFAULT 0"),
        ("legacy_crypto", "INTEGER NOT NULL DEFAULT 0"),
        ("mosh_mode", "TEXT NOT NULL DEFAULT 'off'"),
        ("bastion_single_pty", "INTEGER NOT NULL DEFAULT 0"),
        ("certificate_path", "TEXT NOT NULL DEFAULT ''"),
        ("forward_x11", "TEXT NOT NULL DEFAULT 'off'"),
        ("file_transfer_mode", "TEXT NOT NULL DEFAULT 'auto'"),
    ] {
        ensure_column(conn, "hosts", col, ddl)?;
    }

    for (col, ddl) in [
        ("scope", "TEXT NOT NULL DEFAULT ''"),
        ("custom_title", "TEXT NOT NULL DEFAULT ''"),
    ] {
        ensure_column(conn, "agent_sessions", col, ddl)?;
    }

    for (col, ddl) in [
        ("protocol", "TEXT NOT NULL DEFAULT 'openai'"),
        ("api_version", "TEXT NOT NULL DEFAULT ''"),
        ("proxy_url", "TEXT NOT NULL DEFAULT ''"),
        ("prompt_caching", "INTEGER NOT NULL DEFAULT 1"),
    ] {
        ensure_column(conn, "providers", col, ddl)?;
    }

    Ok(())
}

/// v2: Scheduler v2 alerting/metrics, FinOps LLM usage analytics, MCP clients, and DAG runbooks.
fn migrate_v2(store: &Store) -> AppResult<()> {
    store
        .ensure_scheduler_v2_schema()
        .map_err(AppError::database)?;
    store.ensure_usage_schema().map_err(AppError::database)?;
    crate::mcp_client::ensure_schema(store).map_err(AppError::database)?;
    crate::runbooks::ensure_schema(store).map_err(AppError::database)?;
    Ok(())
}

/// v3: Per-host opt-in legacy SSH algorithm compatibility (`legacy_crypto`).
fn migrate_v3(conn: &Connection) -> AppResult<()> {
    ensure_column(conn, "hosts", "legacy_crypto", "INTEGER NOT NULL DEFAULT 0")?;
    Ok(())
}

/// v4: Per-host Mosh UDP roaming mode (`mosh_mode`: off | auto | force).
fn migrate_v4(conn: &Connection) -> AppResult<()> {
    ensure_column(conn, "hosts", "mosh_mode", "TEXT NOT NULL DEFAULT 'off'")?;
    Ok(())
}

/// v5: Per-host Bastion Single-PTY compatibility mode (`bastion_single_pty`).
fn migrate_v5(conn: &Connection) -> AppResult<()> {
    ensure_column(
        conn,
        "hosts",
        "bastion_single_pty",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    Ok(())
}

/// v6: Enterprise SSH PKI (`certificate_path`, `ssh_host_cas`), X11 forwarding (`forward_x11`),
/// and file transfer protocol preference (`file_transfer_mode`).
fn migrate_v6(conn: &Connection) -> AppResult<()> {
    ensure_column(conn, "hosts", "certificate_path", "TEXT NOT NULL DEFAULT ''")?;
    ensure_column(conn, "hosts", "forward_x11", "TEXT NOT NULL DEFAULT 'off'")?;
    ensure_column(
        conn,
        "hosts",
        "file_transfer_mode",
        "TEXT NOT NULL DEFAULT 'auto'",
    )?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS ssh_host_cas(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL DEFAULT '',
            patterns TEXT NOT NULL,
            public_key TEXT NOT NULL,
            fingerprint TEXT NOT NULL,
            revoked INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

/// v7: proxy account name; passwords remain in the OS credential store.
fn migrate_v7(conn: &Connection) -> AppResult<()> {
    ensure_column(conn, "hosts", "proxy_username", "TEXT NOT NULL DEFAULT ''")
}

/// v8: per-host shell settings, multi-hop jump_host_ids,
/// reusable credentials library, Telnet/Serial config, hierarchical snippets, and nested notes.
fn migrate_v8(conn: &Connection) -> AppResult<()> {
    for (col, ddl) in [
        ("encoding", "TEXT NOT NULL DEFAULT 'UTF-8'"),
        ("backspace_sequence", "TEXT NOT NULL DEFAULT 'DEL'"),
        ("disable_monitoring", "INTEGER NOT NULL DEFAULT 0"),
        ("local_cmd_pre_connect", "TEXT NOT NULL DEFAULT ''"),
        ("local_cmd_post_connect", "TEXT NOT NULL DEFAULT ''"),
        ("local_cmd_pre_disconnect", "TEXT NOT NULL DEFAULT ''"),
        ("session_log_mode", "TEXT NOT NULL DEFAULT 'disabled'"),
        ("session_log_dir", "TEXT NOT NULL DEFAULT ''"),
        ("session_log_auto_filename", "INTEGER NOT NULL DEFAULT 1"),
        ("jump_host_ids", "TEXT NOT NULL DEFAULT ''"),
        ("credential_id", "TEXT NOT NULL DEFAULT ''"),
        ("protocol", "TEXT NOT NULL DEFAULT 'ssh'"),
        ("telnet_line_ending", "TEXT NOT NULL DEFAULT 'CRLF'"),
        ("serial_config", "TEXT NOT NULL DEFAULT ''"),
    ] {
        ensure_column(conn, "hosts", col, ddl)?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS credentials(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            credential_type TEXT NOT NULL DEFAULT 'key',
            username TEXT NOT NULL DEFAULT '',
            key_path TEXT NOT NULL DEFAULT '',
            certificate_path TEXT NOT NULL DEFAULT '',
            sync_enabled INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS snippet_groups(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            parent_id TEXT NOT NULL DEFAULT '',
            sort_order INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS snippet_items(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            content TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            group_id TEXT NOT NULL DEFAULT '',
            tags_json TEXT NOT NULL DEFAULT '[]',
            params_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS note_groups(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            parent_id TEXT NOT NULL DEFAULT '',
            sort_order INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS notes(
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            content TEXT NOT NULL DEFAULT '',
            plain_text TEXT NOT NULL DEFAULT '',
            group_id TEXT NOT NULL DEFAULT '',
            host_id INTEGER,
            note_type TEXT NOT NULL DEFAULT 'markdown',
            tags_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

/// v9: built-in SQL database connections (`db_connections`),
/// VNC/RDP host protocol options (`rdp_options`, `vnc_options`), Bastion Expect auto-login
/// rules (`expect_rules`), and `known_hosts.key_type`.
fn migrate_v9(conn: &Connection) -> AppResult<()> {
    for (col, ddl) in [
        ("rdp_options", "TEXT NOT NULL DEFAULT ''"),
        ("vnc_options", "TEXT NOT NULL DEFAULT ''"),
        ("expect_rules", "TEXT NOT NULL DEFAULT ''"),
    ] {
        ensure_column(conn, "hosts", col, ddl)?;
    }
    ensure_column(conn, "known_hosts", "key_type", "TEXT NOT NULL DEFAULT ''")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS db_connections(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            db_type TEXT NOT NULL DEFAULT 'mysql',
            host TEXT NOT NULL DEFAULT '127.0.0.1',
            port INTEGER NOT NULL DEFAULT 3306,
            username TEXT NOT NULL DEFAULT '',
            database_name TEXT NOT NULL DEFAULT '',
            file_path TEXT NOT NULL DEFAULT '',
            ssl_mode TEXT NOT NULL DEFAULT 'prefer',
            ssh_host_id INTEGER,
            options_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

/// v10: Full Dev+Ops infrastructure expansion — DB env/read-only guard & K8s service tunnel
/// columns, SQL saved queries/history, S3/MinIO/OSS object storage connections, tunneled
/// HTTP/gRPC/WS saved requests, and unified MQ/Observability/Registry connections.
fn migrate_v10(conn: &Connection) -> AppResult<()> {
    for (col, ddl) in [
        ("env_tag", "TEXT NOT NULL DEFAULT ''"),
        ("read_only", "INTEGER NOT NULL DEFAULT 0"),
        ("kube_context", "TEXT NOT NULL DEFAULT ''"),
        ("kube_namespace", "TEXT NOT NULL DEFAULT ''"),
        ("kube_service", "TEXT NOT NULL DEFAULT ''"),
        ("kube_port", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        ensure_column(conn, "db_connections", col, ddl)?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sql_saved_queries(
            id TEXT PRIMARY KEY,
            connection_id TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            sql TEXT NOT NULL,
            is_favorite INTEGER NOT NULL DEFAULT 0,
            duration_ms INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE INDEX IF NOT EXISTS idx_sql_saved_queries_conn
            ON sql_saved_queries(connection_id, is_favorite DESC, created_at DESC);
        CREATE TABLE IF NOT EXISTS object_storage_connections(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            provider TEXT NOT NULL DEFAULT 's3',
            endpoint TEXT NOT NULL,
            region TEXT NOT NULL DEFAULT 'us-east-1',
            bucket TEXT NOT NULL DEFAULT '',
            access_key TEXT NOT NULL DEFAULT '',
            path_style INTEGER NOT NULL DEFAULT 1,
            ssl_mode TEXT NOT NULL DEFAULT 'require',
            ssh_host_id INTEGER,
            env_tag TEXT NOT NULL DEFAULT '',
            options_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS http_saved_requests(
            id TEXT PRIMARY KEY,
            group_name TEXT NOT NULL DEFAULT '',
            name TEXT NOT NULL,
            protocol TEXT NOT NULL DEFAULT 'http',
            method TEXT NOT NULL DEFAULT 'GET',
            url TEXT NOT NULL,
            headers_json TEXT NOT NULL DEFAULT '[]',
            body TEXT NOT NULL DEFAULT '',
            auth_type TEXT NOT NULL DEFAULT 'none',
            channel_kind TEXT NOT NULL DEFAULT 'direct',
            ssh_host_id INTEGER,
            kube_context TEXT NOT NULL DEFAULT '',
            kube_namespace TEXT NOT NULL DEFAULT '',
            kube_service TEXT NOT NULL DEFAULT '',
            kube_port INTEGER NOT NULL DEFAULT 0,
            env_tag TEXT NOT NULL DEFAULT '',
            options_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS infra_connections(
            id TEXT PRIMARY KEY,
            category TEXT NOT NULL,
            kind TEXT NOT NULL,
            name TEXT NOT NULL,
            endpoint TEXT NOT NULL,
            port INTEGER NOT NULL DEFAULT 0,
            username TEXT NOT NULL DEFAULT '',
            namespace TEXT NOT NULL DEFAULT '',
            ssl_mode TEXT NOT NULL DEFAULT 'prefer',
            channel_kind TEXT NOT NULL DEFAULT 'direct',
            ssh_host_id INTEGER,
            kube_context TEXT NOT NULL DEFAULT '',
            kube_namespace TEXT NOT NULL DEFAULT '',
            kube_service TEXT NOT NULL DEFAULT '',
            kube_port INTEGER NOT NULL DEFAULT 0,
            env_tag TEXT NOT NULL DEFAULT '',
            read_only INTEGER NOT NULL DEFAULT 0,
            options_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

/// v11: Service Topology Graph (`service_topologies` + `topology_edges`), cross-layer
/// incident snapshot history (`ops_incident_snapshots`), and durable canary/rollback
/// change plans (`ops_change_plans`).
fn migrate_v11(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_topologies(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            env TEXT NOT NULL DEFAULT 'untagged',
            description TEXT NOT NULL DEFAULT '',
            owner TEXT NOT NULL DEFAULT '',
            entry_url TEXT NOT NULL DEFAULT '',
            tags_json TEXT NOT NULL DEFAULT '[]',
            confirmed INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS topology_edges(
            id TEXT PRIMARY KEY,
            service_id TEXT NOT NULL,
            source_kind TEXT NOT NULL,
            source_id TEXT NOT NULL,
            source_label TEXT NOT NULL,
            target_kind TEXT NOT NULL,
            target_id TEXT NOT NULL,
            target_label TEXT NOT NULL,
            relation TEXT NOT NULL DEFAULT 'depends_on',
            source_origin TEXT NOT NULL DEFAULT 'manual',
            confirmed INTEGER NOT NULL DEFAULT 0,
            metadata_json TEXT NOT NULL DEFAULT '{}',
            updated_at INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_topology_edges_service
            ON topology_edges(service_id);
        CREATE TABLE IF NOT EXISTS ops_incident_snapshots(
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            scope_label TEXT NOT NULL DEFAULT '',
            service_id TEXT NOT NULL DEFAULT '',
            severity TEXT NOT NULL DEFAULT 'ok',
            summary_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE INDEX IF NOT EXISTS idx_ops_incident_snapshots_created
            ON ops_incident_snapshots(created_at DESC);
        CREATE TABLE IF NOT EXISTS ops_change_plans(
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            env TEXT NOT NULL DEFAULT 'untagged',
            state TEXT NOT NULL DEFAULT 'draft',
            plan_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )?;
    Ok(())
}

/// v12: Unified Cross-Module Investigation Sessions (`ops_investigations`) persisted across restarts.
fn migrate_v12(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS ops_investigations(
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            service_name TEXT NOT NULL DEFAULT '',
            env TEXT NOT NULL DEFAULT 'untagged',
            status TEXT NOT NULL DEFAULT 'active',
            record_json TEXT NOT NULL DEFAULT '{}',
            created_at INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_ops_investigations_updated
            ON ops_investigations(updated_at DESC);",
    )?;
    Ok(())
}
