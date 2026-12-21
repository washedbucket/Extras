//! CRC-32 (IEEE 802.3, the ZIP and gzip checksum), table-driven.

const fn table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static TABLE: [u32; 256] = table();

static SLICES: [[u32; 256]; 8] = slices();

const fn slices() -> [[u32; 256]; 8] {
    let mut out = [table(); 8];
    let mut place = 1;
    while place < 8 {
        let mut i = 0;
        while i < 256 {
            let before = out[place - 1][i];
            out[place][i] = (before >> 8) ^ out[0][(before & 0xff) as usize];
            i += 1;
        }
        place += 1;
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "pclmulqdq,sse4.1")]
unsafe fn fold(crc: u32, data: &[u8]) -> u32 {
    use std::arch::x86_64::*;
    unsafe {
        let load = |at: usize| _mm_loadu_si128(data.as_ptr().add(at).cast());
        let step = |x: __m128i, k: __m128i, next: __m128i| {
            let low = _mm_clmulepi64_si128(x, k, 0x00);
            let high = _mm_clmulepi64_si128(x, k, 0x11);
            _mm_xor_si128(_mm_xor_si128(low, high), next)
        };
        let four = _mm_set_epi64x(0x1_c6e4_1596, 0x1_5444_2bd4);
        let one = _mm_set_epi64x(0x0_ccaa_009e, 0x1_7519_97d0);
        let mut x = [_mm_xor_si128(load(0), _mm_cvtsi32_si128(crc as i32)), load(16), load(32), load(48)];
        let mut at = 64;
        while at + 64 <= data.len() {
            for (lane, value) in x.iter_mut().enumerate() {
                *value = step(*value, four, load(at + lane * 16));
            }
            at += 64;
        }
        let mut sum = step(x[0], one, x[1]);
        sum = step(sum, one, x[2]);
        sum = step(sum, one, x[3]);
        while at + 16 <= data.len() {
            sum = step(sum, one, load(at));
            at += 16;
        }
        let mask = _mm_setr_epi32(!0, 0, !0, 0);
        sum = _mm_xor_si128(_mm_srli_si128(sum, 8), _mm_clmulepi64_si128(sum, one, 0x10));
        let top = _mm_srli_si128(sum, 4);
        sum = _mm_clmulepi64_si128(_mm_and_si128(sum, mask), _mm_set_epi64x(0, 0x1_63cd_6124), 0x00);
        sum = _mm_xor_si128(sum, top);
        let barrett = _mm_set_epi64x(0x1_f701_1641, 0x1_db71_0641);
        let mut quotient = _mm_clmulepi64_si128(_mm_and_si128(sum, mask), barrett, 0x10);
        quotient = _mm_clmulepi64_si128(_mm_and_si128(quotient, mask), barrett, 0x00);
        _mm_extract_epi32(_mm_xor_si128(sum, quotient), 1) as u32
    }
}

/// A running CRC-32.
#[derive(Debug, Clone, Copy, Default)]
pub struct Crc32 {
    state: u32,
}

impl Crc32 {
    pub fn new() -> Crc32 {
        Crc32 { state: 0 }
    }

    pub fn update(&mut self, data: &[u8]) {
        let mut c = !self.state;
        #[cfg(target_arch = "x86_64")]
        let data = if data.len() >= 128 && std::arch::is_x86_feature_detected!("pclmulqdq") {
            let whole = data.len() & !15;
            c = unsafe { fold(c, &data[..whole]) };
            &data[whole..]
        } else {
            data
        };
        let mut blocks = data.chunks_exact(8);
        for block in &mut blocks {
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(block);
            let word = u64::from_le_bytes(bytes) ^ u64::from(c);
            c = (0..8).fold(0, |sum, place| sum ^ SLICES[7 - place][(word >> (8 * place)) as usize & 0xff]);
        }
        for &b in blocks.remainder() {
            c = TABLE[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
        }
        self.state = !c;
    }

    pub fn finalize(&self) -> u32 {
        self.state
    }
}

pub fn checksum(data: &[u8]) -> u32 {
    let mut c = Crc32::new();
    c.update(data);
    c.finalize()
}

#[cfg(test)]
mod tests {
    #[test]
    fn folding_matches_bit_by_bit() {
        let data: Vec<u8> = (0..5000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        for length in (0..600).chain([1000, 4096, 4999, 5000]) {
            let mut c = !0u32;
            for &b in &data[..length] {
                c ^= u32::from(b);
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                }
            }
            assert_eq!(super::checksum(&data[..length]), !c, "{length}");
        }
    }
}

#[cfg(debug_assertions)]
#[allow(dead_code)]
fn self_check() {
    debug_assert_eq!(checksum(b"123456789"), 0xCBF4_3926);
}
