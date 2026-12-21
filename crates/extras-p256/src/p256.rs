//! The NIST P-256 curve where a secret is involved: making keys, ECDSA signatures (FIPS 186-4, with the
//! deterministic nonce of RFC 6979) and ECDH; and ECDH on P-384 (`p384`). Written here so nothing outside the
//! standard library and the hash is needed. Every step runs the same instructions whatever the secret: field
//! arithmetic selects with masks, points are added with the complete formulas of Renes, Costello and Batina
//! (which have no special cases), and the scalar multiplication adds on every bit and keeps or drops the result.

use crate::sha2::{Digest, Sha256};
use crate::zeroize::Zeroize;
use std::sync::OnceLock;

/// A number of `N` 64-bit limbs, least significant first: 4 for P-256, 6 for P-384.
pub type Limbs<const N: usize> = [u64; N];

/// a + b + carry as (sum, carry).
pub fn adc(a: u64, b: u64, carry: u64) -> (u64, u64) {
    let t = a as u128 + b as u128 + carry as u128;
    (t as u64, (t >> 64) as u64)
}

/// a - b - borrow as (difference, borrow).
pub fn sbb(a: u64, b: u64, borrow: u64) -> (u64, u64) {
    let t = (a as u128).wrapping_sub(b as u128).wrapping_sub(borrow as u128);
    (t as u64, (t >> 127) as u64)
}

/// a * b + c + d as (low, high).
pub fn mac(a: u64, b: u64, c: u64, d: u64) -> (u64, u64) {
    let t = a as u128 * b as u128 + c as u128 + d as u128;
    (t as u64, (t >> 64) as u64)
}

pub fn add_n<const N: usize>(a: &Limbs<N>, b: &Limbs<N>) -> (Limbs<N>, u64) {
    let (mut out, mut carry) = ([0u64; N], 0);
    for i in 0..N {
        (out[i], carry) = adc(a[i], b[i], carry);
    }
    (out, carry)
}

pub fn sub_n<const N: usize>(a: &Limbs<N>, b: &Limbs<N>) -> (Limbs<N>, u64) {
    let (mut out, mut borrow) = ([0u64; N], 0);
    for i in 0..N {
        (out[i], borrow) = sbb(a[i], b[i], borrow);
    }
    (out, borrow)
}

/// `yes` when `flag` is 1 and `no` when it is 0, without a branch.
pub fn select<const N: usize>(flag: u64, yes: &Limbs<N>, no: &Limbs<N>) -> Limbs<N> {
    let mask = 0u64.wrapping_sub(flag);
    std::array::from_fn(|i| (yes[i] & mask) | (no[i] & !mask))
}

pub fn is_zero<const N: usize>(a: &Limbs<N>) -> u64 {
    let all = a.iter().fold(0, |all, limb| all | limb);
    1 ^ ((all | all.wrapping_neg()) >> 63)
}

pub fn small<const N: usize>(value: u64) -> Limbs<N> {
    std::array::from_fn(|i| if i == 0 { value } else { 0 })
}

/// Arithmetic modulo the field prime or the group order, on numbers in Montgomery form.
pub struct Modulus<const N: usize> {
    pub m: Limbs<N>,
    n0: u64,
    rr: Limbs<N>,
}

impl<const N: usize> Modulus<N> {
    pub fn new(m: Limbs<N>) -> Modulus<N> {
        let mut inverse = m[0];
        for _ in 0..6 {
            inverse = inverse.wrapping_mul(2u64.wrapping_sub(m[0].wrapping_mul(inverse)));
        }
        let mut modulus = Modulus { m, n0: inverse.wrapping_neg(), rr: small(1) };
        // 2^(128 N) modulo m, by doubling 1.
        let mut rr = small(1);
        for _ in 0..128 * N {
            rr = modulus.add(&rr, &rr);
        }
        modulus.rr = rr;
        modulus
    }

    pub fn add(&self, a: &Limbs<N>, b: &Limbs<N>) -> Limbs<N> {
        let (sum, carry) = add_n(a, b);
        let (reduced, borrow) = sub_n(&sum, &self.m);
        select(carry | (1 ^ borrow), &reduced, &sum)
    }

    pub fn sub(&self, a: &Limbs<N>, b: &Limbs<N>) -> Limbs<N> {
        let (difference, borrow) = sub_n(a, b);
        let (wrapped, _) = add_n(&difference, &self.m);
        select(borrow, &wrapped, &difference)
    }

    /// The Montgomery product a * b / 2^(64 N) modulo m.
    pub fn mul(&self, a: &Limbs<N>, b: &Limbs<N>) -> Limbs<N> {
        let mut t = [0u64; N];
        let mut top = 0u64;
        #[allow(clippy::needless_range_loop)]
        for i in 0..N {
            let mut carry = 0;
            for j in 0..N {
                (t[j], carry) = mac(a[j], b[i], t[j], carry);
            }
            let over;
            (top, over) = adc(top, carry, 0);
            let m = t[0].wrapping_mul(self.n0);
            let (_, mut carry) = mac(m, self.m[0], t[0], 0);
            for j in 1..N {
                (t[j - 1], carry) = mac(m, self.m[j], t[j], carry);
            }
            let (low, high) = adc(top, carry, 0);
            (t[N - 1], top) = (low, over + high);
        }
        let (reduced, borrow) = sub_n(&t, &self.m);
        select(top | (1 ^ borrow), &reduced, &t)
    }

    pub fn enter(&self, a: &Limbs<N>) -> Limbs<N> {
        self.mul(a, &self.rr)
    }

    pub fn leave(&self, a: &Limbs<N>) -> Limbs<N> {
        self.mul(a, &small(1))
    }

    pub fn one(&self) -> Limbs<N> {
        self.leave(&self.rr)
    }

    /// The inverse, as the power m - 2. The exponent is public, so its bits may steer the steps.
    pub fn invert(&self, a: &Limbs<N>) -> Limbs<N> {
        let (exponent, _) = sub_n(&self.m, &small(2));
        let mut out = self.one();
        for bit in (0..64 * N).rev() {
            out = self.mul(&out, &out);
            if (exponent[bit / 64] >> (bit % 64)) & 1 == 1 {
                out = self.mul(&out, a);
            }
        }
        out
    }
}

struct Curve<const N: usize> {
    p: Modulus<N>,
    n: Modulus<N>,
    b: Limbs<N>,
    g: Point<N>,
    table: OnceLock<Vec<[Point<N>; 16]>>,
}

/// Big-endian bytes (8 N of them) as limbs.
pub fn limbs<const N: usize>(bytes: &[u8]) -> Limbs<N> {
    std::array::from_fn(|i| u64::from_be_bytes(bytes[8 * (N - 1 - i)..8 * (N - i)].try_into().expect("8 bytes")))
}

pub fn to_bytes<const N: usize>(limbs: &Limbs<N>, out: &mut [u8]) {
    for i in 0..N {
        out[8 * (N - 1 - i)..8 * (N - i)].copy_from_slice(&limbs[i].to_be_bytes());
    }
}

pub fn bytes(limbs: &Limbs<4>) -> [u8; 32] {
    let mut out = [0u8; 32];
    to_bytes(limbs, &mut out);
    out
}

/// A curve y^2 = x^3 - 3x + b from its constants as hexadecimal text.
fn make<const N: usize>(p: &str, n: &str, b: &str, gx: &str, gy: &str) -> Curve<N> {
    let number = |text: &str| -> Limbs<N> {
        let raw: Vec<u8> =
            (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex")).collect();
        limbs(&raw)
    };
    let p = Modulus::new(number(p));
    let n = Modulus::new(number(n));
    let b = p.enter(&number(b));
    let g = Point { x: p.enter(&number(gx)), y: p.enter(&number(gy)), z: p.one() };
    Curve { p, n, b, g, table: OnceLock::new() }
}

fn curve() -> &'static Curve<4> {
    static CURVE: OnceLock<Curve<4>> = OnceLock::new();
    CURVE.get_or_init(|| {
        make(
            "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff",
            "ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551",
            "5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b",
            "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
            "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5",
        )
    })
}

/// A point in projective coordinates (x = X / Z, y = Y / Z), Montgomery form; (0 : 1 : 0) is the point at
/// infinity.
#[derive(Clone, Copy)]
pub struct Point<const N: usize> {
    pub x: Limbs<N>,
    pub y: Limbs<N>,
    pub z: Limbs<N>,
}

impl<const N: usize> Curve<N> {
    /// Algorithm 4 of "Complete addition formulas for prime order elliptic curves": right for every pair of
    /// points, the same point twice and the point at infinity included.
    fn add(&self, p: &Point<N>, q: &Point<N>) -> Point<N> {
        let f = &self.p;
        let mut t0 = f.mul(&p.x, &q.x);
        let mut t1 = f.mul(&p.y, &q.y);
        let mut t2 = f.mul(&p.z, &q.z);
        let mut t3 = f.mul(&f.add(&p.x, &p.y), &f.add(&q.x, &q.y));
        t3 = f.sub(&t3, &f.add(&t0, &t1));
        let mut t4 = f.mul(&f.add(&p.y, &p.z), &f.add(&q.y, &q.z));
        t4 = f.sub(&t4, &f.add(&t1, &t2));
        let mut y3 = f.mul(&f.add(&p.x, &p.z), &f.add(&q.x, &q.z));
        y3 = f.sub(&y3, &f.add(&t0, &t2));
        let mut z3 = f.mul(&self.b, &t2);
        let mut x3 = f.sub(&y3, &z3);
        z3 = f.add(&x3, &x3);
        x3 = f.add(&x3, &z3);
        z3 = f.sub(&t1, &x3);
        x3 = f.add(&t1, &x3);
        y3 = f.mul(&self.b, &y3);
        t1 = f.add(&t2, &t2);
        t2 = f.add(&t1, &t2);
        y3 = f.sub(&f.sub(&y3, &t2), &t0);
        t1 = f.add(&y3, &y3);
        y3 = f.add(&t1, &y3);
        t1 = f.add(&t0, &t0);
        t0 = f.sub(&f.add(&t1, &t0), &t2);
        t1 = f.mul(&t4, &y3);
        t2 = f.mul(&t0, &y3);
        y3 = f.add(&f.mul(&x3, &z3), &t2);
        x3 = f.sub(&f.mul(&t3, &x3), &t1);
        z3 = f.add(&f.mul(&t4, &z3), &f.mul(&t3, &t0));
        Point { x: x3, y: y3, z: z3 }
    }

    /// scalar * point. Every bit costs one doubling and one addition; the bit only decides which result is kept.
    fn multiply(&self, scalar: &Limbs<N>, point: &Point<N>) -> Point<N> {
        let mut out = Point { x: [0; N], y: self.p.one(), z: [0; N] };
        for bit in (0..64 * N).rev() {
            out = self.add(&out, &out);
            let with = self.add(&out, point);
            let flag = (scalar[bit / 64] >> (bit % 64)) & 1;
            out = Point {
                x: select(flag, &with.x, &out.x),
                y: select(flag, &with.y, &out.y),
                z: select(flag, &with.z, &out.z),
            };
        }
        out
    }

    fn multiply_base(&self, scalar: &Limbs<N>) -> Point<N> {
        let zero = Point { x: [0; N], y: self.p.one(), z: [0; N] };
        let table = self.table.get_or_init(|| {
            let mut step = self.g;
            (0..16 * N)
                .map(|_| {
                    let mut row = [zero; 16];
                    for j in 1..16 {
                        row[j] = self.add(&row[j - 1], &step);
                    }
                    step = self.add(&row[15], &step);
                    row
                })
                .collect()
        });
        let mut out = zero;
        for (window, row) in table.iter().enumerate() {
            let digit = (scalar[window / 16] >> (4 * (window % 16))) & 15;
            let mut entry = zero;
            for (index, candidate) in row.iter().enumerate() {
                let difference = digit ^ index as u64;
                let hit = 1 ^ ((difference | difference.wrapping_neg()) >> 63);
                entry = Point {
                    x: select(hit, &candidate.x, &entry.x),
                    y: select(hit, &candidate.y, &entry.y),
                    z: select(hit, &candidate.z, &entry.z),
                };
            }
            out = self.add(&out, &entry);
        }
        out
    }

    /// ECDSA verification. Everything here is public, so a window over `u2` may steer the steps.
    fn verify(&self, public: &[u8], digest: &[u8], r: &[u8], s: &[u8]) -> bool {
        let n = &self.n;
        let (Some(q), Some(r), Some(s)) = (self.point(public), self.signature_part(r), self.signature_part(s)) else {
            return false;
        };
        // The hash, cut to the order's length; one subtraction brings it below n.
        let mut block = [0u8; 48];
        let block = &mut block[..8 * N];
        let taken = digest.len().min(8 * N);
        block[8 * N - taken..].copy_from_slice(&digest[..taken]);
        let z: Limbs<N> = limbs(block);
        let (reduced, borrow) = sub_n(&z, &n.m);
        let z = select(1 ^ borrow, &reduced, &z);
        let w = n.invert(&n.enter(&s));
        let u1 = n.leave(&n.mul(&n.enter(&z), &w));
        let u2 = n.leave(&n.mul(&n.enter(&r), &w));
        let zero = Point { x: [0; N], y: self.p.one(), z: [0; N] };
        let mut table = [zero; 16];
        for i in 1..16 {
            table[i] = self.add(&table[i - 1], &q);
        }
        let mut sum = zero;
        for window in (0..16 * N).rev() {
            for _ in 0..4 {
                sum = self.add(&sum, &sum);
            }
            sum = self.add(&sum, &table[((u2[window / 16] >> (4 * (window % 16))) & 15) as usize]);
        }
        let Some((x, _)) = self.affine(&self.add(&sum, &self.multiply_base(&u1))) else { return false };
        let (reduced, borrow) = sub_n(&x, &n.m);
        select(1 ^ borrow, &reduced, &x) == r
    }

    /// r or s of a signature: a big-endian number from 1 to n - 1, with any leading zeros.
    fn signature_part(&self, bytes: &[u8]) -> Option<Limbs<N>> {
        let bytes = &bytes[bytes.iter().take_while(|b| **b == 0).count()..];
        let mut block = [0u8; 48];
        let block = &mut block[..8 * N];
        block[(8 * N).checked_sub(bytes.len())?..].copy_from_slice(bytes);
        self.scalar(block)
    }

    /// The affine coordinates as numbers, or `None` for the point at infinity.
    fn affine(&self, point: &Point<N>) -> Option<(Limbs<N>, Limbs<N>)> {
        if is_zero(&point.z) == 1 {
            return None;
        }
        let inverse = self.p.invert(&point.z);
        Some((self.p.leave(&self.p.mul(&point.x, &inverse)), self.p.leave(&self.p.mul(&point.y, &inverse))))
    }

    /// The point an uncompressed public key (4, x, y) names, when it is on the curve.
    fn point(&self, key: &[u8]) -> Option<Point<N>> {
        let (x, y): (Limbs<N>, Limbs<N>) = match key {
            [4, rest @ ..] if rest.len() == 16 * N => (limbs(&rest[..8 * N]), limbs(&rest[8 * N..])),
            _ => return None,
        };
        if sub_n(&x, &self.p.m).1 == 0 || sub_n(&y, &self.p.m).1 == 0 {
            return None;
        }
        let f = &self.p;
        let (x, y) = (f.enter(&x), f.enter(&y));
        // y^2 = x^3 - 3x + b.
        let right = f.add(&f.sub(&f.mul(&f.mul(&x, &x), &x), &f.add(&f.add(&x, &x), &x)), &self.b);
        (f.mul(&y, &y) == right).then(|| Point { x, y, z: f.one() })
    }

    /// A secret scalar from its 8 N bytes, when it is from 1 to n - 1.
    fn scalar(&self, secret: &[u8]) -> Option<Limbs<N>> {
        let d = limbs(secret);
        (is_zero(&d) == 0 && sub_n(&d, &self.n.m).1 == 1).then_some(d)
    }

    /// The uncompressed public key of a secret, into `out` (1 + 16 N bytes).
    fn public(&self, secret: &[u8], out: &mut [u8]) -> Option<()> {
        let mut d = self.scalar(secret)?;
        let (x, y) = self.affine(&self.multiply_base(&d))?;
        d.zeroize();
        out[0] = 4;
        to_bytes(&x, &mut out[1..1 + 8 * N]);
        to_bytes(&y, &mut out[1 + 8 * N..]);
        Some(())
    }

    /// The x coordinate of secret * their point, into `out` (8 N bytes).
    fn agree(&self, secret: &[u8], their_public: &[u8], out: &mut [u8]) -> Option<()> {
        let mut d = self.scalar(secret)?;
        let (x, _) = self.affine(&self.multiply(&d, &self.point(their_public)?))?;
        d.zeroize();
        to_bytes(&x, out);
        Some(())
    }
}

/// The public key (4, x, y) of a secret key, or `None` when the secret is not from 1 to n - 1.
pub fn public_key(secret: &[u8; 32]) -> Option<[u8; 65]> {
    let mut out = [0u8; 65];
    curve().public(secret, &mut out).map(|_| out)
}

/// A new secret key from the operating system's random source, and its public key.
pub fn generate() -> Result<([u8; 32], [u8; 65]), crate::random::Error> {
    loop {
        let mut secret = [0u8; 32];
        crate::random::fill(&mut secret)?;
        if let Some(public) = public_key(&secret) {
            return Ok((secret, public));
        }
    }
}

/// The ECDH shared secret (the x coordinate of secret * their point), or `None` when their key is not a point
/// of the curve or the secret is out of range.
pub fn agree(secret: &[u8; 32], their_public: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    curve().agree(secret, their_public, &mut out).map(|_| out)
}

/// Whether (r, s), big-endian, is an ECDSA signature of `digest` by the uncompressed public key.
pub fn verify(public: &[u8], digest: &[u8], r: &[u8], s: &[u8]) -> bool {
    curve().verify(public, digest, r, s)
}

/// ECDH on P-384, for TLS peers that offer nothing smaller.
pub mod p384 {
    use super::*;

    fn curve() -> &'static Curve<6> {
        static CURVE: OnceLock<Curve<6>> = OnceLock::new();
        CURVE.get_or_init(|| {
            make(
                "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000ffffffff",
                "ffffffffffffffffffffffffffffffffffffffffffffffffc7634d81f4372ddf581a0db248b0a77aecec196accc52973",
                "b3312fa7e23ee7e4988e056be3f82d19181d9c6efe8141120314088f5013875ac656398d8a2ed19d2a85c8edd3ec2aef",
                "aa87ca22be8b05378eb1c71ef320ad746e1d3b628ba79b9859f741e082542a385502f25dbf55296c3a545e3872760ab7",
                "3617de4a96262c6f5d9e98bf9292dc29f8f41dbd289a147ce9da3113b5f0b8c00a60b1ce1d7e819d7a431d7c90ea0e5f",
            )
        })
    }

    /// The public key (4, x, y) of a secret key, or `None` when the secret is not from 1 to n - 1.
    pub fn public_key(secret: &[u8; 48]) -> Option<[u8; 97]> {
        let mut out = [0u8; 97];
        curve().public(secret, &mut out).map(|_| out)
    }

    /// A new secret key from the operating system's random source, and its public key.
    pub fn generate() -> Result<([u8; 48], [u8; 97]), crate::random::Error> {
        loop {
            let mut secret = [0u8; 48];
            crate::random::fill(&mut secret)?;
            if let Some(public) = public_key(&secret) {
                return Ok((secret, public));
            }
        }
    }

    /// Whether (r, s) is an ECDSA signature of `digest` by the uncompressed public key.
    pub fn verify(public: &[u8], digest: &[u8], r: &[u8], s: &[u8]) -> bool {
        curve().verify(public, digest, r, s)
    }

    /// The ECDH shared secret, or `None` when their key is not a point of the curve.
    pub fn agree(secret: &[u8; 48], their_public: &[u8]) -> Option<[u8; 48]> {
        let mut out = [0u8; 48];
        curve().agree(secret, their_public, &mut out).map(|_| out)
    }
}

pub fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut pad = [0u8; 64];
    pad[..key.len()].copy_from_slice(key);
    let mut inner = Sha256::new();
    inner.update(pad.map(|b| b ^ 0x36));
    parts.iter().for_each(|part| inner.update(part));
    let mut outer = Sha256::new();
    outer.update(pad.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    pad.zeroize();
    outer.finalize().into()
}

/// A DER INTEGER of a 32-byte number.
fn der_integer(value: &[u8; 32], out: &mut Vec<u8>) {
    let start = value.iter().position(|b| *b != 0).unwrap_or(31);
    let pad = value[start] >> 7;
    out.extend_from_slice(&[0x02, (32 - start) as u8 + pad]);
    if pad == 1 {
        out.push(0);
    }
    out.extend_from_slice(&value[start..]);
}

/// Signs the SHA-256 of `message` and returns the signature as DER (SEQUENCE of r and s), or `None` when the
/// secret is not a valid key. The nonce is derived from the key and the message (RFC 6979), so no random source
/// is needed and a weak one cannot leak the key.
pub fn sign(secret: &[u8; 32], message: &[u8]) -> Option<Vec<u8>> {
    let curve = curve();
    let n = &curve.n;
    let mut d = curve.scalar(secret)?;
    let digest: [u8; 32] = Sha256::digest(message).into();
    // The hash as a number modulo n: one subtraction is enough since n is above 2^255.
    let z: Limbs<4> = limbs(&digest);
    let (reduced, borrow) = sub_n(&z, &n.m);
    let z = select(1 ^ borrow, &reduced, &z);
    let z_bytes = bytes(&z);
    // HMAC-DRBG of RFC 6979 section 3.2.
    let mut v = [1u8; 32];
    let mut k = [0u8; 32];
    k = hmac(&k, &[&v, &[0], secret, &z_bytes]);
    v = hmac(&k, &[&v]);
    k = hmac(&k, &[&v, &[1], secret, &z_bytes]);
    v = hmac(&k, &[&v]);
    loop {
        v = hmac(&k, &[&v]);
        if let Some(mut nonce) = curve.scalar(&v)
            && let Some((x, _)) = curve.affine(&curve.multiply_base(&nonce))
        {
            // r = x modulo n, s = (z + r * d) / nonce modulo n.
            let (reduced, borrow) = sub_n(&x, &n.m);
            let r = select(1 ^ borrow, &reduced, &x);
            let (r_m, d_m, nonce_m) = (n.enter(&r), n.enter(&d), n.enter(&nonce));
            let s = n.leave(&n.mul(&n.add(&n.enter(&z), &n.mul(&r_m, &d_m)), &n.invert(&nonce_m)));
            nonce.zeroize();
            if is_zero(&r) == 0 && is_zero(&s) == 0 {
                d.zeroize();
                k.zeroize();
                v.zeroize();
                let mut body = Vec::with_capacity(70);
                der_integer(&bytes(&r), &mut body);
                der_integer(&bytes(&s), &mut body);
                let mut out = vec![0x30, body.len() as u8];
                out.extend_from_slice(&body);
                return Some(out);
            }
        }
        k = hmac(&k, &[&v, &[0]]);
        v = hmac(&k, &[&v]);
    }
}

/// The start of a PKCS #8 file for a P-256 key, up to the 32 secret bytes; the public key follows them.
const PKCS8_HEAD: [u8; 36] = [
    0x30, 0x81, 0x87, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
    0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x04, 0x6d, 0x30, 0x6b, 0x02, 0x01, 0x01, 0x04, 0x20,
];

/// The key as a PKCS #8 file (DER), in the form OpenSSL and ring write.
pub fn to_pkcs8(secret: &[u8; 32]) -> Option<Vec<u8>> {
    let public = public_key(secret)?;
    let mut out = PKCS8_HEAD.to_vec();
    out.extend_from_slice(secret);
    out.extend_from_slice(&[0xa1, 0x44, 0x03, 0x42, 0x00]);
    out.extend_from_slice(&public);
    Some(out)
}

/// The secret key in a PKCS #8 file written as above.
/// Current limit: only the layout `to_pkcs8`, OpenSSL and ring write is read; parse the DER when keys from other
/// tools (without the public key, or with other lengths) have to be accepted.
pub fn from_pkcs8(der: &[u8]) -> Option<[u8; 32]> {
    let secret: [u8; 32] = der.strip_prefix(&PKCS8_HEAD)?.get(..32)?.try_into().ok()?;
    public_key(&secret).map(|_| secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_verify_and_altered_ones_do_not() {
        let (secret, public) = generate().unwrap();
        let signature = sign(&secret, b"message").unwrap();
        let r_end = 4 + signature[3] as usize;
        let (r, s) = (&signature[4..r_end], &signature[r_end + 2..]);
        let digest: [u8; 32] = Sha256::digest(b"message").into();
        assert!(verify(&public, &digest, r, s));
        let other: [u8; 32] = Sha256::digest(b"massage").into();
        assert!(!verify(&public, &other, r, s));
        assert!(!verify(&public, &digest, s, r));
    }

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    const KEY: &str = "c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721";
    const PUBLIC: &str = "0460fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb67903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299";

    #[test]
    fn keys_and_signatures_match_rfc_6979() {
        let secret: [u8; 32] = hex(KEY).try_into().unwrap();
        assert_eq!(public_key(&secret).unwrap().to_vec(), hex(PUBLIC));
        assert_eq!(
            sign(&secret, b"sample").unwrap(),
            hex(
                "3046022100efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716022100f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8"
            )
        );
        assert_eq!(
            sign(&secret, b"test").unwrap(),
            hex(
                "3045022100f1abb023518351cd71d881567b1ea663ed3efcf6c5132b354f28d3b0b7d383670220019f4113742a2b14bd25926b49c649155f267e60d3814b4c0cc84250e46f0083"
            )
        );
        // Zero and the group order are not keys.
        assert!(public_key(&[0; 32]).is_none() && sign(&[0; 32], b"x").is_none());
        let order: [u8; 32] =
            hex("ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551").try_into().unwrap();
        assert!(public_key(&order).is_none());
    }

    #[test]
    fn two_sides_agree_and_bad_points_are_refused() {
        let ours: [u8; 32] = hex(KEY).try_into().unwrap();
        let theirs: [u8; 32] =
            hex("0f56db78ca460b055c500064824bed999a25aaf48ebb519ac201537b85479813").try_into().unwrap();
        let their_public = public_key(&theirs).unwrap();
        assert_eq!(
            their_public.to_vec(),
            hex(
                "04e266ddfdc12668db30d4ca3e8f7749432c416044f2d2b8c10bf3d4012aeffa8abfa86404a2e9ffe67d47c587ef7a97a7f456b863b4d02cfc6928973ab5b1cb39"
            )
        );
        let shared = hex("90223373f75e989ab8965d8cc88f01ceb4c622875861771da7bf1a0faccae374");
        assert_eq!(agree(&ours, &their_public).unwrap().to_vec(), shared);
        assert_eq!(agree(&theirs, &hex(PUBLIC)).unwrap().to_vec(), shared);
        // Off the curve, the wrong form, out of range.
        let mut off = their_public;
        off[64] ^= 1;
        assert!(
            agree(&ours, &off).is_none()
                && agree(&ours, &their_public[1..]).is_none()
                && agree(&ours, &[4; 65]).is_none()
        );
        let (secret, public) = generate().unwrap();
        assert_eq!(agree(&secret, &their_public), agree(&theirs, &public));
    }

    #[test]
    fn keys_round_trip_through_pkcs8() {
        let secret: [u8; 32] = hex(KEY).try_into().unwrap();
        let file = to_pkcs8(&secret).unwrap();
        assert_eq!(
            file,
            hex(&format!(
                "308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b0201010420{KEY}a144034200{PUBLIC}"
            ))
        );
        assert_eq!(from_pkcs8(&file), Some(secret));
        assert!(from_pkcs8(&file[1..]).is_none());
    }

    #[test]
    fn p384_agrees_with_openssl() {
        let ours: [u8; 48] = [0x11; 48];
        let theirs: [u8; 48] = [0x2f; 48];
        assert_eq!(
            p384::public_key(&ours).unwrap().to_vec(),
            hex(
                "04386e767ea5cb716c9cd620ff7342129c892a6fccefe612140c80bff59e943468019dda16e5079b0c1d9001d23a624b6dd088d0c3826394194787403e8a7d07e5e22f7e9c0b8e80fa1faff5d28b4bb597b267f0b87023ca61fc8454bddefd2e0e"
            )
        );
        let their_public = p384::public_key(&theirs).unwrap();
        assert_eq!(
            their_public.to_vec(),
            hex(
                "0457d9e4734cd88b389d65f994afdd4676b355fb1ea968321f36eafc57c4057c63ac00ee9f0c64c583d2b64b6a6ede5ddf5c42447ae2d084be14fd8aeb597e60fe0168116a62995334416043d98db97764cb2a02e77f977ae85b801d7831759580"
            )
        );
        assert_eq!(
            p384::agree(&ours, &their_public).unwrap().to_vec(),
            hex("7579959cd476b04906e9ca95bd23fc4b64ce75d8aefe5be5df206a02fe898965eb4915b39ad5c549d1f67e874ddc5134")
        );
        let mut off = their_public;
        off[96] ^= 1;
        assert!(p384::agree(&ours, &off).is_none() && p384::agree(&ours, &their_public[..65]).is_none());
    }
}
