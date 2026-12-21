//! Ed25519 signatures (RFC 8032), written here on the Curve25519 field arithmetic of `x25519`. The steps follow
//! TweetNaCl: the same instructions for every secret, points swapped with masks. Verification is strict about
//! the encoding: S must be below the group order, so a signature cannot be altered into a second valid one.

use crate::sha2::{Digest, Sha512};
#[cfg(not(target_os = "none"))]
use crate::x25519::edwards::add_base_public;
#[cfg(target_os = "none")]
use crate::x25519::edwards::base;
use crate::x25519::edwards::{ONE, Point, ZERO, add_points, digits, double};
#[cfg(target_os = "none")]
use crate::x25519::swap;
use crate::x25519::{Field, add, multiply, pack, square, subtract, unpack, words};
use crate::zeroize::Zeroize;

const D: Field = words([
    0x78a3, 0x1359, 0x4dca, 0x75eb, 0xd8ab, 0x4141, 0x0a4d, 0x0070, 0xe898, 0x7779, 0x4079, 0x8cc7, 0xfe73, 0x2b6f,
    0x6cee, 0x5203,
]);
/// The square root of -1.
const I: Field = words([
    0xa0b0, 0x4a0e, 0x1b27, 0xc4ee, 0xe478, 0xad2f, 0x1806, 0x2f43, 0xd7a7, 0x3dfb, 0x0099, 0x2b4d, 0xdf0b, 0x4fc1,
    0x2480, 0x2b83,
]);
/// The group order, little-endian.
const L: [i64; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
];

#[cfg(target_os = "none")]
fn point_swap(p: &mut Point, q: &mut Point, bit: i64) {
    for i in 0..4 {
        swap(&mut p[i], &mut q[i], bit);
    }
}

fn parity(a: &Field) -> u8 {
    pack(a)[0] & 1
}

fn encode(p: &Point) -> [u8; 32] {
    encode_with(p, &crate::x25519::invert(&p[2]))
}

/// `zi` is the inverse of the point's Z.
fn encode_with(p: &Point, zi: &Field) -> [u8; 32] {
    let mut out = pack(&multiply(&p[1], zi));
    out[31] ^= parity(&multiply(&p[0], zi)) << 7;
    out
}

#[cfg(target_os = "none")]
/// `scalar` (32 little-endian bytes) times `q`, the same steps for every scalar.
fn scalar_multiply(q: &Point, scalar: &[u8; 32]) -> Point {
    let mut p: Point = ZERO;
    let mut q = *q;
    for i in (0..256).rev() {
        let bit = ((scalar[i / 8] >> (i & 7)) & 1) as i64;
        point_swap(&mut p, &mut q, bit);
        add_points(&mut q, &p);
        let copy = p;
        add_points(&mut p, &copy);
        point_swap(&mut p, &mut q, bit);
    }
    q.iter_mut().for_each(|f| f.zeroize());
    p
}

#[cfg(target_os = "none")]
fn base_multiply(scalar: &[u8; 32]) -> Point {
    scalar_multiply(&base(), scalar)
}

#[cfg(not(target_os = "none"))]
use crate::x25519::edwards::multiply_base as base_multiply;

/// x modulo the group order, for x below 2^512 in 64 little-endian limbs of one byte each.
fn mod_l(x: &mut [i64; 64]) -> [u8; 32] {
    for i in (32..64).rev() {
        let mut carry = 0;
        let mut j = i - 32;
        while j < i - 12 {
            x[j] += carry - 16 * x[i] * L[j - (i - 32)];
            carry = (x[j] + 128) >> 8;
            x[j] -= carry << 8;
            j += 1;
        }
        x[j] += carry;
        x[i] = 0;
    }
    let mut carry = 0;
    for j in 0..32 {
        x[j] += carry - (x[31] >> 4) * L[j];
        carry = x[j] >> 8;
        x[j] &= 255;
    }
    for j in 0..32 {
        x[j] -= carry * L[j];
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        x[i + 1] += x[i] >> 8;
        out[i] = (x[i] & 255) as u8;
    }
    out
}

fn reduce(hash: &[u8]) -> [u8; 32] {
    let mut x: [i64; 64] = core::array::from_fn(|i| hash[i] as i64);
    let out = mod_l(&mut x);
    x.zeroize();
    out
}

/// The clamped scalar and the nonce prefix of a 32-byte seed.
fn expand(seed: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let mut hash: [u8; 64] = Sha512::digest(seed).into();
    let mut scalar: [u8; 32] = hash[..32].try_into().expect("32 bytes");
    scalar[0] &= 248;
    scalar[31] &= 127;
    scalar[31] |= 64;
    let prefix = hash[32..].try_into().expect("32 bytes");
    hash.zeroize();
    (scalar, prefix)
}

/// The public key of a 32-byte secret seed.
pub fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    let (mut scalar, mut prefix) = expand(seed);
    let out = encode(&base_multiply(&scalar));
    scalar.zeroize();
    prefix.zeroize();
    out
}

/// The 64-byte signature of `message` by the key with this seed.
pub fn sign(seed: &[u8; 32], message: &[u8]) -> [u8; 64] {
    let (mut scalar, mut prefix) = expand(seed);
    let mut r = reduce(&Sha512::new().chain_update(prefix).chain_update(message).finalize());
    // Both points are encoded with one inversion, of the product of their Z.
    let (a, b) = (base_multiply(&scalar), base_multiply(&r));
    let inverse = crate::x25519::invert(&multiply(&a[2], &b[2]));
    let public = encode_with(&a, &multiply(&inverse, &b[2]));
    let big_r = encode_with(&b, &multiply(&inverse, &a[2]));
    let h = reduce(&Sha512::new().chain_update(big_r).chain_update(public).chain_update(message).finalize());
    // S = r + h * scalar modulo the order.
    let mut x = [0i64; 64];
    for i in 0..32 {
        x[i] = r[i] as i64;
    }
    for i in 0..32 {
        for j in 0..32 {
            x[i + j] += h[i] as i64 * scalar[j] as i64;
        }
    }
    let s = mod_l(&mut x);
    for secret in [&mut scalar, &mut prefix, &mut r] {
        secret.zeroize();
    }
    x.zeroize();
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(&big_r);
    out[32..].copy_from_slice(&s);
    out
}

/// The negated point a public key names, or `None` when it is not on the curve.
fn decode_negated(key: &[u8; 32]) -> Option<Point> {
    let y = unpack(key);
    let num = square(&y);
    let den = multiply(&num, &D);
    let num = subtract(&num, &ONE);
    let den = add(&ONE, &den);
    let den2 = square(&den);
    let den6 = multiply(&square(&den2), &den2);
    let mut t = multiply(&multiply(&den6, &num), &den);
    t = multiply(&square(&square(&crate::x25519::power_250(&t).0)), &t);
    let mut x = multiply(&multiply(&multiply(&multiply(&t, &num), &den), &den), &den);
    if pack(&multiply(&square(&x), &den)) != pack(&num) {
        x = multiply(&x, &I);
    }
    if pack(&multiply(&square(&x), &den)) != pack(&num) {
        return None;
    }
    if parity(&x) == key[31] >> 7 {
        x = subtract(&[0; 5], &x);
    }
    Some([x, y, ONE, multiply(&x, &y)])
}

fn public_multiply(q: &Point, scalar: &[u8; 32]) -> Point {
    let mut table: [Point; 8] = [*q; 8];
    for j in 1..8 {
        let mut next = table[j - 1];
        add_points(&mut next, q);
        table[j] = next;
    }
    let mut out = ZERO;
    for digit in digits(scalar).into_iter().rev() {
        for i in 0..4 {
            double(&mut out, i == 3);
        }
        if digit != 0 {
            let mut entry = table[usize::from(digit.unsigned_abs()) - 1];
            if digit < 0 {
                entry[0] = subtract(&[0; 5], &entry[0]);
                entry[3] = subtract(&[0; 5], &entry[3]);
            }
            add_points(&mut out, &entry);
        }
    }
    out
}

/// True when `signature` is a valid signature of `message` by `public`.
pub fn verify(public: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let (Ok(public), Ok(signature)) = (<&[u8; 32]>::try_from(public), <&[u8; 64]>::try_from(signature)) else {
        return false;
    };
    let s: [u8; 32] = signature[32..].try_into().expect("32 bytes");
    // S below the order: compared from the top byte down.
    let below =
        s.iter().rev().zip(L.iter().rev()).find(|(a, b)| **a as i64 != **b).is_some_and(|(a, b)| (*a as i64) < *b);
    let Some(negated) = below.then(|| decode_negated(public)).flatten() else {
        return false;
    };
    let h = reduce(&Sha512::new().chain_update(&signature[..32]).chain_update(public).chain_update(message).finalize());
    let mut p = public_multiply(&negated, &h);
    #[cfg(not(target_os = "none"))]
    add_base_public(&mut p, &s);
    #[cfg(target_os = "none")]
    add_points(&mut p, &base_multiply(&s));
    encode(&p) == signature[..32]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn rfc_8032_vectors() {
        for (seed, public, message, signature) in [
            (
                "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
                "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
                "",
                "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
            ),
            (
                "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
                "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
                "72",
                "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
            ),
            (
                "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
                "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
                "af82",
                "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
            ),
        ] {
            let seed: [u8; 32] = hex(seed).try_into().unwrap();
            let (public, message, signature) = (hex(public), hex(message), hex(signature));
            assert_eq!(public_key(&seed).to_vec(), public);
            assert_eq!(sign(&seed, &message).to_vec(), signature);
            assert!(verify(&public, &message, &signature));
            let mut altered = signature.clone();
            altered[5] ^= 1;
            assert!(!verify(&public, &message, &altered));
            assert!(!verify(&public, b"other", &signature));
            // S + L is the same point but must be refused.
            let mut malleable = signature.clone();
            let mut carry = 0u16;
            for i in 0..32 {
                let sum = malleable[32 + i] as u16 + L[i] as u16 + carry;
                malleable[32 + i] = sum as u8;
                carry = sum >> 8;
            }
            assert!(!verify(&public, &message, &malleable));
        }
    }
}
