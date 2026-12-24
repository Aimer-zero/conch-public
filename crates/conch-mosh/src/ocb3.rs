//! Clean-room RFC 7253 AES-128-OCB3 AEAD implementation (`AEAD_AES_128_OCB_TAGLEN128`).
//!
//! Parameters:
//! - Key length: 128 bits (16 bytes)
//! - Nonce length: 96 bits (12 bytes)
//! - Tag length: 128 bits (16 bytes)

use aes::cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aes::Aes128;
use std::fmt;
use subtle::ConstantTimeEq;

/// AES-128 key length in bytes.
pub const KEY_LEN: usize = 16;
/// OCB3 nonce length in bytes (96 bits, as used by Mosh and RFC 7253 Appendix A).
pub const NONCE_LEN: usize = 12;
/// Authentication tag length in bytes (128 bits).
pub const TAG_LEN: usize = 16;

const BLOCK_LEN: usize = 16;
const PRECOMPUTED_L: usize = 32;

/// Errors returned by AES-128-OCB3 decryption.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcbError {
    /// Input buffer is shorter than the 16-byte authentication tag.
    CiphertextTooShort,
    /// Authentication tag verification failed.
    AuthFailed,
}

impl fmt::Display for OcbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CiphertextTooShort => write!(f, "OCB3 ciphertext shorter than 16-byte tag"),
            Self::AuthFailed => write!(f, "OCB3 authentication tag mismatch"),
        }
    }
}

impl std::error::Error for OcbError {}

/// RFC 7253 AES-128-OCB3 AEAD cipher instance with precomputed `L_*`, `L_$`, and `L_i` masks.
#[derive(Clone)]
pub struct Aes128Ocb3 {
    cipher: Aes128,
    l_star: [u8; BLOCK_LEN],
    l_dollar: [u8; BLOCK_LEN],
    l_table: [[u8; BLOCK_LEN]; PRECOMPUTED_L],
}

impl fmt::Debug for Aes128Ocb3 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Aes128Ocb3").finish_non_exhaustive()
    }
}

impl Aes128Ocb3 {
    /// Initialize an AES-128-OCB3 instance from a 16-byte key.
    pub fn new(key: &[u8; KEY_LEN]) -> Self {
        let cipher = Aes128::new(&Array::from(*key));
        let l_star = encipher_raw(&cipher, [0u8; BLOCK_LEN]);
        let l_dollar = double_block(l_star);
        let mut l_table = [[0u8; BLOCK_LEN]; PRECOMPUTED_L];
        let mut cur = double_block(l_dollar);
        for slot in &mut l_table {
            *slot = cur;
            cur = double_block(cur);
        }
        Self {
            cipher,
            l_star,
            l_dollar,
            l_table,
        }
    }

    /// Encrypt `plaintext` with associated data `aad` and 12-byte `nonce`.
    /// Returns `ciphertext || tag` (`plaintext.len() + 16` bytes).
    pub fn encrypt(&self, nonce: &[u8; NONCE_LEN], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let mut offset = self.initial_offset(nonce);
        let mut checksum = [0u8; BLOCK_LEN];
        let mut out = Vec::with_capacity(plaintext.len() + TAG_LEN);

        let full_blocks = plaintext.len() / BLOCK_LEN;
        for idx in 0..full_blocks {
            let i = idx + 1;
            let l_i = self.get_l(i.trailing_zeros() as usize);
            xor_assign(&mut offset, &l_i);

            let p_i: [u8; BLOCK_LEN] = plaintext[idx * BLOCK_LEN..(idx + 1) * BLOCK_LEN]
                .try_into()
                .expect("full 16-byte block");
            let enc_in = xor_block(p_i, offset);
            let enc_out = self.encipher_block(enc_in);
            let c_i = xor_block(enc_out, offset);
            out.extend_from_slice(&c_i);
            xor_assign(&mut checksum, &p_i);
        }

        let rem = &plaintext[full_blocks * BLOCK_LEN..];
        if !rem.is_empty() {
            xor_assign(&mut offset, &self.l_star);
            let pad = self.encipher_block(offset);
            let mut padded = [0u8; BLOCK_LEN];
            for (j, &b) in rem.iter().enumerate() {
                out.push(b ^ pad[j]);
                padded[j] = b;
            }
            padded[rem.len()] = 0x80;
            xor_assign(&mut checksum, &padded);
        }

        let tag = self.finalize_tag(checksum, offset, aad);
        out.extend_from_slice(&tag);
        out
    }

    /// Decrypt `ciphertext_and_tag` with associated data `aad` and 12-byte `nonce`.
    ///
    /// Performs constant-time verification of the 16-byte authentication tag before returning
    /// plaintext; wipes the temporary buffer and returns [`OcbError::AuthFailed`] on mismatch.
    pub fn decrypt(
        &self,
        nonce: &[u8; NONCE_LEN],
        aad: &[u8],
        ciphertext_and_tag: &[u8],
    ) -> Result<Vec<u8>, OcbError> {
        if ciphertext_and_tag.len() < TAG_LEN {
            return Err(OcbError::CiphertextTooShort);
        }
        let ct_len = ciphertext_and_tag.len() - TAG_LEN;
        let ct = &ciphertext_and_tag[..ct_len];
        let recv_tag = &ciphertext_and_tag[ct_len..];

        let mut offset = self.initial_offset(nonce);
        let mut checksum = [0u8; BLOCK_LEN];
        let mut plaintext = Vec::with_capacity(ct_len);

        let full_blocks = ct_len / BLOCK_LEN;
        for idx in 0..full_blocks {
            let i = idx + 1;
            let l_i = self.get_l(i.trailing_zeros() as usize);
            xor_assign(&mut offset, &l_i);

            let c_i: [u8; BLOCK_LEN] = ct[idx * BLOCK_LEN..(idx + 1) * BLOCK_LEN]
                .try_into()
                .expect("full 16-byte block");
            let dec_in = xor_block(c_i, offset);
            let dec_out = self.decipher_block(dec_in);
            let p_i = xor_block(dec_out, offset);
            plaintext.extend_from_slice(&p_i);
            xor_assign(&mut checksum, &p_i);
        }

        let rem = &ct[full_blocks * BLOCK_LEN..];
        if !rem.is_empty() {
            xor_assign(&mut offset, &self.l_star);
            let pad = self.encipher_block(offset);
            let mut padded = [0u8; BLOCK_LEN];
            for (j, &b) in rem.iter().enumerate() {
                let p_byte = b ^ pad[j];
                plaintext.push(p_byte);
                padded[j] = p_byte;
            }
            padded[rem.len()] = 0x80;
            xor_assign(&mut checksum, &padded);
        }

        let expected_tag = self.finalize_tag(checksum, offset, aad);
        if bool::from(expected_tag.ct_eq(recv_tag)) {
            Ok(plaintext)
        } else {
            // Never leak unauthenticated plaintext bytes.
            plaintext.fill(0);
            Err(OcbError::AuthFailed)
        }
    }

    #[inline]
    fn encipher_block(&self, block: [u8; BLOCK_LEN]) -> [u8; BLOCK_LEN] {
        encipher_raw(&self.cipher, block)
    }

    #[inline]
    fn decipher_block(&self, block: [u8; BLOCK_LEN]) -> [u8; BLOCK_LEN] {
        let mut arr = Array::from(block);
        self.cipher.decrypt_block(&mut arr);
        arr.into()
    }

    #[inline]
    fn get_l(&self, idx: usize) -> [u8; BLOCK_LEN] {
        if idx < PRECOMPUTED_L {
            self.l_table[idx]
        } else {
            let mut cur = self.l_table[PRECOMPUTED_L - 1];
            for _ in PRECOMPUTED_L..=idx {
                cur = double_block(cur);
            }
            cur
        }
    }

    /// RFC 7253 Section 4.2 nonce processing for `TAGLEN = 128` and 96-bit `N`.
    fn initial_offset(&self, nonce: &[u8; NONCE_LEN]) -> [u8; BLOCK_LEN] {
        // Nonce = num2str(TAGLEN mod 128, 7) || zeros(120 - 96) || 1 || N
        //       = 0x00 0x00 0x00 0x01 || N[0..12]
        let mut nonce_block = [0u8; BLOCK_LEN];
        nonce_block[3] = 0x01;
        nonce_block[4..16].copy_from_slice(nonce);

        let bottom = (nonce_block[15] & 0x3f) as usize;
        nonce_block[15] &= 0xc0;
        let ktop = self.encipher_block(nonce_block);

        // Stretch = Ktop || (Ktop[1..64] xor Ktop[9..72])
        let mut stretch = [0u8; 24];
        stretch[..16].copy_from_slice(&ktop);
        for i in 0..8 {
            stretch[16 + i] = ktop[i] ^ ktop[i + 1];
        }

        // Offset_0 = Stretch[1+bottom .. 128+bottom]
        let byte_shift = bottom >> 3;
        let bit_shift = bottom & 7;
        let mut offset = [0u8; BLOCK_LEN];
        if bit_shift == 0 {
            offset.copy_from_slice(&stretch[byte_shift..byte_shift + BLOCK_LEN]);
        } else {
            for (i, slot) in offset.iter_mut().enumerate() {
                *slot = (stretch[byte_shift + i] << bit_shift)
                    | (stretch[byte_shift + i + 1] >> (8 - bit_shift));
            }
        }
        offset
    }

    /// RFC 7253 Section 4.1 HASH(K, A).
    fn hash_aad(&self, aad: &[u8]) -> [u8; BLOCK_LEN] {
        let mut sum = [0u8; BLOCK_LEN];
        let mut offset = [0u8; BLOCK_LEN];

        let full_blocks = aad.len() / BLOCK_LEN;
        for idx in 0..full_blocks {
            let i = idx + 1;
            let l_i = self.get_l(i.trailing_zeros() as usize);
            xor_assign(&mut offset, &l_i);

            let a_i: [u8; BLOCK_LEN] = aad[idx * BLOCK_LEN..(idx + 1) * BLOCK_LEN]
                .try_into()
                .expect("full 16-byte AAD block");
            let enc = self.encipher_block(xor_block(a_i, offset));
            xor_assign(&mut sum, &enc);
        }

        let rem = &aad[full_blocks * BLOCK_LEN..];
        if !rem.is_empty() {
            xor_assign(&mut offset, &self.l_star);
            let mut padded = [0u8; BLOCK_LEN];
            padded[..rem.len()].copy_from_slice(rem);
            padded[rem.len()] = 0x80;
            let enc = self.encipher_block(xor_block(padded, offset));
            xor_assign(&mut sum, &enc);
        }

        sum
    }

    #[inline]
    fn finalize_tag(
        &self,
        checksum: [u8; BLOCK_LEN],
        offset: [u8; BLOCK_LEN],
        aad: &[u8],
    ) -> [u8; TAG_LEN] {
        let mut tag_input = xor_block(checksum, offset);
        xor_assign(&mut tag_input, &self.l_dollar);
        let mut tag = self.encipher_block(tag_input);
        let aad_hash = self.hash_aad(aad);
        xor_assign(&mut tag, &aad_hash);
        tag
    }
}

#[inline]
fn encipher_raw(cipher: &Aes128, block: [u8; BLOCK_LEN]) -> [u8; BLOCK_LEN] {
    let mut arr = Array::from(block);
    cipher.encrypt_block(&mut arr);
    arr.into()
}

/// GF(2^128) doubling with polynomial x^128 + x^7 + x^2 + x + 1 (0x87), constant-time.
#[inline]
fn double_block(block: [u8; BLOCK_LEN]) -> [u8; BLOCK_LEN] {
    let v = u128::from_be_bytes(block);
    let msb = v >> 127;
    let mask = 0u128.wrapping_sub(msb);
    ((v << 1) ^ (0x87u128 & mask)).to_be_bytes()
}

#[inline]
fn xor_block(a: [u8; BLOCK_LEN], b: [u8; BLOCK_LEN]) -> [u8; BLOCK_LEN] {
    let mut out = [0u8; BLOCK_LEN];
    for i in 0..BLOCK_LEN {
        out[i] = a[i] ^ b[i];
    }
    out
}

#[inline]
fn xor_assign(dst: &mut [u8; BLOCK_LEN], src: &[u8; BLOCK_LEN]) {
    for i in 0..BLOCK_LEN {
        dst[i] ^= src[i];
    }
}
