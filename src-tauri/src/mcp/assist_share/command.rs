use crate::agent_policy::{is_ethtool_read, is_network_counter_read, is_safe_interface_name};

pub(super) const HELP: &str = concat!(
    "One command, single spaces, no shell syntax. ",
    "uptime, hostname, uname [-a|-r|-srm], nproc, lscpu, lsblk [-d], ",
    "free [-h|-m|-g], df [-h|-i|-hi|-ih|-Th|-hT] [/], ss -s, netstat -s [-t], ",
    "cat /proc/net/snmp, cat /proc/net/netstat, cat /proc/net/dev, ",
    "ip -s link [show [[dev] IFACE]], ethtool -g IFACE, ethtool -S IFACE, ",
    "cat /sys/class/net/IFACE/statistics/COUNTER. ",
    "Use rx_ or tx_ with bytes, packets, errors, dropped or fifo_errors, ",
    "or rx_missed_errors, rx_over_errors, rx_crc_errors, rx_frame_errors, rx_length_errors."
);

pub(super) fn validate(command: &str) -> Result<(), String> {
    // 不先 trim 或解析引号，确保本地拒绝规则和 SSH 执行看到的都是同一条原始命令。
    if command.len() <= 128 && is_diagnostic(command) {
        return Ok(());
    }
    Err("Unsupported read-only diagnostic command / 不支持该只读诊断命令".into())
}

fn is_diagnostic(command: &str) -> bool {
    if is_network_counter_read(command) || is_ethtool_read(command) {
        return true;
    }
    let words: Vec<_> = command.split(' ').collect();
    match words.as_slice() {
        ["uptime" | "hostname" | "uname" | "nproc" | "lscpu" | "lsblk" | "free" | "df"]
        | ["uname", "-a" | "-r" | "-srm"]
        | ["lsblk", "-d"]
        | ["free", "-h" | "-m" | "-g"]
        | ["df", "/"]
        | ["ss", "-s"]
        | ["netstat", "-s"]
        | ["netstat", "-s", "-t"]
        | ["ip", "-s", "link"]
        | ["ip", "-s", "link", "show"] => true,
        ["df", flag] | ["df", flag, "/"] => {
            matches!(*flag, "-h" | "-i" | "-hi" | "-ih" | "-Th" | "-hT")
        }
        ["ip", "-s", "link", "show", interface] => {
            *interface != "dev" && is_safe_interface_name(interface)
        }
        ["ip", "-s", "link", "show", "dev", interface] => is_safe_interface_name(interface),
        ["cat", path] => is_interface_counter(path),
        _ => false,
    }
}

fn is_interface_counter(path: &str) -> bool {
    let Some((interface, counter)) = path
        .strip_prefix("/sys/class/net/")
        .and_then(|rest| rest.split_once("/statistics/"))
    else {
        return false;
    };
    is_safe_interface_name(interface)
        && matches!(
            counter,
            "rx_bytes"
                | "rx_packets"
                | "rx_errors"
                | "rx_dropped"
                | "rx_fifo_errors"
                | "rx_missed_errors"
                | "rx_over_errors"
                | "rx_crc_errors"
                | "rx_frame_errors"
                | "rx_length_errors"
                | "tx_bytes"
                | "tx_packets"
                | "tx_errors"
                | "tx_dropped"
                | "tx_fifo_errors"
        )
}
