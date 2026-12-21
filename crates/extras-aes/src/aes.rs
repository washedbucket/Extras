//! AES-128 and AES-256 in Galois/Counter Mode (NIST SP 800-38D), written here so nothing outside the standard
//! library is needed for it. The block cipher uses the processor's AES instructions on x86-64 and arm64; elsewhere it runs a
//! version without tables or branches on secret data, so its timing tells nothing about the key. Checked against
//! the FIPS 197 and GCM specification vectors in the tests below.

use alloc::vec::Vec;

use crate::zeroize::Zeroize;

/// Round keys of AES-256; AES-128 uses the first eleven.
const MAX_ROUNDS: usize = 14;
/// Bytes of the authentication tag that ends every sealed message.
pub const TAG: usize = 16;
/// Bytes of the nonce. A nonce must never be used twice with one key.
pub const NONCE: usize = 12;

/// Multiplies in GF(2^8) modulo x^8 + x^4 + x^3 + x + 1, in the same time for every input.
fn gmul(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0u8;
    for _ in 0..8 {
        product ^= a & 0u8.wrapping_sub(b & 1);
        let carry = 0u8.wrapping_sub(a >> 7);
        a = (a << 1) ^ (carry & 0x1b);
        b >>= 1;
    }
    product
}

/// The AES S-box computed instead of looked up: the inverse in GF(2^8) (x^254), then the affine map.
fn sbox(x: u8) -> u8 {
    let x2 = gmul(x, x);
    let x4 = gmul(x2, x2);
    let x8 = gmul(x4, x4);
    let x16 = gmul(x8, x8);
    let x32 = gmul(x16, x16);
    let x64 = gmul(x32, x32);
    let x128 = gmul(x64, x64);
    let inverse = gmul(gmul(gmul(x2, x4), gmul(x8, x16)), gmul(gmul(x32, x64), x128));
    inverse ^ inverse.rotate_left(1) ^ inverse.rotate_left(2) ^ inverse.rotate_left(3) ^ inverse.rotate_left(4) ^ 0x63
}

type RoundKeys = [[u8; 16]; MAX_ROUNDS + 1];

/// The round keys of a 16-byte or 32-byte key, and how many rounds they are for.
fn expand(key: &[u8]) -> (RoundKeys, usize) {
    let length = key.len() / 4;
    let rounds = length + 6;
    let mut words = [[0u8; 4]; 4 * (MAX_ROUNDS + 1)];
    for (word, bytes) in words.iter_mut().zip(key.as_chunks::<4>().0.iter()) {
        word.copy_from_slice(bytes);
    }
    let mut constant = 1u8;
    for i in length..4 * (rounds + 1) {
        let mut t = words[i - 1];
        if i % length == 0 {
            t = [sbox(t[1]) ^ constant, sbox(t[2]), sbox(t[3]), sbox(t[0])];
            constant = gmul(constant, 2);
        } else if length > 6 && i % length == 4 {
            t = t.map(sbox);
        }
        for (k, byte) in t.iter().enumerate() {
            words[i][k] = words[i - length][k] ^ byte;
        }
    }
    let mut keys = [[0u8; 16]; MAX_ROUNDS + 1];
    for (key, four) in keys.iter_mut().zip(words.as_chunks::<4>().0.iter()) {
        for (k, word) in four.iter().enumerate() {
            key[4 * k..4 * k + 4].copy_from_slice(word);
        }
    }
    words.zeroize();
    (keys, rounds)
}

/// One block without processor support and without tables.
fn encrypt_portable(keys: &RoundKeys, rounds: usize, block: &mut [u8; 16]) {
    let add = |state: &mut [u8; 16], key: &[u8; 16]| state.iter_mut().zip(key).for_each(|(s, k)| *s ^= k);
    add(block, &keys[0]);
    #[allow(clippy::needless_range_loop)]
    for round in 1..=rounds {
        let mut next = [0u8; 16];
        // SubBytes and ShiftRows together: row r of column c comes from column c + r.
        for column in 0..4 {
            for row in 0..4 {
                next[row + 4 * column] = sbox(block[row + 4 * ((column + row) % 4)]);
            }
        }
        if round < rounds {
            for column in next.as_chunks_mut::<4>().0 {
                let [a, b, c, d] = [column[0], column[1], column[2], column[3]];
                let all = a ^ b ^ c ^ d;
                column[0] = a ^ all ^ gmul(a ^ b, 2);
                column[1] = b ^ all ^ gmul(b ^ c, 2);
                column[2] = c ^ all ^ gmul(c ^ d, 2);
                column[3] = d ^ all ^ gmul(d ^ a, 2);
            }
        }
        add(&mut next, &keys[round]);
        *block = next;
    }
}

/// SAFETY: every pointer is to 16 readable or writable bytes, and unaligned loads and stores are used.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "aes,sse2")]
unsafe fn encrypt_ni(keys: &RoundKeys, rounds: usize, block: &mut [u8; 16]) {
    use std::arch::x86_64::*;
    // SAFETY: every pointer is to 16 readable or writable bytes.
    unsafe {
        let key = |i: usize| _mm_loadu_si128(keys[i].as_ptr().cast());
        let mut state = _mm_xor_si128(_mm_loadu_si128(block.as_ptr().cast()), key(0));
        for round in 1..rounds {
            state = _mm_aesenc_si128(state, key(round));
        }
        _mm_storeu_si128(block.as_mut_ptr().cast(), _mm_aesenclast_si128(state, key(rounds)));
    }
}

/// Eight blocks side by side: the rounds of one do not wait for those of another.
///
/// SAFETY: the caller checked the AES instructions are there.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "aes,sse2")]
unsafe fn encrypt8_ni(keys: &RoundKeys, rounds: usize, blocks: &mut [[u8; 16]; 8]) {
    use std::arch::x86_64::*;
    // SAFETY: every pointer is to 16 readable or writable bytes.
    unsafe {
        let key = |i: usize| _mm_loadu_si128(keys[i].as_ptr().cast());
        let first = key(0);
        let mut state: [__m128i; 8] =
            core::array::from_fn(|i| _mm_xor_si128(_mm_loadu_si128(blocks[i].as_ptr().cast()), first));
        for round in 1..rounds {
            let k = key(round);
            for s in &mut state {
                *s = _mm_aesenc_si128(*s, k);
            }
        }
        let last = key(rounds);
        for (block, s) in blocks.iter_mut().zip(state) {
            _mm_storeu_si128(block.as_mut_ptr().cast(), _mm_aesenclast_si128(s, last));
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "aes,neon")]
unsafe fn encrypt_ni(keys: &RoundKeys, rounds: usize, block: &mut [u8; 16]) {
    use std::arch::aarch64::*;
    unsafe {
        let key = |i: usize| vld1q_u8(keys[i].as_ptr());
        let mut state = vld1q_u8(block.as_ptr());
        for round in 0..rounds - 1 {
            state = vaesmcq_u8(vaeseq_u8(state, key(round)));
        }
        vst1q_u8(block.as_mut_ptr(), veorq_u8(vaeseq_u8(state, key(rounds - 1)), key(rounds)));
    }
}

fn has_instructions() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("aes");
    #[cfg(target_arch = "aarch64")]
    return std::arch::is_aarch64_feature_detected!("aes");
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    false
}

/// Multiplies in GF(2^128) as GCM orders its bits, one bit per step, in the same time for every input. The
/// reference the fast path is checked against, and the path of processors without a carry-less multiply.
fn ghash_multiply_portable(x: u128, h: u128) -> u128 {
    let (mut product, mut v) = (0u128, h);
    for bit in (0..128).rev() {
        product ^= v & 0u128.wrapping_sub((x >> bit) & 1);
        let low = 0u128.wrapping_sub(v & 1);
        v = (v >> 1) ^ ((0xe1u128 << 120) & low);
    }
    product
}

/// The product of two 64-bit polynomials over GF(2), by the processor's carry-less multiply.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "pclmulqdq,sse2")]
unsafe fn carryless(a: u64, b: u64) -> u128 {
    use std::arch::x86_64::*;
    // SAFETY: plain register operations; the caller checked the instruction is there.
    unsafe {
        core::mem::transmute::<__m128i, u128>(_mm_clmulepi64_si128(
            _mm_set_epi64x(0, a as i64),
            _mm_set_epi64x(0, b as i64),
            0,
        ))
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "aes,neon")]
unsafe fn carryless(a: u64, b: u64) -> u128 {
    std::arch::aarch64::vmull_p64(a, b)
}

/// The same product as `ghash_multiply_portable` through carry-less multiplies. GCM stores polynomials with the
/// bits reversed, so the 256-bit product comes out reversed and one place short; shifted left by one, its high
/// half is the low half of the true product and its low half is the part to fold back in modulo
/// x^128 + x^7 + x^2 + x + 1, where multiplying by x is a shift to the right.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "pclmulqdq,sse2"))]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "aes,neon"))]
unsafe fn ghash_multiply_fast(x: u128, h: u128) -> u128 {
    // SAFETY: the caller checked the instruction is there.
    let (low, high) = unsafe { product(x, h) };
    reduce(low, high)
}

/// The 256-bit product as its two halves, by three carry-less multiplies (Karatsuba).
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "pclmulqdq,sse2"))]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "aes,neon"))]
unsafe fn product(x: u128, h: u128) -> (u128, u128) {
    let (x0, x1, h0, h1) = (x as u64, (x >> 64) as u64, h as u64, (h >> 64) as u64);
    // SAFETY: the caller checked the instruction is there.
    let (low, both, high) = unsafe { (carryless(x0, h0), carryless(x0 ^ x1, h0 ^ h1), carryless(x1, h1)) };
    let middle = both ^ low ^ high;
    (low ^ (middle << 64), high ^ (middle >> 64))
}

/// Brings a product, or a sum of products, back into the field.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn reduce(low: u128, high: u128) -> u128 {
    let (fold, mut result) = (low << 1, (high << 1) | (low >> 127));
    result ^= fold ^ (fold >> 1) ^ (fold >> 2) ^ (fold >> 7);
    // What the three shifts pushed off the end wraps around once more.
    for shift in [1, 2, 7] {
        let spilled = fold << (128 - shift);
        result ^= spilled ^ (spilled >> 1) ^ (spilled >> 2) ^ (spilled >> 7);
    }
    result
}

/// Hashes eight blocks at a time: each is multiplied by its own power of H, the products are added unreduced, and
/// the sum is reduced once.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "pclmulqdq,sse2"))]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "aes,neon"))]
unsafe fn ghash_eights(powers: &[u128; 8], mut hash: u128, chunks: &[[u8; 128]]) -> u128 {
    for chunk in chunks {
        let (mut low, mut high) = (0u128, 0u128);
        for (i, block) in chunk.as_chunks::<16>().0.iter().enumerate() {
            let word = u128::from_be_bytes(*block) ^ if i == 0 { hash } else { 0 };
            // SAFETY: the caller checked the instruction is there.
            let (l, h) = unsafe { product(word, powers[7 - i]) };
            low ^= l;
            high ^= h;
        }
        hash = reduce(low, high);
    }
    hash
}

/// True when this processor runs both AES and GHASH on its own instructions, which is when AES-GCM is the fast
/// cipher to prefer.
pub fn accelerated() -> bool {
    has_instructions() && has_carryless()
}

fn has_carryless() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("pclmulqdq");
    #[cfg(target_arch = "aarch64")]
    return std::arch::is_aarch64_feature_detected!("aes");
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    false
}

/// A key ready to seal and open messages. The key material is wiped when this is dropped.
pub struct AesGcm {
    keys: RoundKeys,
    rounds: usize,
    hash_key: u128,
    instructions: bool,
    carryless: bool,
}

impl Drop for AesGcm {
    fn drop(&mut self) {
        self.keys.zeroize();
        self.hash_key.zeroize();
    }
}

impl AesGcm {
    /// AES-256.
    pub fn new(key: &[u8; 32]) -> Self {
        Self::with(key, has_instructions(), has_carryless())
    }

    /// AES-128.
    pub fn new_128(key: &[u8; 16]) -> Self {
        Self::with(key, has_instructions(), has_carryless())
    }

    fn with(key: &[u8], instructions: bool, carryless: bool) -> Self {
        let (keys, rounds) = expand(key);
        let mut cipher = Self { keys, rounds, hash_key: 0, instructions, carryless };
        let mut zero = [0u8; 16];
        cipher.encrypt(&mut zero);
        cipher.hash_key = u128::from_be_bytes(zero);
        cipher
    }

    fn encrypt(&self, block: &mut [u8; 16]) {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        if self.instructions {
            // SAFETY: `instructions` is only true when the processor reported the AES instructions.
            return unsafe { encrypt_ni(&self.keys, self.rounds, block) };
        }
        encrypt_portable(&self.keys, self.rounds, block)
    }

    fn multiply(&self, x: u128) -> u128 {
        self.times(x, self.hash_key)
    }

    fn times(&self, x: u128, h: u128) -> u128 {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        if self.carryless {
            // SAFETY: `carryless` is only true when the processor reported the carry-less multiply.
            return unsafe { ghash_multiply_fast(x, h) };
        }
        ghash_multiply_portable(x, h)
    }

    /// XORs `data` with the key stream that starts at block `counter` of this nonce.
    fn stream(&self, nonce: &[u8; NONCE], mut counter: u32, data: &mut [u8]) {
        #[allow(unused_mut)]
        let mut data = data;
        #[cfg(target_arch = "x86_64")]
        if self.instructions {
            let (eights, rest) = data.as_chunks_mut::<128>();
            for chunk in eights {
                let mut blocks = [[0u8; 16]; 8];
                for block in &mut blocks {
                    block[..NONCE].copy_from_slice(nonce);
                    block[NONCE..].copy_from_slice(&counter.to_be_bytes());
                    counter = counter.wrapping_add(1);
                }
                // SAFETY: `instructions` is only true when the processor reported the AES instructions.
                unsafe { encrypt8_ni(&self.keys, self.rounds, &mut blocks) };
                chunk.iter_mut().zip(blocks.as_flattened()).for_each(|(byte, key)| *byte ^= key);
            }
            data = rest;
        }
        for chunk in data.chunks_mut(16) {
            let mut block = [0u8; 16];
            block[..NONCE].copy_from_slice(nonce);
            block[NONCE..].copy_from_slice(&counter.to_be_bytes());
            self.encrypt(&mut block);
            chunk.iter_mut().zip(block).for_each(|(byte, key)| *byte ^= key);
            counter = counter.wrapping_add(1);
        }
    }

    fn tag(&self, nonce: &[u8; NONCE], associated: &[u8], ciphertext: &[u8]) -> [u8; TAG] {
        let mut hash = 0u128;
        // Four blocks at once by the powers of H: the four products are independent, so they run side by side.
        let h1 = self.hash_key;
        let h2 = self.times(h1, h1);
        let h3 = self.times(h2, h1);
        let h4 = self.times(h3, h1);
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        let powers = (self.carryless && ciphertext.len() >= 128).then(|| {
            let mut powers = [h1, h2, h3, h4, 0, 0, 0, 0];
            for i in 4..8 {
                powers[i] = self.times(powers[i - 1], h1);
            }
            powers
        });
        for part in [associated, ciphertext] {
            #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
            let part = match &powers {
                Some(powers) => {
                    let (eights, rest) = part.as_chunks::<128>();
                    // SAFETY: the powers are only made when `carryless` is true.
                    hash = unsafe { ghash_eights(powers, hash, eights) };
                    rest
                }
                None => part,
            };
            let (fours, rest) = part.as_chunks::<64>();
            for chunk in fours {
                let word = |i: usize| u128::from_be_bytes(chunk[16 * i..16 * i + 16].try_into().expect("16 bytes"));
                hash = self.times(hash ^ word(0), h4)
                    ^ self.times(word(1), h3)
                    ^ self.times(word(2), h2)
                    ^ self.times(word(3), h1);
            }
            for chunk in rest.chunks(16) {
                let mut block = [0u8; 16];
                block[..chunk.len()].copy_from_slice(chunk);
                hash = self.multiply(hash ^ u128::from_be_bytes(block));
            }
        }
        let lengths = ((associated.len() as u128 * 8) << 64) | (ciphertext.len() as u128 * 8);
        let mut tag = self.multiply(hash ^ lengths).to_be_bytes();
        self.stream(nonce, 1, &mut tag);
        tag
    }

    /// Encrypts `data` where it is and returns its tag. `associated` is authenticated but not encrypted.
    /// Panics past GCM's limit of about 64 GB per message.
    pub fn seal_in_place(&self, nonce: &[u8; NONCE], associated: &[u8], data: &mut [u8]) -> [u8; TAG] {
        assert!(data.len() as u64 <= (1 << 36) - 32, "the message is too long for one GCM nonce");
        self.stream(nonce, 2, data);
        self.tag(nonce, associated, data)
    }

    /// Checks the tag and decrypts `data` where it is; false, with `data` untouched, when the message, the
    /// associated data, the nonce or the key is not what was sealed.
    pub fn open_in_place(&self, nonce: &[u8; NONCE], associated: &[u8], data: &mut [u8], tag: &[u8]) -> bool {
        if tag.len() != TAG || data.len() as u64 > (1 << 36) - 32 {
            return false;
        }
        let expected = self.tag(nonce, associated, data);
        // Every byte is compared, so the time taken does not show where a forged tag first differs.
        if expected.iter().zip(tag).fold(0u8, |difference, (a, b)| difference | (a ^ b)) != 0 {
            return false;
        }
        self.stream(nonce, 2, data);
        true
    }

    /// Encrypts `plaintext` and returns the ciphertext followed by its tag.
    pub fn seal(&self, nonce: &[u8; NONCE], associated: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(plaintext.len() + TAG);
        out.extend_from_slice(plaintext);
        let tag = self.seal_in_place(nonce, associated, &mut out);
        out.extend_from_slice(&tag);
        out
    }

    /// Checks the tag and decrypts; `None` when anything is not what was sealed.
    pub fn open(&self, nonce: &[u8; NONCE], associated: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        let (ciphertext, tag) = sealed.split_at_checked(sealed.len().checked_sub(TAG)?)?;
        let mut out = ciphertext.to_vec();
        self.open_in_place(nonce, associated, &mut out, tag).then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn block_cipher_matches_fips_197_on_both_paths() {
        let key: [u8; 32] = core::array::from_fn(|i| i as u8);
        for instructions in [false, has_instructions()] {
            let short = AesGcm::with(&key[..16], instructions, false);
            let mut block: [u8; 16] = hex("00112233445566778899aabbccddeeff").try_into().unwrap();
            short.encrypt(&mut block);
            assert_eq!(block.to_vec(), hex("69c4e0d86a7b0430d8cdb78070b4c55a"));
            let cipher = AesGcm::with(&key, instructions, false);
            let mut block: [u8; 16] = hex("00112233445566778899aabbccddeeff").try_into().unwrap();
            cipher.encrypt(&mut block);
            assert_eq!(block.to_vec(), hex("8ea2b7ca516745bfeafc49904b496089"));
        }
        assert_eq!([sbox(0x00), sbox(0x01), sbox(0x53), sbox(0xff)], [0x63, 0x7c, 0xed, 0x16]);
    }

    #[test]
    fn gcm_matches_the_specification_vectors() {
        for (instructions, carryless) in [(false, false), (has_instructions(), has_carryless())] {
            // Test case 2, with a 128-bit key.
            assert_eq!(
                AesGcm::with(&[0; 16], instructions, carryless).seal(&[0; 12], &[], &[0; 16]),
                hex("0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf")
            );
            // Test cases 13 and 14 of the GCM specification: a zero key and nonce, no data and one zero block.
            let cipher = AesGcm::with(&[0; 32], instructions, carryless);
            assert_eq!(cipher.seal(&[0; 12], &[], &[]), hex("530f8afbc74536b9a963b4f1c4cb738b"));
            assert_eq!(
                cipher.seal(&[0; 12], &[], &[0; 16]),
                hex("cea7403d4d606b6e074ec5d3baf39d18d0d1c8a799996bf0265b98b5d48ab919")
            );
            // Test case 16: associated data and a message that does not end on a block.
            let key: [u8; 32] =
                hex("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308").try_into().unwrap();
            let nonce: [u8; 12] = hex("cafebabefacedbaddecaf888").try_into().unwrap();
            let associated = hex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
            let plaintext = hex(
                "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
            );
            let cipher = AesGcm::with(&key, instructions, carryless);
            let sealed = cipher.seal(&nonce, &associated, &plaintext);
            assert_eq!(
                sealed,
                hex(concat!(
                    "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662",
                    "76fc6ece0f4e1768cddf8853bb2d551b"
                ))
            );
            assert_eq!(cipher.open(&nonce, &associated, &sealed), Some(plaintext));
        }
    }

    #[test]
    fn the_carryless_multiply_agrees_with_the_bit_by_bit_one() {
        if !has_carryless() {
            return;
        }
        // A fixed sequence that reaches every bit position: each value is the last one multiplied on.
        let (mut x, mut h) =
            (0x0123_4567_89ab_cdef_fedc_ba98_7654_3210u128, 0x8000_0000_0000_0000_0000_0000_0000_0001u128);
        for _ in 0..2000 {
            let slow = ghash_multiply_portable(x, h);
            #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
            assert_eq!(unsafe { ghash_multiply_fast(x, h) }, slow);
            (x, h) = (slow.rotate_left(13) ^ h, x.wrapping_mul(0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c835) ^ slow);
        }
        for edge in [0, 1, u128::MAX, 1 << 127] {
            #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
            assert_eq!(unsafe { ghash_multiply_fast(edge, u128::MAX) }, ghash_multiply_portable(edge, u128::MAX));
        }
    }

    #[test]
    fn a_changed_message_is_refused() {
        let cipher = AesGcm::new(&[7; 32]);
        let sealed = cipher.seal(&[1; 12], b"header", b"secret text");
        assert_eq!(cipher.open(&[1; 12], b"header", &sealed).as_deref(), Some(&b"secret text"[..]));
        assert!(cipher.open(&[1; 12], b"other", &sealed).is_none());
        assert!(cipher.open(&[2; 12], b"header", &sealed).is_none());
        for index in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[index] ^= 1;
            assert!(cipher.open(&[1; 12], b"header", &changed).is_none());
        }
        assert!(cipher.open(&[1; 12], b"header", &sealed[..TAG - 1]).is_none());
    }
}
