//! Mosh SSP wire framing, `MOSH_KEY` decoding, zlib compression, and hand-crafted
//! Protobuf binary codecs (zero `protoc` / codegen dependency).

use crate::ocb3::{Aes128Ocb3, OcbError, KEY_LEN, NONCE_LEN, TAG_LEN};
use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine as _;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::fmt;
use std::io::{Read, Write};

/// Mosh SSP protocol version (`MOSH_PROTOCOL_VERSION = 2`).
pub const MOSH_PROTOCOL_VERSION: u32 = 2;

/// Sentinel timestamp value indicating "no timestamp / invalid" (`0xFFFF`).
pub const TIMESTAMP_NONE: u16 = 0xFFFF;

/// Maximum decompressed `TransportInstruction` size (4 MiB) to defend against zip-bomb DoS.
pub const MAX_DECOMPRESSED_BYTES: usize = 4 * 1024 * 1024;

/// Maximum 63-bit packet sequence number (bit 63 encodes packet direction).
pub const MAX_SEQ: u64 = 0x7FFF_FFFF_FFFF_FFFF;

/// Packet direction encoded in bit 63 of the UDP datagram's leading 8-byte header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Direction {
    ToServer = 0,
    ToClient = 1,
}

/// Errors encountered while encoding or decoding Mosh wire structures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoError {
    InvalidKey(String),
    PacketTooShort,
    UnexpectedDirection,
    Crypto(OcbError),
    Zlib(String),
    DecompressedTooLarge,
    UnexpectedEof,
    VarintOverflow,
    InvalidWireType(u8),
    InvalidFieldType(u32),
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKey(msg) => write!(f, "invalid MOSH_KEY: {msg}"),
            Self::PacketTooShort => write!(f, "UDP datagram shorter than Mosh minimum frame"),
            Self::UnexpectedDirection => write!(f, "unexpected Mosh packet direction bit"),
            Self::Crypto(e) => write!(f, "Mosh packet authentication failed: {e}"),
            Self::Zlib(msg) => write!(f, "zlib error: {msg}"),
            Self::DecompressedTooLarge => write!(
                f,
                "decompressed TransportInstruction exceeded {MAX_DECOMPRESSED_BYTES} byte cap"
            ),
            Self::UnexpectedEof => write!(f, "truncated protobuf message"),
            Self::VarintOverflow => write!(f, "protobuf varint overflow"),
            Self::InvalidWireType(wt) => write!(f, "unsupported protobuf wire type {wt}"),
            Self::InvalidFieldType(field) => {
                write!(f, "unexpected protobuf wire type for field {field}")
            }
        }
    }
}

impl std::error::Error for ProtoError {}

impl From<OcbError> for ProtoError {
    fn from(value: OcbError) -> Self {
        Self::Crypto(value)
    }
}

/// Decode a 22-character unpadded Base64 `MOSH_KEY` into a 16-byte AES-128 key.
pub fn decode_mosh_key(key_base64: &str) -> Result<[u8; KEY_LEN], ProtoError> {
    let trimmed = key_base64.trim();
    if trimmed.len() != 22 {
        return Err(ProtoError::InvalidKey(format!(
            "expected 22-char unpadded base64 key, got {} chars",
            trimmed.len()
        )));
    }
    let bytes = STANDARD_NO_PAD
        .decode(trimmed)
        .map_err(|e| ProtoError::InvalidKey(e.to_string()))?;
    bytes
        .try_into()
        .map_err(|v: Vec<u8>| ProtoError::InvalidKey(format!("expected 16 bytes, got {}", v.len())))
}

/// Peek the `(Direction, seq)` header of a raw Mosh UDP datagram without decrypting.
pub fn peek_packet_header(datagram: &[u8]) -> Result<(Direction, u64), ProtoError> {
    if datagram.len() < 8 + 4 + TAG_LEN {
        return Err(ProtoError::PacketTooShort);
    }
    let header = u64::from_be_bytes(datagram[0..8].try_into().expect("8-byte header"));
    let direction = if (header >> 63) == 0 {
        Direction::ToServer
    } else {
        Direction::ToClient
    };
    let seq = header & MAX_SEQ;
    Ok((direction, seq))
}

/// Authenticated Mosh UDP datagram envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub direction: Direction,
    pub seq: u64,
    pub timestamp: u16,
    pub timestamp_reply: u16,
    pub payload: Vec<u8>,
}

impl Packet {
    /// Encrypt and serialize this packet into a Mosh UDP datagram.
    pub fn encode(&self, cipher: &Aes128Ocb3) -> Vec<u8> {
        let header = ((self.direction as u64) << 63) | (self.seq & MAX_SEQ);
        let header_bytes = header.to_be_bytes();

        let mut nonce = [0u8; NONCE_LEN];
        nonce[4..12].copy_from_slice(&header_bytes);

        let mut pt = Vec::with_capacity(4 + self.payload.len());
        pt.extend_from_slice(&self.timestamp.to_be_bytes());
        pt.extend_from_slice(&self.timestamp_reply.to_be_bytes());
        pt.extend_from_slice(&self.payload);

        let ct = cipher.encrypt(&nonce, &[], &pt);
        let mut wire = Vec::with_capacity(8 + ct.len());
        wire.extend_from_slice(&header_bytes);
        wire.extend_from_slice(&ct);
        wire
    }

    /// Authenticate and decrypt a Mosh UDP datagram.
    pub fn decode(
        cipher: &Aes128Ocb3,
        expected_direction: Option<Direction>,
        datagram: &[u8],
    ) -> Result<Self, ProtoError> {
        let (direction, seq) = peek_packet_header(datagram)?;
        if let Some(expected) = expected_direction {
            if direction != expected {
                return Err(ProtoError::UnexpectedDirection);
            }
        }

        let mut nonce = [0u8; NONCE_LEN];
        nonce[4..12].copy_from_slice(&datagram[0..8]);

        let pt = cipher.decrypt(&nonce, &[], &datagram[8..])?;
        if pt.len() < 4 {
            return Err(ProtoError::PacketTooShort);
        }
        let timestamp = u16::from_be_bytes([pt[0], pt[1]]);
        let timestamp_reply = u16::from_be_bytes([pt[2], pt[3]]);
        let payload = pt[4..].to_vec();

        Ok(Self {
            direction,
            seq,
            timestamp,
            timestamp_reply,
            payload,
        })
    }
}

/// Zlib-compress serialized bytes (typically an encoded [`TransportInstruction`]).
pub fn compress_zlib(data: &[u8]) -> Result<Vec<u8>, ProtoError> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(data)
        .map_err(|e| ProtoError::Zlib(e.to_string()))?;
    encoder
        .finish()
        .map_err(|e| ProtoError::Zlib(e.to_string()))
}

/// Zlib-decompress bytes with a strict output size cap (`max_len`) to guard against zip bombs.
pub fn decompress_zlib(data: &[u8], max_len: usize) -> Result<Vec<u8>, ProtoError> {
    let decoder = ZlibDecoder::new(data);
    let mut limited = decoder.take((max_len as u64).saturating_add(1));
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .map_err(|e| ProtoError::Zlib(e.to_string()))?;
    if out.len() > max_len {
        return Err(ProtoError::DecompressedTooLarge);
    }
    Ok(out)
}

/// Mosh SSP `TransportBuffers.Instruction`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransportInstruction {
    pub protocol_version: Option<u32>,
    pub old_num: Option<u64>,
    pub new_num: Option<u64>,
    pub ack_num: Option<u64>,
    pub throwaway_num: Option<u64>,
    pub diff: Vec<u8>,
    pub chaff: Vec<u8>,
}

impl TransportInstruction {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(v) = self.protocol_version {
            write_varint_field(&mut out, 1, u64::from(v));
        }
        if let Some(v) = self.old_num {
            write_varint_field(&mut out, 2, v);
        }
        if let Some(v) = self.new_num {
            write_varint_field(&mut out, 3, v);
        }
        if let Some(v) = self.ack_num {
            write_varint_field(&mut out, 4, v);
        }
        if let Some(v) = self.throwaway_num {
            write_varint_field(&mut out, 5, v);
        }
        if !self.diff.is_empty() {
            write_bytes_field(&mut out, 6, &self.diff);
        }
        if !self.chaff.is_empty() {
            write_bytes_field(&mut out, 7, &self.chaff);
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtoError> {
        let mut reader = ProtoReader::new(bytes);
        let mut msg = Self::default();
        while !reader.is_empty() {
            let (field_num, wire_type) = reader.read_tag()?;
            match field_num {
                1 => msg.protocol_version = Some(reader.expect_varint(1, wire_type)? as u32),
                2 => msg.old_num = Some(reader.expect_varint(2, wire_type)?),
                3 => msg.new_num = Some(reader.expect_varint(3, wire_type)?),
                4 => msg.ack_num = Some(reader.expect_varint(4, wire_type)?),
                5 => msg.throwaway_num = Some(reader.expect_varint(5, wire_type)?),
                6 => msg.diff = reader.expect_bytes(6, wire_type)?.to_vec(),
                7 => msg.chaff = reader.expect_bytes(7, wire_type)?.to_vec(),
                _ => reader.skip_field(wire_type)?,
            }
        }
        Ok(msg)
    }
}

/// Client-to-server instruction carried inside [`UserMessage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserInstruction {
    Keystroke(Vec<u8>),
    Resize { width: i32, height: i32 },
}

/// Mosh `ClientBuffers.UserMessage`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserMessage {
    pub instructions: Vec<UserInstruction>,
}

impl UserMessage {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for inst in &self.instructions {
            let mut inner_envelope = Vec::new();
            match inst {
                UserInstruction::Keystroke(keys) => {
                    let mut ks = Vec::new();
                    write_bytes_field(&mut ks, 4, keys);
                    write_bytes_field(&mut inner_envelope, 2, &ks);
                }
                UserInstruction::Resize { width, height } => {
                    let mut rs = Vec::new();
                    write_varint_field(&mut rs, 5, i64::from(*width) as u64);
                    write_varint_field(&mut rs, 6, i64::from(*height) as u64);
                    write_bytes_field(&mut inner_envelope, 3, &rs);
                }
            }
            write_bytes_field(&mut out, 1, &inner_envelope);
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtoError> {
        let mut reader = ProtoReader::new(bytes);
        let mut instructions = Vec::new();
        while !reader.is_empty() {
            let (field_num, wire_type) = reader.read_tag()?;
            if field_num == 1 {
                let env_bytes = reader.expect_bytes(1, wire_type)?;
                decode_user_instruction(env_bytes, &mut instructions)?;
            } else {
                reader.skip_field(wire_type)?;
            }
        }
        Ok(Self { instructions })
    }
}

fn decode_user_instruction(
    bytes: &[u8],
    out: &mut Vec<UserInstruction>,
) -> Result<(), ProtoError> {
    let mut reader = ProtoReader::new(bytes);
    while !reader.is_empty() {
        let (field_num, wire_type) = reader.read_tag()?;
        match field_num {
            2 => {
                let ks_bytes = reader.expect_bytes(2, wire_type)?;
                let mut ks_reader = ProtoReader::new(ks_bytes);
                let mut keys = Vec::new();
                while !ks_reader.is_empty() {
                    let (f, wt) = ks_reader.read_tag()?;
                    if f == 4 {
                        keys = ks_reader.expect_bytes(4, wt)?.to_vec();
                    } else {
                        ks_reader.skip_field(wt)?;
                    }
                }
                out.push(UserInstruction::Keystroke(keys));
            }
            3 => {
                let rs_bytes = reader.expect_bytes(3, wire_type)?;
                let (width, height) = decode_resize_message(rs_bytes)?;
                out.push(UserInstruction::Resize { width, height });
            }
            _ => reader.skip_field(wire_type)?,
        }
    }
    Ok(())
}

/// Server-to-client instruction carried inside [`HostMessage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostInstruction {
    HostBytes(Vec<u8>),
    Resize { width: i32, height: i32 },
    EchoAck(u64),
}

/// Mosh `HostBuffers.HostMessage`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostMessage {
    pub instructions: Vec<HostInstruction>,
}

impl HostMessage {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for inst in &self.instructions {
            let mut inner_envelope = Vec::new();
            match inst {
                HostInstruction::HostBytes(hoststring) => {
                    let mut hb = Vec::new();
                    write_bytes_field(&mut hb, 4, hoststring);
                    write_bytes_field(&mut inner_envelope, 2, &hb);
                }
                HostInstruction::Resize { width, height } => {
                    let mut rs = Vec::new();
                    write_varint_field(&mut rs, 5, i64::from(*width) as u64);
                    write_varint_field(&mut rs, 6, i64::from(*height) as u64);
                    write_bytes_field(&mut inner_envelope, 3, &rs);
                }
                HostInstruction::EchoAck(num) => {
                    let mut ea = Vec::new();
                    write_varint_field(&mut ea, 8, *num);
                    write_bytes_field(&mut inner_envelope, 7, &ea);
                }
            }
            write_bytes_field(&mut out, 1, &inner_envelope);
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtoError> {
        let mut reader = ProtoReader::new(bytes);
        let mut instructions = Vec::new();
        while !reader.is_empty() {
            let (field_num, wire_type) = reader.read_tag()?;
            if field_num == 1 {
                let env_bytes = reader.expect_bytes(1, wire_type)?;
                decode_host_instruction(env_bytes, &mut instructions)?;
            } else {
                reader.skip_field(wire_type)?;
            }
        }
        Ok(Self { instructions })
    }
}

fn decode_host_instruction(
    bytes: &[u8],
    out: &mut Vec<HostInstruction>,
) -> Result<(), ProtoError> {
    let mut reader = ProtoReader::new(bytes);
    while !reader.is_empty() {
        let (field_num, wire_type) = reader.read_tag()?;
        match field_num {
            2 => {
                let hb_bytes = reader.expect_bytes(2, wire_type)?;
                let mut hb_reader = ProtoReader::new(hb_bytes);
                let mut hoststring = Vec::new();
                while !hb_reader.is_empty() {
                    let (f, wt) = hb_reader.read_tag()?;
                    if f == 4 {
                        hoststring = hb_reader.expect_bytes(4, wt)?.to_vec();
                    } else {
                        hb_reader.skip_field(wt)?;
                    }
                }
                out.push(HostInstruction::HostBytes(hoststring));
            }
            3 => {
                let rs_bytes = reader.expect_bytes(3, wire_type)?;
                let (width, height) = decode_resize_message(rs_bytes)?;
                out.push(HostInstruction::Resize { width, height });
            }
            7 => {
                let ea_bytes = reader.expect_bytes(7, wire_type)?;
                let mut ea_reader = ProtoReader::new(ea_bytes);
                let mut echo_ack_num = 0u64;
                while !ea_reader.is_empty() {
                    let (f, wt) = ea_reader.read_tag()?;
                    if f == 8 {
                        echo_ack_num = ea_reader.expect_varint(8, wt)?;
                    } else {
                        ea_reader.skip_field(wt)?;
                    }
                }
                out.push(HostInstruction::EchoAck(echo_ack_num));
            }
            _ => reader.skip_field(wire_type)?,
        }
    }
    Ok(())
}

fn decode_resize_message(bytes: &[u8]) -> Result<(i32, i32), ProtoError> {
    let mut reader = ProtoReader::new(bytes);
    let mut width = 0i32;
    let mut height = 0i32;
    while !reader.is_empty() {
        let (f, wt) = reader.read_tag()?;
        match f {
            5 => width = reader.expect_varint(5, wt)? as i32,
            6 => height = reader.expect_varint(6, wt)? as i32,
            _ => reader.skip_field(wt)?,
        }
    }
    Ok((width, height))
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency Protobuf binary wire reader & writer
// ---------------------------------------------------------------------------

const WIRE_VARINT: u8 = 0;
const WIRE_FIXED64: u8 = 1;
const WIRE_LEN: u8 = 2;
const WIRE_FIXED32: u8 = 5;

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(((value as u8) & 0x7f) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn write_tag(out: &mut Vec<u8>, field_num: u32, wire_type: u8) {
    write_varint(out, (u64::from(field_num) << 3) | u64::from(wire_type));
}

fn write_varint_field(out: &mut Vec<u8>, field_num: u32, value: u64) {
    write_tag(out, field_num, WIRE_VARINT);
    write_varint(out, value);
}

fn write_bytes_field(out: &mut Vec<u8>, field_num: u32, bytes: &[u8]) {
    write_tag(out, field_num, WIRE_LEN);
    write_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

struct ProtoReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ProtoReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn read_varint(&mut self) -> Result<u64, ProtoError> {
        let mut result = 0u64;
        let mut shift = 0u32;
        for _ in 0..10 {
            if self.pos >= self.buf.len() {
                return Err(ProtoError::UnexpectedEof);
            }
            let byte = self.buf[self.pos];
            self.pos += 1;
            if shift == 63 && byte > 1 {
                return Err(ProtoError::VarintOverflow);
            }
            result |= u64::from(byte & 0x7f) << shift;
            if (byte & 0x80) == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err(ProtoError::VarintOverflow)
    }

    fn read_tag(&mut self) -> Result<(u32, u8), ProtoError> {
        let raw = self.read_varint()?;
        let wire_type = (raw & 0x07) as u8;
        let field_num = (raw >> 3) as u32;
        if field_num == 0 {
            return Err(ProtoError::InvalidFieldType(0));
        }
        Ok((field_num, wire_type))
    }

    fn read_bytes(&mut self) -> Result<&'a [u8], ProtoError> {
        let len_u64 = self.read_varint()?;
        let len = usize::try_from(len_u64).map_err(|_| ProtoError::UnexpectedEof)?;
        if len > self.remaining() {
            return Err(ProtoError::UnexpectedEof);
        }
        let slice = &self.buf[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    fn expect_varint(&mut self, field_num: u32, wire_type: u8) -> Result<u64, ProtoError> {
        if wire_type != WIRE_VARINT {
            return Err(ProtoError::InvalidFieldType(field_num));
        }
        self.read_varint()
    }

    fn expect_bytes(&mut self, field_num: u32, wire_type: u8) -> Result<&'a [u8], ProtoError> {
        if wire_type != WIRE_LEN {
            return Err(ProtoError::InvalidFieldType(field_num));
        }
        self.read_bytes()
    }

    fn skip_field(&mut self, wire_type: u8) -> Result<(), ProtoError> {
        match wire_type {
            WIRE_VARINT => {
                let _ = self.read_varint()?;
                Ok(())
            }
            WIRE_FIXED64 => {
                if self.remaining() < 8 {
                    return Err(ProtoError::UnexpectedEof);
                }
                self.pos += 8;
                Ok(())
            }
            WIRE_LEN => {
                let _ = self.read_bytes()?;
                Ok(())
            }
            WIRE_FIXED32 => {
                if self.remaining() < 4 {
                    return Err(ProtoError::UnexpectedEof);
                }
                self.pos += 4;
                Ok(())
            }
            other => Err(ProtoError::InvalidWireType(other)),
        }
    }
}
