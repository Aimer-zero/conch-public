//! M8 Remote Network & Firewall Diagnostics from an active SSH host's perspective:
//! - Concurrent internal TCP port reachability matrix (`host:port` list)
//! - Remote DNS resolution + MTR / traceroute path trace
//! - Read-only firewall rules parser (`ufw`, `firewall-cmd`, `nftables`, `iptables -S`)

use crate::{pty::SessionManager, redact::redact_sensitive};
use serde::{Deserialize, Serialize};
use std::time::Instant;
use tauri::State;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortProbeResult {
    pub target: String,
    pub host: String,
    pub port: u16,
    pub reachable: bool,
    pub latency_ms: u64,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTraceResult {
    pub target: String,
    pub dns_records: Vec<String>,
    pub trace_output: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallRuleItem {
    pub engine: String,
    pub chain: String,
    pub action: String,
    pub protocol: String,
    pub ports: String,
    pub source: String,
    pub raw: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFirewallSummary {
    pub engine: String,
    pub status: String,
    pub rules: Vec<FirewallRuleItem>,
    pub raw_output: String,
}

pub fn validate_host_target(raw: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.is_empty()
        || clean.len() > 253
        || clean.starts_with('-')
        || !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c))
    {
        return Err(format!("非法目标主机格式：{clean}"));
    }
    Ok(clean.to_string())
}

pub fn parse_host_port_target(raw: &str) -> Result<(String, u16), String> {
    let trimmed = raw
        .trim()
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or("")
        .trim();
    let (h, p_str) = trimmed
        .rsplit_once(':')
        .ok_or_else(|| format!("目标必须为 host:port 格式：{raw}"))?;
    let host = validate_host_target(h.trim_matches(&['[', ']'][..]))?;
    let port = p_str
        .parse::<u16>()
        .ok()
        .filter(|p| *p > 0)
        .ok_or_else(|| format!("端口无效：{p_str}"))?;
    Ok((host, port))
}

pub fn parse_port_matrix_output(raw: &str) -> Vec<PortProbeResult> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("PROBE\t") else {
            continue;
        };
        let cols: Vec<&str> = rest.split('\t').collect();
        if cols.len() < 5 {
            continue;
        }
        let host = cols[0].to_string();
        let port = cols[1].parse::<u16>().unwrap_or(0);
        let reachable = cols[2] == "OPEN";
        let latency_ms = cols[3].parse::<u64>().unwrap_or(0);
        let detail = cols[4..].join(" ");
        out.push(PortProbeResult {
            target: format!("{host}:{port}"),
            host,
            port,
            reachable,
            latency_ms,
            detail,
        });
    }
    out
}

pub fn parse_firewall_output(raw: &str) -> RemoteFirewallSummary {
    let mut engine = "none".to_string();
    let mut status = "unknown".to_string();
    let mut rules = Vec::new();
    let mut current = "";

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == "===UFW===" {
            current = "ufw";
            engine = "ufw".into();
            continue;
        }
        if trimmed == "===FIREWALLD===" {
            current = "firewalld";
            engine = "firewalld".into();
            continue;
        }
        if trimmed == "===NFT===" {
            current = "nftables";
            engine = "nftables".into();
            continue;
        }
        if trimmed == "===IPTABLES===" {
            current = "iptables";
            engine = "iptables".into();
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        match current {
            "ufw" => {
                if let Some(st) = trimmed.strip_prefix("Status:") {
                    status = st.trim().to_string();
                } else if trimmed.contains("ALLOW") || trimmed.contains("DENY") || trimmed.contains("REJECT") {
                    let parts: Vec<&str> = trimmed.split_whitespace().collect();
                    rules.push(FirewallRuleItem {
                        engine: "ufw".into(),
                        chain: "IN".into(),
                        action: parts.get(1).copied().unwrap_or("ALLOW").to_string(),
                        protocol: "tcp/udp".into(),
                        ports: parts.first().copied().unwrap_or("").to_string(),
                        source: parts.get(2..).map(|s| s.join(" ")).unwrap_or_else(|| "Anywhere".into()),
                        raw: trimmed.to_string(),
                    });
                }
            }
            "firewalld" => {
                if status == "unknown" {
                    status = "active".into();
                }
                if trimmed.starts_with("services:") || trimmed.starts_with("ports:") || trimmed.starts_with("rich rules:") {
                    let (k, v) = trimmed.split_once(':').unwrap_or((trimmed, ""));
                    rules.push(FirewallRuleItem {
                        engine: "firewalld".into(),
                        chain: "zone".into(),
                        action: "ALLOW".into(),
                        protocol: k.trim().to_string(),
                        ports: v.trim().to_string(),
                        source: "default".into(),
                        raw: trimmed.to_string(),
                    });
                }
            }
            "iptables" => {
                if status == "unknown" {
                    status = "active".into();
                }
                if trimmed.starts_with("-A ") || trimmed.starts_with("-P ") {
                    let parts: Vec<&str> = trimmed.split_whitespace().collect();
                    let chain = parts.get(1).copied().unwrap_or("").to_string();
                    let mut action = if trimmed.starts_with("-P ") {
                        parts.get(2).copied().unwrap_or("").to_string()
                    } else {
                        String::new()
                    };
                    let mut proto = "all".to_string();
                    let mut ports = "*".to_string();
                    let mut src = "0.0.0.0/0".to_string();
                    for win in parts.windows(2) {
                        match win[0] {
                            "-j" => action = win[1].to_string(),
                            "-p" => proto = win[1].to_string(),
                            "--dport" | "--dports" => ports = win[1].to_string(),
                            "-s" => src = win[1].to_string(),
                            _ => {}
                        }
                    }
                    rules.push(FirewallRuleItem {
                        engine: "iptables".into(),
                        chain,
                        action: if action.is_empty() { "RULE".into() } else { action },
                        protocol: proto,
                        ports,
                        source: src,
                        raw: trimmed.to_string(),
                    });
                }
            }
            "nftables" => {
                if status == "unknown" {
                    status = "active".into();
                }
                if trimmed.contains("accept") || trimmed.contains("drop") || trimmed.contains("reject") {
                    let action = if trimmed.contains("accept") {
                        "ACCEPT"
                    } else if trimmed.contains("drop") {
                        "DROP"
                    } else {
                        "REJECT"
                    };
                    rules.push(FirewallRuleItem {
                        engine: "nftables".into(),
                        chain: "ruleset".into(),
                        action: action.into(),
                        protocol: if trimmed.contains("tcp") {
                            "tcp".into()
                        } else if trimmed.contains("udp") {
                            "udp".into()
                        } else {
                            "any".into()
                        },
                        ports: "-".into(),
                        source: "-".into(),
                        raw: trimmed.to_string(),
                    });
                }
            }
            _ => {}
        }
    }

    RemoteFirewallSummary {
        engine,
        status,
        rules,
        raw_output: redact_sensitive(raw.trim()),
    }
}

#[tauri::command]
pub async fn remote_net_port_matrix(
    mgr: State<'_, SessionManager>,
    sid: String,
    targets: Vec<String>,
) -> Result<Vec<PortProbeResult>, String> {
    let mut parsed = Vec::new();
    for raw in targets.into_iter().take(24) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        parsed.push(parse_host_port_target(trimmed)?);
    }
    if parsed.is_empty() {
        return Err("请至少输入一个 host:port 目标。".into());
    }

    let targets_json = serde_json::to_string(&parsed).map_err(|e| e.to_string())?;
    let script = format!(
        r#"if command -v python3 >/dev/null 2>&1; then
python3 - <<'PY'
import socket, time, concurrent.futures, json
targets = json.loads('''{targets_json}''')
def probe(item):
    h, p = item[0], int(item[1])
    t0 = time.monotonic()
    s = socket.socket()
    s.settimeout(2.5)
    try:
        s.connect((h, p))
        ms = int((time.monotonic() - t0) * 1000)
        print(f"PROBE\t{{h}}\t{{p}}\tOPEN\t{{ms}}\tconnected")
    except Exception as e:
        ms = int((time.monotonic() - t0) * 1000)
        print(f"PROBE\t{{h}}\t{{p}}\tCLOSED\t{{ms}}\t{{str(e).splitlines()[0]}}")
    finally:
        s.close()
with concurrent.futures.ThreadPoolExecutor(max_workers=8) as ex:
    list(ex.map(probe, targets))
PY
else
{}
fi"#,
        parsed
            .iter()
            .map(|(h, p)| format!(
                "(timeout 2 bash -c 'cat < /dev/null > /dev/tcp/{h}/{p}' 2>/dev/null && echo 'PROBE\t{h}\t{p}\tOPEN\t0\tconnected' || echo 'PROBE\t{h}\t{p}\tCLOSED\t0\tunreachable')"
            ))
            .collect::<Vec<_>>()
            .join("\n")
    );

    let res = mgr.exec_bound(&sid, &script, 15, "remote-net-matrix", None).await?;
    Ok(parse_port_matrix_output(&res.output))
}

#[tauri::command]
pub async fn remote_net_trace_dns(
    mgr: State<'_, SessionManager>,
    sid: String,
    target: String,
) -> Result<RemoteTraceResult, String> {
    let started = Instant::now();
    let host = validate_host_target(&target)?;
    let q = crate::agent_tools::quote(&host);
    let script = format!(
        r#"echo "===DNS==="
if command -v dig >/dev/null 2>&1; then
  dig +short {q} 2>&1 | head -n 16
elif command -v getent >/dev/null 2>&1; then
  getent ahosts {q} 2>&1 | awk '{{print $1}}' | sort -u | head -n 16
else
  nslookup {q} 2>&1 | head -n 16
fi
echo "===TRACE==="
if command -v mtr >/dev/null 2>&1; then
  mtr -r -c 3 -n {q} 2>&1 | head -n 40
elif command -v traceroute >/dev/null 2>&1; then
  traceroute -n -m 12 -w 2 {q} 2>&1 | head -n 40
elif command -v tracepath >/dev/null 2>&1; then
  tracepath -n -m 12 {q} 2>&1 | head -n 40
else
  ping -c 3 {q} 2>&1 | head -n 20
fi"#
    );
    let res = mgr.exec_bound(&sid, &script, 18, "remote-net-trace", None).await?;
    let mut dns_records = Vec::new();
    let mut trace_lines = Vec::new();
    let mut mode = "";
    for line in res.output.lines() {
        let t = line.trim();
        if t == "===DNS===" {
            mode = "dns";
            continue;
        }
        if t == "===TRACE===" {
            mode = "trace";
            continue;
        }
        if mode == "dns" && !t.is_empty() {
            dns_records.push(t.to_string());
        } else if mode == "trace" {
            trace_lines.push(line);
        }
    }
    Ok(RemoteTraceResult {
        target: host,
        dns_records,
        trace_output: redact_sensitive(trace_lines.join("\n").trim()),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

#[tauri::command]
pub async fn remote_net_firewall_inspect(
    mgr: State<'_, SessionManager>,
    sid: String,
) -> Result<RemoteFirewallSummary, String> {
    let script = r#"LC_ALL=C; export LC_ALL
if command -v ufw >/dev/null 2>&1 && ufw status >/dev/null 2>&1; then
  echo "===UFW==="
  ufw status verbose 2>&1 | head -n 120
elif command -v firewall-cmd >/dev/null 2>&1 && firewall-cmd --state >/dev/null 2>&1; then
  echo "===FIREWALLD==="
  firewall-cmd --list-all 2>&1 | head -n 120
elif command -v nft >/dev/null 2>&1 && nft list ruleset >/dev/null 2>&1; then
  echo "===NFT==="
  nft list ruleset 2>&1 | head -n 150
elif command -v iptables >/dev/null 2>&1 && iptables -S >/dev/null 2>&1; then
  echo "===IPTABLES==="
  iptables -S 2>&1 | head -n 150
else
  echo "No readable firewall ruleset (requires ufw/firewalld/nft/iptables read privileges)."
fi"#;
    let res = mgr.exec_bound(&sid, script, 12, "remote-net-firewall", None).await?;
    Ok(parse_firewall_output(&res.output))
}
