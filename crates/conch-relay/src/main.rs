//! CLI entrypoint for `conch-relay`, the stateless blind E2EE WebSocket relay.

use conch_assist_proto::{parse_authorized_keys_text, parse_trust_key};
use conch_relay::{start_relay, RelayConfig};
use std::{path::PathBuf, time::Duration};

fn print_usage() {
    eprintln!(
        "conch-relay — Stateless blind E2EE WebSocket relay for Conch Remote Assist\n\n\
         USAGE:\n\
           conch-relay [OPTIONS]\n\n\
         OPTIONS:\n\
           --bind <ADDR>                         Listen address (default: 0.0.0.0:8787)\n\
           --tls-cert <PATH>                     PEM certificate chain path for native TLS (wss://)\n\
           --tls-key <PATH>                      PEM private key path for native TLS (wss://)\n\
           --auth-token <TOKEN>                  Optional create-room shared secret (or env CONCH_RELAY_TOKEN)\n\
           --allow-controller-key <KEY>          Allowlisted controller Ed25519 public key (repeatable)\n\
           --allow-controller-keys-file <PATH>   File containing allowlisted Ed25519 controller keys\n\
           --max-peers <N>                       Max probes per multi-probe cluster room (default: 16, cap: 32)\n\
           --max-ttl-secs <SECS>                 Maximum bridged session lifetime in seconds (default: 7200)\n\
           --max-frame-bytes <BYTES>             Maximum frame ceiling in bytes (default: 1048576)\n\
           -h, --help                            Show this help message"
    );
}

fn parse_args() -> Result<Option<RelayConfig>, String> {
    let mut cfg = RelayConfig {
        auth_token: std::env::var("CONCH_RELAY_TOKEN")
            .ok()
            .filter(|s| !s.is_empty()),
        ..Default::default()
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "--bind" => {
                cfg.bind = args
                    .next()
                    .ok_or_else(|| "--bind requires an address (e.g. 0.0.0.0:8787)".to_string())?;
            }
            "--tls-cert" => {
                let path = args
                    .next()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "--tls-cert requires a PEM certificate file path".to_string())?;
                cfg.tls_cert_path = Some(PathBuf::from(path));
            }
            "--tls-key" => {
                let path = args
                    .next()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "--tls-key requires a PEM private key file path".to_string())?;
                cfg.tls_key_path = Some(PathBuf::from(path));
            }
            "--auth-token" => {
                let tok = args
                    .next()
                    .ok_or_else(|| "--auth-token requires a value".to_string())?;
                cfg.auth_token = (!tok.is_empty()).then_some(tok);
            }
            "--allow-controller-key" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--allow-controller-key requires a conch-ed25519:... public key".to_string())?;
                let key = parse_trust_key(&raw)?;
                if !cfg.allow_controller_keys.contains(&key) {
                    cfg.allow_controller_keys.push(key);
                }
            }
            "--allow-controller-keys-file" => {
                let path = args
                    .next()
                    .ok_or_else(|| "--allow-controller-keys-file requires a file path".to_string())?;
                let content = std::fs::read_to_string(&path)
                    .map_err(|e| format!("failed to read controller keys file '{path}': {e}"))?;
                for key in parse_authorized_keys_text(&content)? {
                    if !cfg.allow_controller_keys.contains(&key) {
                        cfg.allow_controller_keys.push(key);
                    }
                }
            }
            "--max-peers" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--max-peers requires an integer between 1 and 32".to_string())?;
                let n: u32 = raw
                    .parse()
                    .map_err(|_| format!("invalid --max-peers value: {raw}"))?;
                if !(1..=32).contains(&n) {
                    return Err("--max-peers must be between 1 and 32".to_string());
                }
                cfg.max_peers_per_room = n;
            }
            "--max-ttl-secs" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--max-ttl-secs requires a positive integer".to_string())?;
                let secs: u64 = raw
                    .parse()
                    .map_err(|_| format!("invalid --max-ttl-secs value: {raw}"))?;
                if secs == 0 {
                    return Err("--max-ttl-secs must be > 0".to_string());
                }
                cfg.max_session_ttl = Duration::from_secs(secs);
            }
            "--max-frame-bytes" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--max-frame-bytes requires a positive integer".to_string())?;
                let bytes: usize = raw
                    .parse()
                    .map_err(|_| format!("invalid --max-frame-bytes value: {raw}"))?;
                if bytes < 1024 {
                    return Err("--max-frame-bytes must be >= 1024".to_string());
                }
                cfg.max_frame_bytes = bytes;
            }
            other => {
                return Err(format!("unknown argument: {other} (run with --help)"));
            }
        }
    }

    if cfg.tls_cert_path.is_some() != cfg.tls_key_path.is_some() {
        return Err("both --tls-cert and --tls-key must be provided together".to_string());
    }

    Ok(Some(cfg))
}

#[tokio::main]
async fn main() {
    let cfg = match parse_args() {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };

    let tls_enabled = cfg.tls_cert_path.is_some() && cfg.tls_key_path.is_some();
    let scheme = if tls_enabled { "wss" } else { "ws" };
    let auth_enabled = cfg.auth_token.is_some();
    let ctrl_keys = cfg.allow_controller_keys.len();
    let max_peers = cfg.max_peers_per_room;
    let max_ttl = cfg.max_session_ttl.as_secs();

    match start_relay(cfg).await {
        Ok((addr, handle)) => {
            eprintln!(
                "[conch-relay] listening on {scheme}://{addr} (tls={}, auth_token={}, controller_keys={}, max_peers={}, max_ttl={}s)",
                if tls_enabled { "enabled" } else { "disabled" },
                if auth_enabled { "enabled" } else { "disabled" },
                ctrl_keys,
                max_peers,
                max_ttl
            );
            let _ = tokio::signal::ctrl_c().await;
            eprintln!("[conch-relay] shutting down cleanly");
            handle.abort();
        }
        Err(e) => {
            eprintln!("[conch-relay] fatal: {e}");
            std::process::exit(1);
        }
    }
}
