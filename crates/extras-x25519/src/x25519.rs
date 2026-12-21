//! X25519 (RFC 7748): the Diffie-Hellman key agreement on Curve25519, written here so nothing outside the standard
//! library is needed for it. Field elements are five 51-bit limbs; every key takes the same steps, and swaps are
//! done with masks, so the timing tells nothing about the secret.

use crate::zeroize::Zeroize;

/// An element of the field modulo 2^255 - 19; limbs stay a little above 51 bits at most.
pub type Field = [u64; 5];

const LOW: u64 = (1 << 51) - 1;
const A24: Field = [121665, 0, 0, 0, 0];

/// A constant written as sixteen 16-bit words, least significant first.
pub const fn words(w: [u16; 16]) -> Field {
    let mut q = [0u64; 4];
    let mut i = 0;
    while i < 16 {
        q[i / 4] |= (w[i] as u64) << (16 * (i % 4));
        i += 1;
    }
    [
        q[0] & LOW,
        (q[0] >> 51 | q[1] << 13) & LOW,
        (q[1] >> 38 | q[2] << 26) & LOW,
        (q[2] >> 25 | q[3] << 39) & LOW,
        (q[3] >> 12) & LOW,
    ]
}

/// Brings every limb back under 52 bits; what leaves the top comes back times 19, since 2^255 is 19 here.
#[inline]
fn carry(mut o: Field) -> Field {
    for i in 0..4 {
        o[i + 1] += o[i] >> 51;
        o[i] &= LOW;
    }
    o[0] += 19 * (o[4] >> 51);
    o[4] &= LOW;
    o
}

/// Swaps `p` and `q` when `bit` is 1, without a branch.
pub fn swap(p: &mut Field, q: &mut Field, bit: i64) {
    let mask = core::hint::black_box(0u64.wrapping_sub(bit as u64));
    for i in 0..5 {
        let t = mask & (p[i] ^ q[i]);
        p[i] ^= t;
        q[i] ^= t;
    }
}

/// The one encoding below the prime.
pub fn pack(n: &Field) -> [u8; 32] {
    let mut t = carry(carry(*n));
    // `over` is 1 when t is the prime or more: adding 19 then carries out of bit 255.
    let mut over = (t[0] + 19) >> 51;
    for limb in &t[1..] {
        over = (limb + over) >> 51;
    }
    t[0] += 19 * over;
    for i in 0..4 {
        t[i + 1] += t[i] >> 51;
        t[i] &= LOW;
    }
    t[4] &= LOW;
    let words = [t[0] | t[1] << 51, t[1] >> 13 | t[2] << 38, t[2] >> 26 | t[3] << 25, t[3] >> 39 | t[4] << 12];
    let mut out = [0u8; 32];
    for (chunk, word) in out.as_chunks_mut::<8>().0.iter_mut().zip(words) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    t.zeroize();
    out
}

/// Reads 255 bits; the top bit is ignored.
pub fn unpack(bytes: &[u8; 32]) -> Field {
    let at =
        |from: usize, shift: u32| u64::from_le_bytes(bytes[from..from + 8].try_into().expect("8 bytes")) >> shift & LOW;
    [at(0, 0), at(6, 3), at(12, 6), at(19, 1), at(24, 12)]
}

#[inline]
pub fn add(a: &Field, b: &Field) -> Field {
    carry(core::array::from_fn(|i| a[i] + b[i]))
}

#[inline]
pub fn subtract(a: &Field, b: &Field) -> Field {
    // Four times the prime is added first so no limb goes below zero.
    carry(core::array::from_fn(|i| a[i] + 4 * (LOW - if i == 0 { 18 } else { 0 }) - b[i]))
}

#[inline]
pub fn multiply(a: &Field, b: &Field) -> Field {
    let m = |x: u64, y: u64| x as u128 * y as u128;
    let [a0, a1, a2, a3, a4] = *a;
    let [b0, b1, b2, b3, b4] = *b;
    let (c1, c2, c3, c4) = (b1 * 19, b2 * 19, b3 * 19, b4 * 19);
    let mut t = [
        m(a0, b0) + m(a1, c4) + m(a2, c3) + m(a3, c2) + m(a4, c1),
        m(a0, b1) + m(a1, b0) + m(a2, c4) + m(a3, c3) + m(a4, c2),
        m(a0, b2) + m(a1, b1) + m(a2, b0) + m(a3, c4) + m(a4, c3),
        m(a0, b3) + m(a1, b2) + m(a2, b1) + m(a3, b0) + m(a4, c4),
        m(a0, b4) + m(a1, b3) + m(a2, b2) + m(a3, b1) + m(a4, b0),
    ];
    let mut out = [0u64; 5];
    for i in 0..4 {
        t[i + 1] += t[i] >> 51;
        out[i] = t[i] as u64 & LOW;
    }
    out[4] = t[4] as u64 & LOW;
    out[0] += 19 * (t[4] >> 51) as u64;
    out[1] += out[0] >> 51;
    out[0] &= LOW;
    out
}

#[inline]
pub fn square(a: &Field) -> Field {
    let m = |x: u64, y: u64| x as u128 * y as u128;
    let [a0, a1, a2, a3, a4] = *a;
    let (d0, d1, d2) = (2 * a0, 2 * a1, 2 * a2);
    let (c3, c4) = (19 * a3, 19 * a4);
    let mut t = [
        m(a0, a0) + m(d1, c4) + m(d2, c3),
        m(d0, a1) + m(d2, c4) + m(a3, c3),
        m(d0, a2) + m(a1, a1) + m(2 * a3, c4),
        m(d0, a3) + m(d1, a2) + m(a4, c4),
        m(d0, a4) + m(d1, a3) + m(a2, a2),
    ];
    let mut out = [0u64; 5];
    for i in 0..4 {
        t[i + 1] += t[i] >> 51;
        out[i] = t[i] as u64 & LOW;
    }
    out[4] = t[4] as u64 & LOW;
    out[0] += 19 * (t[4] >> 51) as u64;
    out[1] += out[0] >> 51;
    out[0] &= LOW;
    out
}

/// The inverse, as the power p - 2.
pub fn invert(input: &Field) -> Field {
    let (high, eleven) = power_250(input);
    multiply(&squared(high, 5), &eleven)
}

fn squared(mut value: Field, times: u32) -> Field {
    for _ in 0..times {
        value = square(&value);
    }
    value
}

pub fn power_250(z: &Field) -> (Field, Field) {
    let two = square(z);
    let nine = multiply(&squared(two, 2), z);
    let eleven = multiply(&nine, &two);
    let e5 = multiply(&square(&eleven), &nine);
    let e10 = multiply(&squared(e5, 5), &e5);
    let e20 = multiply(&squared(e10, 10), &e10);
    let e40 = multiply(&squared(e20, 20), &e20);
    let e50 = multiply(&squared(e40, 10), &e10);
    let e100 = multiply(&squared(e50, 50), &e50);
    let e200 = multiply(&squared(e100, 100), &e100);
    (multiply(&squared(e200, 50), &e50), eleven)
}

/// The point `scalar` times `point`. `None` when the result is all zeros, which a point of small order gives and
/// a key agreement must refuse.
pub fn multiply_point(scalar: &[u8; 32], point: &[u8; 32]) -> Option<[u8; 32]> {
    let mut z = *scalar;
    z[31] = (z[31] & 127) | 64;
    z[0] &= 248;
    let x = unpack(point);
    let (mut a, mut b, mut c, mut d): (Field, Field, Field, Field) = ([0; 5], x, [0; 5], [0; 5]);
    a[0] = 1;
    d[0] = 1;
    for i in (0..255).rev() {
        let bit = ((z[i >> 3] >> (i & 7)) & 1) as i64;
        swap(&mut a, &mut b, bit);
        swap(&mut c, &mut d, bit);
        let mut e = add(&a, &c);
        a = subtract(&a, &c);
        c = add(&b, &d);
        b = subtract(&b, &d);
        d = square(&e);
        let f = square(&a);
        a = multiply(&c, &a);
        c = multiply(&b, &e);
        e = add(&a, &c);
        a = subtract(&a, &c);
        b = square(&a);
        c = subtract(&d, &f);
        a = multiply(&c, &A24);
        a = add(&a, &d);
        c = multiply(&c, &a);
        a = multiply(&d, &f);
        d = multiply(&b, &x);
        b = square(&e);
        swap(&mut a, &mut b, bit);
        swap(&mut c, &mut d, bit);
    }
    let out = pack(&multiply(&a, &invert(&c)));
    z.zeroize();
    for field in [&mut a, &mut b, &mut c, &mut d] {
        field.zeroize();
    }
    (out.iter().fold(0u8, |all, byte| all | byte) != 0).then_some(out)
}

/// The public key of a secret: the secret times the curve's base point.
#[cfg(target_os = "none")]
pub fn public_key(secret: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    multiply_point(secret, &base).expect("the base point has large order")
}

/// The public key of a secret: the secret times the curve's base point, added up on the Edwards form, where
/// u = (Z + Y) / (Z - Y).
#[cfg(not(target_os = "none"))]
pub fn public_key(secret: &[u8; 32]) -> [u8; 32] {
    let mut z = *secret;
    z[31] = (z[31] & 127) | 64;
    z[0] &= 248;
    let point = edwards::multiply_base(&z);
    z.zeroize();
    pack(&multiply(&add(&point[2], &point[1]), &invert(&subtract(&point[2], &point[1]))))
}

/// The same curve in its Edwards form, -x^2 + y^2 = 1 + d x^2 y^2, which Ed25519 signs on.
pub mod edwards {
    use super::{Field, add, multiply, square, subtract, words};
    #[cfg(not(target_os = "none"))]
    use super::{invert, swap};

    /// A point in extended coordinates (X, Y, Z, T).
    pub type Point = [Field; 4];

    pub const ONE: Field = [1, 0, 0, 0, 0];
    pub const ZERO: Point = [[0; 5], ONE, ONE, [0; 5]];
    const D2: Field = words([
        0xf159, 0x26b2, 0x9b94, 0xebd6, 0xb156, 0x8283, 0x149a, 0x00e0, 0xd130, 0xeef3, 0x80f2, 0x198e, 0xfce7, 0x56df,
        0xd9dc, 0x2406,
    ]);
    const GX: Field = words([
        0xd51a, 0x8f25, 0x2d60, 0xc956, 0xa7b2, 0x9525, 0xc760, 0x692c, 0xdc5c, 0xfdd6, 0xe231, 0xc0a4, 0x53fe, 0xcd6e,
        0x36d3, 0x2169,
    ]);
    const GY: Field = words([
        0x6658, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666,
        0x6666, 0x6666,
    ]);

    /// The base point.
    pub fn base() -> Point {
        [GX, GY, ONE, multiply(&GX, &GY)]
    }

    pub fn add_points(p: &mut Point, q: &Point) {
        let a = multiply(&subtract(&p[1], &p[0]), &subtract(&q[1], &q[0]));
        let b = multiply(&add(&p[0], &p[1]), &add(&q[0], &q[1]));
        let c = multiply(&multiply(&p[3], &q[3]), &D2);
        let d = multiply(&p[2], &q[2]);
        let d = add(&d, &d);
        let (e, f, g, h) = (subtract(&b, &a), subtract(&d, &c), add(&d, &c), add(&b, &a));
        *p = [multiply(&e, &f), multiply(&h, &g), multiply(&g, &f), multiply(&e, &h)];
    }

    /// Doubles `p`. T is only needed before an addition, so a run of doublings can leave it out.
    pub fn double(p: &mut Point, with_t: bool) {
        let a = square(&p[0]);
        let b = square(&p[1]);
        let c = square(&p[2]);
        let c = add(&c, &c);
        let h = add(&a, &b);
        let e = subtract(&h, &square(&add(&p[0], &p[1])));
        let g = subtract(&a, &b);
        let f = add(&c, &g);
        let t = if with_t { multiply(&e, &h) } else { [0; 5] };
        *p = [multiply(&e, &f), multiply(&g, &h), multiply(&f, &g), t];
    }

    /// A scalar below 2^255 as 64 digits from -8 to 8, four bits apart.
    pub fn digits(scalar: &[u8; 32]) -> [i8; 64] {
        let mut out = [0i8; 64];
        for (pair, byte) in out.as_chunks_mut::<2>().0.iter_mut().zip(scalar) {
            *pair = [(byte & 15) as i8, (byte >> 4) as i8];
        }
        let mut carry = 0;
        for digit in &mut out[..63] {
            *digit += carry;
            carry = (*digit + 8) >> 4;
            *digit -= carry << 4;
        }
        out[63] += carry;
        out
    }

    /// An affine point ready to be added: (y + x, y - x, 2dxy).
    #[cfg(not(target_os = "none"))]
    type Ready = [Field; 3];

    /// Row i holds one to eight times 16^i times the base point.
    #[cfg(not(target_os = "none"))]
    fn table() -> &'static [[Ready; 8]] {
        static TABLE: std::sync::OnceLock<Vec<[Ready; 8]>> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            let mut step = base();
            let mut points = Vec::with_capacity(512);
            for _ in 0..64 {
                let mut next = step;
                for _ in 0..8 {
                    points.push(next);
                    add_points(&mut next, &step);
                }
                for _ in 0..4 {
                    double(&mut step, true);
                }
            }
            // All the Z are inverted with one inversion, through their running products.
            let mut before = Vec::with_capacity(512);
            let mut all = ONE;
            for point in &points {
                before.push(all);
                all = multiply(&all, &point[2]);
            }
            let mut inverse = invert(&all);
            let mut rows = vec![[[[0; 5]; 3]; 8]; 64];
            for (i, point) in points.iter().enumerate().rev() {
                let zi = multiply(&inverse, &before[i]);
                inverse = multiply(&inverse, &point[2]);
                let (x, y) = (multiply(&point[0], &zi), multiply(&point[1], &zi));
                rows[i / 8][i % 8] = [add(&y, &x), subtract(&y, &x), multiply(&multiply(&x, &y), &D2)];
            }
            rows
        })
    }

    #[cfg(not(target_os = "none"))]
    fn add_ready(p: &mut Point, q: &Ready) {
        let a = multiply(&subtract(&p[1], &p[0]), &q[1]);
        let b = multiply(&add(&p[0], &p[1]), &q[0]);
        let c = multiply(&p[3], &q[2]);
        let d = add(&p[2], &p[2]);
        let (e, f, g, h) = (subtract(&b, &a), subtract(&d, &c), add(&d, &c), add(&b, &a));
        *p = [multiply(&e, &f), multiply(&h, &g), multiply(&g, &f), multiply(&e, &h)];
    }

    /// `scalar` (below 2^255) times the base point, the same steps for every scalar.
    #[cfg(not(target_os = "none"))]
    pub fn multiply_base(scalar: &[u8; 32]) -> Point {
        let mut out = ZERO;
        for (row, digit) in table().iter().zip(digits(scalar)) {
            let size = u64::from(digit.unsigned_abs());
            let mut entry: Ready = [ONE, ONE, [0; 5]];
            for (index, candidate) in (1u64..).zip(row) {
                let difference = size ^ index;
                let hit = 1 ^ ((difference | difference.wrapping_neg()) >> 63);
                let mask = core::hint::black_box(0u64.wrapping_sub(hit));
                for (into, from) in entry.iter_mut().zip(candidate) {
                    for (limb, value) in into.iter_mut().zip(from) {
                        *limb ^= (*limb ^ value) & mask;
                    }
                }
            }
            let negative = i64::from(digit < 0);
            let [sum, difference, product] = &mut entry;
            swap(sum, difference, negative);
            swap(product, &mut subtract(&[0; 5], product), negative);
            add_ready(&mut out, &entry);
        }
        out
    }

    /// Adds `scalar` times the base point to `p`. The steps depend on the scalar, so it must be public.
    #[cfg(not(target_os = "none"))]
    pub fn add_base_public(p: &mut Point, scalar: &[u8; 32]) {
        for (row, digit) in table().iter().zip(digits(scalar)) {
            if digit != 0 {
                let [sum, difference, product] = row[usize::from(digit.unsigned_abs()) - 1];
                let entry =
                    if digit > 0 { [sum, difference, product] } else { [difference, sum, subtract(&[0; 5], &product)] };
                add_ready(p, &entry);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(text: &str) -> [u8; 32] {
        core::array::from_fn(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
    }

    #[test]
    fn matches_rfc_7748() {
        // Section 5.2: one multiplication.
        let out = multiply_point(
            &bytes("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4"),
            &bytes("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c"),
        );
        assert_eq!(out, Some(bytes("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552")));
        // Section 5.2: the base point multiplied by itself a thousand times over.
        let (mut k, mut u) = (
            bytes("0900000000000000000000000000000000000000000000000000000000000000"),
            bytes("0900000000000000000000000000000000000000000000000000000000000000"),
        );
        for _ in 0..1000 {
            let next = multiply_point(&k, &u).unwrap();
            (u, k) = (k, next);
        }
        assert_eq!(k, bytes("684cf59ba83309552800ef566f2f4d3c1c3887c49360e3875f2eb94d99532c51"));
        // Section 6.1: both sides of an agreement reach the same secret.
        let alice = bytes("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let bob = bytes("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        assert_eq!(public_key(&alice), bytes("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a"));
        let shared = bytes("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
        assert_eq!(multiply_point(&alice, &public_key(&bob)), Some(shared));
        assert_eq!(multiply_point(&bob, &public_key(&alice)), Some(shared));
        // A point of small order gives nothing to agree on.
        assert_eq!(multiply_point(&alice, &[0; 32]), None);
    }
}
