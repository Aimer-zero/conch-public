use super::{
    capture_process, current_hostname, excerpt, split_ssh_target_port, validate_service_name,
    ToolExecutor, ToolSpec, DEFAULT_TOOL_TIMEOUT,
};
use conch_assist_proto::redact_text;
use serde_json::{json, Value};

// Supplied as stdin to a fresh, noninteractive shell on exactly one configured host.
const COLLECT: &str = r#"set -eu
export LC_ALL=C
test "$(uname -s)" = Linux || { echo 'Expected a Linux server' >&2; exit 1; }
hostname
date -u '+%Y-%m-%dT%H:%M:%SZ'
systemctl --no-pager show --property=Id,LoadState,ActiveState,SubState,Result,ExecMainCode,ExecMainStatus,StateChangeTimestamp -- "$1"
printf '%s\n' '--- journal ---'
journalctl --no-pager --utc --output=short-iso --since='30 minutes ago' --lines=80 --unit="$1" || printf '%s\n' 'Journal unavailable / 无法读取服务日志' >&2
"#;

const FAILED: &str = r#"set -eu
export LC_ALL=C SYSTEMD_COLORS=0
test "$(uname -s)" = Linux || { echo 'Expected a Linux server' >&2; exit 1; }
hostname
date -u '+%Y-%m-%dT%H:%M:%SZ'
systemctl --no-pager --no-legend --plain list-units --type=service --state=failed
"#;

pub(super) fn specs(targets: &[String]) -> Vec<ToolSpec> {
    let mut servers: Vec<String> = targets.iter().map(|t| format!("ssh:{t}")).collect();
    if cfg!(target_os = "linux") {
        servers.push("local".into());
    }
    if servers.is_empty() {
        return Vec::new();
    }
    let failed = ToolSpec {
        name: "probe_failed_services".into(),
        description: "List failed systemd services on one authorized Linux server. / 列出指定 Linux 服务器上失败的 systemd 服务。".into(),
        read_only: true,
        input_schema: json!({"type":"object","additionalProperties":false,
            "properties":{"server":{"type":"string","enum":servers}}, "required":["server"]}),
    };
    vec![failed, ToolSpec {
        name: "probe_service_report".into(),
        description: "Read one Linux systemd service state and recent journal on the specified server. / 读取指定 Linux 服务器的单个服务状态及最近日志。".into(),
        read_only: true,
        input_schema: json!({"type":"object","additionalProperties":false,
            "properties":{"server":{"type":"string","enum":servers},"service":{"type":"string","description":"systemd service unit, for example nginx.service"}},
            "required":["server","service"]}),
    }]
}

impl ToolExecutor {
    pub(super) async fn service_report(&self, args: &Value) -> Result<String, String> {
        let unit = validate_service_name(args["service"].as_str())?;
        let unit = if unit.ends_with(".service") {
            unit
        } else {
            format!("{unit}.service")
        };
        let (server, stdout, stderr) = self.collect_service_data(args, Some(&unit)).await?;
        report(&server, &unit, &stdout, &stderr)
    }

    pub(super) async fn failed_services(&self, args: &Value) -> Result<String, String> {
        let (server, stdout, stderr) = self.collect_service_data(args, None).await?;
        let mut lines = stdout.lines();
        let hostname = lines
            .next()
            .filter(|h| !h.trim().is_empty())
            .ok_or("缺少主机名 / Missing hostname")?;
        let time = lines
            .next()
            .filter(|s| chrono::DateTime::parse_from_rfc3339(s).is_ok())
            .ok_or("缺少采集时间 / Missing timestamp")?;
        let mut units = Vec::new();
        for line in lines.filter(|s| !s.trim().is_empty()) {
            let name = line.split_whitespace().next().unwrap_or("");
            if !name.ends_with(".service") {
                return Err("服务列表格式异常 / Unexpected service list".into());
            }
            units.push(name.to_owned());
        }
        let total = units.len();
        units.truncate(100);
        Ok(json!({"server":server,"hostname":hostname,"collected_at_utc":time,
            "failed_services":units,"total":total,"warnings":excerpt(&redact_text(&stderr),1024,"\n…\n")}).to_string())
    }

    async fn collect_service_data(
        &self,
        args: &Value,
        unit: Option<&str>,
    ) -> Result<(String, String, String), String> {
        let server = args["server"]
            .as_str()
            .ok_or("Missing server / 缺少目标服务器")?;
        let mut cmd = self.service_command(server, unit)?;
        cmd.env("SSH_ASKPASS_REQUIRE", "never");
        let (code, stdout, stderr) = capture_process(
            cmd,
            DEFAULT_TOOL_TIMEOUT,
            Some(if unit.is_some() {
                COLLECT.as_bytes()
            } else {
                FAILED.as_bytes()
            }),
        )
        .await?;
        if code != Some(0) {
            return Err(format!(
                "{server} exit {code:?}: {}",
                excerpt(&redact_text(&stderr), 2048, "\n…\n")
            ));
        }
        Ok((server.to_owned(), stdout, stderr))
    }

    fn service_command(
        &self,
        server: &str,
        unit: Option<&str>,
    ) -> Result<tokio::process::Command, String> {
        let (program, argv) = if server == "local" && cfg!(target_os = "linux") {
            let mut args = vec!["-s".into(), "--".into()];
            args.extend(unit.map(str::to_owned));
            ("sh", args)
        } else {
            let target = server
                .strip_prefix("ssh:")
                .filter(|t| self.ssh_targets.iter().any(|s| s == t))
                .ok_or(
                    "Server is outside this probe's authorized targets / 此服务器未获探针授权",
                )?;
            let (host, port) = split_ssh_target_port(target);
            let mut argv = vec![
                "-T",
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oConnectTimeout=5",
                "-oClearAllForwardings=yes",
                "-oForwardAgent=no",
                "-oForwardX11=no",
                "-oPermitLocalCommand=no",
                "-oControlPath=none",
            ]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>();
            if let Some(port) = port {
                argv.extend(["-p".into(), port.to_string()]);
            }
            argv.extend([
                "--".into(),
                host.into(),
                unit.map_or_else(|| "sh -s --".into(), |name| format!("sh -s -- '{name}'")),
            ]);
            ("ssh", argv)
        };
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(argv);
        #[cfg(windows)]
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        Ok(cmd)
    }
}

fn report(server: &str, unit: &str, stdout: &str, stderr: &str) -> Result<String, String> {
    let (header, journal) = stdout
        .split_once("\n--- journal ---\n")
        .ok_or("Incomplete service report / 服务报告不完整")?;
    let mut fields = header.splitn(3, '\n');
    let (Some(hostname), Some(time), Some(state)) = (fields.next(), fields.next(), fields.next())
    else {
        return Err("Missing server identity / 缺少目标服务器标识".into());
    };
    if hostname.trim().is_empty()
        || chrono::DateTime::parse_from_rfc3339(time).is_err()
        || !state.lines().any(|l| l.starts_with("LoadState="))
    {
        return Err("Invalid service report header / 服务报告来源或状态无效".into());
    }
    Ok(json!({"access_host":current_hostname(),"server":server,"hostname":hostname,"collected_at_utc":time,"service":unit,
            "state":state,"journal_last_30m":excerpt(&redact_text(journal), 16384, "\n…\n"),"warnings":excerpt(&redact_text(stderr), 1024, "\n…\n")}).to_string())
}
