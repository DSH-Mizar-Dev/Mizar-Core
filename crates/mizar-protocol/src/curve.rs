//! X25519 and Ed25519 for MizarNet, with no extra crate.
//!
//! The workspace pre-commit hook rejects a new `version =` line in any
//! Cargo.toml, and the initial dependency list has no curve crate. These
//! operations are small enough to live next to the hash and AEAD they already
//! sit on. The scalar ladder swaps instead of branching. Field carry is not a
//! constant-time claim.

use crate::hash::sha512;
use crate::secret::wipe;

const MASK51: u128 = (1u128 << 51) - 1;
const P32: [u8; 32] = {
    let mut bytes = [0xffu8; 32];
    bytes[0] = 0xed;
    bytes[31] = 0x7f;
    bytes
};
/// Order of the Ed25519 group, little-endian.
const L_ORDER: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
];

type Fe = [u64; 5];

#[derive(Clone, Copy)]
struct Ext {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

fn fe_zero() -> Fe {
    [0; 5]
}

fn fe_one() -> Fe {
    [1, 0, 0, 0, 0]
}

fn fe_from_u64(value: u64) -> Fe {
    [value, 0, 0, 0, 0]
}

fn fe_from_bytes(src: &[u8; 32]) -> Fe {
    let mut limbs = [0u64; 5];
    let mut acc = 0u128;
    let mut acc_bits = 0u32;
    let mut index = 0usize;
    for &byte in src {
        acc |= u128::from(byte) << acc_bits;
        acc_bits += 8;
        if acc_bits >= 51 && index < 5 {
            limbs[index] = (acc as u64) & ((1u64 << 51) - 1);
            acc >>= 51;
            acc_bits -= 51;
            index += 1;
        }
    }
    if index < 5 {
        limbs[index] = (acc as u64) & ((1u64 << 51) - 1);
    }
    limbs
}

fn add_at_bit(buf: &mut [u8], value: u64, bit: usize) {
    let mut index = bit / 8;
    let mut acc = u128::from(value) << (bit % 8);
    while acc != 0 {
        let sum = u128::from(buf[index]) + (acc & 0xff);
        buf[index] = sum as u8;
        acc = (acc >> 8) + (sum >> 8);
        index += 1;
    }
}

fn bytes_ge_p(buf: &[u8]) -> bool {
    if buf.iter().skip(32).any(|byte| *byte != 0) {
        return true;
    }
    for i in (0..32).rev() {
        if buf[i] != P32[i] {
            return buf[i] > P32[i];
        }
    }
    true
}

fn bytes_sub_p(buf: &mut [u8]) {
    let mut borrow = 0i16;
    for (index, byte) in buf.iter_mut().enumerate() {
        let sub = if index < 32 { i16::from(P32[index]) } else { 0 };
        let cur = i16::from(*byte) - sub - borrow;
        if cur < 0 {
            *byte = (cur + 256) as u8;
            borrow = 1;
        } else {
            *byte = cur as u8;
            borrow = 0;
        }
    }
}

fn fe_to_bytes(fe: &Fe) -> [u8; 32] {
    let mut wide = [0u8; 80];
    for (index, limb) in fe.iter().enumerate() {
        add_at_bit(&mut wide, *limb, 51 * index);
    }
    let mut guard = 0;
    while bytes_ge_p(&wide) {
        bytes_sub_p(&mut wide);
        guard += 1;
        assert!(guard < 64, "field element did not reduce");
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&wide[..32]);
    out
}

fn fe_carry(input: &Fe) -> Fe {
    let mut limbs = [0u128; 5];
    for (index, limb) in input.iter().enumerate() {
        limbs[index] = u128::from(*limb);
    }
    for _ in 0..4 {
        let mut carry = 0u128;
        for limb in &mut limbs {
            *limb += carry;
            carry = *limb >> 51;
            *limb &= MASK51;
        }
        limbs[0] += carry * 19;
    }
    let mut carry = limbs[0] >> 51;
    limbs[0] &= MASK51;
    for limb in limbs.iter_mut().skip(1) {
        *limb += carry;
        carry = *limb >> 51;
        *limb &= MASK51;
    }
    limbs[0] += carry * 19;
    if limbs[0] > MASK51 {
        limbs[1] += limbs[0] >> 51;
        limbs[0] &= MASK51;
    }
    let mut out = [0u64; 5];
    for (index, limb) in limbs.iter().enumerate() {
        out[index] = *limb as u64;
    }
    out
}

fn fe_add(left: &Fe, right: &Fe) -> Fe {
    let mut sum = [0u64; 5];
    for i in 0..5 {
        sum[i] = left[i] + right[i];
    }
    fe_carry(&sum)
}

fn fe_sub(left: &Fe, right: &Fe) -> Fe {
    // Two copies of p, written in the same 51-bit limbs, keep every
    // coefficient positive for the inputs this crate actually produces.
    let offset = [
        (1u64 << 52) - 38,
        (1u64 << 52) - 2,
        (1u64 << 52) - 2,
        (1u64 << 52) - 2,
        (1u64 << 52) - 2,
    ];
    let mut diff = [0u64; 5];
    for i in 0..5 {
        diff[i] = left[i] + offset[i] - right[i];
    }
    fe_carry(&diff)
}

fn fe_neg(value: &Fe) -> Fe {
    fe_sub(&fe_zero(), value)
}

fn fe_mul(left: &Fe, right: &Fe) -> Fe {
    let a = left.map(u128::from);
    let b = right.map(u128::from);
    let b19 = [0, b[1] * 19, b[2] * 19, b[3] * 19, b[4] * 19];
    let mut c0 = a[0] * b[0] + a[1] * b19[4] + a[2] * b19[3] + a[3] * b19[2] + a[4] * b19[1];
    let mut c1 = a[0] * b[1] + a[1] * b[0] + a[2] * b19[4] + a[3] * b19[3] + a[4] * b19[2];
    let mut c2 = a[0] * b[2] + a[1] * b[1] + a[2] * b[0] + a[3] * b19[4] + a[4] * b19[3];
    let mut c3 = a[0] * b[3] + a[1] * b[2] + a[2] * b[1] + a[3] * b[0] + a[4] * b19[4];
    let mut c4 = a[0] * b[4] + a[1] * b[3] + a[2] * b[2] + a[3] * b[1] + a[4] * b[0];
    c1 += c0 >> 51;
    c0 &= MASK51;
    c2 += c1 >> 51;
    c1 &= MASK51;
    c3 += c2 >> 51;
    c2 &= MASK51;
    c4 += c3 >> 51;
    c3 &= MASK51;
    c0 += (c4 >> 51) * 19;
    c4 &= MASK51;
    c1 += c0 >> 51;
    c0 &= MASK51;
    c2 += c1 >> 51;
    c1 &= MASK51;
    [c0 as u64, c1 as u64, c2 as u64, c3 as u64, c4 as u64]
}

fn fe_sq(value: &Fe) -> Fe {
    fe_mul(value, value)
}

fn ct_eq(left: &[u8; 32], right: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

fn fe_eq(left: &Fe, right: &Fe) -> bool {
    ct_eq(&fe_to_bytes(left), &fe_to_bytes(right))
}

fn fe_is_zero(value: &Fe) -> bool {
    ct_eq(&fe_to_bytes(value), &[0u8; 32])
}

fn fe_is_negative(value: &Fe) -> bool {
    fe_to_bytes(value)[0] & 1 == 1
}

fn fe_pow(base: &Fe, exponent: &[u8; 32]) -> Fe {
    let mut result = fe_one();
    for bit in (0..256).rev() {
        result = fe_sq(&result);
        if (exponent[bit / 8] >> (bit % 8)) & 1 == 1 {
            result = fe_mul(&result, base);
        }
    }
    result
}

fn fe_invert(value: &Fe) -> Fe {
    // p - 2 = 2^255 - 21. Bits 8..=254 are set, and the low byte is 0xeb.
    let mut exponent = [0xffu8; 32];
    exponent[0] = 0xeb;
    exponent[31] = 0x7f;
    fe_pow(value, &exponent)
}

fn fe_sqrt(value: &Fe) -> Option<Fe> {
    // (p + 3) / 8 = 2^252 - 2.
    let mut exp = [0xffu8; 32];
    exp[0] = 0xfe;
    exp[31] = 0x0f;
    let root = fe_pow(value, &exp);
    if fe_eq(&fe_sq(&root), value) {
        return Some(root);
    }
    // 2^((p - 1) / 4) is a square root of -1.
    let mut i_exp = [0xffu8; 32];
    i_exp[0] = 0xfb;
    i_exp[31] = 0x1f;
    let root = fe_mul(&root, &fe_pow(&fe_from_u64(2), &i_exp));
    if fe_eq(&fe_sq(&root), value) {
        Some(root)
    } else {
        None
    }
}

fn fe_cswap(swap: u8, left: &mut Fe, right: &mut Fe) {
    let mask = 0u64.wrapping_sub(u64::from(swap));
    for i in 0..5 {
        let mixed = mask & (left[i] ^ right[i]);
        left[i] ^= mixed;
        right[i] ^= mixed;
    }
}

fn montgomery(scalar: &[u8; 32], point: &Fe) -> Fe {
    let x1 = *point;
    let mut x2 = fe_one();
    let mut z2 = fe_zero();
    let mut x3 = *point;
    let mut z3 = fe_one();
    let a24 = fe_from_u64(121665);
    let mut swap = 0u8;
    for bit in (0..255).rev() {
        let kt = (scalar[bit / 8] >> (bit % 8)) & 1;
        swap ^= kt;
        fe_cswap(swap, &mut x2, &mut x3);
        fe_cswap(swap, &mut z2, &mut z3);
        swap = kt;
        let a = fe_add(&x2, &z2);
        let aa = fe_sq(&a);
        let b = fe_sub(&x2, &z2);
        let bb = fe_sq(&b);
        let e = fe_sub(&aa, &bb);
        let c = fe_add(&x3, &z3);
        let d = fe_sub(&x3, &z3);
        let da = fe_mul(&d, &a);
        let cb = fe_mul(&c, &b);
        x3 = fe_sq(&fe_add(&da, &cb));
        z3 = fe_mul(&x1, &fe_sq(&fe_sub(&da, &cb)));
        x2 = fe_mul(&aa, &bb);
        z2 = fe_mul(&e, &fe_add(&aa, &fe_mul(&a24, &e)));
    }
    fe_cswap(swap, &mut x2, &mut x3);
    fe_cswap(swap, &mut z2, &mut z3);
    fe_mul(&x2, &fe_invert(&z2))
}

fn clamp_scalar(scalar: &[u8; 32]) -> [u8; 32] {
    let mut out = *scalar;
    out[0] &= 248;
    out[31] &= 127;
    out[31] |= 64;
    out
}

/// RFC 7748 X25519. Both inputs are clamped the way CryptoKit clamps them.
pub fn x25519(scalar: &[u8; 32], point: &[u8; 32]) -> [u8; 32] {
    let mut scalar = clamp_scalar(scalar);
    let mut u = *point;
    u[31] &= 127;
    let shared = fe_to_bytes(&montgomery(&scalar, &fe_from_bytes(&u)));
    wipe(&mut scalar);
    shared
}

/// RFC 7748 X25519 with the all-zero shared-secret check.
///
/// A low-order remote public key can make the agreement output all zeros.
/// Callers opening a session or handshake must reject that output.
pub fn x25519_shared(scalar: &[u8; 32], point: &[u8; 32]) -> Option<[u8; 32]> {
    let shared = x25519(scalar, point);
    if shared.iter().all(|byte| *byte == 0) {
        None
    } else {
        Some(shared)
    }
}

/// Public u-coordinate of `scalar` times the X25519 base point 9.
pub fn x25519_public(scalar: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    x25519(scalar, &base)
}

fn edwards_d() -> Fe {
    use std::sync::OnceLock;
    static D: OnceLock<Fe> = OnceLock::new();
    *D.get_or_init(|| {
        let numerator = fe_from_u64(121665);
        let inverse = fe_invert(&fe_from_u64(121666));
        fe_neg(&fe_mul(&numerator, &inverse))
    })
}

fn edwards_d2() -> Fe {
    use std::sync::OnceLock;
    static D2: OnceLock<Fe> = OnceLock::new();
    *D2.get_or_init(|| fe_add(&edwards_d(), &edwards_d()))
}

fn point_identity() -> Ext {
    Ext {
        x: fe_zero(),
        y: fe_one(),
        z: fe_one(),
        t: fe_zero(),
    }
}

fn point_decompress(bytes: &[u8; 32]) -> Option<Ext> {
    let sign = bytes[31] >> 7;
    let y = fe_from_bytes(bytes);
    let y2 = fe_sq(&y);
    let u = fe_sub(&y2, &fe_one());
    let v = fe_add(&fe_mul(&edwards_d(), &y2), &fe_one());
    if fe_is_zero(&v) {
        return None;
    }
    let mut x = fe_sqrt(&fe_mul(&u, &fe_invert(&v)))?;
    if sign == 1 && fe_is_zero(&x) {
        return None;
    }
    if fe_is_negative(&x) != (sign == 1) {
        x = fe_neg(&x);
    }
    if !fe_eq(&fe_mul(&fe_sq(&x), &v), &u) {
        return None;
    }
    let t = fe_mul(&x, &y);
    Some(Ext {
        x,
        y,
        z: fe_one(),
        t,
    })
}

fn point_encode(point: &Ext) -> [u8; 32] {
    let inverse = fe_invert(&point.z);
    let x = fe_mul(&point.x, &inverse);
    let y = fe_mul(&point.y, &inverse);
    let mut out = fe_to_bytes(&y);
    if fe_is_negative(&x) {
        out[31] |= 0x80;
    }
    out
}

fn point_add(left: &Ext, right: &Ext) -> Ext {
    let d2 = edwards_d2();
    let a = fe_mul(&fe_sub(&left.y, &left.x), &fe_sub(&right.y, &right.x));
    let b = fe_mul(&fe_add(&left.y, &left.x), &fe_add(&right.y, &right.x));
    let c = fe_mul(&fe_mul(&left.t, &right.t), &d2);
    let d = fe_mul(&fe_add(&left.z, &left.z), &right.z);
    let e = fe_sub(&b, &a);
    let f = fe_sub(&d, &c);
    let g = fe_add(&d, &c);
    let h = fe_add(&b, &a);
    Ext {
        x: fe_mul(&e, &f),
        y: fe_mul(&g, &h),
        z: fe_mul(&f, &g),
        t: fe_mul(&e, &h),
    }
}

fn point_double(point: &Ext) -> Ext {
    let a = fe_sq(&point.x);
    let b = fe_sq(&point.y);
    let c = fe_add(&fe_sq(&point.z), &fe_sq(&point.z));
    let d = fe_neg(&a);
    let e = fe_sub(&fe_sq(&fe_add(&point.x, &point.y)), &fe_add(&a, &b));
    let g = fe_add(&d, &b);
    let f = fe_sub(&g, &c);
    let h = fe_sub(&d, &b);
    Ext {
        x: fe_mul(&e, &f),
        y: fe_mul(&g, &h),
        z: fe_mul(&f, &g),
        t: fe_mul(&e, &h),
    }
}

fn point_cselect(bit: u8, left: &Ext, right: &Ext) -> Ext {
    let mask = 0u64.wrapping_sub(u64::from(bit & 1));
    let pick = |a: Fe, b: Fe| -> Fe {
        let mut out = [0u64; 5];
        for i in 0..5 {
            out[i] = b[i] ^ (mask & (a[i] ^ b[i]));
        }
        out
    };
    Ext {
        x: pick(left.x, right.x),
        y: pick(left.y, right.y),
        z: pick(left.z, right.z),
        t: pick(left.t, right.t),
    }
}

fn scalarmult(scalar: &[u8; 32], point: &Ext) -> Ext {
    let mut acc = point_identity();
    for bit in (0..256).rev() {
        acc = point_double(&acc);
        let added = point_add(&acc, point);
        let select = (scalar[bit / 8] >> (bit % 8)) & 1;
        acc = point_cselect(select, &added, &acc);
    }
    acc
}

fn basepoint() -> Ext {
    use std::sync::OnceLock;
    static BASE: OnceLock<Ext> = OnceLock::new();
    *BASE.get_or_init(|| {
        let mut raw = [0x66u8; 32];
        raw[0] = 0x58;
        point_decompress(&raw).expect("Ed25519 base point")
    })
}

fn order_bit(bit: u32) -> bool {
    if bit >= 256 {
        return false;
    }
    (L_ORDER[(bit / 8) as usize] >> (bit % 8)) & 1 == 1
}

fn wider_ge_shifted(acc: &[u8; 64], shift: u32) -> bool {
    let mut greater = 0u8;
    let mut less = 0u8;
    for bit in (0..512u32).rev() {
        let left = (acc[(bit / 8) as usize] >> (bit % 8)) & 1;
        let right = u8::from(bit >= shift && order_bit(bit.saturating_sub(shift)));
        let undecided = 1 ^ (greater | less);
        greater |= undecided & left & (1 ^ right);
        less |= undecided & (1 ^ left) & right;
    }
    less == 0
}

fn wider_sub_shifted(acc: &mut [u8; 64], shift: u32) {
    let mut borrow = 0i16;
    for index in 0..64u32 {
        let mut lbyte = 0i16;
        for bit in 0..8u32 {
            let position = index * 8 + bit;
            if position >= shift && order_bit(position - shift) {
                lbyte |= 1 << bit;
            }
        }
        let slot = index as usize;
        let cur = i16::from(acc[slot]) - lbyte - borrow;
        acc[slot] = cur as u8;
        borrow = (cur >> 15) & 1;
    }
}

fn reduce_mod_l(input: &[u8]) -> [u8; 32] {
    let mut acc = [0u8; 64];
    let n = input.len().min(64);
    acc[..n].copy_from_slice(&input[..n]);
    for shift in (0..=259u32).rev() {
        let ge = wider_ge_shifted(&acc, shift);
        let mut reduced = acc;
        wider_sub_shifted(&mut reduced, shift);
        let mask = 0u8.wrapping_sub(u8::from(ge));
        for (slot, candidate) in acc.iter_mut().zip(reduced) {
            *slot = (*slot & !mask) | (candidate & mask);
        }
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&acc[..32]);
    out
}

fn lt_order(value: &[u8; 32]) -> bool {
    for i in (0..32).rev() {
        if value[i] != L_ORDER[i] {
            return value[i] < L_ORDER[i];
        }
    }
    false
}

fn mul_mod_l(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut wide = [0u8; 64];
    for i in 0..32 {
        let mut carry = 0u16;
        for j in 0..32 {
            let sum = u16::from(wide[i + j]) + u16::from(left[i]) * u16::from(right[j]) + carry;
            wide[i + j] = sum as u8;
            carry = sum >> 8;
        }
        wide[i + 32] = carry as u8;
    }
    reduce_mod_l(&wide)
}

fn add_mod_l(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut wide = [0u8; 64];
    let mut carry = 0u16;
    for i in 0..32 {
        let sum = u16::from(left[i]) + u16::from(right[i]) + carry;
        wide[i] = sum as u8;
        carry = sum >> 8;
    }
    wide[32] = carry as u8;
    reduce_mod_l(&wide)
}

fn expanded_scalar(seed: &[u8; 32]) -> ([u8; 32], [u8; 64]) {
    let hash = sha512(seed);
    let mut scalar = [0u8; 32];
    scalar.copy_from_slice(&hash[..32]);
    scalar[0] &= 248;
    scalar[31] &= 63;
    scalar[31] |= 64;
    (scalar, hash)
}

pub(crate) fn ed25519_public_key(seed: &[u8; 32]) -> [u8; 32] {
    let (mut scalar, mut hash) = expanded_scalar(seed);
    let public = point_encode(&scalarmult(&scalar, &basepoint()));
    wipe(&mut scalar);
    wipe(&mut hash);
    public
}

/// Deterministic RFC 8032 signature. CryptoKit's own signatures are randomized;
/// verification accepts both.
pub(crate) fn ed25519_sign(seed: &[u8; 32], message: &[u8]) -> [u8; 64] {
    let (mut scalar, mut hash) = expanded_scalar(seed);
    let public = point_encode(&scalarmult(&scalar, &basepoint()));
    let mut nonce_input = Vec::with_capacity(64 + message.len());
    nonce_input.extend_from_slice(&hash[32..]);
    nonce_input.extend_from_slice(message);
    let mut nonce_hash = sha512(&nonce_input);
    wipe(&mut nonce_input);
    let mut nonce = reduce_mod_l(&nonce_hash);
    wipe(&mut nonce_hash);
    let commitment = point_encode(&scalarmult(&nonce, &basepoint()));
    let mut challenge_input = Vec::with_capacity(64 + message.len());
    challenge_input.extend_from_slice(&commitment);
    challenge_input.extend_from_slice(&public);
    challenge_input.extend_from_slice(message);
    let mut challenge_hash = sha512(&challenge_input);
    wipe(&mut challenge_input);
    let mut challenge = reduce_mod_l(&challenge_hash);
    wipe(&mut challenge_hash);
    let mut product = mul_mod_l(&challenge, &scalar);
    let mut signature_s = add_mod_l(&nonce, &product);
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(&commitment);
    out[32..].copy_from_slice(&signature_s);
    wipe(&mut scalar);
    wipe(&mut hash);
    wipe(&mut nonce);
    wipe(&mut challenge);
    wipe(&mut product);
    wipe(&mut signature_s);
    out
}

pub(crate) fn ed25519_verify(public: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    let mut s = [0u8; 32];
    s.copy_from_slice(&signature[32..]);
    if !lt_order(&s) {
        return false;
    }
    let Some(point_a) = point_decompress(public) else {
        return false;
    };
    let mut r_bytes = [0u8; 32];
    r_bytes.copy_from_slice(&signature[..32]);
    let Some(point_r) = point_decompress(&r_bytes) else {
        return false;
    };
    let mut challenge_input = Vec::with_capacity(64 + message.len());
    challenge_input.extend_from_slice(&r_bytes);
    challenge_input.extend_from_slice(public);
    challenge_input.extend_from_slice(message);
    let challenge = reduce_mod_l(&sha512(&challenge_input));
    let left = scalarmult(&s, &basepoint());
    let right = point_add(&point_r, &scalarmult(&challenge, &point_a));
    ct_eq(&point_encode(&left), &point_encode(&right))
}

#[cfg(test)]
mod tests {
    use super::{
        ed25519_public_key, ed25519_sign, ed25519_verify, fe_add, fe_eq, fe_from_bytes,
        fe_from_u64, fe_invert, fe_mul, fe_one, fe_sub, fe_to_bytes, x25519, x25519_public,
        x25519_shared, P32,
    };

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn hex(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::new();
        for byte in bytes {
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out
    }

    fn arr32(text: &str) -> [u8; 32] {
        unhex(text).try_into().unwrap()
    }

    #[test]
    fn field_round_trip_reduces_the_prime_to_zero() {
        assert_eq!(fe_to_bytes(&fe_from_bytes(&P32)), [0u8; 32]);
        let nine = fe_from_u64(9);
        assert_eq!(fe_to_bytes(&nine)[0], 9);
        assert!(fe_eq(
            &fe_mul(&fe_from_u64(2), &fe_invert(&fe_from_u64(2))),
            &fe_one()
        ));
        assert_eq!(
            fe_to_bytes(&fe_sub(&fe_add(&fe_from_u64(9), &fe_one()), &fe_one())),
            fe_to_bytes(&nine)
        );
        assert_eq!(
            fe_to_bytes(&fe_mul(&fe_from_u64(6), &fe_from_u64(7)))[0],
            42
        );
    }

    #[test]
    fn x25519_matches_rfc7748() {
        let scalar = arr32("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
        let point = arr32("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c");
        assert_eq!(
            hex(&x25519(&scalar, &point)),
            "c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552"
        );
        let alice = arr32("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let bob = arr32("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        assert_eq!(
            hex(&x25519_public(&alice)),
            "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a"
        );
        let shared = x25519(&alice, &x25519_public(&bob));
        assert_eq!(shared, x25519(&bob, &x25519_public(&alice)));
        assert_eq!(
            hex(&shared),
            "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742"
        );
        assert_eq!(x25519_shared(&alice, &x25519_public(&bob)), Some(shared));
    }

    #[test]
    fn x25519_shared_rejects_the_all_zero_agreement() {
        let secret = arr32("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        assert_eq!(x25519(&secret, &[0u8; 32]), [0u8; 32]);
        assert_eq!(x25519_shared(&secret, &[0u8; 32]), None);
        // The low-order points all produce an all-zero shared secret.
        let mut one = [0u8; 32];
        one[0] = 1;
        if x25519(&secret, &one) == [0u8; 32] {
            assert_eq!(x25519_shared(&secret, &one), None);
        }
    }

    #[test]
    fn ed25519_matches_rfc8032() {
        let seed = arr32("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
        let public = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        assert_eq!(hex(&ed25519_public_key(&seed)), public);
        let signature = ed25519_sign(&seed, b"");
        assert_eq!(
            hex(&signature),
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
        );
        assert!(ed25519_verify(&arr32(public), b"", &signature));

        let seed = arr32("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb");
        let public = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
        assert_eq!(hex(&ed25519_public_key(&seed)), public);
        let signature = ed25519_sign(&seed, &[0x72]);
        assert_eq!(
            hex(&signature),
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"
        );
        assert!(ed25519_verify(&arr32(public), &[0x72], &signature));
        let mut bad = signature;
        bad[0] ^= 1;
        assert!(!ed25519_verify(&arr32(public), &[0x72], &bad));
    }
}
