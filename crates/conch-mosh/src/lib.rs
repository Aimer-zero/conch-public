// SPDX-License-Identifier: MPL-2.0
//! Native Mosh UDP SSP client implemented in Rust.
//!
//! Implements:
//! - RFC 7253 AES-128-OCB3 authenticated encryption ([`ocb3`])
//! - Mosh SSP UDP packet framing, `MOSH_KEY` decoding, zlib framing, and wire Protobuf
//!   codecs ([`proto`])
//! - UDP instruction fragmentation and out-of-order reassembly ([`fragment`])
//! - Asynchronous Tokio SSP client with SRTT adaptive retransmission, sliding-window
//!   replay protection, and transparent UDP socket roaming ([`session`])

pub mod fragment;
pub mod ocb3;
pub mod proto;
pub mod session;

pub use fragment::{Fragment, FragmentAssembler, FragmentError, Fragmenter, DEFAULT_MTU};
pub use ocb3::{Aes128Ocb3, OcbError, KEY_LEN, NONCE_LEN, TAG_LEN};
pub use proto::{
    compress_zlib, decode_mosh_key, decompress_zlib, Direction, HostInstruction, HostMessage,
    Packet, ProtoError, TransportInstruction, UserInstruction, UserMessage, MAX_DECOMPRESSED_BYTES,
    MOSH_PROTOCOL_VERSION, TIMESTAMP_NONE,
};
pub use session::{connect, MoshConfig, MoshEvent, MoshHandle, ReplayWindow};
