//! Mosh SSP instruction fragmentation and bounded out-of-order reassembly.

use crate::ocb3::TAG_LEN;
use std::collections::BTreeMap;
use std::fmt;

/// Default safe UDP payload MTU (fits comfortably inside IPv6 1280B minimum path MTU).
pub const DEFAULT_MTU: usize = 1200;

/// Per-packet header overhead inside a UDP datagram:
/// 8B (dir+seq) + 16B (OCB3 tag) + 4B (timestamps) + 10B (fragment header).
pub const PACKET_OVERHEAD: usize = 8 + TAG_LEN + 4 + FRAGMENT_HEADER_LEN;

/// Wire size of a Mosh fragment header: `id: u64 BE` + `frag_field: u16 BE`.
pub const FRAGMENT_HEADER_LEN: usize = 10;

/// Maximum number of fragments accepted for a single instruction reassembly.
pub const MAX_FRAGMENTS: usize = 512;

/// Maximum total reassembled payload bytes per instruction (4 MiB).
pub const MAX_REASSEMBLED_BYTES: usize = 4 * 1024 * 1024;

/// Maximum representable 15-bit fragment index (`0x7FFF`).
const MAX_FRAGMENT_NUM: usize = 0x7FFF;

/// Errors raised during fragment encoding, decoding, fragmentation, or reassembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FragmentError {
    FragmentTooShort,
    TooManyFragments,
    PayloadTooLarge,
    InconsistentFinalMarker,
}

impl fmt::Display for FragmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FragmentTooShort => write!(f, "fragment shorter than 10-byte header"),
            Self::TooManyFragments => write!(f, "instruction exceeds maximum fragment count"),
            Self::PayloadTooLarge => write!(f, "reassembled instruction exceeds size limit"),
            Self::InconsistentFinalMarker => {
                write!(f, "conflicting final fragment marker in instruction")
            }
        }
    }
}

impl std::error::Error for FragmentError {}

/// Single wire-level Mosh SSP fragment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    pub id: u64,
    pub fragment_num: u16,
    pub is_final: bool,
    pub contents: Vec<u8>,
}

impl Fragment {
    /// Encode into the wire format placed inside the OCB3 plaintext after the 4-byte timestamps.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(FRAGMENT_HEADER_LEN + self.contents.len());
        out.extend_from_slice(&self.id.to_be_bytes());
        let field = ((u16::from(self.is_final)) << 15) | (self.fragment_num & 0x7FFF);
        out.extend_from_slice(&field.to_be_bytes());
        out.extend_from_slice(&self.contents);
        out
    }

    /// Decode a raw fragment slice (the `Packet::payload` bytes).
    pub fn decode(bytes: &[u8]) -> Result<Self, FragmentError> {
        if bytes.len() < FRAGMENT_HEADER_LEN {
            return Err(FragmentError::FragmentTooShort);
        }
        let id = u64::from_be_bytes(bytes[0..8].try_into().expect("8-byte id"));
        let field = u16::from_be_bytes([bytes[8], bytes[9]]);
        let is_final = (field & 0x8000) != 0;
        let fragment_num = field & 0x7FFF;
        Ok(Self {
            id,
            fragment_num,
            is_final,
            contents: bytes[FRAGMENT_HEADER_LEN..].to_vec(),
        })
    }
}

/// Splits compressed `TransportInstruction` payloads into MTU-bounded [`Fragment`]s.
#[derive(Debug, Clone)]
pub struct Fragmenter {
    next_id: u64,
    max_chunk_len: usize,
}

impl Default for Fragmenter {
    fn default() -> Self {
        Self::new(DEFAULT_MTU)
    }
}

impl Fragmenter {
    /// Create a fragmenter respecting the given UDP payload `mtu`.
    pub fn new(mtu: usize) -> Self {
        Self {
            next_id: 1,
            max_chunk_len: mtu.saturating_sub(PACKET_OVERHEAD).max(1),
        }
    }

    /// Fragment `payload` with a fresh incrementing `instruction_id`.
    pub fn make_fragments(&mut self, payload: &[u8]) -> Result<Vec<Fragment>, FragmentError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);

        if payload.is_empty() {
            return Ok(vec![Fragment {
                id,
                fragment_num: 0,
                is_final: true,
                contents: Vec::new(),
            }]);
        }

        let total_chunks = payload.len().div_ceil(self.max_chunk_len);
        if total_chunks > MAX_FRAGMENT_NUM + 1 {
            return Err(FragmentError::TooManyFragments);
        }

        let mut out = Vec::with_capacity(total_chunks);
        for (idx, chunk) in payload.chunks(self.max_chunk_len).enumerate() {
            out.push(Fragment {
                id,
                fragment_num: idx as u16,
                is_final: idx + 1 == total_chunks,
                contents: chunk.to_vec(),
            });
        }
        Ok(out)
    }
}

/// Out-of-order reassembler for incoming Mosh SSP fragments with memory/count limits.
#[derive(Debug)]
pub struct FragmentAssembler {
    current_id: Option<u64>,
    completed: bool,
    fragments: BTreeMap<u16, Vec<u8>>,
    final_num: Option<u16>,
    total_bytes: usize,
    max_fragments: usize,
    max_bytes: usize,
}

impl Default for FragmentAssembler {
    fn default() -> Self {
        Self::with_limits(MAX_FRAGMENTS, MAX_REASSEMBLED_BYTES)
    }
}

impl FragmentAssembler {
    pub fn with_limits(max_fragments: usize, max_bytes: usize) -> Self {
        Self {
            current_id: None,
            completed: false,
            fragments: BTreeMap::new(),
            final_num: None,
            total_bytes: 0,
            max_fragments,
            max_bytes,
        }
    }

    fn reset(&mut self, id: u64) {
        self.current_id = Some(id);
        self.completed = false;
        self.fragments.clear();
        self.final_num = None;
        self.total_bytes = 0;
    }

    /// Feed a decoded fragment. Returns `Ok(Some(reassembled))` once all fragments
    /// `0..=final_num` for the active instruction ID have arrived.
    pub fn add_fragment(&mut self, frag: Fragment) -> Result<Option<Vec<u8>>, FragmentError> {
        if (frag.fragment_num as usize) >= self.max_fragments {
            return Err(FragmentError::TooManyFragments);
        }

        match self.current_id {
            Some(cur_id) if frag.id < cur_id => {
                // Stale fragment from an older instruction; silently discard.
                return Ok(None);
            }
            Some(cur_id) if frag.id > cur_id => {
                // Newer instruction started; abandon any incomplete older instruction.
                self.reset(frag.id);
            }
            Some(_) => {
                if self.completed {
                    // Duplicate fragment for an already-completed instruction.
                    return Ok(None);
                }
            }
            None => {
                self.reset(frag.id);
            }
        }

        if let Some(existing_final) = self.final_num {
            if frag.fragment_num > existing_final
                || (frag.is_final && frag.fragment_num != existing_final)
            {
                return Err(FragmentError::InconsistentFinalMarker);
            }
        }

        if frag.is_final {
            if let Some(&max_seen) = self.fragments.keys().next_back() {
                if max_seen > frag.fragment_num {
                    return Err(FragmentError::InconsistentFinalMarker);
                }
            }
            self.final_num = Some(frag.fragment_num);
        }

        if !self.fragments.contains_key(&frag.fragment_num) {
            let new_total = self.total_bytes.saturating_add(frag.contents.len());
            if new_total > self.max_bytes {
                self.fragments.clear();
                self.total_bytes = 0;
                self.final_num = None;
                return Err(FragmentError::PayloadTooLarge);
            }
            self.total_bytes = new_total;
            self.fragments.insert(frag.fragment_num, frag.contents);
        }

        if let Some(last) = self.final_num {
            let expected = (last as usize) + 1;
            if self.fragments.len() == expected {
                let assembled = if last == 0 {
                    self.fragments.remove(&0).unwrap_or_default()
                } else {
                    let mut buf = Vec::with_capacity(self.total_bytes);
                    for idx in 0..=last {
                        if let Some(chunk) = self.fragments.remove(&idx) {
                            buf.extend_from_slice(&chunk);
                        }
                    }
                    buf
                };
                self.completed = true;
                self.total_bytes = 0;
                self.final_num = None;
                return Ok(Some(assembled));
            }
        }

        Ok(None)
    }
}
