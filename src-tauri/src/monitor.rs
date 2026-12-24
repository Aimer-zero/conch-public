//! Small, fixed read-only probes. No agent-generated commands and no background auto-start.
use crate::pty::SessionManager;
use serde::{Deserialize, Serialize};
use tauri::State;

// POSIX remote shells on Linux/macOS. Missing metrics remain null, never fake zeroes.
pub const UNIX_PROBE: &str = r#"LC_ALL=C; export LC_ALL
case "$(uname -s)" in
Linux)
 echo os=Linux
 awk '{print "load=" $1; print "load5=" $2; print "load15=" $3}' /proc/loadavg
 awk '{print "uptime=" $1}' /proc/uptime
 getconf _NPROCESSORS_ONLN | awk '{print "cores=" $1}'
 awk '/MemTotal:/ {t=$2} /MemAvailable:/ {a=$2; found=1} END {if(t>0 && found) {print "memoryTotal=" t*1024; print "memoryUsed=" (t-a)*1024}}' /proc/meminfo
 awk 'NR>2 && $1!="lo:" {rx+=$2; tx+=$10} END {printf "rx=%.0f\ntx=%.0f\n",rx,tx}' /proc/net/dev
 awk '/^cpu / {s=0; for(i=2;i<=9;i++) s+=$i; printf "cpuTotal=%.0f\ncpuIdle=%.0f\n",s,$5+$6}' /proc/stat
 ;;
Darwin)
 echo os=Darwin
 sysctl -n vm.loadavg | awk '{print "load=" $2; print "load5=" $3; print "load15=" $4}'
 sysctl -n hw.logicalcpu | awk '{print "cores=" $1}'
 sysctl -n kern.boottime | awk -v now="$(date +%s)" '{gsub(/,/,"",$4); if($4+0>0) print "uptime=" now-$4}'
 sysctl -n hw.memsize | awk '{print "memoryTotal=" $1}'
 vm_stat | awk '/page size/ {p=$8} /Pages active:/ {a=$3} /Pages wired down:/ {w=$4} /Pages occupied by compressor:/ {c=$6} END {if(p>0) printf "memoryUsed=%.0f\n",(a+w+c)*p}'
 ;;
*) echo unsupported; exit 3 ;;
esac
df -Pk / | awk 'END {if($2+0>0) {print "diskTotal=" $2*1024; print "diskUsed=" $3*1024; print "diskAvailable=" $4*1024}}'
"#;
const WINDOWS_PROBE: &str = r#"$ErrorActionPreference='Stop'; $os=Get-CimInstance Win32_OperatingSystem; $disk=Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='$env:SystemDrive'"; Write-Output 'os=Windows'; Write-Output "memoryTotal=$($os.TotalVisibleMemorySize*1024)"; Write-Output "memoryUsed=$(($os.TotalVisibleMemorySize-$os.FreePhysicalMemory)*1024)"; Write-Output "diskTotal=$($disk.Size)"; Write-Output "diskUsed=$($disk.Size-$disk.FreeSpace)"; Write-Output "diskAvailable=$($disk.FreeSpace)""#;
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub os: String,
    pub timestamp: u64,
    pub load: Option<f64>,
    pub load5: Option<f64>, pub load15: Option<f64>,
    pub cores: Option<f64>, pub uptime: Option<f64>,
    pub memory_total: Option<f64>, pub memory_used: Option<f64>,
    pub disk_total: Option<f64>, pub disk_used: Option<f64>, pub disk_available: Option<f64>,
    pub rx: Option<f64>, pub tx: Option<f64>, pub cpu_total: Option<f64>, pub cpu_idle: Option<f64>,
}
pub fn parse(output: &str) -> Result<Sample, String> {
    let fields: std::collections::HashMap<_,_> = output.lines().filter_map(|l| l.trim().split_once('=')).collect();
    let os = fields.get("os").filter(|s| ["Linux","Darwin","Windows"].contains(s)).ok_or("当前仅支持 Linux/macOS SSH 或 Windows 本地监控")?.to_string();
    let n = |k| fields.get(k).and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite() && *v>=0.);
    Ok(Sample { os, timestamp: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
        load:n("load"), load5:n("load5"), load15:n("load15"), cores:n("cores"), uptime:n("uptime"), memory_total:n("memoryTotal"), memory_used:n("memoryUsed"),
        disk_total:n("diskTotal"),disk_used:n("diskUsed"),disk_available:n("diskAvailable"),
        rx:n("rx"),tx:n("tx"),cpu_total:n("cpuTotal"),cpu_idle:n("cpuIdle") })
}
pub async fn sample_ssh_handle(
    handle: &russh::client::Handle<crate::ssh::SshHandler>,
    timeout_secs: u64,
) -> Result<Sample, String> {
    let cancel = tokio_util::sync::CancellationToken::new();
    let (output, code, interrupted, truncated) = crate::ssh::exec_once(
        handle,
        UNIX_PROBE,
        timeout_secs.clamp(1, 30),
        &cancel,
    )
    .await?;
    if interrupted || code != Some(0) || truncated {
        return Err("监控采集失败或超时；请检查系统类型、命令权限及连接".into());
    }
    parse(&output)
}

pub(crate) async fn sample_session(
    mgr: &SessionManager,
    sid: &str,
    execution_id: &str,
    confirmed_single_pty: bool,
) -> Result<Sample, String> {
    let (identity, remote) = mgr.monitor_target(sid, confirmed_single_pty)?;
    let cmd = if cfg!(windows) && !remote { WINDOWS_PROBE } else { UNIX_PROBE };
    let result = mgr.exec_bound(sid, cmd, 8, execution_id, Some(&identity)).await?;
    if result.interrupted || result.code != Some(0) || result.truncated {
        return Err("监控采集失败或超时；请检查系统类型、命令权限及连接".into());
    }
    parse(&result.output)
}

#[tauri::command]
pub async fn monitor_sample(
    mgr: State<'_, SessionManager>, sid: String, execution_id: String, confirmed_single_pty: Option<bool>,
) -> Result<Sample, String> {
    sample_session(&mgr, &sid, &execution_id, confirmed_single_pty.unwrap_or(false)).await
}

pub const UNIX_DETAILS_PROBE: &str = r#"LC_ALL=C; export LC_ALL
os="$(uname -s)"
case "$os" in
Linux)
 echo ===OS===
 echo Linux
 echo ===MOUNTS===
 df -Pk -x tmpfs -x devtmpfs -x squashfs -x overlay -x proc -x sysfs -x cgroup -x cgroup2 -x efivarfs -x autofs 2>/dev/null || df -Pk 2>/dev/null || true
 if ps -p $$ -o pid= --sort=-%cpu >/dev/null 2>&1; then
  echo ===TOP_CPU===
  ps -eo pid=,pcpu=,pmem=,comm= --sort=-%cpu 2>/dev/null | head -n 18 || true
  echo ===TOP_MEM===
  ps -eo pid=,pcpu=,pmem=,comm= --sort=-%mem 2>/dev/null | head -n 18 || true
 else
  echo ===TOP_CPU===
  ps -eo pid=,pcpu=,pmem=,comm= 2>/dev/null | sort -k2,2rn | head -n 18 || true
  echo ===TOP_MEM===
  ps -eo pid=,pcpu=,pmem=,comm= 2>/dev/null | sort -k3,3rn | head -n 18 || true
 fi
 echo ===PORTS===
 p="$(ss -lntup 2>/dev/null | head -n 30)"
 if [ -n "$p" ]; then
  printf '%s\n' "$p"
 else
  netstat -lntp 2>/dev/null | head -n 30 || true
 fi
 echo ===GPU===
 if command -v nvidia-smi >/dev/null 2>&1; then
  nvidia-smi --query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw --format=csv,noheader,nounits 2>/dev/null || true
 elif command -v lspci >/dev/null 2>&1; then
  lspci 2>/dev/null | grep -iE 'vga|3d|display' | head -n 4 | awk '{printf "BASIC|%d|%s\n", NR-1, $0}' || true
 fi
 echo ===CPU_EXTRA===
 if [ -r /sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq ]; then
  awk '{printf "freqMhz=%.0f\n", $1/1000}' /sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq 2>/dev/null || true
 fi
 if [ -r /sys/class/thermal/thermal_zone0/temp ]; then
  awk '{printf "tempC=%.1f\n", $1/1000}' /sys/class/thermal/thermal_zone0/temp 2>/dev/null || true
 fi
 echo ===FD_LIMITS===
 if [ -r /proc/sys/fs/file-nr ]; then
  awk '{print "used=" $1; print "max=" $3}' /proc/sys/fs/file-nr 2>/dev/null || true
 fi
 echo "soft=$(ulimit -Sn 2>/dev/null || echo 0)"
 echo "hard=$(ulimit -Hn 2>/dev/null || echo 0)"
 echo ===NET_STATS===
 ss -s 2>/dev/null | head -n 12 || true
 ;;
Darwin)
 echo ===OS===
 echo Darwin
 echo ===MOUNTS===
 df -Pk -l 2>/dev/null || df -Pk 2>/dev/null || true
 echo ===TOP_CPU===
 ps -Ao pid=,pcpu=,pmem=,comm= -r 2>/dev/null | head -n 18 || true
 echo ===TOP_MEM===
 ps -Ao pid=,pcpu=,pmem=,comm= -m 2>/dev/null | head -n 18 || true
 echo ===PORTS===
 lsof -nP -iTCP -sTCP:LISTEN 2>/dev/null | head -n 30 || true
 echo ===CPU_EXTRA===
 sysctl -n hw.cpufrequency 2>/dev/null | awk '{if($1>0) printf "freqMhz=%.0f\n", $1/1000000}' || true
 echo ===FD_LIMITS===
 echo "soft=$(ulimit -Sn 2>/dev/null || echo 0)"
 echo "hard=$(ulimit -Hn 2>/dev/null || echo 0)"
 ;;
*) echo unsupported; exit 3 ;;
esac
"#;

// PerfProc exposes sampled CPU percentages; Get-Process.CPU is cumulative seconds.
pub const WINDOWS_DETAILS_PROBE: &str = r#"$ErrorActionPreference='Stop'
$ci=[Globalization.CultureInfo]::InvariantCulture
Write-Output '===OS==='
Write-Output 'Windows'
Write-Output '===MOUNTS==='
Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3' | ForEach-Object {
 if ($_.Size -gt 0) { $u=$_.Size-$_.FreeSpace; Write-Output "$($_.DeviceID)`t$($_.FileSystem)`t$($_.Size)`t$u`t$($_.FreeSpace)" }
}
$mt=[double]((Get-CimInstance Win32_OperatingSystem).TotalVisibleMemorySize)*1024
$cores=[Math]::Max(1,[Environment]::ProcessorCount)
$ps=@(Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $_.IDProcess -gt 0 -and $_.Name -ne '_Total' })
function Write-ConchProcess($p) {
 $cpu=[Math]::Min(100,[Math]::Max(0,[double]$p.PercentProcessorTime/$cores))
 $c=$cpu.ToString('0.0',$ci)
 $m=if($mt -gt 0){([double]$p.WorkingSet/$mt*100).ToString('0.0',$ci)}else{'0.0'}
 Write-Output "$($p.IDProcess) $c $m $($p.Name)"
}
Write-Output '===TOP_CPU==='
$ps | Sort-Object -Property PercentProcessorTime -Descending | Select-Object -First 8 | ForEach-Object { Write-ConchProcess $_ }
Write-Output '===TOP_MEM==='
$ps | Sort-Object -Property WorkingSet -Descending | Select-Object -First 8 | ForEach-Object { Write-ConchProcess $_ }
Write-Output '===PORTS==='
try {
 $pm=@{}; $ps | ForEach-Object { $pm[[int]$_.IDProcess]=$_.Name }
 Get-NetTCPConnection -State Listen -ErrorAction Stop | Select-Object -First 24 | ForEach-Object {
  $pn=if($pm.ContainsKey([int]$_.OwningProcess)){$pm[[int]$_.OwningProcess]}else{''}
  Write-Output "WIN_PORT`ttcp`t$($_.LocalAddress)`t$($_.LocalPort)`t$pn"
 }
} catch {}
"#;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiskMount {
    pub mount: String,
    pub filesystem: String,
    pub total: f64,
    pub used: f64,
    pub available: f64,
    pub percent: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProcessInfo {
    pub pid: u32,
    pub cpu_pct: f64,
    pub mem_pct: f64,
    pub command: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ListeningPort {
    pub proto: String,
    pub address: String,
    pub port: u16,
    pub process: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub index: u32,
    pub name: String,
    pub utilization_pct: Option<f64>,
    pub memory_used_mb: Option<f64>,
    pub memory_total_mb: Option<f64>,
    pub temperature_c: Option<f64>,
    pub power_draw_w: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileHandleLimits {
    pub used: Option<u64>,
    pub max: Option<u64>,
    pub user_soft: Option<String>,
    pub user_hard: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NetworkSocketStats {
    pub established: u64,
    pub listen: u64,
    pub time_wait: u64,
    pub udp: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostDetails {
    pub os: String,
    pub timestamp: u64,
    pub mounts: Vec<DiskMount>,
    pub top_cpu: Vec<ProcessInfo>,
    pub top_mem: Vec<ProcessInfo>,
    pub listening_ports: Vec<ListeningPort>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gpus: Vec<GpuInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_freq_mhz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_temp_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_handles: Option<FileHandleLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net_stats: Option<NetworkSocketStats>,
}

const MAX_MOUNTS: usize = 12;
const MAX_TOP_PROCESSES: usize = 15;
const MAX_LISTENING_PORTS: usize = 24;
const MAX_COMMAND_CHARS: usize = 64;

fn is_virtual_mount(filesystem: &str, mount: &str) -> bool {
    let fs_lower = filesystem.to_ascii_lowercase();
    if matches!(
        fs_lower.as_str(),
        "tmpfs"
            | "devtmpfs"
            | "overlay"
            | "squashfs"
            | "devfs"
            | "map auto_home"
            | "proc"
            | "sysfs"
            | "cgroup"
            | "cgroup2"
            | "efivarfs"
            | "autofs"
            | "udev"
            | "none"
            | "shm"
            | "mqueue"
            | "hugetlbfs"
            | "debugfs"
            | "tracefs"
            | "securityfs"
            | "pstore"
            | "configfs"
            | "fusectl"
            | "binfmt_misc"
            | "nsfs"
            | "ramfs"
    ) || fs_lower.starts_with("map ")
    {
        return true;
    }

    const IGNORED_MOUNT_PREFIXES: &[&str] = &[
        "/System/Volumes/VM",
        "/System/Volumes/Preboot",
        "/System/Volumes/Update",
        "/System/Volumes/xarts",
        "/System/Volumes/iSCPreboot",
        "/System/Volumes/Hardware",
        "/dev",
        "/proc",
        "/sys",
    ];
    IGNORED_MOUNT_PREFIXES.iter().any(|prefix| {
        mount == *prefix
            || mount
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

fn is_primary_mount(mount: &str) -> bool {
    mount == "/" || mount.eq_ignore_ascii_case("C:") || mount.eq_ignore_ascii_case("C:\\")
}

fn compute_disk_percent(used: f64, available: f64) -> f64 {
    let denom = used + available;
    if denom.is_finite() && denom > 0.0 {
        (used / denom * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    }
}

fn parse_unix_mount_line(line: &str) -> Option<DiskMount> {
    let mut tokens: Vec<(usize, usize, &str)> = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        tokens.push((start, i, &line[start..i]));
    }
    if tokens.len() < 6 {
        return None;
    }
    for k in 1..=(tokens.len() - 5) {
        let Ok(total_kb) = tokens[k].2.parse::<u64>() else {
            continue;
        };
        let Ok(used_kb) = tokens[k + 1].2.parse::<u64>() else {
            continue;
        };
        let Ok(avail_kb) = tokens[k + 2].2.parse::<u64>() else {
            continue;
        };
        let cap = tokens[k + 3].2;
        let cap_ok = cap == "-"
            || cap
                .strip_suffix('%')
                .is_some_and(|n| n.parse::<f64>().is_ok_and(|v| v.is_finite()));
        if !cap_ok {
            continue;
        }
        let filesystem = line[..tokens[k].0].trim();
        let mount = line[tokens[k + 3].1..].trim();
        if filesystem.is_empty() || mount.is_empty() {
            continue;
        }
        let total = total_kb as f64 * 1024.0;
        let used = used_kb as f64 * 1024.0;
        let available = avail_kb as f64 * 1024.0;
        if !total.is_finite() || total <= 0.0 {
            return None;
        }
        return Some(DiskMount {
            mount: mount.to_string(),
            filesystem: filesystem.to_string(),
            total,
            used,
            available,
            percent: compute_disk_percent(used, available),
        });
    }
    None
}

fn parse_windows_mount_line(line: &str) -> Option<DiskMount> {
    let parts: Vec<&str> = line.split('\t').collect();
    if parts.len() < 5 {
        return None;
    }
    let mount = parts[0].trim();
    let filesystem = parts[1].trim();
    let total = parts[2]
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)?;
    let used = parts[3]
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)?;
    let available = parts[4]
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)?;
    if mount.is_empty() {
        return None;
    }
    Some(DiskMount {
        mount: mount.to_string(),
        filesystem: if filesystem.is_empty() {
            mount.to_string()
        } else {
            filesystem.to_string()
        },
        total,
        used,
        available,
        percent: compute_disk_percent(used, available),
    })
}

fn parse_mounts(lines: &[&str], is_windows: bool) -> Vec<DiskMount> {
    let mut seen = std::collections::HashSet::new();
    let mut mounts = Vec::new();
    for raw in lines {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let parsed = if is_windows {
            parse_windows_mount_line(line).or_else(|| parse_unix_mount_line(line))
        } else {
            parse_unix_mount_line(line)
        };
        let Some(disk) = parsed else {
            continue;
        };
        if is_virtual_mount(&disk.filesystem, &disk.mount) {
            continue;
        }
        if seen.insert(disk.mount.clone()) {
            mounts.push(disk);
        }
    }
    mounts.sort_by(|a, b| {
        is_primary_mount(&b.mount)
            .cmp(&is_primary_mount(&a.mount))
            .then_with(|| b.percent.total_cmp(&a.percent))
            .then_with(|| a.mount.cmp(&b.mount))
    });
    mounts.truncate(MAX_MOUNTS);
    mounts
}

fn split_next_token(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    match s.find(char::is_whitespace) {
        Some(idx) => Some((&s[..idx], &s[idx..])),
        None => Some((s, "")),
    }
}

fn sanitize_process_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let base = if trimmed.starts_with('/') || trimmed.starts_with("./") || trimmed.starts_with("../") {
        let without_trailing = trimmed.trim_end_matches('/');
        without_trailing
            .rsplit_once('/')
            .map(|(_, name)| name)
            .filter(|name| !name.is_empty())
            .unwrap_or(trimmed)
    } else if trimmed.contains(":\\") || trimmed.starts_with("\\\\") {
        let without_trailing = trimmed.trim_end_matches('\\');
        without_trailing
            .rsplit_once('\\')
            .map(|(_, name)| name)
            .filter(|name| !name.is_empty())
            .unwrap_or(trimmed)
    } else {
        trimmed
    };
    let redacted = crate::redact::redact_sensitive(base);
    redacted
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_COMMAND_CHARS)
        .collect()
}

fn parse_process_line(line: &str) -> Option<ProcessInfo> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (pid_str, rest) = split_next_token(trimmed)?;
    let (cpu_str, rest) = split_next_token(rest)?;
    let (mem_str, rest) = split_next_token(rest)?;
    let pid = pid_str.parse::<u32>().ok()?;
    let cpu_pct = cpu_str
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)?;
    let mem_pct = mem_str
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)?;
    let command = sanitize_process_name(rest);
    if command.is_empty() {
        return None;
    }
    Some(ProcessInfo {
        pid,
        cpu_pct,
        mem_pct,
        command,
    })
}

fn parse_processes(lines: &[&str], sort_by_cpu: bool) -> Vec<ProcessInfo> {
    let mut seen_pids = std::collections::HashSet::new();
    let mut procs = Vec::new();
    for line in lines {
        let Some(proc_info) = parse_process_line(line) else {
            continue;
        };
        if seen_pids.insert(proc_info.pid) {
            procs.push(proc_info);
        }
    }
    procs.sort_by(|a, b| {
        if sort_by_cpu {
            b.cpu_pct
                .total_cmp(&a.cpu_pct)
                .then_with(|| b.mem_pct.total_cmp(&a.mem_pct))
                .then_with(|| a.pid.cmp(&b.pid))
        } else {
            b.mem_pct
                .total_cmp(&a.mem_pct)
                .then_with(|| b.cpu_pct.total_cmp(&a.cpu_pct))
                .then_with(|| a.pid.cmp(&b.pid))
        }
    });
    procs.truncate(MAX_TOP_PROCESSES);
    procs
}

fn normalize_proto(raw: &str) -> Option<&'static str> {
    match raw.to_ascii_lowercase().as_str() {
        "tcp" | "tcp6" => Some("tcp"),
        "udp" | "udp6" => Some("udp"),
        _ => None,
    }
}

fn normalize_address(raw: &str) -> String {
    let host = raw.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty() {
        "*".to_string()
    } else {
        host.to_string()
    }
}

fn split_addr_port(raw: &str) -> Option<(String, u16)> {
    let (host, port_str) = raw.trim().rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok()?;
    if port == 0 {
        return None;
    }
    Some((normalize_address(host), port))
}

fn extract_ss_process(line: &str) -> String {
    let Some(idx) = line.find("users:(") else {
        return String::new();
    };
    let tail = &line[idx + "users:(".len()..];
    let Some(first_quote) = tail.find('"') else {
        return String::new();
    };
    let after_open = &tail[first_quote + 1..];
    let Some(close_quote) = after_open.find('"') else {
        return String::new();
    };
    sanitize_process_name(&after_open[..close_quote])
}

fn parse_port_line(line: &str) -> Option<ListeningPort> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Windows PowerShell tab-separated format: WIN_PORT\ttcp\t0.0.0.0\t445\tSystem
    if let Some(rest) = trimmed.strip_prefix("WIN_PORT\t") {
        let parts: Vec<&str> = rest.split('\t').collect();
        if parts.len() >= 3 {
            let proto = normalize_proto(parts[0].trim())?;
            let address = normalize_address(parts[1]);
            let port = parts[2].trim().parse::<u16>().ok()?;
            if port == 0 {
                return None;
            }
            let process = parts
                .get(3)
                .map(|p| sanitize_process_name(p))
                .unwrap_or_default();
            return Some(ListeningPort {
                proto: proto.to_string(),
                address,
                port,
                process,
            });
        }
        return None;
    }

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() < 5 {
        return None;
    }

    // 2. Linux `ss -lntup`: Netid State Recv-Q Send-Q Local Peer [Process]
    if let Some(proto) = normalize_proto(tokens[0]) {
        let state = tokens[1].to_ascii_uppercase();
        if (state == "LISTEN" || state == "UNCONN")
            && tokens.len() >= 6
            && tokens[2].parse::<u64>().is_ok()
            && tokens[3].parse::<u64>().is_ok()
        {
            let (address, port) = split_addr_port(tokens[4])?;
            let process = extract_ss_process(trimmed);
            return Some(ListeningPort {
                proto: proto.to_string(),
                address,
                port,
                process,
            });
        }

        // 3. Linux `netstat -lntp`: Proto Recv-Q Send-Q Local Foreign [State] [PID/Program]
        if tokens[1].parse::<u64>().is_ok() && tokens[2].parse::<u64>().is_ok() {
            let (address, port) = split_addr_port(tokens[3])?;
            let proc_tok = if proto == "tcp" {
                let st = tokens.get(5)?;
                if !st.eq_ignore_ascii_case("LISTEN") {
                    return None;
                }
                tokens.get(6).copied()
            } else if tokens
                .get(5)
                .is_some_and(|t| t.eq_ignore_ascii_case("LISTEN") || t.eq_ignore_ascii_case("UNCONN"))
            {
                tokens.get(6).copied()
            } else {
                tokens.get(5).copied()
            };
            let process = proc_tok
                .and_then(|t| {
                    if t == "-" {
                        None
                    } else {
                        t.split_once('/')
                            .map(|(_, name)| name.trim_end_matches(':'))
                    }
                })
                .map(sanitize_process_name)
                .unwrap_or_default();
            return Some(ListeningPort {
                proto: proto.to_string(),
                address,
                port,
                process,
            });
        }
    }

    // 4. macOS `lsof -nP -iTCP -sTCP:LISTEN`: COMMAND PID USER FD TYPE DEVICE [SIZE/OFF] NODE NAME (LISTEN)
    if tokens.len() >= 7 && tokens[1].parse::<u32>().is_ok() {
        for idx in 4..tokens.len() {
            let Some(proto) = normalize_proto(tokens[idx]) else {
                continue;
            };
            let Some(addr_port) = tokens.get(idx + 1) else {
                continue;
            };
            if proto == "tcp"
                && !tokens
                    .get(idx + 2)
                    .is_some_and(|s| s.eq_ignore_ascii_case("(LISTEN)"))
            {
                continue;
            }
            let (address, port) = split_addr_port(addr_port)?;
            let raw_proc = tokens[0].replace("\\x20", " ");
            let process = sanitize_process_name(&raw_proc);
            return Some(ListeningPort {
                proto: proto.to_string(),
                address,
                port,
                process,
            });
        }
    }

    None
}

fn parse_ports(lines: &[&str]) -> Vec<ListeningPort> {
    let mut index_by_key: std::collections::HashMap<(String, String, u16), usize> =
        std::collections::HashMap::new();
    let mut ports: Vec<ListeningPort> = Vec::new();
    for line in lines {
        let Some(entry) = parse_port_line(line) else {
            continue;
        };
        let key = (entry.proto.clone(), entry.address.clone(), entry.port);
        if let Some(&idx) = index_by_key.get(&key) {
            if ports[idx].process.is_empty() && !entry.process.is_empty() {
                ports[idx].process = entry.process;
            }
        } else {
            index_by_key.insert(key, ports.len());
            ports.push(entry);
        }
    }
    ports.sort_by(|a, b| {
        a.port
            .cmp(&b.port)
            .then_with(|| a.proto.cmp(&b.proto))
            .then_with(|| a.address.cmp(&b.address))
    });
    ports.truncate(MAX_LISTENING_PORTS);
    ports
}

fn parse_gpus(lines: &[&str]) -> Vec<GpuInfo> {
    let mut out = Vec::new();
    for raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("BASIC|") {
            let parts: Vec<&str> = rest.splitn(2, '|').collect();
            if parts.len() == 2 {
                out.push(GpuInfo {
                    index: parts[0].trim().parse().unwrap_or(out.len() as u32),
                    name: parts[1].trim().chars().take(120).collect(),
                    utilization_pct: None,
                    memory_used_mb: None,
                    memory_total_mb: None,
                    temperature_c: None,
                    power_draw_w: None,
                });
            }
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if cols.len() >= 2 {
            let num = |idx: usize| -> Option<f64> {
                cols.get(idx)
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|v| v.is_finite() && *v >= 0.0)
            };
            out.push(GpuInfo {
                index: cols[0].parse().unwrap_or(out.len() as u32),
                name: cols[1].chars().take(120).collect(),
                utilization_pct: num(2),
                memory_used_mb: num(3),
                memory_total_mb: num(4),
                temperature_c: num(5),
                power_draw_w: num(6),
            });
        }
    }
    out.truncate(8);
    out
}

fn parse_fd_limits(lines: &[&str]) -> Option<FileHandleLimits> {
    let mut used = None;
    let mut max = None;
    let mut soft = None;
    let mut hard = None;
    for raw in lines {
        if let Some((k, v)) = raw.trim().split_once('=') {
            let val = v.trim();
            match k.trim() {
                "used" => used = val.parse::<u64>().ok(),
                "max" => max = val.parse::<u64>().ok(),
                "soft" if !val.is_empty() && val != "0" => soft = Some(val.to_string()),
                "hard" if !val.is_empty() && val != "0" => hard = Some(val.to_string()),
                _ => {}
            }
        }
    }
    if used.is_some() || max.is_some() || soft.is_some() || hard.is_some() {
        Some(FileHandleLimits {
            used,
            max,
            user_soft: soft,
            user_hard: hard,
        })
    } else {
        None
    }
}

fn parse_net_stats(lines: &[&str]) -> Option<NetworkSocketStats> {
    let mut stats = NetworkSocketStats {
        established: 0,
        listen: 0,
        time_wait: 0,
        udp: 0,
        total: 0,
    };
    let mut found = false;
    for raw in lines {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("Total:") {
            if let Some(tok) = rest.split_whitespace().next() {
                if let Ok(v) = tok.parse::<u64>() {
                    stats.total = v;
                    found = true;
                }
            }
        } else if trimmed.starts_with("TCP:") {
            found = true;
            for part in trimmed.split(['(', ')', ',']) {
                let p = part.trim();
                if let Some(v) = p.strip_prefix("estab ") {
                    if let Ok(n) = v.trim().parse::<u64>() {
                        stats.established = n;
                    }
                } else if let Some(v) = p.strip_prefix("timewait ") {
                    if let Ok(n) = v.split('/').next().unwrap_or("").trim().parse::<u64>() {
                        stats.time_wait = n;
                    }
                }
            }
        } else if trimmed.starts_with("UDP") {
            let tokens: Vec<&str> = trimmed.split_whitespace().collect();
            if let Some(Ok(n)) = tokens.get(1).map(|t| t.parse::<u64>()) {
                stats.udp = n;
                found = true;
            }
        }
    }
    found.then_some(stats)
}

pub fn parse_details(output: &str) -> Result<HostDetails, String> {
    enum Section {
        None,
        Os,
        Mounts,
        TopCpu,
        TopMem,
        Ports,
        Gpu,
        CpuExtra,
        FdLimits,
        NetStats,
    }
    let mut section = Section::None;
    let mut os_lines = Vec::new();
    let mut mount_lines = Vec::new();
    let mut cpu_lines = Vec::new();
    let mut mem_lines = Vec::new();
    let mut port_lines = Vec::new();
    let mut gpu_lines = Vec::new();
    let mut cpu_extra_lines = Vec::new();
    let mut fd_lines = Vec::new();
    let mut net_lines = Vec::new();

    for raw in output.lines() {
        let trimmed = raw.trim();
        match trimmed {
            "===OS===" => section = Section::Os,
            "===MOUNTS===" => section = Section::Mounts,
            "===TOP_CPU===" => section = Section::TopCpu,
            "===TOP_MEM===" => section = Section::TopMem,
            "===PORTS===" => section = Section::Ports,
            "===GPU===" => section = Section::Gpu,
            "===CPU_EXTRA===" => section = Section::CpuExtra,
            "===FD_LIMITS===" => section = Section::FdLimits,
            "===NET_STATS===" => section = Section::NetStats,
            _ => match section {
                Section::None => {}
                Section::Os => os_lines.push(trimmed),
                Section::Mounts => mount_lines.push(raw),
                Section::TopCpu => cpu_lines.push(raw),
                Section::TopMem => mem_lines.push(raw),
                Section::Ports => port_lines.push(raw),
                Section::Gpu => gpu_lines.push(raw),
                Section::CpuExtra => cpu_extra_lines.push(raw),
                Section::FdLimits => fd_lines.push(raw),
                Section::NetStats => net_lines.push(raw),
            },
        }
    }

    let os_raw = os_lines
        .into_iter()
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let os = os_raw.strip_prefix("os=").unwrap_or(os_raw);
    if !["Linux", "Darwin", "Windows"].contains(&os) {
        return Err("当前仅支持 Linux/macOS SSH 或 Windows 本地监控".into());
    }

    let is_windows = os == "Windows";
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;

    let mut cpu_freq_mhz = None;
    let mut cpu_temp_c = None;
    for raw in &cpu_extra_lines {
        if let Some((k, v)) = raw.trim().split_once('=') {
            if let Ok(num) = v.trim().parse::<f64>() {
                if num.is_finite() && num > 0.0 {
                    match k.trim() {
                        "freqMhz" => cpu_freq_mhz = Some(num),
                        "tempC" => cpu_temp_c = Some(num),
                        _ => {}
                    }
                }
            }
        }
    }
    let listening_ports = parse_ports(&port_lines);
    let mut net_stats = parse_net_stats(&net_lines);
    if let Some(ns) = net_stats.as_mut() {
        if ns.listen == 0 {
            ns.listen = listening_ports.len() as u64;
        }
    }

    Ok(HostDetails {
        os: os.to_string(),
        timestamp,
        mounts: parse_mounts(&mount_lines, is_windows),
        top_cpu: parse_processes(&cpu_lines, true),
        top_mem: parse_processes(&mem_lines, false),
        listening_ports,
        gpus: parse_gpus(&gpu_lines),
        cpu_freq_mhz,
        cpu_temp_c,
        file_handles: parse_fd_limits(&fd_lines),
        net_stats,
    })
}

pub(crate) async fn host_details_session(
    mgr: &SessionManager,
    sid: &str,
    execution_id: &str,
    confirmed_single_pty: bool,
) -> Result<HostDetails, String> {
    let (identity, remote) = mgr.monitor_target(sid, confirmed_single_pty)?;
    let cmd = if cfg!(windows) && !remote {
        WINDOWS_DETAILS_PROBE
    } else {
        UNIX_DETAILS_PROBE
    };
    let result = mgr.exec_bound(sid, cmd, 10, execution_id, Some(&identity)).await?;
    if result.interrupted || result.code != Some(0) || result.truncated {
        return Err("主机详情采集失败或超时；请检查系统类型、命令权限及连接".into());
    }
    parse_details(&result.output)
}

#[tauri::command]
pub async fn monitor_host_details(
    mgr: State<'_, SessionManager>,
    sid: String,
    execution_id: String,
    confirmed_single_pty: Option<bool>,
) -> Result<HostDetails, String> {
    host_details_session(&mgr, &sid, &execution_id, confirmed_single_pty.unwrap_or(false)).await
}

#[tauri::command]
pub async fn monitor_kill_process(
    mgr: State<'_, SessionManager>,
    sid: String,
    pid: u32,
    force: Option<bool>,
) -> Result<String, String> {
    if pid <= 1 {
        return Err("拒绝终止 PID 0/1 系统初始化进程".into());
    }
    let sig = if force.unwrap_or(false) { "-9" } else { "-15" };
    let cmd = format!("kill {sig} {pid}");
    let exec_id = format!("monitor-kill-{pid}");
    let res = mgr.exec(&sid, &cmd, 10, &exec_id).await?;
    if res.code != Some(0) {
        return Err(format!("终止进程 PID {pid} 失败：{}", res.output.trim()));
    }
    Ok(format!("已向 PID {pid} 发送信号 {sig}"))
}
