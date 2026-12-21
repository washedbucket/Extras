//! ChaCha20-Poly1305 (RFC 8439), written here so nothing outside the standard library is needed for it. Neither
//! part looks anything up by secret data or branches on it, so its timing tells nothing about the key.

use crate::zeroize::Zeroize;

pub const TAG: usize = 16;
pub const NONCE: usize = 12;

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// One 64-byte block of key stream.
fn block(key: &[u8; 32], counter: u32, nonce: &[u8; NONCE]) -> [u8; 64] {
    let mut start = [
        0x6170_7865,
        0x3320_646e,
        0x7962_2d32,
        0x6b20_6574,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        counter,
        word(nonce),
        word(&nonce[4..]),
        word(&nonce[8..]),
    ];
    for (slot, bytes) in start[4..12].iter_mut().zip(key.as_chunks::<4>().0.iter()) {
        *slot = word(bytes);
    }
    let mut x = start;
    macro_rules! quarter {
        ($a:expr, $b:expr, $c:expr, $d:expr) => {
            x[$a] = x[$a].wrapping_add(x[$b]);
            x[$d] = (x[$d] ^ x[$a]).rotate_left(16);
            x[$c] = x[$c].wrapping_add(x[$d]);
            x[$b] = (x[$b] ^ x[$c]).rotate_left(12);
            x[$a] = x[$a].wrapping_add(x[$b]);
            x[$d] = (x[$d] ^ x[$a]).rotate_left(8);
            x[$c] = x[$c].wrapping_add(x[$d]);
            x[$b] = (x[$b] ^ x[$c]).rotate_left(7);
        };
    }
    for _ in 0..10 {
        quarter!(0, 4, 8, 12);
        quarter!(1, 5, 9, 13);
        quarter!(2, 6, 10, 14);
        quarter!(3, 7, 11, 15);
        quarter!(0, 5, 10, 15);
        quarter!(1, 6, 11, 12);
        quarter!(2, 7, 8, 13);
        quarter!(3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for (i, bytes) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        bytes.copy_from_slice(&x[i].wrapping_add(start[i]).to_le_bytes());
    }
    x.zeroize();
    start.zeroize();
    out
}

#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
struct Lanes(core::arch::x86_64::__m128i);

#[cfg(target_arch = "x86_64")]
impl Lanes {
    #[inline(always)]
    fn from(words: [u32; 4]) -> Lanes {
        use core::arch::x86_64::_mm_set_epi32;
        let [a, b, c, d] = words.map(u32::cast_signed);
        Lanes(unsafe { _mm_set_epi32(d, c, b, a) })
    }

    #[inline(always)]
    fn words(self) -> [u32; 4] {
        unsafe { core::mem::transmute::<core::arch::x86_64::__m128i, [u32; 4]>(self.0) }
    }

    #[inline(always)]
    fn add(self, other: Lanes) -> Lanes {
        Lanes(unsafe { core::arch::x86_64::_mm_add_epi32(self.0, other.0) })
    }

    #[inline(always)]
    fn mix<const LEFT: i32, const RIGHT: i32>(self, other: Lanes) -> Lanes {
        use core::arch::x86_64::{_mm_or_si128, _mm_slli_epi32, _mm_srli_epi32, _mm_xor_si128};
        unsafe {
            let x = _mm_xor_si128(self.0, other.0);
            Lanes(_mm_or_si128(_mm_slli_epi32::<LEFT>(x), _mm_srli_epi32::<RIGHT>(x)))
        }
    }
}

#[cfg(not(target_arch = "x86_64"))]
#[derive(Clone, Copy)]
struct Lanes([u32; 4]);

#[cfg(not(target_arch = "x86_64"))]
impl Lanes {
    #[inline(always)]
    fn from(words: [u32; 4]) -> Lanes {
        Lanes(words)
    }

    #[inline(always)]
    fn words(self) -> [u32; 4] {
        self.0
    }

    #[inline(always)]
    fn add(self, other: Lanes) -> Lanes {
        Lanes(core::array::from_fn(|i| self.0[i].wrapping_add(other.0[i])))
    }

    #[inline(always)]
    fn mix<const LEFT: i32, const RIGHT: i32>(self, other: Lanes) -> Lanes {
        Lanes(core::array::from_fn(|i| (self.0[i] ^ other.0[i]).rotate_left(LEFT.cast_unsigned())))
    }
}

#[inline(always)]
fn quarter(x: &mut [Lanes; 16], [a, b, c, d]: [usize; 4]) {
    x[a] = x[a].add(x[b]);
    x[d] = x[d].mix::<16, 16>(x[a]);
    x[c] = x[c].add(x[d]);
    x[b] = x[b].mix::<12, 20>(x[c]);
    x[a] = x[a].add(x[b]);
    x[d] = x[d].mix::<8, 24>(x[a]);
    x[c] = x[c].add(x[d]);
    x[b] = x[b].mix::<7, 25>(x[c]);
}

fn four_blocks(key: &[u8; 32], counter: u32, nonce: &[u8; NONCE], data: &mut [u8; 256]) {
    let mut words = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    for (slot, bytes) in words[4..12].iter_mut().zip(key.as_chunks::<4>().0) {
        *slot = word(bytes);
    }
    words[13..].copy_from_slice(&[word(nonce), word(&nonce[4..]), word(&nonce[8..])]);
    let mut start: [Lanes; 16] = core::array::from_fn(|i| Lanes::from([words[i]; 4]));
    start[12] = Lanes::from(core::array::from_fn(|lane| counter.wrapping_add(lane as u32)));
    let mut x = start;
    for _ in 0..10 {
        for at in [[0, 4, 8, 12], [1, 5, 9, 13], [2, 6, 10, 14], [3, 7, 11, 15]] {
            quarter(&mut x, at);
        }
        for at in [[0, 5, 10, 15], [1, 6, 11, 12], [2, 7, 8, 13], [3, 4, 9, 14]] {
            quarter(&mut x, at);
        }
    }
    for i in 0..16 {
        x[i] = x[i].add(start[i]);
    }
    let mut pads = x.map(Lanes::words);
    for (lane, block) in data.as_chunks_mut::<64>().0.iter_mut().enumerate() {
        for (bytes, pad) in block.as_chunks_mut::<4>().0.iter_mut().zip(&pads) {
            *bytes = (u32::from_le_bytes(*bytes) ^ pad[lane]).to_le_bytes();
        }
    }
    words.zeroize();
    pads.as_flattened_mut().zeroize();
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn eight_blocks(key: &[u8; 32], counter: u32, nonce: &[u8; NONCE], data: &mut [u8; 512]) {
    use core::arch::x86_64::*;
    let mut words = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    for (slot, bytes) in words[4..12].iter_mut().zip(key.as_chunks::<4>().0) {
        *slot = word(bytes);
    }
    words[13..].copy_from_slice(&[word(nonce), word(&nonce[4..]), word(&nonce[8..])]);
    let mut start: [__m256i; 16] = core::array::from_fn(|i| _mm256_set1_epi32(words[i].cast_signed()));
    start[12] = _mm256_add_epi32(_mm256_set1_epi32(counter.cast_signed()), _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7));
    let by16 = _mm256_setr_epi8(
        2, 3, 0, 1, 6, 7, 4, 5, 10, 11, 8, 9, 14, 15, 12, 13, 2, 3, 0, 1, 6, 7, 4, 5, 10, 11, 8, 9, 14, 15, 12, 13,
    );
    let by8 = _mm256_setr_epi8(
        3, 0, 1, 2, 7, 4, 5, 6, 11, 8, 9, 10, 15, 12, 13, 14, 3, 0, 1, 2, 7, 4, 5, 6, 11, 8, 9, 10, 15, 12, 13, 14,
    );
    let mut x = start;
    macro_rules! quarter {
        ($a:expr, $b:expr, $c:expr, $d:expr) => {
            x[$a] = _mm256_add_epi32(x[$a], x[$b]);
            x[$d] = _mm256_shuffle_epi8(_mm256_xor_si256(x[$d], x[$a]), by16);
            x[$c] = _mm256_add_epi32(x[$c], x[$d]);
            let t = _mm256_xor_si256(x[$b], x[$c]);
            x[$b] = _mm256_or_si256(_mm256_slli_epi32::<12>(t), _mm256_srli_epi32::<20>(t));
            x[$a] = _mm256_add_epi32(x[$a], x[$b]);
            x[$d] = _mm256_shuffle_epi8(_mm256_xor_si256(x[$d], x[$a]), by8);
            x[$c] = _mm256_add_epi32(x[$c], x[$d]);
            let t = _mm256_xor_si256(x[$b], x[$c]);
            x[$b] = _mm256_or_si256(_mm256_slli_epi32::<7>(t), _mm256_srli_epi32::<25>(t));
        };
    }
    for _ in 0..10 {
        quarter!(0, 4, 8, 12);
        quarter!(1, 5, 9, 13);
        quarter!(2, 6, 10, 14);
        quarter!(3, 7, 11, 15);
        quarter!(0, 5, 10, 15);
        quarter!(1, 6, 11, 12);
        quarter!(2, 7, 8, 13);
        quarter!(3, 4, 9, 14);
    }
    for i in 0..16 {
        x[i] = _mm256_add_epi32(x[i], start[i]);
    }
    let out = data.as_mut_ptr();
    for half in 0..2 {
        let rows = transpose(core::array::from_fn(|i| x[half * 8 + i]));
        for (lane, row) in rows.into_iter().enumerate() {
            unsafe {
                let at = out.add(lane * 64 + half * 32).cast::<__m256i>();
                _mm256_storeu_si256(at, _mm256_xor_si256(_mm256_loadu_si256(at), row));
            }
        }
    }
    words.zeroize();
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn transpose(r: [core::arch::x86_64::__m256i; 8]) -> [core::arch::x86_64::__m256i; 8] {
    use core::arch::x86_64::*;
    let pair = |a, b| (_mm256_unpacklo_epi32(a, b), _mm256_unpackhi_epi32(a, b));
    let (a, b) = pair(r[0], r[1]);
    let (c, d) = pair(r[2], r[3]);
    let (e, f) = pair(r[4], r[5]);
    let (g, h) = pair(r[6], r[7]);
    let quad = |a, b| (_mm256_unpacklo_epi64(a, b), _mm256_unpackhi_epi64(a, b));
    let (q0, q1) = quad(a, c);
    let (q2, q3) = quad(b, d);
    let (q4, q5) = quad(e, g);
    let (q6, q7) = quad(f, h);
    [
        _mm256_permute2x128_si256::<0x20>(q0, q4),
        _mm256_permute2x128_si256::<0x20>(q1, q5),
        _mm256_permute2x128_si256::<0x20>(q2, q6),
        _mm256_permute2x128_si256::<0x20>(q3, q7),
        _mm256_permute2x128_si256::<0x31>(q0, q4),
        _mm256_permute2x128_si256::<0x31>(q1, q5),
        _mm256_permute2x128_si256::<0x31>(q2, q6),
        _mm256_permute2x128_si256::<0x31>(q3, q7),
    ]
}

/// XORs `data` with the key stream that starts at block `counter`.
fn stream(key: &[u8; 32], nonce: &[u8; NONCE], mut counter: u32, mut data: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        let (groups, rest) = data.as_chunks_mut::<512>();
        for group in groups {
            unsafe { eight_blocks(key, counter, nonce, group) };
            counter = counter.wrapping_add(8);
        }
        data = rest;
    }
    let (groups, rest) = data.as_chunks_mut::<256>();
    for group in groups {
        four_blocks(key, counter, nonce, group);
        counter = counter.wrapping_add(4);
    }
    for chunk in rest.chunks_mut(64) {
        let mut pad = block(key, counter, nonce);
        chunk.iter_mut().zip(pad).for_each(|(byte, key)| *byte ^= key);
        pad.zeroize();
        counter = counter.wrapping_add(1);
    }
}

const LOW44: u64 = (1 << 44) - 1;
const LOW42: u64 = (1 << 42) - 1;
const FULL: u64 = 1 << 40;

fn halves(bytes: &[u8; 16]) -> (u64, u64) {
    let whole = u128::from_le_bytes(*bytes);
    (whole as u64, (whole >> 64) as u64)
}

fn limbs((low, high): (u64, u64)) -> [u64; 3] {
    [low & LOW44, (low >> 44 | high << 20) & LOW44, high >> 24]
}

#[inline]
fn product([h0, h1, h2]: [u64; 3], [r0, r1, r2]: [u64; 3]) -> [u128; 3] {
    let wide = |a: u64, b: u64| u128::from(a) * u128::from(b);
    let (s1, s2) = (r1 * 20, r2 * 20);
    [
        wide(h0, r0) + wide(h1, s2) + wide(h2, s1),
        wide(h0, r1) + wide(h1, r0) + wide(h2, s2),
        wide(h0, r2) + wide(h1, r1) + wide(h2, r0),
    ]
}

#[inline]
fn reduce([d0, mut d1, mut d2]: [u128; 3]) -> [u64; 3] {
    d1 += d0 >> 44;
    d2 += d1 >> 44;
    let h0 = (d0 as u64 & LOW44) + (d2 >> 42) as u64 * 5;
    [h0 & LOW44, (d1 as u64 & LOW44) + (h0 >> 44), d2 as u64 & LOW42]
}

/// Poly1305 over limbs of 44, 44 and 42 bits, so each block takes nine wide products.
struct Poly1305 {
    r: [u64; 3],
    h: [u64; 3],
    pad: [u64; 2],
}

impl Poly1305 {
    fn new(key: &[u8; 32]) -> Self {
        let (low, high) = halves(key[..16].try_into().expect("16 bytes"));
        let pad = halves(key[16..].try_into().expect("16 bytes"));
        Self { r: limbs((low & 0x0fff_fffc_0fff_ffff, high & 0x0fff_fffc_0fff_fffc)), h: [0; 3], pad: [pad.0, pad.1] }
    }

    /// Takes in one 16-byte block; `high` is the bit just past the block (2^128), absent from a padded last one.
    #[inline]
    fn absorb(&mut self, m: &[u8; 16], high: u64) {
        let [m0, m1, m2] = limbs(halves(m));
        let sum = [self.h[0] + m0, self.h[1] + m1, self.h[2] + (m2 | high)];
        self.h = reduce(product(sum, self.r));
    }

    fn absorb_pairs<'a>(&mut self, data: &'a [u8]) -> &'a [u8] {
        let (pairs, rest) = data.as_chunks::<32>();
        if pairs.is_empty() {
            return rest;
        }
        let mut squared = reduce(product(self.r, self.r));
        for pair in pairs {
            let (first, second) = pair.split_at(16);
            let [a0, a1, a2] = limbs(halves(first.try_into().expect("16 bytes")));
            let [b0, b1, b2] = limbs(halves(second.try_into().expect("16 bytes")));
            let early = product([self.h[0] + a0, self.h[1] + a1, self.h[2] + (a2 | FULL)], squared);
            let late = product([b0, b1, b2 | FULL], self.r);
            self.h = reduce(core::array::from_fn(|i| early[i] + late[i]));
        }
        squared.zeroize();
        rest
    }

    /// Takes in `data`, padded with zeros to whole blocks as the AEAD wants.
    fn update_padded(&mut self, data: &[u8]) {
        for chunk in self.absorb_pairs(data).chunks(16) {
            let mut block = [0u8; 16];
            block[..chunk.len()].copy_from_slice(chunk);
            self.absorb(&block, FULL);
        }
    }

    fn finish(mut self) -> [u8; TAG] {
        let [mut h0, mut h1, mut h2] = self.h;
        h2 += h1 >> 44;
        h1 &= LOW44;
        h0 += (h2 >> 42) * 5;
        h2 &= LOW42;
        h1 += h0 >> 44;
        h0 &= LOW44;
        h2 += h1 >> 44;
        h1 &= LOW44;
        // h minus the prime 2^130 - 5: taken when it does not go negative, without a branch.
        let g0 = h0 + 5;
        let g1 = h1 + (g0 >> 44);
        let g2 = (h2 + (g1 >> 44)).wrapping_sub(1 << 42);
        let take = (g2 >> 63).wrapping_sub(1);
        h0 = (h0 & !take) | (g0 & LOW44 & take);
        h1 = (h1 & !take) | (g1 & LOW44 & take);
        h2 = (h2 & !take) | (g2 & take);
        let value = u128::from(h0) + (u128::from(h1) << 44) + (u128::from(h2) << 88);
        let pad = u128::from(self.pad[0]) | u128::from(self.pad[1]) << 64;
        let tag = value.wrapping_add(pad).to_le_bytes();
        self.r.zeroize();
        self.h.zeroize();
        self.pad.zeroize();
        tag
    }
}

/// chacha20-poly1305@openssh.com (OpenSSH's PROTOCOL.chacha): one key seals the 4-byte packet length, the
/// other the rest; the tag is plain Poly1305 over both, keyed from the second key's first block. The packet
/// sequence number is the nonce.
pub struct OpenSsh {
    main: [u8; 32],
    header: [u8; 32],
}

impl Drop for OpenSsh {
    fn drop(&mut self) {
        self.main.zeroize();
        self.header.zeroize();
    }
}

impl OpenSsh {
    pub fn new(key: &[u8; 64]) -> Self {
        Self { main: key[..32].try_into().expect("32 bytes"), header: key[32..].try_into().expect("32 bytes") }
    }

    fn nonce(sequence: u32) -> [u8; NONCE] {
        let mut nonce = [0u8; NONCE];
        nonce[8..].copy_from_slice(&sequence.to_be_bytes());
        nonce
    }

    fn mac(&self, sequence: u32, sealed: &[u8]) -> [u8; TAG] {
        let mut first = block(&self.main, 0, &Self::nonce(sequence));
        let mut mac = Poly1305::new(first[..32].try_into().expect("32 bytes"));
        first.zeroize();
        let (chunks, rest) = mac.absorb_pairs(sealed).as_chunks::<16>();
        for chunk in chunks {
            mac.absorb(chunk, FULL);
        }
        if !rest.is_empty() {
            let mut last = [0u8; 16];
            last[..rest.len()].copy_from_slice(rest);
            last[rest.len()] = 1;
            mac.absorb(&last, 0);
        }
        mac.finish()
    }

    /// The packet length from its four sealed bytes.
    pub fn length(&self, sequence: u32, sealed: [u8; 4]) -> [u8; 4] {
        let mut out = sealed;
        stream(&self.header, &Self::nonce(sequence), 0, &mut out);
        out
    }

    /// Seals a packet (length, then the rest) where it is and returns its tag.
    pub fn seal_in_place(&self, sequence: u32, packet: &mut [u8]) -> [u8; TAG] {
        let (head, body) = packet.split_at_mut(4);
        stream(&self.header, &Self::nonce(sequence), 0, head);
        stream(&self.main, &Self::nonce(sequence), 1, body);
        self.mac(sequence, packet)
    }

    /// Checks the tag of a sealed packet (length included) and opens everything after the length where it is.
    pub fn open_in_place(&self, sequence: u32, packet: &mut [u8], sealed_tag: &[u8]) -> bool {
        let expected = self.mac(sequence, packet);
        if packet.len() < 4
            || sealed_tag.len() != TAG
            || expected.iter().zip(sealed_tag).fold(0u8, |d, (a, b)| d | (a ^ b)) != 0
        {
            return false;
        }
        stream(&self.main, &Self::nonce(sequence), 1, &mut packet[4..]);
        true
    }
}

fn tag(key: &[u8; 32], nonce: &[u8; NONCE], associated: &[u8], ciphertext: &[u8]) -> [u8; TAG] {
    let mut first = block(key, 0, nonce);
    let mut mac = Poly1305::new(first[..32].try_into().expect("32 bytes"));
    first.zeroize();
    mac.update_padded(associated);
    mac.update_padded(ciphertext);
    let mut lengths = [0u8; 16];
    lengths[..8].copy_from_slice(&(associated.len() as u64).to_le_bytes());
    lengths[8..].copy_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    mac.absorb(&lengths, FULL);
    mac.finish()
}

/// Encrypts `data` where it is and returns its tag. `associated` is authenticated but not encrypted. A nonce
/// must never be used twice with one key. Panics past the cipher's limit of about 256 GB per message.
pub fn seal_in_place(key: &[u8; 32], nonce: &[u8; NONCE], associated: &[u8], data: &mut [u8]) -> [u8; TAG] {
    assert!(data.len() as u64 <= 64 * (u32::MAX as u64), "the message is too long for one nonce");
    stream(key, nonce, 1, data);
    tag(key, nonce, associated, data)
}

/// Checks the tag and decrypts `data` where it is; false, with `data` untouched, when the message, the associated
/// data, the nonce or the key is not what was sealed.
pub fn open_in_place(
    key: &[u8; 32],
    nonce: &[u8; NONCE],
    associated: &[u8],
    data: &mut [u8],
    sealed_tag: &[u8],
) -> bool {
    if sealed_tag.len() != TAG || data.len() as u64 > 64 * (u32::MAX as u64) {
        return false;
    }
    let expected = tag(key, nonce, associated, data);
    // Every byte is compared, so the time taken does not show where a forged tag first differs.
    if expected.iter().zip(sealed_tag).fold(0u8, |difference, (a, b)| difference | (a ^ b)) != 0 {
        return false;
    }
    stream(key, nonce, 1, data);
    true
}

/// HChaCha20: a 32-byte subkey from the key and the first 16 bytes of an extended nonce (XChaCha20's first step).
fn hchacha20(key: &[u8; 32], nonce: &[u8]) -> crate::zeroize::Zeroizing<[u8; 32]> {
    let mut x = [
        0x6170_7865,
        0x3320_646e,
        0x7962_2d32,
        0x6b20_6574,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        word(nonce),
        word(&nonce[4..]),
        word(&nonce[8..]),
        word(&nonce[12..]),
    ];
    for (slot, bytes) in x[4..12].iter_mut().zip(key.as_chunks::<4>().0.iter()) {
        *slot = word(bytes);
    }
    macro_rules! quarter {
        ($a:expr, $b:expr, $c:expr, $d:expr) => {
            x[$a] = x[$a].wrapping_add(x[$b]);
            x[$d] = (x[$d] ^ x[$a]).rotate_left(16);
            x[$c] = x[$c].wrapping_add(x[$d]);
            x[$b] = (x[$b] ^ x[$c]).rotate_left(12);
            x[$a] = x[$a].wrapping_add(x[$b]);
            x[$d] = (x[$d] ^ x[$a]).rotate_left(8);
            x[$c] = x[$c].wrapping_add(x[$d]);
            x[$b] = (x[$b] ^ x[$c]).rotate_left(7);
        };
    }
    for _ in 0..10 {
        quarter!(0, 4, 8, 12);
        quarter!(1, 5, 9, 13);
        quarter!(2, 6, 10, 14);
        quarter!(3, 7, 11, 15);
        quarter!(0, 5, 10, 15);
        quarter!(1, 6, 11, 12);
        quarter!(2, 7, 8, 13);
        quarter!(3, 4, 9, 14);
    }
    let mut out = crate::zeroize::Zeroizing::new([0u8; 32]);
    for (i, w) in x[..4].iter().chain(&x[12..]).enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    x.zeroize();
    out
}

pub const XNONCE: usize = 24;

fn x_parts(key: &[u8; 32], nonce: &[u8; XNONCE]) -> (crate::zeroize::Zeroizing<[u8; 32]>, [u8; NONCE]) {
    let mut short = [0u8; NONCE];
    short[4..].copy_from_slice(&nonce[16..]);
    (hchacha20(key, &nonce[..16]), short)
}

/// XChaCha20-Poly1305: the same AEAD with a 24-byte nonce, safe to pick at random for every message.
pub fn xseal_in_place(key: &[u8; 32], nonce: &[u8; XNONCE], associated: &[u8], data: &mut [u8]) -> [u8; TAG] {
    let (subkey, short) = x_parts(key, nonce);
    seal_in_place(&subkey, &short, associated, data)
}

pub fn xopen_in_place(
    key: &[u8; 32],
    nonce: &[u8; XNONCE],
    associated: &[u8],
    data: &mut [u8],
    sealed_tag: &[u8],
) -> bool {
    let (subkey, short) = x_parts(key, nonce);
    open_in_place(&subkey, &short, associated, data, sealed_tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    fn sealed(key: &[u8; 32], nonce: &[u8; NONCE], associated: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let mut out = plaintext.to_vec();
        let tag = seal_in_place(key, nonce, associated, &mut out);
        out.extend_from_slice(&tag);
        out
    }

    #[test]
    fn matches_rfc_8439_and_a_second_implementation() {
        // The example of RFC 8439 section 2.8.2.
        let key: [u8; 32] = core::array::from_fn(|i| 0x80 + i as u8);
        let nonce: [u8; 12] = hex("070000004041424344454647").try_into().unwrap();
        let text = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let out = sealed(&key, &nonce, &hex("50515253c0c1c2c3c4c5c6c7"), text);
        assert_eq!(
            out,
            hex(
                "d31a8d34648e60db7b86afbc53ef7ec2a4aded51296e08fea9e2b5a736ee62d63dbea45e8ca9671282fafb69da92728b1a71de0a9e060b2905d6a5b67ecd3b3692ddbd7f2d778b8c9803aee328091b58fab324e4fad675945585808b4831d7bc3ff4def08e4b7a9de576d26586cec64b61161ae10b594f09e26a7e902ecbd0600691"
            )
        );
        assert_eq!(out[out.len() - TAG..].to_vec(), hex("1ae10b594f09e26a7e902ecbd0600691"));
        // Nothing at all, and all-ones inputs that push every limb to its carry.
        assert_eq!(sealed(&[0; 32], &[0; 12], &[], &[]), hex("4eb972c9a8fb3a1b382bb4d36f5ffad1"));
        assert_eq!(
            sealed(&[255; 32], &[255; 12], &[255; 17], &[255; 300]),
            hex(
                "22d8bfc313e141bd692c82cec7785b295f8ddae08dbbc49a2deb545ef8a39534d8c0bdab2521070568ade0405d54eebcfecd35122cb5133d931f64722e053522921fa005c4cc1d4bfe7673c8a164fed502ff85a80d681dcb64db2cec4469f41878cf87d636346a245a39e5afa33cb63b09977af03ee19d2533e7ccad992d5a217094d125fa524b6f5745f1f2bbd998389a0e437072189349878a4309637385b9c798c87f129c19615fe3a1e8e025f9c9e3290060a2954a81f12bfc3d4f814ad8d009788b553270340b499c9b77e206bbb98842cef14c295bbf148816d90b4507c5a7ce0f1e04700d7e3b3c2f9694020792b87fb8b1f7a1ad87d966636ae6fe22a9fbfb012a1a17ab8b5e95b8ff34d19e9ebf1778118bfdb491156d90cf9d90eea83e219980ac460dbafcda2012d2ccffe4370ad7915f2fb30f1b8265"
            )
        );
    }

    #[test]
    fn a_changed_message_is_refused() {
        let out = sealed(&[9; 32], &[3; 12], b"header", b"some secret text");
        let (data, tag) = out.split_at(out.len() - TAG);
        let mut opened = data.to_vec();
        assert!(open_in_place(&[9; 32], &[3; 12], b"header", &mut opened, tag));
        assert_eq!(opened, b"some secret text");
        for index in 0..out.len() {
            let mut changed = out.clone();
            changed[index] ^= 0x80;
            let (data, tag) = changed.split_at_mut(data.len());
            assert!(!open_in_place(&[9; 32], &[3; 12], b"header", data, tag));
        }
        assert!(!open_in_place(&[9; 32], &[3; 12], b"other", &mut data.to_vec(), tag));
    }
}
