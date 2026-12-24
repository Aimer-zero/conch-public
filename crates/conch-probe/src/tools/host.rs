use super::*;

impl ToolExecutor {
    pub(super) async fn tool_host_metrics(&self) -> Result<String, String> {
        let hostname = current_hostname();

        #[cfg(target_os = "linux")]
        {
            let loadavg = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
            let uptime = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
            let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();

            let load_parts: Vec<f64> = loadavg
                .split_whitespace()
                .take(3)
                .map(|s| s.parse::<f64>().unwrap_or(0.0))
                .collect();
            let uptime_secs: u64 = uptime
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
                .map(|v| v.max(0.0) as u64)
                .unwrap_or(0);

            let (mem_total_kb, mem_avail_kb, _, _) = parse_linux_meminfo(&meminfo);
            let mem_used_kb = mem_total_kb.saturating_sub(mem_avail_kb);
            let mem_total_mb = mem_total_kb / 1024;
            let mem_used_mb = mem_used_kb / 1024;
            let mem_pct = if mem_total_kb > 0 {
                round1(mem_used_kb as f64 * 100.0 / mem_total_kb as f64)
            } else {
                0.0
            };

            let cpu_pct = sample_linux_cpu_pct().await;
            let df_out = run_cmd_bounded("df", &["-Pk"], Duration::from_secs(5), None, &[])
                .await
                .unwrap_or_default();
            let disks = parse_df_pk_disks(&df_out);

            let payload = json!({
                "hostname": hostname,
                "label": self.label,
                "role": self.role,
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "cpu_pct": cpu_pct,
                "load_1m": load_parts.first().copied().unwrap_or(0.0),
                "load_5m": load_parts.get(1).copied().unwrap_or(0.0),
                "load_15m": load_parts.get(2).copied().unwrap_or(0.0),
                "mem_total_mb": mem_total_mb,
                "mem_used_mb": mem_used_mb,
                "mem_pct": mem_pct,
                "uptime_secs": uptime_secs,
                "disks": disks,
            });
            Ok(payload.to_string())
        }

        #[cfg(target_os = "macos")]
        {
            let load_raw = run_cmd_bounded(
                "sysctl",
                &["-n", "vm.loadavg"],
                Duration::from_secs(5),
                None,
                &[],
            )
            .await
            .unwrap_or_default();
            let mem_raw = run_cmd_bounded(
                "sysctl",
                &["-n", "hw.memsize"],
                Duration::from_secs(5),
                None,
                &[],
            )
            .await
            .unwrap_or_default();
            let ncpu_raw = run_cmd_bounded(
                "sysctl",
                &["-n", "hw.ncpu"],
                Duration::from_secs(5),
                None,
                &[],
            )
            .await
            .unwrap_or_default();
            let boot_raw = run_cmd_bounded(
                "sysctl",
                &["-n", "kern.boottime"],
                Duration::from_secs(5),
                None,
                &[],
            )
            .await
            .unwrap_or_default();
            let vm_stat = run_cmd_bounded("vm_stat", &[], Duration::from_secs(5), None, &[])
                .await
                .unwrap_or_default();
            let ps_cpu = run_cmd_bounded(
                "ps",
                &["-A", "-o", "%cpu"],
                Duration::from_secs(5),
                None,
                &[],
            )
            .await
            .unwrap_or_default();
            let df_out = run_cmd_bounded("df", &["-Pk"], Duration::from_secs(5), None, &[])
                .await
                .unwrap_or_default();

            let (load_1m, load_5m, load_15m) = parse_macos_loadavg(&load_raw);
            let mem_total_bytes = mem_raw.trim().parse::<u64>().unwrap_or(0);
            let mem_total_mb = mem_total_bytes / (1024 * 1024);
            let mem_used_bytes = parse_macos_vm_stat_used_bytes(&vm_stat).min(mem_total_bytes);
            let mem_used_mb = mem_used_bytes / (1024 * 1024);
            let mem_pct = if mem_total_bytes > 0 {
                round1(mem_used_bytes as f64 * 100.0 / mem_total_bytes as f64)
            } else {
                0.0
            };
            let ncpu = ncpu_raw.trim().parse::<f64>().unwrap_or(1.0).max(1.0);
            let total_ps_cpu: f64 = ps_cpu
                .lines()
                .skip(1)
                .filter_map(|l| l.trim().parse::<f64>().ok())
                .sum();
            let cpu_pct = round1((total_ps_cpu / ncpu).clamp(0.0, 100.0));
            let uptime_secs = parse_macos_uptime_secs(&boot_raw);
            let disks = parse_df_pk_disks(&df_out);

            let payload = json!({
                "hostname": hostname,
                "label": self.label,
                "role": self.role,
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "cpu_pct": cpu_pct,
                "load_1m": load_1m,
                "load_5m": load_5m,
                "load_15m": load_15m,
                "mem_total_mb": mem_total_mb,
                "mem_used_mb": mem_used_mb,
                "mem_pct": mem_pct,
                "uptime_secs": uptime_secs,
                "disks": disks,
            });
            Ok(payload.to_string())
        }

        #[cfg(windows)]
        {
            use windows_sys::Win32::System::SystemInformation::{
                GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
            };
            let first = windows_cpu_times()?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let last = windows_cpu_times()?;
            let total = last.1.saturating_sub(first.1);
            let busy = total.saturating_sub(last.0.saturating_sub(first.0));
            let cpu = (total > 0).then(|| 100.0 * busy as f64 / total as f64);
            let mut mem = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            // SAFETY: mem is initialized with the size required by GlobalMemoryStatusEx.
            if unsafe { GlobalMemoryStatusEx(&mut mem) } == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            // SAFETY: GetTickCount64 has no arguments or caller preconditions.
            let uptime_secs = unsafe { GetTickCount64() } / 1000;
            Ok(json!({
                "hostname": hostname, "label": self.label, "role": self.role,
                "os": "windows", "arch": std::env::consts::ARCH,
                "cpu_pct": cpu, "mem_pct": mem.dwMemoryLoad,
                "mem_total_mb": mem.ullTotalPhys / 1048576,
                "mem_used_mb": mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys) / 1048576,
                "uptime_secs": uptime_secs, "disks": []
            })
            .to_string())
        }

        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            Err(format!(
                "Host metrics unavailable on {}",
                std::env::consts::OS
            ))
        }
    }

    pub(super) async fn tool_host_details(&self) -> Result<String, String> {
        let mounts = run_cmd_bounded("df", &["-Pk"], Duration::from_secs(5), None, &[])
            .await
            .unwrap_or_else(|e| format!("df unavailable: {e}"));

        #[cfg(target_os = "linux")]
        let top_cpu = run_cmd_bounded(
            "ps",
            &["-eo", "pid,pcpu,pmem,comm,args", "--sort=-pcpu"],
            Duration::from_secs(5),
            None,
            &[],
        )
        .await
        .map(|s| first_n_lines(&s, 6))
        .unwrap_or_default();

        #[cfg(not(target_os = "linux"))]
        let top_cpu = run_cmd_bounded(
            "ps",
            &["-arcwwwxo", "pid,pcpu,pmem,comm,args"],
            Duration::from_secs(5),
            None,
            &[],
        )
        .await
        .map(|s| first_n_lines(&s, 6))
        .unwrap_or_default();

        #[cfg(target_os = "linux")]
        let top_mem = run_cmd_bounded(
            "ps",
            &["-eo", "pid,pcpu,pmem,comm,args", "--sort=-pmem"],
            Duration::from_secs(5),
            None,
            &[],
        )
        .await
        .map(|s| first_n_lines(&s, 6))
        .unwrap_or_default();

        #[cfg(not(target_os = "linux"))]
        let top_mem = run_cmd_bounded(
            "ps",
            &["-amcwwwxo", "pid,pcpu,pmem,comm,args"],
            Duration::from_secs(5),
            None,
            &[],
        )
        .await
        .map(|s| first_n_lines(&s, 6))
        .unwrap_or_default();

        let listening = if cfg!(target_os = "linux") {
            match run_cmd_bounded("ss", &["-tlnp"], Duration::from_secs(5), None, &[]).await {
                Ok(out) => out,
                Err(_) => run_cmd_bounded("netstat", &["-tln"], Duration::from_secs(5), None, &[])
                    .await
                    .unwrap_or_default(),
            }
        } else {
            match run_cmd_bounded(
                "lsof",
                &["-nP", "-iTCP", "-sTCP:LISTEN"],
                Duration::from_secs(5),
                None,
                &[],
            )
            .await
            {
                Ok(out) => out,
                Err(_) => run_cmd_bounded("netstat", &["-an"], Duration::from_secs(5), None, &[])
                    .await
                    .unwrap_or_default(),
            }
        };

        let payload = json!({
            "hostname": current_hostname(),
            "label": self.label,
            "role": self.role,
            "mounts": mounts.trim(),
            "top_cpu_processes": top_cpu.trim(),
            "top_mem_processes": top_mem.trim(),
            "listening_ports": first_n_lines(&listening, 60),
        });
        Ok(payload.to_string())
    }
}

pub(super) fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn parse_df_pk_disks(raw: &str) -> Vec<Value> {
    let mut disks = Vec::new();
    let mut seen = Vec::new();
    for line in raw.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let fs = cols[0];
        let mount = cols[5..].join(" ");
        let is_pseudo = matches!(
            fs,
            "tmpfs" | "devtmpfs" | "devfs" | "overlay" | "squashfs" | "proc" | "sysfs" | "efivarfs"
        ) || fs.starts_with("map ")
            || mount.starts_with("/dev")
            || mount.starts_with("/System/Volumes/VM")
            || mount.starts_with("/System/Volumes/Preboot")
            || mount.starts_with("/System/Volumes/Update")
            || mount.starts_with("/System/Volumes/xarts")
            || mount.starts_with("/System/Volumes/iSCPreboot")
            || mount.starts_with("/System/Volumes/Hardware");
        if is_pseudo && mount != "/" {
            continue;
        }
        if seen.contains(&mount) {
            continue;
        }
        let Ok(total_kb) = cols[1].parse::<u64>() else {
            continue;
        };
        let Ok(used_kb) = cols[2].parse::<u64>() else {
            continue;
        };
        if total_kb == 0 {
            continue;
        }
        let total_gb = round1(total_kb as f64 / (1024.0 * 1024.0));
        let used_gb = round1(used_kb as f64 / (1024.0 * 1024.0));
        let pct = round1(used_kb as f64 * 100.0 / total_kb as f64);
        seen.push(mount.clone());
        disks.push(json!({
            "mount": mount,
            "total_gb": total_gb,
            "used_gb": used_gb,
            "pct": pct,
        }));
        if disks.len() >= 16 {
            break;
        }
    }
    disks
}

#[cfg(target_os = "linux")]
fn parse_linux_meminfo(raw: &str) -> (u64, u64, u64, u64) {
    let mut total = 0u64;
    let mut avail = 0u64;
    let mut free = 0u64;
    let mut buffers = 0u64;
    let mut cached = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let val: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        match key {
            "MemTotal:" => total = val,
            "MemAvailable:" => avail = val,
            "MemFree:" => free = val,
            "Buffers:" => buffers = val,
            "Cached:" => cached = val,
            "SwapTotal:" => swap_total = val,
            "SwapFree:" => swap_free = val,
            _ => {}
        }
    }
    if avail == 0 && total > 0 {
        avail = free
            .saturating_add(buffers)
            .saturating_add(cached)
            .min(total);
    }
    (total, avail, swap_total, swap_free)
}

#[cfg(target_os = "linux")]
fn parse_linux_cpu_jiffies(raw: &str) -> Option<(u64, u64)> {
    let first = raw.lines().next()?;
    if !first.starts_with("cpu ") {
        return None;
    }
    let vals: Vec<u64> = first
        .split_whitespace()
        .skip(1)
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    if vals.len() < 4 {
        return None;
    }
    let idle = vals[3].saturating_add(vals.get(4).copied().unwrap_or(0));
    let total: u64 = vals.iter().copied().sum();
    Some((total, idle))
}

#[cfg(target_os = "linux")]
async fn sample_linux_cpu_pct() -> f64 {
    let Ok(s1) = std::fs::read_to_string("/proc/stat") else {
        return 0.0;
    };
    let Some((t1, i1)) = parse_linux_cpu_jiffies(&s1) else {
        return 0.0;
    };
    time::sleep(Duration::from_millis(50)).await;
    let Ok(s2) = std::fs::read_to_string("/proc/stat") else {
        return 0.0;
    };
    let Some((t2, i2)) = parse_linux_cpu_jiffies(&s2) else {
        return 0.0;
    };
    let dt = t2.saturating_sub(t1);
    let di = i2.saturating_sub(i1);
    if dt == 0 {
        return 0.0;
    }
    let busy = dt.saturating_sub(di);
    round1((busy as f64 * 100.0 / dt as f64).clamp(0.0, 100.0))
}

#[cfg(target_os = "macos")]
fn parse_macos_loadavg(raw: &str) -> (f64, f64, f64) {
    let nums: Vec<f64> = raw
        .replace(['{', '}'], " ")
        .split_whitespace()
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    (
        nums.first().copied().unwrap_or(0.0),
        nums.get(1).copied().unwrap_or(0.0),
        nums.get(2).copied().unwrap_or(0.0),
    )
}

#[cfg(target_os = "macos")]
fn parse_macos_vm_stat_used_bytes(raw: &str) -> u64 {
    let mut page_size: u64 = 4096;
    let mut active: u64 = 0;
    let mut wired: u64 = 0;
    let mut compressed: u64 = 0;
    for line in raw.lines() {
        if let Some(idx) = line.find("page size of ") {
            let rest = &line[idx + "page size of ".len()..];
            if let Some(num) = rest.split_whitespace().next().and_then(|s| s.parse().ok()) {
                page_size = num;
            }
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let count: u64 = v.trim().trim_end_matches('.').parse().unwrap_or(0);
        match k.trim() {
            "Pages active" => active = count,
            "Pages wired down" => wired = count,
            "Pages occupied by compressor" => compressed = count,
            _ => {}
        }
    }
    active
        .saturating_add(wired)
        .saturating_add(compressed)
        .saturating_mul(page_size)
}

#[cfg(target_os = "macos")]
fn parse_macos_uptime_secs(boot_raw: &str) -> u64 {
    let Some(idx) = boot_raw.find("sec = ") else {
        return 0;
    };
    let rest = &boot_raw[idx + "sec = ".len()..];
    let boot_sec: u64 = rest
        .split([',', ' ', '}'])
        .next()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    now.saturating_sub(boot_sec)
}

pub fn current_hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown-host".to_string())
}

#[cfg(windows)]
fn windows_cpu_times() -> Result<(u64, u64), String> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: all three pointers refer to separate writable FILETIME values.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Ok((ticks(idle), ticks(kernel) + ticks(user)))
}
