//! ChaCha20-Poly1305 as CryptoKit spells it: ciphertext, then the 16-byte tag.
//!
//! The MizarNet nonce is twelve bytes: four zeros, then the packet number as
//! an 8-byte big-endian integer. The nonce is not on the wire.

fn quarter(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] ^= state[a];
    state[d] = state[d].rotate_left(16);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] ^= state[c];
    state[b] = state[b].rotate_left(12);
    state[a] = state[a].wrapping_add(state[b]);
    state[d] ^= state[a];
    state[d] = state[d].rotate_left(8);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] ^= state[c];
    state[b] = state[b].rotate_left(7);
}

fn chacha20_block(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for i in 0..8 {
        state[4 + i] = u32::from_le_bytes(key[i * 4..i * 4 + 4].try_into().expect("key"));
    }
    state[12] = counter;
    state[13] = u32::from_le_bytes(nonce[0..4].try_into().expect("nonce"));
    state[14] = u32::from_le_bytes(nonce[4..8].try_into().expect("nonce"));
    state[15] = u32::from_le_bytes(nonce[8..12].try_into().expect("nonce"));
    let start = state;
    for _ in 0..10 {
        quarter(&mut state, 0, 4, 8, 12);
        quarter(&mut state, 1, 5, 9, 13);
        quarter(&mut state, 2, 6, 10, 14);
        quarter(&mut state, 3, 7, 11, 15);
        quarter(&mut state, 0, 5, 10, 15);
        quarter(&mut state, 1, 6, 11, 12);
        quarter(&mut state, 2, 7, 8, 13);
        quarter(&mut state, 3, 4, 9, 14);
    }
    for i in 0..16 {
        state[i] = state[i].wrapping_add(start[i]);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[i * 4..i * 4 + 4].copy_from_slice(&state[i].to_le_bytes());
    }
    out
}

fn xor_keystream(key: &[u8; 32], nonce: &[u8; 12], input: &[u8], counter: u32) -> Vec<u8> {
    let mut out = vec![0u8; input.len()];
    let mut offset = 0;
    let mut block_counter = counter;
    while offset < input.len() {
        let block = chacha20_block(key, nonce, block_counter);
        let n = (input.len() - offset).min(64);
        for i in 0..n {
            out[offset + i] = input[offset + i] ^ block[i];
        }
        offset += n;
        block_counter = block_counter.wrapping_add(1);
    }
    out
}

fn clamp_r(raw: &[u8; 16]) -> u128 {
    let mut r = *raw;
    r[3] &= 15;
    r[7] &= 15;
    r[11] &= 15;
    r[15] &= 15;
    r[4] &= 252;
    r[8] &= 252;
    r[12] &= 252;
    u128::from_le_bytes(r)
}

fn widening_mul(left: u128, right: u128) -> (u128, u128) {
    let a0 = left as u64 as u128;
    let a1 = left >> 64;
    let b0 = right as u64 as u128;
    let b1 = right >> 64;
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 64) + (p01 & u64::MAX as u128) + (p10 & u64::MAX as u128);
    let lo = (p00 & u64::MAX as u128) | ((mid & u64::MAX as u128) << 64);
    let hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64);
    (lo, hi)
}

/// Reduce `lo + hi * 2^128 + top * 2^256` modulo `2^130 - 5`.
///
/// The result is `(low 128 bits, bits 128 and 129)`.
fn reduce_1305(lo: u128, hi: u128, top: u128) -> (u128, u8) {
    let high_lo_sum = (hi >> 2).wrapping_add((top & 0x03) << 126);
    let high_lo_carry = if high_lo_sum < (hi >> 2) { 1u128 } else { 0 };
    let high_hi = (top >> 2).wrapping_add(high_lo_carry);
    let (p0, p1) = widening_mul(high_lo_sum, 5);
    let (q0, q1) = widening_mul(high_hi, 5);
    let mut acc_lo = lo;
    let mut acc_hi = hi & 0x03;
    let sum = acc_lo.wrapping_add(p0);
    let carry = if sum < acc_lo { 1u128 } else { 0 };
    acc_lo = sum;
    acc_hi = acc_hi.wrapping_add(p1).wrapping_add(q0).wrapping_add(carry);
    let extra = (acc_hi >> 2).wrapping_add(q1 << 126);
    acc_hi &= 0x03;
    if extra != 0 {
        let (e0, e1) = widening_mul(extra, 5);
        let sum = acc_lo.wrapping_add(e0);
        let carry = if sum < acc_lo { 1u128 } else { 0 };
        acc_lo = sum;
        acc_hi = acc_hi.wrapping_add(e1).wrapping_add(carry);
    }
    fully_reduce(acc_lo, acc_hi)
}

fn fully_reduce(mut lo: u128, mut hi: u128) -> (u128, u8) {
    for _ in 0..3 {
        if hi > 3 {
            let spill = hi >> 2;
            hi &= 0x03;
            let (e0, e1) = widening_mul(spill, 5);
            let sum = lo.wrapping_add(e0);
            let carry = if sum < lo { 1u128 } else { 0 };
            lo = sum;
            hi = hi.wrapping_add(e1).wrapping_add(carry);
            continue;
        }
        // Subtract 2^130-5 while the 130-bit value is at least that large.
        let (sum, overflow) = lo.overflowing_add(5);
        if hi + u128::from(overflow) >= 4 {
            lo = sum;
            hi = hi + u128::from(overflow) - 4;
            continue;
        }
        break;
    }
    (lo, hi as u8)
}

pub fn poly1305(one_time_key: &[u8; 32], message: &[u8]) -> [u8; 16] {
    let mut r_bytes = [0u8; 16];
    r_bytes.copy_from_slice(&one_time_key[..16]);
    let r = clamp_r(&r_bytes);
    let mut acc_lo = 0u128;
    let mut acc_hi = 0u8;
    let mut offset = 0;
    while offset < message.len() {
        let n = (message.len() - offset).min(16);
        let mut block = [0u8; 17];
        block[..n].copy_from_slice(&message[offset..offset + n]);
        block[n] = 1;
        let add = u128::from_le_bytes(block[..16].try_into().expect("block"));
        let sum = acc_lo.wrapping_add(add);
        let carry = u128::from(sum < acc_lo);
        acc_lo = sum;
        let hi = u128::from(acc_hi) + u128::from(block[16]) + carry;
        let (plo, phi) = widening_mul(acc_lo, r);
        let (qlo, qhi) = widening_mul(hi, r);
        let mid = phi.wrapping_add(qlo);
        let mid_carry = u128::from(mid < phi);
        let (nlo, nhi) = reduce_1305(plo, mid, qhi.wrapping_add(mid_carry));
        acc_lo = nlo;
        acc_hi = nhi;
        offset += n;
    }
    let (acc_lo, _) = fully_reduce(acc_lo, u128::from(acc_hi));
    let mut tag = acc_lo.to_le_bytes();
    let mut carry = 0u16;
    for i in 0..16 {
        let sum = u16::from(tag[i]) + u16::from(one_time_key[16 + i]) + carry;
        tag[i] = sum as u8;
        carry = sum >> 8;
    }
    tag
}

fn pad16(out: &mut Vec<u8>) {
    let extra = (16 - (out.len() % 16)) % 16;
    out.extend(std::iter::repeat_n(0, extra));
}

pub fn aead_seal(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let one_time = chacha20_block(key, nonce, 0);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&one_time[..32]);
    let ciphertext = xor_keystream(key, nonce, plaintext, 1);
    let mut mac_input = Vec::with_capacity(aad.len() + ciphertext.len() + 32);
    mac_input.extend_from_slice(aad);
    pad16(&mut mac_input);
    mac_input.extend_from_slice(&ciphertext);
    pad16(&mut mac_input);
    mac_input.extend_from_slice(&(aad.len() as u64).to_le_bytes());
    mac_input.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    let tag = poly1305(&otk, &mac_input);
    let mut sealed = ciphertext;
    sealed.extend_from_slice(&tag);
    sealed
}

pub fn aead_open(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < 16 {
        return None;
    }
    let split = sealed.len() - 16;
    let ciphertext = &sealed[..split];
    let tag = &sealed[split..];
    let one_time = chacha20_block(key, nonce, 0);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&one_time[..32]);
    let mut mac_input = Vec::with_capacity(aad.len() + ciphertext.len() + 32);
    mac_input.extend_from_slice(aad);
    pad16(&mut mac_input);
    mac_input.extend_from_slice(ciphertext);
    pad16(&mut mac_input);
    mac_input.extend_from_slice(&(aad.len() as u64).to_le_bytes());
    mac_input.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    let expected = poly1305(&otk, &mac_input);
    if !constant_eq(tag, &expected) {
        return None;
    }
    Some(xor_keystream(key, nonce, ciphertext, 1))
}

fn constant_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Twelve-byte nonce: four zero bytes, then the packet number as eight
/// big-endian bytes. A `u32` number therefore sits in the last four bytes.
pub fn packet_nonce(packet_number: u32) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[8..].copy_from_slice(&packet_number.to_be_bytes());
    nonce
}

pub fn seal_packet(key: &[u8; 32], packet_number: u32, aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    aead_seal(key, &packet_nonce(packet_number), aad, plaintext)
}

pub fn open_packet(
    key: &[u8; 32],
    packet_number: u32,
    aad: &[u8],
    sealed: &[u8],
) -> Option<Vec<u8>> {
    aead_open(key, &packet_nonce(packet_number), aad, sealed)
}

#[cfg(test)]
mod tests {
    use super::{aead_open, aead_seal, chacha20_block, poly1305};

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex"))
            .collect()
    }

    fn hex(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out
    }

    #[test]
    fn chacha20_zero_block() {
        let block = chacha20_block(&[0u8; 32], &[0u8; 12], 0);
        assert_eq!(
            hex(&block),
            "76b8e0ada0f13d90405d6ae55386bd28bdd219b8a08ded1aa836efcc8b770dc7da41597c5157488d7724e03fb8d84a376a43b8f41518a11cc387b669b2ee6586"
        );
    }

    #[test]
    fn poly1305_rfc_message() {
        let key = unhex("85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b");
        let mut otk = [0u8; 32];
        otk.copy_from_slice(&key);
        let tag = poly1305(&otk, b"Cryptographic Forum Research Group");
        assert_eq!(hex(&tag), "a8061dc1305136c6c22b8baf0c0127a9");
    }

    #[test]
    fn rfc8439_chacha20_poly1305_vector() {
        let key_vec = unhex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
        let key: [u8; 32] = key_vec.try_into().expect("key");
        let nonce_vec = unhex("070000004041424344454647");
        let nonce: [u8; 12] = nonce_vec.try_into().expect("nonce");
        let aad = unhex("50515253c0c1c2c3c4c5c6c7");
        let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let expected_ciphertext = concat!(
            "d31a8d34648e60db7b86afbc53ef7ec2",
            "a4aded51296e08fea9e2b5a736ee62d6",
            "3dbea45e8ca9671282fafb69da92728b",
            "1a71de0a9e060b2905d6a5b67ecd3b36",
            "92ddbd7f2d778b8c9803aee328091b58",
            "fab324e4fad675945585808b4831d7bc",
            "3ff4def08e4b7a9de576d26586cec64b",
            "6116"
        );
        let expected_tag = "1ae10b594f09e26a7e902ecbd0600691";
        let sealed = aead_seal(&key, &nonce, &aad, plaintext);
        assert_eq!(hex(&sealed), format!("{expected_ciphertext}{expected_tag}"));
        assert_eq!(
            aead_open(&key, &nonce, &aad, &sealed).as_deref(),
            Some(plaintext.as_slice())
        );
        let mut bad = sealed.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(aead_open(&key, &nonce, &aad, &bad).is_none());
    }

    #[test]
    fn seal_round_trips_and_rejects_a_flipped_bit() {
        let key = [7u8; 32];
        let nonce = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let sealed = aead_seal(&key, &nonce, b"hdr", b"hello mizar");
        assert_eq!(
            aead_open(&key, &nonce, b"hdr", &sealed).as_deref(),
            Some(b"hello mizar".as_slice())
        );
        let mut bad = sealed.clone();
        bad[0] ^= 1;
        assert!(aead_open(&key, &nonce, b"hdr", &bad).is_none());
        assert!(aead_open(&key, &nonce, b"hdR", &sealed).is_none());
    }
}
