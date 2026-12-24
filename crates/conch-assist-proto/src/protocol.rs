//! Wire protocol messages, approval modes, pairing code helpers, and MCP-compatible tool specs.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Current Remote Assist wire protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

/// 32-character unambiguous uppercase alphabet (excludes `0`, `O`, `1`, `I`).
const PAIRING_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Approval policy enforced locally by `conch-probe`.
/// The remote controller can never escalate beyond the probe's configured ceiling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApproveMode {
    /// Instant unattended execution for all tools enabled under probe's configured mode.
    #[serde(rename = "none")]
    None,
    /// Auto-approve built-in read-only tools; prompt operator for custom/write tools.
    #[default]
    #[serde(rename = "readonly-auto")]
    ReadonlyAuto,
    /// Prompt operator on every single tool call (with 60s fail-closed timeout).
    #[serde(rename = "every")]
    Every,
}

impl ApproveMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::ReadonlyAuto => "readonly-auto",
            Self::Every => "every",
        }
    }
}

impl fmt::Display for ApproveMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ApproveMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Ok(Self::None),
            "readonly-auto" | "readonly_auto" => Ok(Self::ReadonlyAuto),
            "every" => Ok(Self::Every),
            other => Err(format!(
                "invalid approve mode '{other}': expected one of none, readonly-auto, every"
            )),
        }
    }
}

/// Capability ceiling mode configured when starting `conch-probe`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProbeMode {
    #[default]
    #[serde(rename = "readonly")]
    Readonly,
    #[serde(rename = "standard")]
    Standard,
}

impl ProbeMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Readonly => "readonly",
            Self::Standard => "standard",
        }
    }
}

impl fmt::Display for ProbeMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProbeMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "readonly" | "read-only" => Ok(Self::Readonly),
            "standard" => Ok(Self::Standard),
            other => Err(format!(
                "invalid probe mode '{other}': expected readonly or standard"
            )),
        }
    }
}

/// Generate a cryptographically random `XXXX-XXXX` pairing code (40 bits entropy, no 0/O/1/I).
pub fn generate_pairing_code() -> Result<String, String> {
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw).map_err(|e| format!("CSPRNG failure generating pairing code: {e}"))?;
    let mut out = String::with_capacity(9);
    for (idx, b) in raw.iter().enumerate() {
        if idx == 4 {
            out.push('-');
        }
        let ch = PAIRING_ALPHABET[(*b & 0x1F) as usize] as char;
        out.push(ch);
    }
    Ok(out)
}

/// Generate a high-entropy `XXXX-XXXX-XXXX` pairing code (60 bits entropy, no 0/O/1/I).
pub fn generate_pairing_code_v2() -> Result<String, String> {
    let mut raw = [0u8; 12];
    getrandom::fill(&mut raw).map_err(|e| format!("CSPRNG failure generating pairing code: {e}"))?;
    let mut out = String::with_capacity(14);
    for (idx, b) in raw.iter().enumerate() {
        if idx == 4 || idx == 8 {
            out.push('-');
        }
        let ch = PAIRING_ALPHABET[(*b & 0x1F) as usize] as char;
        out.push(ch);
    }
    Ok(out)
}

/// Validate and canonicalize a user-supplied pairing code into `XXXX-XXXX` (v1, 8 chars)
/// or `XXXX-XXXX-XXXX` (v2, 12 chars).
pub fn normalize_pairing_code(input: &str) -> Result<String, String> {
    let cleaned: String = input
        .trim()
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();

    if cleaned.len() != 8 && cleaned.len() != 12 {
        return Err(format!(
            "invalid pairing code length: expected 8 (XXXX-XXXX) or 12 (XXXX-XXXX-XXXX) characters, got {}",
            cleaned.len()
        ));
    }

    for ch in cleaned.bytes() {
        if !PAIRING_ALPHABET.contains(&ch) {
            return Err(format!(
                "invalid character '{}' in pairing code (0/O/1/I are excluded)",
                ch as char
            ));
        }
    }

    if cleaned.len() == 8 {
        Ok(format!("{}-{}", &cleaned[0..4], &cleaned[4..8]))
    } else {
        Ok(format!(
            "{}-{}-{}",
            &cleaned[0..4],
            &cleaned[4..8],
            &cleaned[8..12]
        ))
    }
}

/// Size in bytes of the big-endian `peer_id` multiplex header prefix.
pub const MUX_HEADER_LEN: usize = 4;

/// Encode a multiplexed binary relay frame `[u32 peer_id_be][ciphertext]`.
pub fn encode_mux_frame(peer_id: u32, ciphertext: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(MUX_HEADER_LEN + ciphertext.len());
    out.extend_from_slice(&peer_id.to_be_bytes());
    out.extend_from_slice(ciphertext);
    out
}

/// Decode a multiplexed binary relay frame `[u32 peer_id_be][ciphertext]`.
pub fn decode_mux_frame(frame: &[u8]) -> Result<(u32, &[u8]), String> {
    if frame.len() < MUX_HEADER_LEN {
        return Err(format!(
            "multiplex frame too short: expected at least {MUX_HEADER_LEN} bytes, got {}",
            frame.len()
        ));
    }
    let peer_id = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]);
    Ok((peer_id, &frame[MUX_HEADER_LEN..]))
}

/// Safe public descriptor of a configured database alias (NEVER contains DSN/host/credentials).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbAliasInfo {
    pub alias: String,
    pub engine: String,
}

/// Plaintext JSON control frames exchanged ONLY with `conch-relay` before E2EE tunnel handoff.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RelayMessage {
    CreateRoom {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth_token: Option<String>,
        ttl_secs: u64,
        controller_pubkey_b64: String,
        #[serde(default)]
        allow_multi_probe: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_peers: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        controller_identity_pub: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth_ts_secs: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth_sig_b64: Option<String>,
    },
    RoomCreated {
        code: String,
        expires_in_secs: u64,
    },
    JoinRoom {
        code: String,
        probe_pubkey_b64: String,
    },
    PeerJoined {
        peer_pubkey_b64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        peer_id: Option<u32>,
    },
    PeerJoining {
        peer_id: u32,
        probe_pubkey_b64: String,
    },
    PeerAccept {
        peer_id: u32,
        controller_pubkey_b64: String,
    },
    PeerLeft {
        peer_id: u32,
        reason: String,
    },
    KickPeer {
        peer_id: u32,
    },
    RelayError {
        code: String,
        message: String,
    },
    Ping {
        ts_ms: u64,
    },
    Pong {
        ts_ms: u64,
    },
    Close {
        reason: String,
    },
}

/// MCP-compatible tool descriptor advertised by `conch-probe` in [`AssistEnvelope::Hello`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub read_only: bool,
    pub input_schema: serde_json::Value,
}

/// Result returned for each Remote Assist tool invocation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCallResult {
    pub content: String,
    pub is_error: bool,
    pub duration_ms: u64,
    pub approved_by: String,
}

/// End-to-end encrypted JSON envelopes sent exclusively inside [`crate::SecureChannel`] frames.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AssistEnvelope {
    Hello {
        protocol_version: u32,
        probe_version: String,
        hostname: String,
        os: String,
        arch: String,
        mode: ProbeMode,
        approve_mode: ApproveMode,
        ttl_secs: u64,
        tools: Vec<ToolSpec>,
        #[serde(default)]
        label: String,
        #[serde(default)]
        role: String,
        #[serde(default)]
        db_aliases: Vec<DbAliasInfo>,
        #[serde(default)]
        log_dirs: Vec<String>,
        #[serde(default)]
        has_docker: bool,
        #[serde(default)]
        has_kube: bool,
        #[serde(default)]
        has_ssh_targets: bool,
    },
    ControllerAuth {
        pubkey: String,
        ts_secs: u64,
        signature_b64: String,
    },
    RpcRequest {
        id: String,
        tool: String,
        #[serde(default)]
        arguments: serde_json::Value,
    },
    RpcResponse {
        id: String,
        result: ToolCallResult,
    },
    ApprovalNotice {
        id: String,
        tool: String,
        status: String,
        #[serde(default)]
        detail: String,
    },
    Goodbye {
        reason: String,
    },
}
