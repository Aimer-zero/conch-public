//! Shared protocol, E2EE channel crypto, strict read-only SQL guard, and secret
//! redaction primitives for Conch Remote Assist (`conch-relay`, `conch-probe`, and Conch).

mod invitation;
pub use invitation::Invitation;
pub mod crypto;
pub mod protocol;
pub mod redact;
pub mod sql_guard;
pub mod window_snapshot;

pub use crypto::{
    build_handshake_transcript, build_relay_create_transcript, format_key_fingerprint,
    parse_authorized_keys_text, parse_trust_key, scrub_bytes, verify_ed25519_signature,
    ChannelReceiver, ChannelSender, ControllerIdentity, EphemeralKeypair, Role, SecureChannel,
    MAX_FRAME_BYTES, TRUST_KEY_PREFIX,
};
pub use protocol::{
    decode_mux_frame, encode_mux_frame, generate_pairing_code, generate_pairing_code_v2,
    normalize_pairing_code, ApproveMode, AssistEnvelope, DbAliasInfo, ProbeMode, RelayMessage,
    ToolCallResult, ToolSpec, MUX_HEADER_LEN, PROTOCOL_VERSION,
};
pub use redact::{redact_json_value, redact_text};
pub use sql_guard::{validate_and_normalize_readonly_sql, DEFAULT_SQL_MAX_ROWS, HARD_SQL_MAX_ROWS};
