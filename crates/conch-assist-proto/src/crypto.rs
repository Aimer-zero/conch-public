//! End-to-end encrypted channel for Conch Remote Assist.
//!
//! - Key agreement: ephemeral X25519 (`ring::agreement::X25519`)
//! - Key derivation: HKDF-SHA256 with salt = normalized pairing code, info = `b"conch-assist-v1"`
//!   deriving distinct directional AES-256-GCM keys (`c2p_key`, `p2c_key`) and a 4-digit SAS code (`XX-XX`).
//! - Framing: `[u64 seq_be][ciphertext || 16-byte GCM tag]` with 96-bit directional nonce
//!   `[direction_byte, 0, 0, 0, seq_be_8bytes]` and strict monotonic replay/reorder rejection.

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM},
    agreement::{self, EphemeralPrivateKey, UnparsedPublicKey, X25519},
    digest::{digest, SHA256},
    hkdf::{KeyType, Salt, HKDF_SHA256},
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey as SigUnparsedPublicKey, ED25519},
};
use std::{
    fmt,
    sync::atomic::{compiler_fence, Ordering},
};

use crate::protocol::normalize_pairing_code;

/// Prefix used for encoded Ed25519 controller trust public keys.
pub const TRUST_KEY_PREFIX: &str = "conch-ed25519:";

/// HKDF context string binding derived keys to Conch Remote Assist v1.
pub const HKDF_INFO: &[u8] = b"conch-assist-v1";

/// Direction byte for Controller -> Probe frames.
pub const DIR_CONTROLLER_TO_PROBE: u8 = 0x01;
/// Direction byte for Probe -> Controller frames.
pub const DIR_PROBE_TO_CONTROLLER: u8 = 0x02;

/// Maximum encrypted frame payload size (1 MiB), enforced before allocation/decryption.
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

const SEQ_LEN: usize = 8;
const TAG_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;
const OKM_LEN: usize = KEY_LEN * 2 + 4; // 32B c2p + 32B p2c + 4B SAS material

/// Volatile byte zeroing to scrub sensitive key material before drop.
pub fn scrub_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid, aligned, mutable reference to an initialized u8.
        unsafe {
            std::ptr::write_volatile(b, 0);
        }
    }
    compiler_fence(Ordering::SeqCst);
}

/// Fixed-size buffer whose contents are deterministically scrubbed on drop.
struct SensitiveBytes<const N: usize>([u8; N]);

impl<const N: usize> SensitiveBytes<N> {
    fn zeroed() -> Self {
        Self([0u8; N])
    }
}

impl<const N: usize> Drop for SensitiveBytes<N> {
    fn drop(&mut self) {
        scrub_bytes(&mut self.0);
    }
}

struct OkmLen(usize);

impl KeyType for OkmLen {
    fn len(&self) -> usize {
        self.0
    }
}

/// Endpoint role in a Remote Assist E2EE session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Controller,
    Probe,
}

/// Ephemeral X25519 keypair generated fresh for every session.
pub struct EphemeralKeypair {
    private_key: EphemeralPrivateKey,
    public_key: [u8; 32],
}

impl EphemeralKeypair {
    /// Generate a fresh X25519 ephemeral keypair using OS CSPRNG.
    pub fn generate() -> Result<Self, String> {
        let rng = SystemRandom::new();
        let private_key = EphemeralPrivateKey::generate(&X25519, &rng)
            .map_err(|_| "failed to generate X25519 ephemeral keypair".to_string())?;
        let pub_raw = private_key
            .compute_public_key()
            .map_err(|_| "failed to compute X25519 public key".to_string())?;
        let mut public_key = [0u8; 32];
        if pub_raw.as_ref().len() != 32 {
            return Err("unexpected X25519 public key length".to_string());
        }
        public_key.copy_from_slice(pub_raw.as_ref());
        Ok(Self {
            private_key,
            public_key,
        })
    }

    /// Raw 32-byte X25519 public key.
    pub fn public_key_bytes(&self) -> &[u8; 32] {
        &self.public_key
    }

    /// Base64-encoded (standard) X25519 public key for relay handshake frames.
    pub fn public_key_b64(&self) -> String {
        B64.encode(self.public_key)
    }

    /// Perform X25519 ECDH + HKDF-SHA256 to derive directional AES-256-GCM keys and SAS code.
    /// Equivalent to [`Self::derive_channel_for_peer`] with `peer_id = None`.
    pub fn derive_channel(
        self,
        role: Role,
        peer_pubkey_b64: &str,
        pairing_code: &str,
    ) -> Result<SecureChannel, String> {
        self.derive_channel_for_peer(role, peer_pubkey_b64, pairing_code, None)
    }

    /// Perform X25519 ECDH + HKDF-SHA256 with optional per-peer domain-separated salt.
    ///
    /// - When `peer_id` is `None` or `Some(0)`: salt = `normalized_code.as_bytes()` (v1 compatible).
    /// - When `peer_id` is `Some(id)` with `id > 0`: salt = `format!("{normalized_code}:peer:{id}").as_bytes()`.
    pub fn derive_channel_for_peer(
        self,
        role: Role,
        peer_pubkey_b64: &str,
        pairing_code: &str,
        peer_id: Option<u32>,
    ) -> Result<SecureChannel, String> {
        let normalized_code = normalize_pairing_code(pairing_code)?;
        let peer_bytes = B64
            .decode(peer_pubkey_b64.trim())
            .map_err(|e| format!("invalid peer public key base64: {e}"))?;
        if peer_bytes.len() != 32 {
            return Err(format!(
                "invalid peer X25519 public key length: expected 32, got {}",
                peer_bytes.len()
            ));
        }
        if peer_bytes.iter().all(|&b| b == 0) {
            return Err("invalid all-zero peer X25519 public key".to_string());
        }

        let salt_material = match peer_id {
            Some(id) if id > 0 => format!("{normalized_code}:peer:{id}"),
            _ => normalized_code,
        };

        let peer_pub = UnparsedPublicKey::new(&X25519, &peer_bytes);
        let derived: Result<SecureChannel, String> =
            agreement::agree_ephemeral(self.private_key, &peer_pub, |shared_secret| {
                let mut okm_buf = SensitiveBytes::<OKM_LEN>::zeroed();
                let salt = Salt::new(HKDF_SHA256, salt_material.as_bytes());
                let prk = salt.extract(shared_secret);
                let okm = prk
                    .expand(&[HKDF_INFO], OkmLen(OKM_LEN))
                    .map_err(|_| "HKDF expansion failed".to_string())?;
                okm.fill(&mut okm_buf.0)
                    .map_err(|_| "HKDF fill failed".to_string())?;

                let mut c2p_raw = SensitiveBytes::<KEY_LEN>::zeroed();
                let mut p2c_raw = SensitiveBytes::<KEY_LEN>::zeroed();
                c2p_raw.0.copy_from_slice(&okm_buf.0[0..KEY_LEN]);
                p2c_raw.0.copy_from_slice(&okm_buf.0[KEY_LEN..KEY_LEN * 2]);

                let sas_raw = u32::from_be_bytes([
                    okm_buf.0[KEY_LEN * 2],
                    okm_buf.0[KEY_LEN * 2 + 1],
                    okm_buf.0[KEY_LEN * 2 + 2],
                    okm_buf.0[KEY_LEN * 2 + 3],
                ]);
                let sas_num = sas_raw % 10_000;
                let sas_code = format!("{:02}-{:02}", sas_num / 100, sas_num % 100);

                let c2p_key = LessSafeKey::new(
                    UnboundKey::new(&AES_256_GCM, &c2p_raw.0)
                        .map_err(|_| "failed to construct c2p AES-256-GCM key".to_string())?,
                );
                let p2c_key = LessSafeKey::new(
                    UnboundKey::new(&AES_256_GCM, &p2c_raw.0)
                        .map_err(|_| "failed to construct p2c AES-256-GCM key".to_string())?,
                );

                let (send_key, recv_key, send_dir, recv_dir) = match role {
                    Role::Controller => (
                        c2p_key,
                        p2c_key,
                        DIR_CONTROLLER_TO_PROBE,
                        DIR_PROBE_TO_CONTROLLER,
                    ),
                    Role::Probe => (
                        p2c_key,
                        c2p_key,
                        DIR_PROBE_TO_CONTROLLER,
                        DIR_CONTROLLER_TO_PROBE,
                    ),
                };

                Ok(SecureChannel {
                    role,
                    sender: ChannelSender {
                        key: send_key,
                        dir: send_dir,
                        send_seq: 0,
                        sas_code: sas_code.clone(),
                        max_frame_bytes: MAX_FRAME_BYTES,
                    },
                    receiver: ChannelReceiver {
                        key: recv_key,
                        dir: recv_dir,
                        last_recv_seq: 0,
                        sas_code,
                        max_frame_bytes: MAX_FRAME_BYTES,
                    },
                })
            })
            .map_err(|_| "X25519 key agreement failed".to_string())?;

        derived
    }
}

/// Persistent Ed25519 identity keypair held by a Conch controller for anti-impersonation auth.
pub struct ControllerIdentity {
    keypair: Ed25519KeyPair,
    public_key: [u8; 32],
}

impl fmt::Debug for ControllerIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControllerIdentity")
            .field("fingerprint", &self.fingerprint())
            .finish_non_exhaustive()
    }
}

impl ControllerIdentity {
    /// Generate a fresh PKCS#8-encoded Ed25519 private key using OS CSPRNG.
    pub fn generate_pkcs8() -> Result<Vec<u8>, String> {
        let rng = SystemRandom::new();
        let doc = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| "failed to generate Ed25519 controller identity".to_string())?;
        Ok(doc.as_ref().to_vec())
    }

    /// Reconstruct a [`ControllerIdentity`] from PKCS#8 DER bytes.
    pub fn from_pkcs8(pkcs8: &[u8]) -> Result<Self, String> {
        let keypair = Ed25519KeyPair::from_pkcs8(pkcs8)
            .map_err(|_| "invalid Ed25519 PKCS#8 controller identity key".to_string())?;
        let pub_slice = keypair.public_key().as_ref();
        if pub_slice.len() != 32 {
            return Err(format!(
                "unexpected Ed25519 public key length: {}",
                pub_slice.len()
            ));
        }
        let mut public_key = [0u8; 32];
        public_key.copy_from_slice(pub_slice);
        Ok(Self {
            keypair,
            public_key,
        })
    }

    /// Generate a fresh [`ControllerIdentity`] alongside its PKCS#8 DER bytes for secure storage.
    pub fn generate() -> Result<(Self, Vec<u8>), String> {
        let pkcs8 = Self::generate_pkcs8()?;
        let identity = Self::from_pkcs8(&pkcs8)?;
        Ok((identity, pkcs8))
    }

    /// Raw 32-byte Ed25519 public key.
    pub fn public_key_bytes(&self) -> &[u8; 32] {
        &self.public_key
    }

    /// Encoded trust key string (`"conch-ed25519:<standard-b64>"`).
    pub fn public_key_encoded(&self) -> String {
        format!("{TRUST_KEY_PREFIX}{}", B64.encode(self.public_key))
    }

    /// Human-readable SHA-256 fingerprint (`"SHA256:xxxxxxxx:yyyyyyyy"`).
    pub fn fingerprint(&self) -> String {
        format_key_fingerprint(&self.public_key)
    }

    /// Sign arbitrary message bytes with Ed25519 and return standard base64 signature.
    pub fn sign(&self, msg: &[u8]) -> String {
        let sig = self.keypair.sign(msg);
        B64.encode(sig.as_ref())
    }
}

/// Format an Ed25519 public key as `"SHA256:<8 hex>:<8 hex>"` (first 16 lowercase hex chars of SHA-256).
pub fn format_key_fingerprint(pubkey_bytes: &[u8; 32]) -> String {
    let hash = digest(&SHA256, pubkey_bytes);
    let h = hash.as_ref();
    format!(
        "SHA256:{:02x}{:02x}{:02x}{:02x}:{:02x}{:02x}{:02x}{:02x}",
        h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]
    )
}

/// Parse a `"conch-ed25519:<b64>"` or raw 32-byte standard base64 Ed25519 public key.
pub fn parse_trust_key(raw: &str) -> Result<[u8; 32], String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty Ed25519 trust key".to_string());
    }
    let b64 = trimmed.strip_prefix(TRUST_KEY_PREFIX).unwrap_or(trimmed).trim();
    let decoded = B64
        .decode(b64)
        .map_err(|e| format!("invalid Ed25519 trust key base64: {e}"))?;
    if decoded.len() != 32 {
        return Err(format!(
            "invalid Ed25519 trust key length: expected 32 bytes, got {}",
            decoded.len()
        ));
    }
    if decoded.iter().all(|&b| b == 0) {
        return Err("all-zero Ed25519 trust key rejected".to_string());
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&decoded);
    Ok(key)
}

/// Parse an `authorized_keys`-style text file (blank lines and `#` comments ignored;
/// first whitespace-separated token per line parsed with [`parse_trust_key`]).
pub fn parse_authorized_keys_text(content: &str) -> Result<Vec<[u8; 32]>, String> {
    let mut keys = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let token = trimmed.split_whitespace().next().unwrap_or("");
        let parsed = parse_trust_key(token)
            .map_err(|e| format!("authorized_keys line {}: {e}", idx + 1))?;
        if !keys.contains(&parsed) {
            keys.push(parsed);
        }
    }
    Ok(keys)
}

fn push_len_prefixed(buf: &mut Vec<u8>, bytes: &[u8]) {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(bytes);
}

/// Build the domain-separated canonical transcript signed by the Controller in `ControllerAuth`.
pub fn build_handshake_transcript(
    code: &str,
    peer_id: u32,
    ctrl_x25519_b64: &str,
    probe_x25519_b64: &str,
    relay_host: &str,
    ts_secs: u64,
) -> Result<Vec<u8>, String> {
    let normalized_code = normalize_pairing_code(code)?;
    let ctrl_pub = ctrl_x25519_b64.trim();
    let probe_pub = probe_x25519_b64.trim();
    let host_norm = relay_host
        .trim()
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();

    let mut out = Vec::with_capacity(
        24 + normalized_code.len() + ctrl_pub.len() + probe_pub.len() + host_norm.len() + 32,
    );
    out.extend_from_slice(b"conch-assist-auth-v2\0");
    push_len_prefixed(&mut out, normalized_code.as_bytes());
    out.extend_from_slice(&peer_id.to_be_bytes());
    push_len_prefixed(&mut out, ctrl_pub.as_bytes());
    push_len_prefixed(&mut out, probe_pub.as_bytes());
    push_len_prefixed(&mut out, host_norm.as_bytes());
    out.extend_from_slice(&ts_secs.to_be_bytes());
    Ok(out)
}

/// Build the domain-separated canonical transcript signed by the Controller in `CreateRoom`.
pub fn build_relay_create_transcript(ctrl_x25519_b64: &str, ts_secs: u64) -> Vec<u8> {
    let ctrl_pub = ctrl_x25519_b64.trim();
    let mut out = Vec::with_capacity(28 + ctrl_pub.len() + 12);
    out.extend_from_slice(b"conch-relay-create-v2\0");
    push_len_prefixed(&mut out, ctrl_pub.as_bytes());
    out.extend_from_slice(&ts_secs.to_be_bytes());
    out
}

/// Verify an Ed25519 base64 signature over `message` against a 32-byte public key.
pub fn verify_ed25519_signature(
    pubkey_bytes: &[u8; 32],
    message: &[u8],
    sig_b64: &str,
) -> Result<(), String> {
    if pubkey_bytes.iter().all(|&b| b == 0) {
        return Err("all-zero Ed25519 public key rejected".to_string());
    }
    let sig_bytes = B64
        .decode(sig_b64.trim())
        .map_err(|e| format!("invalid Ed25519 signature base64: {e}"))?;
    if sig_bytes.len() != 64 {
        return Err(format!(
            "invalid Ed25519 signature length: expected 64 bytes, got {}",
            sig_bytes.len()
        ));
    }
    SigUnparsedPublicKey::new(&ED25519, pubkey_bytes)
        .verify(message, &sig_bytes)
        .map_err(|_| "Ed25519 signature verification failed".to_string())
}

fn make_nonce(dir: u8, seq_be: [u8; SEQ_LEN]) -> Nonce {
    let mut raw = [0u8; NONCE_LEN];
    raw[0] = dir;
    raw[4..12].copy_from_slice(&seq_be);
    Nonce::assume_unique_for_key(raw)
}

/// Outbound half of an E2EE [`SecureChannel`] for zero-contention full-duplex operation.
pub struct ChannelSender {
    key: LessSafeKey,
    dir: u8,
    send_seq: u64,
    sas_code: String,
    max_frame_bytes: usize,
}

impl ChannelSender {
    pub fn sas_code(&self) -> &str {
        &self.sas_code
    }

    pub fn set_max_frame_bytes(&mut self, max: usize) {
        self.max_frame_bytes = max;
    }

    /// Seal `plaintext` into `[u64 seq_be][ciphertext || 16B GCM tag]`.
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let total_len = SEQ_LEN
            .checked_add(plaintext.len())
            .and_then(|n| n.checked_add(TAG_LEN))
            .ok_or_else(|| "plaintext length overflow".to_string())?;
        if total_len > self.max_frame_bytes {
            return Err(format!(
                "frame size {total_len} exceeds max_frame_bytes {}",
                self.max_frame_bytes
            ));
        }

        let next_seq = self
            .send_seq
            .checked_add(1)
            .ok_or_else(|| "send sequence counter exhausted".to_string())?;
        let seq_be = next_seq.to_be_bytes();
        let nonce = make_nonce(self.dir, seq_be);

        let mut buf = Vec::with_capacity(plaintext.len() + TAG_LEN);
        buf.extend_from_slice(plaintext);
        self.key
            .seal_in_place_append_tag(nonce, Aad::from(seq_be), &mut buf)
            .map_err(|_| "AES-256-GCM encryption failed".to_string())?;

        let mut frame = Vec::with_capacity(SEQ_LEN + buf.len());
        frame.extend_from_slice(&seq_be);
        frame.extend_from_slice(&buf);
        self.send_seq = next_seq;
        Ok(frame)
    }
}

/// Inbound half of an E2EE [`SecureChannel`] with strict monotonic replay/reorder rejection.
pub struct ChannelReceiver {
    key: LessSafeKey,
    dir: u8,
    last_recv_seq: u64,
    sas_code: String,
    max_frame_bytes: usize,
}

impl ChannelReceiver {
    pub fn sas_code(&self) -> &str {
        &self.sas_code
    }

    pub fn set_max_frame_bytes(&mut self, max: usize) {
        self.max_frame_bytes = max;
    }

    /// Open and authenticate `[u64 seq_be][ciphertext || 16B GCM tag]`.
    /// Rejects oversized frames before allocation, tampered frames, and any `seq <= last_recv_seq`.
    pub fn open(&mut self, frame: &[u8]) -> Result<Vec<u8>, String> {
        if frame.len() > self.max_frame_bytes {
            return Err(format!(
                "frame size {} exceeds max_frame_bytes {}",
                frame.len(),
                self.max_frame_bytes
            ));
        }
        if frame.len() < SEQ_LEN + TAG_LEN {
            return Err("frame too short".to_string());
        }

        let mut seq_be = [0u8; SEQ_LEN];
        seq_be.copy_from_slice(&frame[0..SEQ_LEN]);
        let seq = u64::from_be_bytes(seq_be);
        if seq <= self.last_recv_seq {
            return Err(format!(
                "replay or out-of-order frame rejected (seq={seq}, last={})",
                self.last_recv_seq
            ));
        }

        let nonce = make_nonce(self.dir, seq_be);
        let mut buf = frame[SEQ_LEN..].to_vec();
        let plaintext = self
            .key
            .open_in_place(nonce, Aad::from(seq_be), &mut buf)
            .map_err(|_| "AES-256-GCM authentication failed (tampered or wrong key)".to_string())?;
        let plain_len = plaintext.len();
        buf.truncate(plain_len);
        // Advance replay watermark ONLY after AEAD authentication succeeds.
        self.last_recv_seq = seq;
        Ok(buf)
    }
}

/// Full-duplex E2EE channel holding directional AES-256-GCM keys and monotonic counters.
pub struct SecureChannel {
    role: Role,
    sender: ChannelSender,
    receiver: ChannelReceiver,
}

impl SecureChannel {
    pub fn role(&self) -> Role {
        self.role
    }

    /// Human-verifiable 4-digit Short Authentication String (`XX-XX`) identical on both peers.
    pub fn sas_code(&self) -> &str {
        self.sender.sas_code()
    }

    pub fn set_max_frame_bytes(&mut self, max: usize) {
        self.sender.set_max_frame_bytes(max);
        self.receiver.set_max_frame_bytes(max);
    }

    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        self.sender.seal(plaintext)
    }

    pub fn open(&mut self, frame: &[u8]) -> Result<Vec<u8>, String> {
        self.receiver.open(frame)
    }

    /// Split into independent send/receive halves for full-duplex async tasks.
    pub fn split(self) -> (ChannelSender, ChannelReceiver) {
        (self.sender, self.receiver)
    }
}

/// Verify that a base64 public key decodes to a valid non-zero 32-byte X25519 key.
pub fn validate_pubkey_b64(pubkey_b64: &str) -> Result<(), String> {
    let bytes = B64
        .decode(pubkey_b64.trim())
        .map_err(|e| format!("invalid public key base64: {e}"))?;
    if bytes.len() != 32 {
        return Err(format!("invalid public key length: {}", bytes.len()));
    }
    if bytes.iter().all(|&b| b == 0) {
        return Err("all-zero public key rejected".to_string());
    }
    Ok(())
}
