//! secp256k1 (y^2 = x^3 + 7), for Ethereum keys and signatures: public keys, and recoverable ECDSA over a 32-byte
//! hash with the RFC 6979 nonce and low s, as wallets expect. Constant-time in the same way as `p256`: masked
//! field arithmetic, the complete addition formulas for a = 0 (Renes, Costello, Batina, algorithm 7), and a
//! scalar multiplication that adds on every bit.

use crate::p256::{Limbs, Modulus, Point, bytes, hmac, is_zero, limbs, select, sub_n};
use crate::zeroize::Zeroize;
use std::sync::OnceLock;

struct Curve {
    p: Modulus<4>,
    n: Modulus<4>,
    /// 3 b = 21, in Montgomery form.
    b3: Limbs<4>,
    g: Point<4>,
    table: OnceLock<Vec<[Point<4>; 16]>>,
}

fn number(text: &str) -> Limbs<4> {
    let raw: Vec<u8> =
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex")).collect();
    limbs(&raw)
}

fn curve() -> &'static Curve {
    static CURVE: OnceLock<Curve> = OnceLock::new();
    CURVE.get_or_init(|| {
        let p = Modulus::new(number("fffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2f"));
        let n = Modulus::new(number("fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141"));
        let b3 = p.enter(&[21, 0, 0, 0]);
        let g = Point {
            x: p.enter(&number("79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798")),
            y: p.enter(&number("483ada7726a3c4655da4fbfc0e1108a8fd17b448a68554199c47d08ffb10d4b8")),
            z: p.one(),
        };
        Curve { p, n, b3, g, table: OnceLock::new() }
    })
}

impl Curve {
    fn add(&self, a: &Point<4>, b: &Point<4>) -> Point<4> {
        let f = &self.p;
        let mut t0 = f.mul(&a.x, &b.x);
        let mut t1 = f.mul(&a.y, &b.y);
        let mut t2 = f.mul(&a.z, &b.z);
        let mut t3 = f.mul(&f.add(&a.x, &a.y), &f.add(&b.x, &b.y));
        let mut t4 = f.add(&t0, &t1);
        t3 = f.sub(&t3, &t4);
        t4 = f.mul(&f.add(&a.y, &a.z), &f.add(&b.y, &b.z));
        let mut x3 = f.add(&t1, &t2);
        t4 = f.sub(&t4, &x3);
        x3 = f.mul(&f.add(&a.x, &a.z), &f.add(&b.x, &b.z));
        let mut y3 = f.add(&t0, &t2);
        y3 = f.sub(&x3, &y3);
        x3 = f.add(&t0, &t0);
        t0 = f.add(&x3, &t0);
        t2 = f.mul(&self.b3, &t2);
        let mut z3 = f.add(&t1, &t2);
        t1 = f.sub(&t1, &t2);
        y3 = f.mul(&self.b3, &y3);
        x3 = f.mul(&t4, &y3);
        t2 = f.mul(&t3, &t1);
        x3 = f.sub(&t2, &x3);
        y3 = f.mul(&y3, &t0);
        t1 = f.mul(&t1, &z3);
        y3 = f.add(&t1, &y3);
        t0 = f.mul(&t0, &t3);
        z3 = f.mul(&z3, &t4);
        z3 = f.add(&z3, &t0);
        Point { x: x3, y: y3, z: z3 }
    }

    fn multiply_base(&self, scalar: &Limbs<4>) -> Point<4> {
        let zero = Point { x: [0; 4], y: self.p.one(), z: [0; 4] };
        let table = self.table.get_or_init(|| {
            let mut step = self.g;
            (0..64)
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

    fn affine(&self, point: &Point<4>) -> Option<(Limbs<4>, Limbs<4>)> {
        if is_zero(&point.z) == 1 {
            return None;
        }
        let inverse = self.p.invert(&point.z);
        Some((self.p.leave(&self.p.mul(&point.x, &inverse)), self.p.leave(&self.p.mul(&point.y, &inverse))))
    }

    fn scalar(&self, secret: &[u8]) -> Option<Limbs<4>> {
        let d = limbs(secret);
        (is_zero(&d) == 0 && sub_n(&d, &self.n.m).1 == 1).then_some(d)
    }
}

/// The secret is a valid key: from 1 to n - 1.
pub fn valid(secret: &[u8; 32]) -> bool {
    curve().scalar(secret).is_some()
}

/// The uncompressed public key (4, x, y), or `None` when the secret is not from 1 to n - 1.
pub fn public_key(secret: &[u8; 32]) -> Option<[u8; 65]> {
    let c = curve();
    let mut d = c.scalar(secret)?;
    let (x, y) = c.affine(&c.multiply_base(&d))?;
    d.zeroize();
    let mut out = [0u8; 65];
    out[0] = 4;
    out[1..33].copy_from_slice(&bytes(&x));
    out[33..].copy_from_slice(&bytes(&y));
    Some(out)
}

/// Signs a 32-byte hash: r ‖ s (s in the lower half of the order) and the recovery id (bit 0: y of R is odd;
/// bit 1: R's x was at least n). The nonce follows RFC 6979 with HMAC-SHA-256.
pub fn sign_prehash_recoverable(secret: &[u8; 32], hash: &[u8; 32]) -> Option<([u8; 64], u8)> {
    let c = curve();
    let n = &c.n;
    let mut d = c.scalar(secret)?;
    let z: Limbs<4> = limbs(hash);
    let (reduced, borrow) = sub_n(&z, &n.m);
    let z = select(1 ^ borrow, &reduced, &z);
    let z_bytes = bytes(&z);
    let mut v = [1u8; 32];
    let mut k = [0u8; 32];
    k = hmac(&k, &[&v, &[0], secret, &z_bytes]);
    v = hmac(&k, &[&v]);
    k = hmac(&k, &[&v, &[1], secret, &z_bytes]);
    v = hmac(&k, &[&v]);
    loop {
        v = hmac(&k, &[&v]);
        if let Some(mut nonce) = c.scalar(&v)
            && let Some((x, y)) = c.affine(&c.multiply_base(&nonce))
        {
            let (reduced, borrow) = sub_n(&x, &n.m);
            let overflow = 1 ^ borrow as u8;
            let r = select(1 ^ borrow, &reduced, &x);
            let (r_m, d_m, nonce_m) = (n.enter(&r), n.enter(&d), n.enter(&nonce));
            let mut s = n.leave(&n.mul(&n.add(&n.enter(&z), &n.mul(&r_m, &d_m)), &n.invert(&nonce_m)));
            nonce.zeroize();
            if is_zero(&r) == 0 && is_zero(&s) == 0 {
                let mut recovery = (y[0] & 1) as u8 | (overflow << 1);
                // Low s: when s > n / 2 use n - s, which flips R's y parity.
                let half = number("7fffffffffffffffffffffffffffffff5d576e7357a4501ddfe92f46681b20a0");
                if sub_n(&half, &s).1 == 1 {
                    s = sub_n(&n.m, &s).0;
                    recovery ^= 1;
                }
                d.zeroize();
                k.zeroize();
                v.zeroize();
                let mut out = [0u8; 64];
                out[..32].copy_from_slice(&bytes(&r));
                out[32..].copy_from_slice(&bytes(&s));
                return Some((out, recovery));
            }
        }
        k = hmac(&k, &[&v, &[0]]);
        v = hmac(&k, &[&v]);
    }
}
