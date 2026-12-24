use super::*;

pub(super) fn build_tool_specs(
    has_log_dirs: bool,
    db_targets: &[DbTarget],
    enable_docker: bool,
    enable_kube: bool,
    allow_custom_exec: bool,
    ssh_targets: &[String],
) -> Vec<ToolSpec> {
    let mut specs = vec![
        ToolSpec {
            name: "probe_host_metrics".into(),
            description: "Read-only structured JSON host CPU, load, memory, uptime, and disk metrics."
                .into(),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "probe_host_details".into(),
            description: "Read-only mounts, top 5 CPU/memory processes, and listening ports."
                .into(),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "probe_net_check".into(),
            description: "Concurrent pure-Rust TCP/HTTP/HTTPS connectivity & latency checks (cloud metadata blocked)."
                .into(),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "targets": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 24,
                        "items": {
                            "type": "object",
                            "properties": {
                                "host": { "type": "string" },
                                "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                                "scheme": { "type": "string", "enum": ["tcp", "http", "https"], "default": "tcp" },
                                "path": { "type": "string", "default": "/" },
                                "timeout_ms": { "type": "integer", "minimum": 200, "maximum": 5000, "default": 2000 }
                            },
                            "required": ["host", "port"]
                        }
                    }
                },
                "required": ["targets"]
            }),
        },
        ToolSpec {
            name: "probe_services_ro".into(),
            description: "Read-only bare-metal services (systemd/pm2/supervisor/launchd), journalctl service_logs, top processes with runtime classification, listening ports, JVM (jps/jstat/jstack), and kernel OOM/kill events."
                .into(),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["services", "service_logs", "processes", "ports", "jvm", "oom"]
                    },
                    "service": { "type": "string", "description": "systemd unit name for service_logs" },
                    "pid": { "type": "integer", "description": "Optional Java PID for jvm inspection" },
                    "tail": { "type": "integer", "minimum": 1, "maximum": 500, "default": 150 },
                    "grep": { "type": "string", "description": "Optional case-insensitive filter for logs" }
                },
                "required": ["action"]
            }),
        },
        ToolSpec {
            name: "probe_exec_readonly".into(),
            description: "Execute strictly whitelisted read-only ops commands (no shell pipes)."
                .into(),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Whitelisted diagnostic command" }
                },
                "required": ["command"]
            }),
        },
    ];

    specs.extend(service_report::specs(ssh_targets));

    if has_log_dirs {
        specs.push(ToolSpec {
            name: "probe_read_log".into(),
            description: "Tail (max 500 lines) or grep a file inside whitelisted --allow-log dirs."
                .into(),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "mode": { "type": "string", "enum": ["tail", "grep"], "default": "tail" },
                    "lines": { "type": "integer", "minimum": 1, "maximum": 500 },
                    "pattern": { "type": "string" },
                    "case_insensitive": { "type": "boolean" },
                    "max_matches": { "type": "integer", "minimum": 1, "maximum": 200 }
                },
                "required": ["path"]
            }),
        });
    }

    if !db_targets.is_empty() {
        // Expose ONLY alias & engine — never host, port, username, or credentials!
        let aliases_desc = db_targets
            .iter()
            .map(|t| format!("{} ({})", t.alias, t.engine))
            .collect::<Vec<_>>()
            .join(", ");
        specs.push(ToolSpec {
            name: "probe_db_inspect".into(),
            description: format!(
                "Structured read-only database diagnostics (MySQL/PostgreSQL/Redis). Aliases: {aliases_desc}"
            ),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "alias": { "type": "string", "description": "Configured DB alias or engine" },
                    "action": {
                        "type": "string",
                        "description": "MySQL: overview|processlist|locks|databases|tables|innodb_status|slow_vars|explain; Postgres: overview|activity|locks|databases|tables|indexes|explain; Redis: overview|slowlog|clients|latency|keyspace"
                    },
                    "database": { "type": "string" },
                    "sql": { "type": "string", "description": "Read-only SQL statement for action='explain'" }
                },
                "required": ["action"]
            }),
        });
        specs.push(ToolSpec {
            name: "probe_sql_readonly".into(),
            description: format!(
                "Execute strictly validated read-only SQL/Redis query (alias: probe_db_query; max 200 rows). Aliases: {aliases_desc}"
            ),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "alias": { "type": "string" },
                    "target": { "type": "string" },
                    "query": { "type": "string" },
                    "sql": { "type": "string" },
                    "command": { "type": "string" },
                    "max_rows": { "type": "integer", "minimum": 1, "maximum": 200 }
                }
            }),
        });
    }

    if enable_docker {
        specs.push(ToolSpec {
            name: "probe_docker_readonly".into(),
            description: "Read-only docker/podman/nerdctl ps, stats, compose_ls, logs (with since/grep), inspect (env redacted), and top (alias: probe_docker_ro)."
                .into(),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["ps", "stats", "compose_ls", "logs", "inspect", "top"] },
                    "container": { "type": "string" },
                    "target": { "type": "string" },
                    "tail": { "type": "integer", "minimum": 1, "maximum": 500 },
                    "since": { "type": "string" },
                    "grep": { "type": "string" }
                },
                "required": ["action"]
            }),
        });
    }

    if enable_kube {
        specs.push(ToolSpec {
            name: "probe_kube_readonly".into(),
            description: "Read-only kubectl diagnostics with compact JSON output (Secrets strictly blocked; alias: probe_kube_ro)."
                .into(),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["contexts", "namespaces", "nodes", "pods", "deployments", "services", "events", "logs", "describe", "top_nodes", "top_pods", "get"]
                    },
                    "namespace": { "type": "string" },
                    "all_namespaces": { "type": "boolean" },
                    "resource": { "type": "string" },
                    "name": { "type": "string" },
                    "container": { "type": "string" },
                    "previous": { "type": "boolean" },
                    "tail": { "type": "integer", "minimum": 1, "maximum": 500 },
                    "context": { "type": "string" }
                },
                "required": ["action"]
            }),
        });
    }

    if !ssh_targets.is_empty() {
        specs.push(ToolSpec {
            name: "probe_cluster_ssh_ro".into(),
            description: format!(
                "Opt-in read-only preset fleet fan-out over SSH. Allowed targets: {}",
                ssh_targets.join(", ")
            ),
            read_only: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "targets": {
                        "type": "array", "items": { "type": "string", "enum": ssh_targets },
                        "minItems": 1, "maxItems": 32, "uniqueItems": true
                    },
                    "preset": {
                        "type": "string",
                        "enum": ["metrics", "top_procs", "docker_ps", "disk", "ports", "log_tail", "log_grep"]
                    },
                    "path": { "type": "string" },
                    "pattern": { "type": "string" },
                    "lines": { "type": "integer", "minimum": 1, "maximum": 200 }
                },
                "required": ["preset"]
            }),
        });
    }

    if allow_custom_exec {
        specs.push(ToolSpec {
            name: "probe_exec_custom".into(),
            description:
                "Execute custom diagnostic shell command (standard mode + --allow-custom-exec only)."
                    .into(),
            read_only: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string" }
                },
                "required": ["command"]
            }),
        });
    }

    specs
}
