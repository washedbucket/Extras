//! RSA signing (RFC 8017: PKCS #1 v1.5 and PSS) with a private key from a PEM file, written here so nothing
//! outside the standard library and the hashes is needed. The exponentiation reads the secret exponent four bits
//! at a time and fetches the table entry by scanning every entry with masks, and the Montgomery products subtract
//! with masks, so the timing does not follow the key. Each signature is checked with the public exponent before
//! it leaves, so a fault in the arithmetic cannot leak the key.

use crate::sha2::{Digest, Sha256, Sha384, Sha512};
use crate::zeroize::Zeroize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hash {
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut hasher = D::new();
            parts.iter().for_each(|part| hasher.update(part));
            hasher.finalize().to_vec()
        }
        match self {
            Hash::Sha256 => run::<Sha256>(parts),
            Hash::Sha384 => run::<Sha384>(parts),
            Hash::Sha512 => run::<Sha512>(parts),
        }
    }

    fn length(self) -> usize {
        match self {
            Hash::Sha256 => 32,
            Hash::Sha384 => 48,
            Hash::Sha512 => 64,
        }
    }

    /// The DER DigestInfo header that comes before the hash in a PKCS #1 v1.5 signature.
    fn prefix(self) -> &'static [u8] {
        match self {
            Hash::Sha256 => &[
                0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00,
                0x04, 0x20,
            ],
            Hash::Sha384 => &[
                0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02, 0x05, 0x00,
                0x04, 0x30,
            ],
            Hash::Sha512 => &[
                0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03, 0x05, 0x00,
                0x04, 0x40,
            ],
        }
    }
}

/// Limbs of 64 bits, least significant first, all as long as the modulus.
type Num = Vec<u64>;

fn from_be(bytes: &[u8], limbs: usize) -> Num {
    let mut out = vec![0u64; limbs];
    for (i, byte) in bytes.iter().rev().enumerate().take(limbs * 8) {
        out[i / 8] |= (*byte as u64) << (8 * (i % 8));
    }
    out
}

fn to_be(n: &[u64], length: usize) -> Vec<u8> {
    (0..length).rev().map(|i| n.get(i / 8).map_or(0, |limb| (limb >> (8 * (i % 8))) as u8)).collect()
}

/// a - b over the full length, returning the difference and the borrow (0 or 1).
fn subtract(a: &[u64], b: &[u64]) -> (Num, u64) {
    let mut borrow = 0u64;
    let out = a
        .iter()
        .zip(b)
        .map(|(x, y)| {
            let t = (*x as u128).wrapping_sub(*y as u128).wrapping_sub(borrow as u128);
            borrow = (t >> 127) as u64;
            t as u64
        })
        .collect();
    (out, borrow)
}

/// `yes` when `flag` is 1, `no` when it is 0, without a branch.
fn select(flag: u64, yes: &[u64], no: &[u64]) -> Num {
    let mask = 0u64.wrapping_sub(flag);
    yes.iter().zip(no).map(|(y, n)| (y & mask) | (n & !mask)).collect()
}

/// One Montgomery multiplication into the zeroed `t`, all slices of the same length; returns the carry limb.
#[inline(always)]
fn montgomery(t: &mut [u64], a: &[u64], b: &[u64], m: &[u64], n0: u64) -> u64 {
    let k = m.len();
    let (t, a, b) = (&mut t[..k], &a[..k], &b[..k]);
    let mut top = 0u64;
    for &limb in b {
        let mut carry = 0u128;
        for j in 0..k {
            let v = t[j] as u128 + a[j] as u128 * limb as u128 + carry;
            t[j] = v as u64;
            carry = v >> 64;
        }
        let high = top as u128 + carry;
        let factor = t[0].wrapping_mul(n0);
        let mut carry = (t[0] as u128 + factor as u128 * m[0] as u128) >> 64;
        for j in 1..k {
            let v = t[j] as u128 + factor as u128 * m[j] as u128 + carry;
            t[j - 1] = v as u64;
            carry = v >> 64;
        }
        let v = (high as u64) as u128 + carry;
        t[k - 1] = v as u64;
        top = (high >> 64) as u64 + (v >> 64) as u64;
    }
    top
}

struct Mont {
    m: Num,
    n0: u64,
    rr: Num,
}

impl Mont {
    fn new(m: Num) -> Mont {
        let mut inverse = m[0];
        for _ in 0..6 {
            inverse = inverse.wrapping_mul(2u64.wrapping_sub(m[0].wrapping_mul(inverse)));
        }
        let k = m.len();
        let mut mont = Mont { m, n0: inverse.wrapping_neg(), rr: Vec::new() };
        // R^2 modulo m, by doubling 1 a total of 128 k times.
        let mut rr = vec![0u64; k];
        rr[0] = 1;
        for _ in 0..128 * k {
            let top = rr[k - 1] >> 63;
            let mut carry = 0;
            for limb in rr.iter_mut() {
                let next = *limb >> 63;
                *limb = (*limb << 1) | carry;
                carry = next;
            }
            let (reduced, borrow) = subtract(&rr, &mont.m);
            rr = select(top | (1 ^ borrow), &reduced, &rr);
        }
        mont.rr = rr;
        mont
    }

    fn sum(&self, a: &[u64], b: &[u64]) -> (Num, u64) {
        let mut carry = 0u64;
        let out = a
            .iter()
            .zip(b)
            .map(|(x, y)| {
                let v = u128::from(*x) + u128::from(*y) + u128::from(carry);
                carry = (v >> 64) as u64;
                v as u64
            })
            .collect();
        (out, carry)
    }

    fn add(&self, a: &[u64], b: &[u64]) -> Num {
        let (total, carry) = self.sum(a, b);
        let (reduced, borrow) = subtract(&total, &self.m);
        select(carry | (1 ^ borrow), &reduced, &total)
    }

    /// a * b / R modulo m.
    fn mul(&self, a: &[u64], b: &[u64]) -> Num {
        // The sizes of RSA-2048, 3072 and 4096 and of their primes get their own copies of the loop.
        match self.m.len() {
            16 => self.mul_fixed::<16>(a, b),
            24 => self.mul_fixed::<24>(a, b),
            32 => self.mul_fixed::<32>(a, b),
            48 => self.mul_fixed::<48>(a, b),
            64 => self.mul_fixed::<64>(a, b),
            k => {
                let mut t = vec![0u64; k];
                let top = montgomery(&mut t, a, b, &self.m, self.n0);
                let out = self.reduce(&t, top);
                t.zeroize();
                out
            }
        }
    }

    /// With the length known at compile time the bounds checks go and the inner loop unrolls.
    fn mul_fixed<const K: usize>(&self, a: &[u64], b: &[u64]) -> Num {
        let a: &[u64; K] = a[..K].try_into().expect("K limbs");
        let b: &[u64; K] = b[..K].try_into().expect("K limbs");
        let m: &[u64; K] = self.m[..K].try_into().expect("K limbs");
        let mut t = [0u64; K];
        let top = montgomery(&mut t, a, b, m, self.n0);
        let out = self.reduce(&t, top);
        t[..].zeroize();
        out
    }

    fn reduce(&self, t: &[u64], top: u64) -> Num {
        let (reduced, borrow) = subtract(t, &self.m);
        select(top | (1 ^ borrow), &reduced, t)
    }

    /// base^exponent modulo m, for base below m; the exponent's bits only pick masked table entries.
    fn power(&self, base: &[u64], exponent: &[u64]) -> Num {
        let k = self.m.len();
        let mut one = vec![0u64; k];
        one[0] = 1;
        let mut table = vec![self.mul(&self.rr, &one)];
        let base = self.mul(base, &self.rr);
        for i in 1..16 {
            let next = self.mul(&table[i - 1], &base);
            table.push(next);
        }
        let mut out = table[0].clone();
        for window in (0..16 * exponent.len()).rev() {
            for _ in 0..4 {
                out = self.mul(&out, &out);
            }
            let bits = (exponent[window / 16] >> (4 * (window % 16))) & 15;
            let mut entry = vec![0u64; k];
            for (index, candidate) in table.iter().enumerate() {
                let difference = bits ^ index as u64;
                let hit = 1 ^ ((difference | difference.wrapping_neg()) >> 63);
                entry = select(hit, candidate, &entry);
            }
            out = self.mul(&out, &entry);
            entry.zeroize();
        }
        table.iter_mut().for_each(|entry| entry.zeroize());
        self.mul(&out, &one)
    }
}

/// An RSA private key: the modulus, the public exponent and the private exponent.
pub struct PrivateKey {
    n: Vec<u8>,
    e: Vec<u8>,
    d: Num,
    mont: Mont,
    primes: Option<Box<Primes>>,
}

struct Primes {
    p: Mont,
    q: Mont,
    dp: Num,
    dq: Num,
    qinv: Num,
}

impl Primes {
    fn residue(mont: &Mont, value: &[u64]) -> Num {
        let k = mont.m.len();
        let mut one = vec![0u64; k];
        one[0] = 1;
        let part = |from: usize| -> Num { (0..k).map(|i| value.get(from + i).copied().unwrap_or(0)).collect() };
        let low = mont.mul(&mont.mul(&part(0), &mont.rr), &one);
        let high = mont.mul(&part(k), &mont.rr);
        mont.add(&low, &high)
    }

    fn power(&self, message: &[u64], limbs: usize) -> Num {
        let first = self.p.power(&Primes::residue(&self.p, message), &self.dp);
        let mut second = self.q.power(&Primes::residue(&self.q, message), &self.dq);
        let (difference, borrow) = subtract(&first, &Primes::residue(&self.p, &second));
        let wrapped = self.p.sum(&difference, &self.p.m).0;
        let difference = select(borrow, &wrapped, &difference);
        let h = self.p.mul(&self.p.mul(&difference, &self.qinv), &self.p.rr);
        let mut out = vec![0u64; limbs + 1];
        out[..second.len()].copy_from_slice(&second);
        for (i, &x) in h.iter().enumerate() {
            let mut carry = 0u128;
            for (j, &y) in self.q.m.iter().enumerate() {
                let Some(place) = out.get_mut(i + j) else { break };
                let v = u128::from(*place) + u128::from(x) * u128::from(y) + carry;
                *place = v as u64;
                carry = v >> 64;
            }
            for place in out.iter_mut().skip(i + self.q.m.len()) {
                let v = u128::from(*place) + carry;
                *place = v as u64;
                carry = v >> 64;
            }
        }
        out.truncate(limbs);
        second.zeroize();
        out
    }
}

impl Drop for PrivateKey {
    fn drop(&mut self) {
        self.d.zeroize();
        if let Some(primes) = &mut self.primes {
            for secret in [
                &mut primes.p.m,
                &mut primes.p.rr,
                &mut primes.q.m,
                &mut primes.q.rr,
                &mut primes.dp,
                &mut primes.dq,
                &mut primes.qinv,
            ] {
                secret.zeroize();
            }
        }
    }
}

/// One DER element: (tag, contents, rest).
fn element(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = der.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (length, rest) = if first < 0x80 {
        (first as usize, rest)
    } else {
        let count = (first & 0x7f) as usize;
        if count == 0 || count > 3 || rest.len() < count {
            return None;
        }
        (rest[..count].iter().fold(0usize, |n, b| (n << 8) | *b as usize), &rest[count..])
    };
    (rest.len() >= length).then(|| (tag, &rest[..length], &rest[length..]))
}

/// A positive DER INTEGER's bytes without the leading zero.
fn integer(der: &[u8]) -> Option<(&[u8], &[u8])> {
    let (tag, value, rest) = element(der)?;
    (tag == 0x02 && !value.is_empty() && value[0] & 0x80 == 0)
        .then(|| (&value[value.iter().take_while(|b| **b == 0).count().min(value.len() - 1)..], rest))
}

impl PrivateKey {
    /// From a PKCS #1 RSAPrivateKey (DER).
    pub fn from_pkcs1(der: &[u8]) -> Option<PrivateKey> {
        let (tag, body, _) = element(der)?;
        if tag != 0x30 {
            return None;
        }
        let (version, rest) = integer(body)?;
        let (n, rest) = integer(rest)?;
        let (e, rest) = integer(rest)?;
        let (d, mut rest) = integer(rest)?;
        if version != [0] {
            return None;
        }
        let mut key = PrivateKey::from_parts(n, e, d)?;
        let mut crt = [&[][..]; 5];
        for part in &mut crt {
            let Some((value, next)) = integer(rest) else { return Some(key) };
            (*part, rest) = (value, next);
        }
        let [p, q, dp, dq, qinv] = crt.map(|v| &v[v.iter().take_while(|b| **b == 0).count()..]);
        let limbs = p.len().max(q.len()).div_ceil(8);
        let odd = |v: &[u8]| v.last().is_some_and(|b| b & 1 == 1);
        if odd(p) && odd(q) && p.len() + q.len() <= key.n.len() + 1 {
            let primes = Primes {
                p: Mont::new(from_be(p, limbs)),
                q: Mont::new(from_be(q, limbs)),
                dp: from_be(dp, limbs),
                dq: from_be(dq, limbs),
                qinv: from_be(qinv, limbs),
            };
            let total = key.mont.m.len();
            let probe = from_be(&[2], total);
            if key.public(&primes.power(&probe, total)) == probe {
                key.primes = Some(Box::new(primes));
            }
        }
        Some(key)
    }

    /// From the modulus and both exponents (big-endian), as an OpenSSH key file holds them. `None` when the
    /// modulus is not 1024 to 8192 bits or the exponents do not undo each other.
    pub fn from_parts(n: &[u8], e: &[u8], d: &[u8]) -> Option<PrivateKey> {
        let strip = |v: &[u8]| v.iter().take_while(|b| **b == 0).count();
        let (n, e, d) = (&n[strip(n)..], &e[strip(e)..], &d[strip(d)..]);
        if n.len() < 128 || n.len() > 1024 || n[n.len() - 1] & 1 == 0 || e.is_empty() || d.len() > n.len() {
            return None;
        }
        let limbs = n.len().div_ceil(8);
        let key = PrivateKey {
            n: n.to_vec(),
            e: e.to_vec(),
            d: from_be(d, limbs),
            mont: Mont::new(from_be(n, limbs)),
            primes: None,
        };
        // The pair must undo each other, or the file is not a key.
        let probe = from_be(&[2], limbs);
        (key.public(&key.mont.power(&probe, &key.d)) == probe).then_some(key)
    }

    /// From a PKCS #8 PrivateKeyInfo holding an rsaEncryption key (DER).
    pub fn from_pkcs8(der: &[u8]) -> Option<PrivateKey> {
        const RSA: [u8; 9] = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
        let (tag, body, _) = element(der)?;
        let (_, rest) = integer(body)?;
        let (algorithm_tag, algorithm, rest) = element(rest)?;
        let (oid_tag, oid, _) = element(algorithm)?;
        let (octet_tag, inner, _) = element(rest)?;
        (tag == 0x30 && algorithm_tag == 0x30 && oid_tag == 0x06 && oid == RSA && octet_tag == 0x04).then_some(())?;
        PrivateKey::from_pkcs1(inner)
    }

    /// The modulus and public exponent as big-endian bytes.
    pub fn public_parts(&self) -> (&[u8], &[u8]) {
        (&self.n, &self.e)
    }

    /// The size of a signature in bytes.
    pub fn size(&self) -> usize {
        self.n.len()
    }

    fn public(&self, value: &[u64]) -> Num {
        let mut one = vec![0u64; self.mont.m.len()];
        one[0] = 1;
        let base = self.mont.mul(value, &self.mont.rr);
        let mut out = self.mont.mul(&self.mont.rr, &one);
        for byte in &self.e {
            for bit in (0..8).rev() {
                out = self.mont.mul(&out, &out);
                if byte >> bit & 1 == 1 {
                    out = self.mont.mul(&out, &base);
                }
            }
        }
        self.mont.mul(&out, &one)
    }

    /// The signature of an encoded message `em` (as long as the modulus), checked before it is returned.
    fn private(&self, em: &[u8]) -> Option<Vec<u8>> {
        let limbs = self.mont.m.len();
        let m = from_be(em, limbs);
        if subtract(&m, &self.mont.m).1 == 0 {
            return None;
        }
        let s = match &self.primes {
            Some(primes) => primes.power(&m, limbs),
            None => self.mont.power(&m, &self.d),
        };
        (self.public(&s) == m).then(|| to_be(&s, self.n.len()))
    }

    /// A PKCS #1 v1.5 signature of `message` with `hash`.
    pub fn sign_pkcs1(&self, hash: Hash, message: &[u8]) -> Option<Vec<u8>> {
        let digest = hash.digest(&[message]);
        let prefix = hash.prefix();
        let length = self.n.len();
        let fill = length.checked_sub(3 + prefix.len() + digest.len())?;
        let mut em = vec![0, 1];
        em.resize(2 + fill, 0xff);
        em.push(0);
        em.extend_from_slice(prefix);
        em.extend_from_slice(&digest);
        self.private(&em)
    }

    /// A PSS signature of `message` with `hash`, MGF1 on the same hash and a salt as long as the hash.
    pub fn sign_pss(&self, hash: Hash, message: &[u8]) -> Option<Vec<u8>> {
        let h_len = hash.length();
        let bits = self.n.len() * 8 - self.n[0].leading_zeros() as usize;
        let em_bits = bits - 1;
        let em_len = em_bits.div_ceil(8);
        if em_len < 2 * h_len + 2 {
            return None;
        }
        let mut salt = vec![0u8; h_len];
        crate::random::fill(&mut salt).ok()?;
        let m_hash = hash.digest(&[message]);
        let h = hash.digest(&[&[0u8; 8], &m_hash, &salt]);
        let db_len = em_len - h_len - 1;
        let mut db = vec![0u8; db_len - h_len - 1];
        db.push(1);
        db.extend_from_slice(&salt);
        // MGF1: hashes of h with a counter, laid over the data block.
        let mut counter = 0u32;
        let mut at = 0;
        while at < db_len {
            for byte in hash.digest(&[&h, &counter.to_be_bytes()]) {
                if at < db_len {
                    db[at] ^= byte;
                    at += 1;
                }
            }
            counter += 1;
        }
        db[0] &= 0xff >> (8 * em_len - em_bits);
        let mut em = vec![0u8; self.n.len() - em_len];
        em.extend_from_slice(&db);
        em.extend_from_slice(&h);
        em.push(0xbc);
        self.private(&em)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2048-bit test key, PKCS #1 DER in hexadecimal, made by `openssl genrsa` for these tests only.
    const KEY: &str = include_str!("../../extras/tests/fixtures/rsa2048.hex");

    fn hex(text: &str) -> Vec<u8> {
        let text: String = text.split_whitespace().collect();
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn signatures_match_openssl() {
        let key = PrivateKey::from_pkcs1(&hex(KEY)).unwrap();
        let expected = hex(include_str!("../../extras/tests/fixtures/rsa2048-sha256-hello.hex"));
        assert_eq!(key.sign_pkcs1(Hash::Sha256, b"hello").unwrap(), expected);
        // PSS has a random salt; it is checked against OpenSSL in the TLS tests. Here: the right length and two
        // signatures that differ.
        let (a, b) = (key.sign_pss(Hash::Sha256, b"hello").unwrap(), key.sign_pss(Hash::Sha256, b"hello").unwrap());
        assert!(a.len() == 256 && a != b);
        let wrapped = PrivateKey::from_pkcs8(&hex(include_str!("../../extras/tests/fixtures/rsa2048.p8.hex"))).unwrap();
        assert_eq!(wrapped.sign_pkcs1(Hash::Sha256, b"hello").unwrap(), expected);
        let mut broken = hex(KEY);
        // A byte of the private exponent, which starts after the modulus and the public exponent.
        broken[400] ^= 1;
        assert!(PrivateKey::from_pkcs1(&broken).is_none());
    }
}
